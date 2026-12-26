import type { ReactNode } from "react";
import { create } from "zustand";
import { call, toAppError } from "@/lib/api";
import { forget } from "@/lib/meta";
import type { AppError, AppInfo, Engine, Favorite, Group, Info, ObjectInfo, Plan, Profile, SavedProfile, ScriptResult, Settings, SqlInfo, TxInfo } from "@/lib/types";

export type Section = "connections" | "explorer" | "saved" | "history" | "diagrams" | "backups";
export type TabKind = "sql" | "table" | "object" | "diagram" | "monitor" | "roles" | "compare" | "backup" | "redis" | "mongo" | "code" | "settings";
export type Pane = 0 | 1;

export interface Tab {
  id: string;
  kind: TabKind;
  title: string;
  pane: Pane;
  profileId: string | null;
  database: string;
  schema: string;
  object?: ObjectInfo;
  /** Tab inside the tab */
  view?: string;
  /** Rows a table tab starts with, for example those that belong to a record */
  filters?: { column: string; op: string; value: string }[];
  /** Text of an editor, kept for the next start */
  sql?: string;
  savedId?: string;
  autocommit?: boolean;
  private?: boolean;
}

export interface Session {
  profile: Profile;
  info: Info;
  /** Set when the connection broke. Commands try to open it again. */
  lost?: string;
}

/** What an editor tab is doing, and what it last returned. It is never written to disk. */
export interface Run {
  running: boolean;
  startedAt: number;
  what: "run" | "explain";
  result?: ScriptResult;
  error?: AppError;
  plan?: Plan;
  /** Offset of the text that ran inside the editor, for error markers */
  base: number;
  /** The text had parameters, so it cannot run again on its own */
  params?: boolean;
  tx: TxInfo;
}
export const NO_TX: TxInfo = { state: "none", since: null };

interface Toast {
  id: number;
  tone: "ok" | "bad" | "info";
  text: string;
  hint?: string;
}
interface Modal {
  id: number;
  render: (close: (v?: unknown) => void) => ReactNode;
  resolve: (v: unknown) => void;
}
/** What the details sidebar shows for a table tab */
export interface Selected {
  column?: string;
  pending?: { kind: string; text: string }[];
}

interface State {
  ready: boolean;
  failure: AppError | null;
  info: AppInfo | null;
  settings: Settings | null;
  dark: boolean;
  profiles: SavedProfile[];
  groups: Group[];
  favorites: Favorite[];
  sessions: Record<string, Session>;
  connecting: Record<string, boolean>;
  tabs: Tab[];
  active: [string | null, string | null];
  pane: Pane;
  section: Section;
  sidebar: boolean;
  details: boolean;
  runs: Record<string, Run>;
  /** Unsaved row changes per table tab */
  dirty: Record<string, number>;
  selected: Record<string, Selected>;
  /** Counts up when the structure of a database may have changed */
  version: Record<string, number>;
  /** Counts up when the saved queries, history or backups changed */
  lists: number;
  toasts: Toast[];
  modals: Modal[];
}

export const useApp = create<State>()(() => ({
  ready: false,
  failure: null,
  info: null,
  settings: null,
  dark: true,
  profiles: [],
  groups: [],
  favorites: [],
  sessions: {},
  connecting: {},
  tabs: [],
  active: [null, null],
  pane: 0,
  section: "connections",
  sidebar: true,
  details: false,
  runs: {},
  dirty: {},
  selected: {},
  version: {},
  lists: 0,
  toasts: [],
  modals: [],
}));
const { getState: get, setState: set } = useApp;

// ---- messages and dialogs ----

let next = 1;
export function toast(tone: Toast["tone"], text: string, hint?: string) {
  const id = next++;
  set((s) => ({ toasts: [...s.toasts.slice(-3), { id, tone, text, hint }] }));
  // Errors stay until they are dismissed, so they can be read.
  if (tone !== "bad") window.setTimeout(() => dismiss(id), 4000);
}
export const dismiss = (id: number) => set((s) => ({ toasts: s.toasts.filter((t) => t.id !== id) }));
export function fail(e: unknown) {
  const err = toAppError(e);
  if (err.kind !== "cancelled") toast("bad", err.message, err.hint ?? err.detail);
}
/** Runs an action and shows its error. `undefined` means that it failed. */
export async function attempt<T>(work: Promise<T>): Promise<T | undefined> {
  try {
    return await work;
  } catch (e) {
    fail(e);
    return undefined;
  }
}

/** Shows a dialog and waits for its answer. `undefined` means it was closed. */
export function ask<T>(render: (close: (v?: T) => void) => ReactNode): Promise<T | undefined> {
  return new Promise((resolve) => {
    set((s) => ({ modals: [...s.modals, { id: next++, render: render as Modal["render"], resolve: resolve as Modal["resolve"] }] }));
  });
}
export function answer(m: Modal, v?: unknown) {
  set((s) => ({ modals: s.modals.filter((x) => x.id !== m.id) }));
  m.resolve(v);
}

// ---- start ----

const KEEP = ["tabs", "active", "pane", "section", "sidebar", "details"] as const;
type Kept = Pick<State, (typeof KEEP)[number]>;

function applyTheme() {
  const theme = get().settings?.theme ?? "system";
  const dark = theme === "dark" || (theme === "system" && matchMedia("(prefers-color-scheme: dark)").matches);
  document.documentElement.classList.toggle("dark", dark);
  if (get().dark !== dark) set({ dark });
}

export async function start() {
  try {
    const [info, settings, lists, kept] = await Promise.all([
      call<AppInfo>("app_info"),
      call<Settings>("settings_get"),
      call<{ profiles: SavedProfile[]; groups: Group[]; favorites: Favorite[] }>("profiles_list"),
      call<Kept | null>("state_get", { key: "workspace" }),
    ]);
    const tabs = settings.restoreTabs ? (kept?.tabs ?? []) : [];
    const has = (id: string | null | undefined) => (tabs.some((t) => t.id === id) ? (id ?? null) : null);
    set({
      ready: true,
      failure: null,
      info,
      settings,
      ...lists,
      ...(kept ? { section: kept.section, sidebar: kept.sidebar, details: kept.details } : {}),
      tabs,
      active: [has(kept?.active[0]), has(kept?.active[1])],
      pane: has(kept?.active[1]) ? (kept?.pane ?? 0) : 0,
    });
  } catch (e) {
    set({ failure: toAppError(e) });
    return;
  }
  applyTheme();
  matchMedia("(prefers-color-scheme: dark)").addEventListener("change", applyTheme);
  let timer = 0;
  let last = "";
  useApp.subscribe((s, old) => {
    if (s.settings !== old.settings) applyTheme();
    if (KEEP.every((k) => s[k] === old[k])) return;
    window.clearTimeout(timer);
    timer = window.setTimeout(() => void saveWorkspace(), 600);
  });
  async function saveWorkspace() {
    const s = get();
    // Connections that were never saved cannot be opened again.
    const tabs = s.settings?.restoreTabs ? s.tabs.filter((t) => !t.profileId?.startsWith("quick-")).map(({ filters: _, ...t }) => t) : [];
    const value = { ...Object.fromEntries(KEEP.map((k) => [k, s[k]])), tabs };
    const text = JSON.stringify(value);
    if (text === last) return;
    last = text;
    await call("state_set", { key: "workspace", value }).catch(fail);
  }
}

export async function saveSettings(change: Partial<Settings>) {
  const now = get().settings;
  if (!now) return;
  const settings = await attempt(call<Settings>("settings_set", { settings: { ...now, ...change } }));
  if (settings) set({ settings });
}
export async function loadProfiles() {
  const lists = await attempt(call<{ profiles: SavedProfile[]; groups: Group[]; favorites: Favorite[] }>("profiles_list"));
  if (lists) set(lists);
}
export const touchLists = () => set((s) => ({ lists: s.lists + 1 }));

// ---- connections ----

export const sqlInfo = (s: Session | undefined): SqlInfo | undefined => (s?.info.kind === "sql" ? s.info : undefined);
export const engineOf = (s: Session | undefined): Engine | undefined => sqlInfo(s)?.engine ?? s?.profile.engine;
export const profileName = (id: string | null) => {
  const s = get();
  return (id && (s.sessions[id]?.profile.name ?? s.profiles.find((p) => p.profile.id === id)?.profile.name)) || "No connection";
};

export function setSession(id: string, session: Session | null) {
  set((s) => {
    const sessions = { ...s.sessions };
    if (session) sessions[id] = session;
    else delete sessions[id];
    return { sessions };
  });
}
/** The tables of a database may have changed: cached names are read again. */
export function changed(id: string) {
  forget(id);
  set((s) => ({ version: { ...s.version, [id]: (s.version[id] ?? 0) + 1 } }));
}

// ---- tabs ----

export const patchTab = (id: string, patch: Partial<Tab>) => set((s) => ({ tabs: s.tabs.map((t) => (t.id === id ? { ...t, ...patch } : t)) }));
export const patchRun = (id: string, patch: Partial<Run>) =>
  set((s) => ({ runs: { ...s.runs, [id]: { running: false, startedAt: 0, what: "run", base: 0, tx: NO_TX, ...s.runs[id], ...patch } } }));

export const startRun = (id: string, what: Run["what"], patch: Partial<Run>) => patchRun(id, { running: true, startedAt: Date.now(), what, error: undefined, ...patch });

export function activate(id: string) {
  set((s) => {
    const t = s.tabs.find((x) => x.id === id);
    if (!t) return {};
    const active: State["active"] = [...s.active];
    active[t.pane] = id;
    return { active, pane: t.pane };
  });
}
export function currentTab(s: State = get()): Tab | undefined {
  return s.tabs.find((t) => t.id === s.active[s.pane]);
}

type NewTab = Omit<Tab, "id" | "pane" | "database" | "schema"> & Partial<Pick<Tab, "database" | "schema" | "pane">>;
/** Tabs that show one thing are opened only once. */
export function openTab(t: NewTab): string {
  const s = get();
  const same = (x: Tab) =>
    t.kind !== "sql" && x.kind === t.kind && x.profileId === t.profileId && x.database === (t.database ?? "") && x.schema === (t.schema ?? "") && x.object?.kind === t.object?.kind && x.object?.name === t.object?.name && x.object?.id === t.object?.id;
  const old = t.filters ? undefined : s.tabs.find(same);
  if (old) {
    if (t.view) patchTab(old.id, { view: t.view });
    activate(old.id);
    return old.id;
  }
  const tab: Tab = { database: "", schema: "", pane: s.pane, ...t, id: crypto.randomUUID() };
  const at = s.tabs.findIndex((x) => x.id === s.active[tab.pane]);
  const tabs = [...s.tabs];
  tabs.splice(at < 0 ? tabs.length : at + 1, 0, tab);
  set({ tabs });
  activate(tab.id);
  return tab.id;
}
export function newQuery(from?: Partial<Tab>) {
  const s = get();
  const cur = currentTab(s);
  const id = from?.profileId ?? (cur?.profileId && sqlInfo(s.sessions[cur.profileId]) ? cur.profileId : Object.values(s.sessions).find((x) => sqlInfo(x))?.profile.id) ?? null;
  const info = id ? sqlInfo(s.sessions[id]) : undefined;
  const near = cur?.profileId === id ? cur : undefined;
  const used = new Set(s.tabs.map((t) => t.title));
  let n = 1;
  while (used.has(`Query ${n}`)) n++;
  return openTab({
    kind: "sql",
    title: `Query ${n}`,
    profileId: id,
    database: near?.database || startDatabase(info),
    schema: near?.schema || info?.defaultSchema || "",
    sql: "",
    autocommit: s.settings?.autocommit ?? true,
    ...from,
  });
}
/** Engines with one connection per database need its name. MySQL calls a schema a database. */
export const startDatabase = (info: SqlInfo | undefined) => (info?.capabilities.databases ? (info.database ?? "") : "");

/** Closed tabs of this session, the last one at the end */
const closed: Tab[] = [];
export function reopenTab() {
  const t = closed.pop();
  if (!t) return;
  set((s) => ({ tabs: [...s.tabs, t] }));
  activate(t.id);
}
export function removeTab(id: string) {
  const t = get().tabs.find((x) => x.id === id);
  if (!t) return;
  if (t.kind !== "sql" || t.sql?.trim()) closed.push(t);
  if (closed.length > 30) closed.shift();
  if (t.kind === "sql" && t.profileId && get().sessions[t.profileId]) void call("tab_close", { id: t.profileId, tab: id }).catch(() => undefined);
  set((s) => {
    const side = s.tabs.filter((x) => x.pane === t.pane);
    const at = side.findIndex((x) => x.id === id);
    const tabs = s.tabs.filter((x) => x.id !== id);
    const active: State["active"] = [...s.active];
    if (active[t.pane] === id) active[t.pane] = (side[at + 1] ?? side[at - 1])?.id ?? null;
    const drop = <T,>(r: Record<string, T>) => Object.fromEntries(Object.entries(r).filter(([k]) => k !== id));
    return { tabs, active, pane: active[s.pane] ? s.pane : active[0] ? 0 : active[1] ? 1 : 0, runs: drop(s.runs), dirty: drop(s.dirty), selected: drop(s.selected) };
  });
}
export function moveToPane(id: string, pane: Pane) {
  set((s) => {
    const t = s.tabs.find((x) => x.id === id);
    if (!t || t.pane === pane) return {};
    const active: State["active"] = [...s.active];
    if (active[t.pane] === id) {
      const side = s.tabs.filter((x) => x.pane === t.pane);
      const at = side.findIndex((x) => x.id === id);
      active[t.pane] = (side[at + 1] ?? side[at - 1])?.id ?? null;
    }
    active[pane] = id;
    return { tabs: s.tabs.map((x) => (x.id === id ? { ...x, pane } : x)), active, pane };
  });
}
export function reorderTab(id: string, before: string | null) {
  set((s) => {
    const t = s.tabs.find((x) => x.id === id);
    if (!t || id === before) return {};
    const rest = s.tabs.filter((x) => x.id !== id);
    const at = before ? rest.findIndex((x) => x.id === before) : -1;
    const pane = before ? (rest[at]?.pane ?? t.pane) : t.pane;
    rest.splice(at < 0 ? rest.length : at, 0, { ...t, pane });
    return { tabs: rest };
  });
}

import { Archive, Bookmark, Database, FolderTree, GitFork, History as HistoryIcon, PanelLeft, PanelRight, Plus, Settings, SquareSplitHorizontal, X, type LucideIcon } from "lucide-react";
import { Component, lazy, Suspense, useEffect, useRef, useState, type DragEvent, type ReactNode } from "react";
import { Group, Panel, Separator, useDefaultLayout } from "react-resizable-panels";
import { connect, openConnection } from "@/dialogs/connect";
import { editProfile, quickConnect } from "@/dialogs/ProfileDialog";
import { call, toAppError } from "@/lib/api";
import { runCommand, useCommand, useShortcuts } from "@/lib/commands";
import { plural } from "@/lib/format";
import { COMMANDS, shown } from "@/lib/shortcuts";
import { cn } from "@/lib/utils";
import { Connections, EngineMark } from "@/sidebar/Connections";
import { Explorer } from "@/sidebar/Explorer";
import { Backups, Diagrams, History, Saved } from "@/sidebar/Lists";
import { activate, currentTab, dismiss, engineOf, moveToPane, newQuery, openTab, profileName, removeTab, reopenTab, reorderTab, setSession, toast, useApp, type Pane, type Section, type Tab } from "@/store";
import { CommandPalette } from "./CommandPalette";
import { confirm, Empty, ErrorNote, Loading } from "./common";
import { Details } from "./Details";
import { Button, ContextMenu, IconButton, Menu, Tip } from "./ui";
import { StatusBar } from "./StatusBar";

const SqlTab = lazy(() => import("@/tabs/SqlTab").then((m) => ({ default: m.SqlTab })));
const TableTab = lazy(() => import("@/tabs/TableTab").then((m) => ({ default: m.TableTab })));
const ObjectTab = lazy(() => import("@/tabs/ObjectTab").then((m) => ({ default: m.ObjectTab })));
const DiagramTab = lazy(() => import("@/tabs/DiagramTab").then((m) => ({ default: m.DiagramTab })));
const MonitorTab = lazy(() => import("@/tabs/MonitorTab").then((m) => ({ default: m.MonitorTab })));
const RolesTab = lazy(() => import("@/tabs/RolesTab").then((m) => ({ default: m.RolesTab })));
const CompareTab = lazy(() => import("@/tabs/CompareTab").then((m) => ({ default: m.CompareTab })));
const BackupTab = lazy(() => import("@/tabs/BackupTab").then((m) => ({ default: m.BackupTab })));
const RedisTab = lazy(() => import("@/tabs/RedisTab").then((m) => ({ default: m.RedisTab })));
const MongoTab = lazy(() => import("@/tabs/MongoTab").then((m) => ({ default: m.MongoTab })));
const CodeTab = lazy(() => import("@/tabs/CodeTab").then((m) => ({ default: m.CodeTab })));
const SettingsTab = lazy(() => import("@/tabs/SettingsTab").then((m) => ({ default: m.SettingsTab })));

const SECTIONS: { id: Section; label: string; icon: LucideIcon; view: () => ReactNode }[] = [
  { id: "connections", label: "Connections", icon: Database, view: () => <Connections /> },
  { id: "explorer", label: "Database explorer", icon: FolderTree, view: () => <Explorer /> },
  { id: "saved", label: "Saved queries", icon: Bookmark, view: () => <Saved /> },
  { id: "history", label: "Query history", icon: HistoryIcon, view: () => <History /> },
  { id: "diagrams", label: "Schema diagrams", icon: GitFork, view: () => <Diagrams /> },
  { id: "backups", label: "Backup history", icon: Archive, view: () => <Backups /> },
];

/** One broken view does not take the whole window with it. */
export class Guard extends Component<{ children: ReactNode }, { error: unknown }> {
  override state = { error: null as unknown };
  static getDerivedStateFromError(error: unknown) {
    return { error };
  }
  override render() {
    if (!this.state.error) return this.props.children;
    const e = this.state.error;
    return (
      <div className="p-4">
        <ErrorNote error={`This view stopped working. ${e instanceof Error ? e.message : toAppError(e).message}`} retry={() => this.setState({ error: null })} />
      </div>
    );
  }
}

/** Asks before unsaved changes or an open transaction are lost. */
export async function closeTab(id: string) {
  const s = useApp.getState();
  const t = s.tabs.find((x) => x.id === id);
  if (!t) return;
  const dirty = s.dirty[id] ?? 0;
  const run = s.runs[id];
  if (dirty || run?.tx.state === "active" || run?.running) {
    const ok = await confirm({
      title: `Close ${t.title}?`,
      body: dirty ? `${plural(dirty, "change")} to rows were not committed yet, and will be lost.` : run?.running ? "The running statement is cancelled. What was not committed is rolled back." : "The open transaction is rolled back.",
      action: "Close tab",
      danger: true,
    });
    if (!ok) return;
  }
  removeTab(id);
}

function View({ tab, visible, focused }: { tab: Tab; visible: boolean; focused: boolean }) {
  switch (tab.kind) {
    case "sql":
      return <SqlTab tab={tab} visible={visible} focused={focused} />;
    case "settings":
      return <SettingsTab />;
    default:
      return <Connected tab={tab} focused={focused} />;
  }
}
/** Everything but the editor needs an open connection before it can show anything. */
function Connected({ tab, focused }: { tab: Tab; focused: boolean }) {
  const session = useApp((s) => (tab.profileId ? s.sessions[tab.profileId] : undefined));
  const busy = useApp((s) => Boolean(tab.profileId && s.connecting[tab.profileId]));
  if (!session) {
    const id = tab.profileId;
    const exists = id && useApp.getState().profiles.some((p) => p.profile.id === id);
    return busy ? (
      <Loading label="Connecting" />
    ) : (
      <Empty
        icon={Database}
        title={`${profileName(id)} is not connected`}
        action={
          exists ? (
            <Button variant="primary" onClick={() => void connect(id)}>
              Connect
            </Button>
          ) : (
            <Button onClick={() => void closeTab(tab.id)}>Close tab</Button>
          )
        }
      >
        {exists ? "Connect to see this again." : "This connection does not exist any more."}
      </Empty>
    );
  }
  const p = { tab, focused };
  switch (tab.kind) {
    case "table":
      return <TableTab {...p} />;
    case "object":
      return <ObjectTab {...p} />;
    case "diagram":
      return <DiagramTab {...p} />;
    case "monitor":
      return <MonitorTab {...p} />;
    case "roles":
      return <RolesTab {...p} />;
    case "compare":
      return <CompareTab {...p} />;
    case "backup":
      return <BackupTab {...p} />;
    case "redis":
      return <RedisTab {...p} />;
    case "mongo":
      return <MongoTab {...p} />;
    case "code":
      return <CodeTab {...p} />;
    default:
      return null;
  }
}

function TabStrip({ pane, tabs, active }: { pane: Pane; tabs: Tab[]; active: string | null }) {
  const { runs, dirty, sessions, pane: focusedPane } = useApp();
  const strip = useRef<HTMLDivElement>(null);
  // With braces: newer browsers return a promise here, which is no cleanup function.
  useEffect(() => {
    void strip.current?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: "nearest", inline: "nearest" });
  }, [active, tabs.length]);
  const drop = (e: DragEvent, before: string | null) => {
    const id = e.dataTransfer.getData("application/x-bakudb-tab");
    if (!id) return;
    e.preventDefault();
    e.stopPropagation();
    if (useApp.getState().tabs.find((t) => t.id === id)?.pane !== pane) void move(id, pane);
    reorderTab(id, before);
  };
  return (
    <div className="flex h-8 shrink-0 items-stretch border-b bg-surface" onDragOver={(e) => e.preventDefault()} onDrop={(e) => drop(e, null)}>
      <div ref={strip} role="tablist" aria-label={pane === 0 ? "Open tabs" : "Open tabs, right side"} className="flex min-w-0 flex-1 items-stretch overflow-x-auto [scrollbar-width:none]" onWheel={(e) => (e.currentTarget.scrollLeft += e.deltaY)}>
        {tabs.map((t) => {
          const on = t.id === active;
          const session = t.profileId ? sessions[t.profileId] : undefined;
          const marked = Boolean(dirty[t.id]) || runs[t.id]?.tx.state === "active";
          const production = session?.profile.environment === "production";
          return (
            <ContextMenu
              key={t.id}
              items={() => [
                { label: "Close", keys: shown("mod+w"), onSelect: () => void closeTab(t.id) },
                { label: "Close others", disabled: tabs.length < 2, onSelect: () => void closeMany(tabs.filter((x) => x.id !== t.id)) },
                { label: "Close all", onSelect: () => void closeMany(tabs) },
                { label: pane === 0 ? "Move to the right" : "Move to the left", separated: true, onSelect: () => void move(t.id, pane === 0 ? 1 : 0) },
                ...(t.kind === "sql" ? [{ label: "Duplicate", onSelect: () => void newQuery({ profileId: t.profileId, database: t.database, schema: t.schema, sql: t.sql, title: `${t.title} copy` }) }] : []),
              ]}
            >
              <div
                role="tab"
                tabIndex={on ? 0 : -1}
                aria-selected={on}
                draggable
                title={[t.title, profileName(t.profileId), t.database, t.schema].filter(Boolean).join("\n")}
                onDragStart={(e) => e.dataTransfer.setData("application/x-bakudb-tab", t.id)}
                onDrop={(e) => drop(e, t.id)}
                onMouseDown={(e) => {
                  if (e.button === 0) activate(t.id);
                  if (e.button === 1) {
                    e.preventDefault();
                    void closeTab(t.id);
                  }
                }}
                onKeyDown={(e) => {
                  const at = tabs.indexOf(t);
                  const next = e.key === "ArrowRight" ? tabs[at + 1] : e.key === "ArrowLeft" ? tabs[at - 1] : undefined;
                  if (next) {
                    activate(next.id);
                    (e.currentTarget.parentElement?.children[tabs.indexOf(next)] as HTMLElement | undefined)?.focus();
                  }
                }}
                className={cn(
                  "group flex max-w-56 min-w-24 shrink-0 items-center gap-1.5 border-r border-t-2 border-t-transparent px-2 text-muted focus-visible:-outline-offset-2",
                  on && "bg-background text-foreground",
                  on && (production ? "border-t-bad" : focusedPane === pane ? "border-t-accent" : "border-t-strong"),
                )}
              >
                {session ? <EngineMark engine={engineOf(session)!} /> : t.kind === "settings" ? <Settings className="size-3.5 shrink-0" aria-hidden /> : null}
                <span className="min-w-0 flex-1 truncate">{t.title}</span>
                {runs[t.id]?.running && <span className="size-1.5 shrink-0 animate-pulse rounded-full bg-(--series-1)" aria-label="Running" />}
                {marked && <span className="size-1.5 shrink-0 rounded-full bg-warn" aria-label="Not committed" />}
                <button
                  type="button"
                  tabIndex={-1}
                  aria-label={`Close ${t.title}`}
                  onMouseDown={(e) => e.stopPropagation()}
                  onClick={() => void closeTab(t.id)}
                  className={cn("shrink-0 rounded p-0.5 text-faint opacity-0 group-hover:opacity-100 hover:bg-border hover:text-foreground", on && "opacity-100")}
                >
                  <X className="size-3" />
                </button>
              </div>
            </ContextMenu>
          );
        })}
      </div>
      {pane === focusedPane && (
        <div className="flex items-center px-1">
          <IconButton label={`New SQL tab (${shown("mod+t")})`} className="size-6" onClick={() => newQuery()}>
            <Plus />
          </IconButton>
          <Menu
            trigger={
              <Button variant="ghost" size="icon" className="size-6" aria-label="Tab layout">
                <SquareSplitHorizontal />
              </Button>
            }
            items={[
              { label: pane === 0 ? "Move tab to the right" : "Move tab to the left", disabled: !active, keys: shown("mod+\\"), onSelect: () => active && void move(active, pane === 0 ? 1 : 0) },
              { label: "New SQL tab on the other side", onSelect: () => void newQuery({ pane: pane === 0 ? 1 : 0 }) },
              { label: "Reopen closed tab", separated: true, onSelect: reopenTab },
            ]}
          />
        </div>
      )}
    </div>
  );
}
/** Changes that were not committed live in the view, which is made anew on the other side. */
async function move(id: string, pane: Pane) {
  if (useApp.getState().dirty[id]) return void toast("info", "Commit or discard the changes of this tab before you move it.");
  moveToPane(id, pane);
}
async function closeMany(list: Tab[]) {
  for (const t of list) await closeTab(t.id);
}

function PaneView({ pane }: { pane: Pane }) {
  const all = useApp((s) => s.tabs);
  const active = useApp((s) => s.active[pane]);
  const focusedPane = useApp((s) => s.pane);
  const tabs = all.filter((t) => t.pane === pane);
  // A tab is built when it is first shown, and then kept, so nothing in it gets lost.
  const [seen, setSeen] = useState<Set<string>>(new Set());
  if (active && !seen.has(active)) setSeen(new Set([...seen, active]));
  return (
    <div className="flex h-full min-w-0 flex-col" onMouseDownCapture={() => focusedPane !== pane && active && useApp.setState({ pane })} onFocusCapture={() => focusedPane !== pane && active && useApp.setState({ pane })}>
      <TabStrip pane={pane} tabs={tabs} active={active} />
      <div className="relative min-h-0 flex-1">
        {tabs
          .filter((t) => seen.has(t.id))
          .map((t) => (
            // `invisible` alone is not enough: the diagram makes its tables visible again.
            <div key={t.id} role="tabpanel" aria-label={t.title} className={cn("absolute inset-0", t.id !== active && "invisible opacity-0")} inert={t.id !== active}>
              <Guard>
                <Suspense fallback={<Loading />}>
                  <View tab={t} visible={t.id === active} focused={t.id === active && focusedPane === pane} />
                </Suspense>
              </Guard>
            </div>
          ))}
        {!active && <Welcome />}
      </div>
    </div>
  );
}

function Welcome() {
  const { profiles, sessions } = useApp();
  const recent = [...profiles].sort((a, b) => (b.lastUsedAt ?? 0) - (a.lastUsedAt ?? 0)).slice(0, 6);
  return (
    <div className="flex h-full flex-col items-center justify-center gap-6 overflow-auto p-6">
      <div className="text-center">
        <h1 className="text-lg font-semibold">BakuDB</h1>
        <p className="text-muted">{profiles.length ? "Open a connection, or start with an SQL tab." : "Connect to PostgreSQL, MySQL, MariaDB, SQLite, Redis or MongoDB."}</p>
      </div>
      <div className="flex gap-2">
        <Button variant="primary" onClick={() => void editProfile()}>
          New connection
        </Button>
        <Button onClick={() => void quickConnect().then((id) => id && void openConnection(id))}>Quick connect</Button>
        {Object.keys(sessions).length > 0 && <Button onClick={() => newQuery()}>New SQL tab</Button>}
      </div>
      {recent.length > 0 && (
        <ul className="w-80 max-w-full">
          {recent.map((p) => (
            <li key={p.profile.id}>
              <button type="button" className="flex w-full items-center gap-2 rounded px-2 py-1.5 text-left hover:bg-raised" onClick={() => void openConnection(p.profile.id)}>
                <EngineMark engine={p.profile.engine} on={Boolean(sessions[p.profile.id])} />
                <span className="truncate">{p.profile.name}</span>
              </button>
            </li>
          ))}
        </ul>
      )}
      <dl className="grid grid-cols-[auto_auto] gap-x-4 gap-y-1 text-xs text-muted">
        {(["palette", "newQuery", "run", "searchObjects"] as const).map((id) => {
          const c = COMMANDS.find((x) => x.id === id)!;
          return (
            <div key={id} className="contents">
              <dt className="text-right">{c.label}</dt>
              <dd className="font-mono text-faint">{shown(c.keys)}</dd>
            </div>
          );
        })}
      </dl>
    </div>
  );
}

const sash = "w-px bg-border transition-colors hover:bg-accent focus-visible:bg-accent data-[separator=active]:bg-accent";

export function Shell() {
  const { section, sidebar, details, tabs, settings, sessions } = useApp();
  const split = tabs.some((t) => t.pane === 1);
  const [palette, setPalette] = useState(false);
  const ids = [...(sidebar ? ["left"] : []), "main", ...(details ? ["right"] : [])];
  const outer = useDefaultLayout({ id: "shell", panelIds: ids, storage: localStorage });
  const inner = useDefaultLayout({ id: "panes", panelIds: split ? ["p0", "p1"] : ["p0"], storage: localStorage });
  useShortcuts(settings?.shortcuts ?? NONE);

  const cur = () => currentTab();
  const step = (n: number) => {
    const s = useApp.getState();
    const side = s.tabs.filter((t) => t.pane === s.pane);
    const at = side.findIndex((t) => t.id === s.active[s.pane]);
    const next = side[(at + n + side.length) % side.length];
    if (next) activate(next.id);
  };
  useCommand("palette", () => setPalette(true));
  useCommand("newQuery", () => void newQuery());
  useCommand("closeTab", () => void (cur() && closeTab(cur()!.id)));
  useCommand("reopenTab", reopenTab);
  useCommand("nextTab", () => step(1));
  useCommand("previousTab", () => step(-1));
  useCommand("splitTab", () => void (cur() && move(cur()!.id, cur()!.pane === 0 ? 1 : 0)));
  useCommand("toggleSidebar", () => useApp.setState((s) => ({ sidebar: !s.sidebar })));
  useCommand("toggleDetails", () => useApp.setState((s) => ({ details: !s.details })));
  useCommand("settings", () => void openTab({ kind: "settings", title: "Settings", profileId: null }));
  // While the explorer is hidden, this brings it up. The explorer then takes over.
  useCommand(
    "searchObjects",
    () => {
      useApp.setState({ section: "explorer", sidebar: true });
      window.setTimeout(() => runCommand("searchObjects"), 50);
    },
    !(sidebar && section === "explorer"),
  );

  // Tunnels can break while nobody is looking.
  const tunnelled = Object.values(sessions).filter((s) => s.profile.ssh && !s.lost).map((s) => s.profile.id).join();
  useEffect(() => {
    if (!tunnelled) return;
    const t = window.setInterval(() => {
      for (const id of tunnelled.split(","))
        void call<boolean | null>("connection_state", { id }).then(
          (alive) => {
            const s = useApp.getState().sessions[id];
            if (alive === false && s) setSession(id, { ...s, lost: "The SSH tunnel broke. It is opened again when it is needed." });
          },
          () => undefined,
        );
    }, 10_000);
    return () => window.clearInterval(t);
  }, [tunnelled]);

  const Current = SECTIONS.find((s) => s.id === section) ?? SECTIONS[0]!;
  return (
    <div className="flex h-full flex-col">
      <div className="flex min-h-0 flex-1">
        <nav aria-label="Sections" className="flex w-10 shrink-0 flex-col items-center gap-0.5 border-r bg-surface py-1">
          {SECTIONS.map((s) => {
            const on = sidebar && s.id === section;
            return (
              <Tip key={s.id} text={s.label} side="right">
                <button
                  type="button"
                  aria-label={s.label}
                  aria-pressed={on}
                  onClick={() => useApp.setState({ section: s.id, sidebar: !(on && sidebar) })}
                  className={cn("relative flex size-8 items-center justify-center rounded text-faint hover:text-foreground", on && "bg-raised text-foreground before:absolute before:-left-1 before:h-5 before:w-0.5 before:rounded before:bg-accent")}
                >
                  <s.icon className="size-4" aria-hidden />
                </button>
              </Tip>
            );
          })}
          <div className="mt-auto flex flex-col items-center gap-0.5">
            <IconButton side="right" label={`Left sidebar (${shown("mod+b")})`} aria-pressed={sidebar} onClick={() => runCommand("toggleSidebar")}>
              <PanelLeft />
            </IconButton>
            <IconButton side="right" label={`Details (${shown("mod+alt+b")})`} aria-pressed={details} className={details ? "text-foreground" : ""} onClick={() => runCommand("toggleDetails")}>
              <PanelRight />
            </IconButton>
            <IconButton side="right" label={`Settings (${shown("mod+,")})`} onClick={() => runCommand("settings")}>
              <Settings />
            </IconButton>
          </div>
        </nav>
        <Group orientation="horizontal" defaultLayout={outer.defaultLayout} onLayoutChanged={outer.onLayoutChanged} className="min-w-0 flex-1">
          {sidebar && (
            <>
              <Panel id="left" defaultSize="21%" minSize="12%" maxSize="45%">
                <aside aria-label={Current.label} className="flex h-full flex-col bg-surface">
                  <h2 className="flex h-8 shrink-0 items-center border-b px-3 text-xs font-semibold">{Current.label}</h2>
                  <Guard key={section}>{Current.view()}</Guard>
                </aside>
              </Panel>
              <Separator className={sash} />
            </>
          )}
          <Panel id="main" minSize="30%">
            <Group orientation="horizontal" defaultLayout={inner.defaultLayout} onLayoutChanged={inner.onLayoutChanged} className="h-full">
              <Panel id="p0" minSize="20%">
                <PaneView pane={0} />
              </Panel>
              {split && (
                <>
                  <Separator className={sash} />
                  <Panel id="p1" minSize="20%">
                    <PaneView pane={1} />
                  </Panel>
                </>
              )}
            </Group>
          </Panel>
          {details && (
            <>
              <Separator className={sash} />
              <Panel id="right" defaultSize="20%" minSize="12%" maxSize="45%">
                <Guard>
                  <Details />
                </Guard>
              </Panel>
            </>
          )}
        </Group>
      </div>
      <StatusBar />
      <CommandPalette open={palette} onClose={() => setPalette(false)} />
      <Toasts />
    </div>
  );
}
const NONE = {};

function Toasts() {
  const toasts = useApp((s) => s.toasts);
  return (
    <div aria-live="polite" className="pointer-events-none fixed right-3 bottom-24 z-80 flex w-96 max-w-[calc(100vw-2rem)] flex-col gap-2">
      {toasts.map((t) => (
        <div key={t.id} role={t.tone === "bad" ? "alert" : "status"} className={cn("pointer-events-auto flex items-start gap-2 rounded border bg-surface px-3 py-2 shadow-lg", t.tone === "bad" ? "border-bad/60" : t.tone === "ok" ? "border-ok/50" : "border-strong")}>
          <div className="selectable min-w-0 flex-1 break-words">
            <p className={t.tone === "bad" ? "text-bad" : ""}>{t.text}</p>
            {t.hint && <p className="mt-0.5 text-xs text-muted">{t.hint}</p>}
          </div>
          <button type="button" aria-label="Dismiss" onClick={() => dismiss(t.id)} className="text-faint hover:text-foreground">
            <X className="size-3.5" />
          </button>
        </div>
      ))}
    </div>
  );
}

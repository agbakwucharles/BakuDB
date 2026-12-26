import { useVirtualizer } from "@tanstack/react-virtual";
import {
  Braces, ChevronDown, ChevronRight, CirclePlus, Columns3, Database, Eye, Folder, FolderOpen, GitBranch, Hash, KeyRound, Layers, Link2, ListOrdered, LoaderCircle, Package, Puzzle, RefreshCw, Search, SquareFunction, Table2, TimerReset, TriangleAlert, Type, Workflow, Zap, type LucideIcon,
} from "lucide-react";
import { useEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { copy, Empty, Loading, prompt, SearchInput } from "@/components/common";
import { Button, ContextMenu, IconButton, type MenuItem } from "@/components/ui";
import { connect } from "@/dialogs/connect";
import { previewChanges } from "@/dialogs/SqlPreview";
import { tableDesigner } from "@/dialogs/TableDesigner";
import { newView } from "@/dialogs/ViewDialog";
import { call } from "@/lib/api";
import { useCommand } from "@/lib/commands";
import { objectMenu, openObject } from "@/lib/objectMenu";
import { isMysql, KINDS } from "@/lib/sql";
import type { AppError, ObjectInfo } from "@/lib/types";
import { cn } from "@/lib/utils";
import { runScript } from "@/dialogs/ScriptDialog";
import { attempt, changed, engineOf, newQuery, openTab, sqlInfo, useApp } from "@/store";
import { connectionMenu, EngineMark } from "./Connections";
import { connectionNode, load, objectNode, reload, toggle, useTree, type Icon, type Node } from "./tree";

const ICONS: Record<Icon, LucideIcon> = {
  connection: Database, database: Database, schema: Layers, folder: Folder, table: Table2, view: Eye, materializedView: Package, sequence: ListOrdered, function: SquareFunction, procedure: Workflow, trigger: Zap, type: Type, extension: Puzzle, index: Hash, event: TimerReset, column: Columns3, key: KeyRound, link: Link2, check: GitBranch, collection: Braces,
};
const TONES: Partial<Record<Icon, string>> = { table: "text-(--series-1)", collection: "text-(--series-1)", view: "text-(--series-3)", materializedView: "text-(--series-3)", key: "text-warn", database: "text-muted" };

interface Line {
  node: Node;
  depth: number;
  state?: "loading" | AppError;
  /** Position among its siblings, for screen readers */
  at: number;
  of: number;
}

function toolsMenu(n: Node): MenuItem[] {
  const s = useApp.getState().sessions[n.id];
  const cap = sqlInfo(s)?.capabilities;
  if (!s) return [];
  const at = { profileId: n.id, database: n.database };
  // MySQL calls a schema a database.
  const within = n.database || (isMysql(engineOf(s)!) ? n.schema : "");
  return [
    ...(cap ? [{ label: "New query", icon: <CirclePlus />, onSelect: () => void newQuery({ ...at, database: n.database || (cap.databases ? (sqlInfo(s)?.database ?? "") : ""), ...(n.schema ? { schema: n.schema } : {}) }) }] : []),
    ...(!cap || cap.monitoring ? [{ label: "Monitor", onSelect: () => void openTab({ kind: "monitor", title: `Monitor: ${n.database || s.profile.name}`, ...at }) }] : []),
    ...(cap?.roles ? [{ label: "Users and roles", onSelect: () => void openTab({ kind: "roles", title: `Roles: ${s.profile.name}`, ...at }) }] : []),
    ...(cap?.backup ? [{ label: "Back up or restore", onSelect: () => void openTab({ kind: "backup", title: `Backup: ${n.database || s.profile.name}`, ...at, database: within }) }] : []),
    ...(cap ? [{ label: "Run a SQL file…", disabled: s.profile.readOnly, onSelect: () => void runScript(n.id, within) }] : []),
  ];
}

export function nodeMenu(n: Node): MenuItem[] {
  const app = useApp.getState();
  const s = app.sessions[n.id];
  const cap = sqlInfo(s)?.capabilities;
  if (!s) return [];
  const at = { id: n.id, database: n.database };
  const ro = s.profile.readOnly;
  const refresh = { label: "Refresh", icon: <RefreshCw />, separated: true, onSelect: () => changed(n.id) };
  if (n.role === "object" || n.role === "part") {
    const part: MenuItem[] = n.role === "part" ? [{ label: "Copy name", onSelect: () => void copy(n.label) }] : objectMenu(n.id, n.database, n.object!);
    return [...part, refresh];
  }
  const createTable = { label: "New table…", icon: <Table2 />, disabled: ro, onSelect: () => void tableDesigner({ ...at, schema: n.schema || "main" }) };
  const createView = { label: "New view…", icon: <Eye />, disabled: ro, onSelect: () => void newView({ ...at, schema: n.schema || "main" }) };
  const lite = engineOf(s) === "sqlite";
  const ofSchema: MenuItem[] = [
    { ...createTable, separated: true },
    createView,
    { label: "Diagram", separated: true, onSelect: () => void openTab({ kind: "diagram", title: `Diagram: ${n.schema || n.label}`, profileId: n.id, database: n.database, schema: n.schema || (lite ? "main" : "") }) },
    { label: "Generate code…", onSelect: () => void openTab({ kind: "code", title: `Code: ${n.schema || n.label}`, profileId: n.id, database: n.database, schema: n.schema || (lite ? "main" : "") }) },
    { label: "Compare with…", onSelect: () => void openTab({ kind: "compare", title: `Compare: ${n.schema || n.label}`, profileId: n.id, database: n.database, schema: n.schema || (lite ? "main" : "") }) },
  ];
  const newSchema = cap?.createSchema
    ? [{ label: isMysql(engineOf(s)!) ? "New database…" : "New schema…", disabled: ro, separated: true, onSelect: () => void prompt({ title: isMysql(engineOf(s)!) ? "New database" : "New schema", label: "Name", action: "Preview" }).then((name) => (name ? previewChanges([{ op: "createSchema", name }], { ...at, title: `Create ${name}`, done: `${name} created` }) : false)) }]
    : [];
  if (n.role === "connection") {
    const saved = app.profiles.find((p) => p.profile.id === n.id) ?? { profile: s.profile, hasPassword: false, hasSshSecret: false, lastUsedAt: null };
    return [...toolsMenu(n), ...(lite ? ofSchema : []), ...(cap && !cap.databases ? newSchema : []), ...connectionMenu(saved, true).map((m, i) => (i === 0 ? { ...m, separated: true } : m)), refresh];
  }
  if (n.role === "database") return [...toolsMenu(n), ...newSchema, { label: "Copy name", onSelect: () => void copy(n.label) }, refresh];
  if (n.role === "schema")
    return [
      ...(isMysql(engineOf(s)!) ? toolsMenu(n) : toolsMenu(n).slice(0, 1)),
      ...ofSchema,
      { label: "Copy name", separated: true, onSelect: () => void copy(n.label) },
      ...(cap?.createSchema ? [{ label: isMysql(engineOf(s)!) ? "Drop database…" : "Drop schema…", danger: true, disabled: ro, onSelect: () => void previewChanges([{ op: "dropSchema", name: n.schema, cascade: false }], { ...at, title: `Drop ${n.schema}`, type: n.schema, done: `${n.schema} dropped` }) }] : []),
      refresh,
    ];
  if (n.role === "folder") return [...(n.kind === "table" ? [createTable] : n.kind === "view" ? [createView] : []), refresh];
  if (n.role === "redisDb" || n.role === "collection") return [{ label: "Open", onSelect: () => activate(n) }, { label: "Copy name", onSelect: () => void copy(n.label) }, ...(n.role === "collection" ? [{ label: "Drop collection…", danger: true, disabled: ro, separated: true, onSelect: () => void dropCollection(n) }] : []), refresh];
  if (n.role === "mongoDb")
    return [
      {
        label: "New collection…",
        disabled: ro,
        onSelect: () =>
          void prompt({ title: "New collection", label: "Name", action: "Create" }).then(async (name) => {
            if (name && (await attempt(call("mongo_change", { id: n.id, db: n.database, collection: name, change: { op: "createCollection" } }))) !== undefined) changed(n.id);
          }),
      },
      { label: "Copy name", onSelect: () => void copy(n.label) },
      refresh,
    ];
  return [refresh];
}
async function dropCollection(n: Node) {
  const { confirm } = await import("@/components/common");
  const ok = await confirm({ title: `Drop ${n.label}?`, body: "All of its documents and indexes are deleted. This cannot be undone.", type: n.label, action: "Drop collection", danger: true });
  if (ok && (await attempt(call("mongo_change", { id: n.id, db: n.database, collection: n.label, change: { op: "dropCollection" } }))) !== undefined) changed(n.id);
}

/** What a double-click or Enter does */
function activate(n: Node) {
  if (n.role === "object" || (n.role === "part" && !n.children)) return void openObject(n.id, n.database, n.object!, n.role === "part" ? "structure" : undefined);
  if (n.role === "redisDb") return void openTab({ kind: "redis", title: `${useApp.getState().sessions[n.id]?.profile.name}: ${n.label}`, profileId: n.id, database: n.database });
  if (n.role === "collection") return void openTab({ kind: "mongo", title: n.label, profileId: n.id, database: n.database, schema: n.schema });
  toggle(n);
}

export function Explorer() {
  const sessions = useApp((s) => s.sessions);
  const version = useApp((s) => s.version);
  const profiles = useApp((s) => s.profiles);
  const favorites = useApp((s) => s.favorites);
  const { open, children, system } = useTree();
  const [search, setSearch] = useState("");
  const [cursor, setCursor] = useState<string | null>(null);
  const box = useRef<HTMLDivElement>(null);
  const input = useRef<HTMLDivElement>(null);

  const roots = useMemo(() => Object.values(sessions).map(connectionNode), [sessions]);
  useCommand("searchObjects", () => input.current?.querySelector("input")?.focus());
  useCommand("refresh", () => roots.forEach((r) => changed(r.id)), useApp((s) => s.section === "explorer" && !s.active[s.pane]));

  // A new connection opens by itself, and a changed one is read again.
  const seen = useRef<Record<string, number>>({});
  useEffect(() => {
    for (const r of roots) {
      const v = version[r.id] ?? 0;
      if (seen.current[r.id] === v) continue;
      const first = seen.current[r.id] === undefined;
      seen.current[r.id] = v;
      if (first && useTree.getState().children[r.key] === undefined) toggle(r, true);
      else reload(r);
    }
    for (const id of Object.keys(seen.current)) if (!roots.some((r) => r.id === id)) Reflect.deleteProperty(seen.current, id);
  }, [roots, version]);

  const favs = useMemo(
    () => favorites.filter((f) => sessions[f.profileId]).map((f) => objectNode(f.profileId, f.database, { kind: f.kind as ObjectInfo["kind"], schema: f.schema, name: f.name, id: null, detail: null }, `fav:${f.profileId}/${f.database}/${f.schema}/${f.kind}`)),
    [favorites, sessions],
  );
  const lines = useMemo(() => {
    const out: Line[] = [];
    const walk = (list: Node[], depth: number) =>
      list.forEach((node, i) => {
        const c = children[node.key];
        out.push({ node, depth, state: c && !Array.isArray(c) ? c : undefined, at: i + 1, of: list.length });
        if (open.has(node.key) && Array.isArray(c)) {
          if (c.length) walk(c, depth + 1);
          else out.push({ node: { ...node, key: `${node.key}/none`, label: "Empty", children: undefined, icon: "folder", role: "part" }, depth: depth + 1, at: 0, of: 0 });
        }
      });
    walk(favs, 0);
    walk(roots, 0);
    return out;
  }, [roots, favs, open, children]);

  const v = useVirtualizer({ count: lines.length, getScrollElement: () => box.current, estimateSize: () => 24, overscan: 15, getItemKey: (i) => lines[i]!.node.key });
  const onKeyDown = (e: KeyboardEvent) => {
    const i = lines.findIndex((l) => l.node.key === cursor);
    const line = lines[i];
    const go = (n: number) => {
      const next = lines[Math.max(0, Math.min(lines.length - 1, n))];
      if (next) {
        setCursor(next.node.key);
        v.scrollToIndex(lines.indexOf(next));
      }
    };
    if (e.key === "ArrowDown") go(i + 1);
    else if (e.key === "ArrowUp") go(i - 1);
    else if (e.key === "Home") go(0);
    else if (e.key === "End") go(lines.length - 1);
    else if (!line) return;
    else if (e.key === "ArrowRight" && line.node.children) {
      if (open.has(line.node.key)) go(i + 1);
      else toggle(line.node, true);
    }
    else if (e.key === "ArrowLeft") {
      if (open.has(line.node.key)) toggle(line.node, false);
      else {
        for (let k = i - 1; k >= 0; k--)
          if (lines[k]!.depth < line.depth) {
            go(k);
            break;
          }
      }
    } else if (e.key === "Enter" || e.key === " ") activate(line.node);
    else return;
    e.preventDefault();
  };

  const closedProfiles = profiles.filter((p) => !sessions[p.profile.id]);
  return (
    <>
      <div className="flex items-center gap-1 border-b p-1.5">
        <div ref={input} className="min-w-0 flex-1">
          <SearchInput label="Search tables and other objects" value={search} onChange={setSearch} disabled={!roots.length} />
        </div>
        <IconButton label={system ? "Hide system schemas" : "Show system schemas"} aria-pressed={system} className={system ? "bg-raised text-foreground" : ""} onClick={() => {
          useTree.setState({ system: !system });
          roots.forEach(reload);
        }}>
          <Layers />
        </IconButton>
        <IconButton label="Refresh" onClick={() => roots.forEach((r) => changed(r.id))}>
          <RefreshCw />
        </IconButton>
      </div>
      {!roots.length ? (
        <Empty
          icon={Database}
          title="Nothing is connected"
          action={
            closedProfiles.length ? (
              <div className="flex flex-col gap-1">
                {closedProfiles.slice(0, 5).map((p) => (
                  <Button key={p.profile.id} size="sm" onClick={() => void connect(p.profile.id)}>
                    <EngineMark engine={p.profile.engine} />
                    {p.profile.name}
                  </Button>
                ))}
              </div>
            ) : (
              <Button onClick={() => useApp.setState({ section: "connections" })}>Go to connections</Button>
            )
          }
        >
          The objects of open connections are listed here.
        </Empty>
      ) : search.trim().length > 1 ? (
        <Found text={search.trim()} />
      ) : (
        <div
          ref={box}
          role="tree"
          aria-label="Database explorer"
          tabIndex={0}
          aria-activedescendant={cursor ? `tree-${cursor}` : undefined}
          onKeyDown={onKeyDown}
          className="min-h-0 flex-1 overflow-auto py-1 outline-none focus-visible:ring-1 focus-visible:ring-accent/60 focus-visible:ring-inset"
        >
          <div className="relative" style={{ height: v.getTotalSize() }}>
            {v.getVirtualItems().map((item) => {
              const line = lines[item.index]!;
              return <TreeRow key={line.node.key} line={line} top={item.start} open={open.has(line.node.key)} here={cursor === line.node.key} onPick={() => setCursor(line.node.key)} fav={line.depth === 0 && line.node.role === "object"} />;
            })}
          </div>
        </div>
      )}
    </>
  );
}

function TreeRow({ line, top, open, here, onPick, fav }: { line: Line; top: number; open: boolean; here: boolean; onPick: () => void; fav: boolean }) {
  const { node: n, depth, state } = line;
  const session = useApp((s) => s.sessions[n.id]);
  const none = line.of === 0;
  const Icon = n.icon === "folder" && open ? FolderOpen : ICONS[n.icon];
  const failed = state && state !== "loading" ? state : null;
  const body = (
    <div
      id={`tree-${n.key}`}
      role="treeitem"
      aria-level={depth + 1}
      aria-expanded={n.children ? open : undefined}
      aria-selected={here}
      aria-posinset={line.at || undefined}
      aria-setsize={line.of || undefined}
      title={failed ? failed.message : (n.title ?? (fav ? `${n.database} ${n.schema}`.trim() : undefined))}
      onClick={() => {
        onPick();
        if (n.children && n.role !== "object") toggle(n);
      }}
      onContextMenu={onPick}
      onDoubleClick={() => (n.role === "object" || !n.children) && !none && activate(n)}
      className={cn("absolute left-0 flex h-6 w-full items-center gap-1 pr-2 whitespace-nowrap hover:bg-raised", here && "bg-raised")}
      style={{ top, paddingLeft: 4 + depth * 13 }}
    >
      <span
        aria-hidden
        className={cn("flex size-4 shrink-0 items-center justify-center text-faint", !n.children && "invisible")}
        onClick={(e) => {
          e.stopPropagation();
          toggle(n);
        }}
      >
        {state === "loading" ? <LoaderCircle className="size-3 animate-spin" /> : open ? <ChevronDown className="size-3.5" /> : <ChevronRight className="size-3.5" />}
      </span>
      {none ? null : n.role === "connection" && session ? <EngineMark engine={engineOf(session)!} on={!session.lost} /> : <Icon className={cn("size-3.5 shrink-0", TONES[n.icon] ?? "text-faint")} aria-hidden />}
      <span className={cn("truncate", none && "text-xs text-faint italic", n.role === "connection" && "font-medium")}>{n.label}</span>
      {n.detail && <span className="min-w-0 truncate text-xs text-faint">{n.detail}</span>}
      {failed && (
        <button
          type="button"
          aria-label={`Loading failed: ${failed.message}. Try again`}
          className="ml-auto text-bad"
          onClick={(e) => {
            e.stopPropagation();
            void load(n);
          }}
        >
          <TriangleAlert className="size-3.5" />
        </button>
      )}
    </div>
  );
  return none ? body : <ContextMenu items={() => nodeMenu(n)}>{body}</ContextMenu>;
}

function Found({ text }: { text: string }) {
  const sessions = useApp((s) => s.sessions);
  const [found, setFound] = useState<{ text: string; list: { node: Node; where: string }[]; errors: string[] } | null>(null);
  useEffect(() => {
    let live = true;
    const t = window.setTimeout(async () => {
      const places = Object.values(sessions).flatMap((s) => {
        const info = sqlInfo(s);
        if (!info) return [];
        // PostgreSQL has a connection per database. The search covers those that are open in the tree.
        const { children } = useTree.getState();
        const inTree = info.capabilities.databases ? Object.keys(children).filter((k) => k.startsWith(`${s.profile.id}/`) && k.split("/").length === 2).map((k) => k.slice(s.profile.id.length + 1)) : [];
        return [...new Set([info.capabilities.databases ? (info.database ?? "") : "", ...inTree])].map((database) => ({ s, database }));
      });
      const errors: string[] = [];
      const lists = await Promise.all(
        places.map(({ s, database }) =>
          call<ObjectInfo[]>("objects_search", { id: s.profile.id, database, text }).then(
            (l) => l.map((o) => ({ node: objectNode(s.profile.id, database, o, `find:${s.profile.id}/${database}/${o.schema}/${o.kind}`), where: [s.profile.name, database, o.schema].filter(Boolean).join(" / ") })),
            (e: AppError) => {
              errors.push(`${s.profile.name}: ${e.message}`);
              return [];
            },
          ),
        ),
      );
      if (live) setFound({ text, list: lists.flat(), errors });
    }, 250);
    return () => {
      live = false;
      window.clearTimeout(t);
    };
  }, [text, sessions]);
  if (!found) return <Loading label="Searching" />;
  return (
    <div className="min-h-0 flex-1 overflow-y-auto py-1" aria-busy={found.text !== text}>
      {found.errors.map((e) => (
        <p key={e} className="px-3 py-1 text-xs text-bad">
          {e}
        </p>
      ))}
      {found.list.length === 0 && !found.errors.length && <Empty icon={Search} title={`Nothing is named like “${found.text}”`} />}
      {found.list.map(({ node, where }) => {
        const Icon = ICONS[node.icon];
        return (
          <ContextMenu key={node.key} items={() => nodeMenu(node)}>
            <button type="button" onClick={() => activate(node)} title={KINDS[node.kind!].one} className="flex w-full items-center gap-2 px-3 py-1 text-left hover:bg-raised focus-visible:-outline-offset-2">
              <Icon className={cn("size-3.5 shrink-0", TONES[node.icon] ?? "text-faint")} aria-hidden />
              <span className="min-w-0 flex-1">
                <span className="block truncate">{node.label}</span>
                <span className="block truncate text-xs text-faint">{where}</span>
              </span>
            </button>
          </ContextMenu>
        );
      })}
    </div>
  );
}

import { Archive, Bookmark, CircleAlert, GitFork, History as HistoryIcon, RotateCcw, Trash2 } from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import { confirm, copy, Empty, Result, SearchInput } from "@/components/common";
import { Badge, Button, ContextMenu, IconButton, Select } from "@/components/ui";
import { call } from "@/lib/api";
import { ago, baseName, bytes, duration, plural } from "@/lib/format";
import type { BackupItem, HistoryItem, SavedQuery } from "@/lib/types";
import { useAsync } from "@/lib/useAsync";
import { attempt, newQuery, openTab, profileName, saveSettings, touchLists, useApp } from "@/store";
import { prompt } from "@/components/common";

const row = "flex w-full flex-col gap-0.5 px-3 py-1.5 text-left hover:bg-raised focus-visible:-outline-offset-2";
const known = (id: string | null) => (id && useApp.getState().profiles.some((p) => p.profile.id === id) ? id : null);

export function Saved() {
  const lists = useApp((s) => s.lists);
  const q = useAsync(`saved/${lists}`, () => call<SavedQuery[]>("saved_list"));
  const [search, setSearch] = useState("");
  const open = (s: SavedQuery) => {
    const old = useApp.getState().tabs.find((t) => t.savedId === s.id);
    if (old) return void useApp.setState((x) => ({ active: old.pane === 0 ? [old.id, x.active[1]] : [x.active[0], old.id], pane: old.pane }));
    const id = known(s.profileId);
    newQuery({ title: s.name, sql: s.sql, savedId: s.id, ...(id ? { profileId: id } : {}) });
  };
  return (
    <>
      <div className="border-b p-1.5">
        <SearchInput label="Search saved queries" value={search} onChange={setSearch} />
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto py-1">
        <Result of={q} empty={<Empty icon={Bookmark} title="No saved queries">Save the text of an SQL tab to find it here again.</Empty>}>
          {(all) => {
            const list = all.filter((s) => `${s.folder} ${s.name} ${s.sql}`.toLowerCase().includes(search.trim().toLowerCase()));
            const folders = [...new Set(list.map((s) => s.folder))].sort();
            return folders.map((f) => (
              <section key={f}>
                {f && <h3 className="px-3 pt-2 pb-0.5 text-xs font-medium text-muted">{f}</h3>}
                {list
                  .filter((s) => s.folder === f)
                  .map((s) => (
                    <ContextMenu
                      key={s.id}
                      items={() => [
                        { label: "Open", onSelect: () => open(s) },
                        {
                          label: "Rename…",
                          onSelect: () =>
                            void prompt({ title: "Rename query", label: "Name. Use “Folder / Name” to sort it into a folder.", value: s.folder ? `${s.folder} / ${s.name}` : s.name, action: "Rename" }).then(async (n) => {
                              if (!n) return;
                              const cut = n.indexOf("/");
                              await attempt(call("saved_save", { query: { ...s, name: cut > 0 ? n.slice(cut + 1).trim() : n, folder: cut > 0 ? n.slice(0, cut).trim() : "" } }));
                              touchLists();
                            }),
                        },
                        { label: "Copy SQL", onSelect: () => void copy(s.sql) },
                        {
                          label: "Delete…",
                          danger: true,
                          separated: true,
                          onSelect: () =>
                            void confirm({ title: `Delete “${s.name}”?`, body: "The saved query is removed from BakuDB.", action: "Delete", danger: true }).then(async (ok) => {
                              if (!ok) return;
                              await attempt(call("saved_delete", { query: s.id }));
                              touchLists();
                            }),
                        },
                      ]}
                    >
                      <button type="button" className={row} onClick={() => open(s)}>
                        <span className="truncate">{s.name}</span>
                        <span className="truncate font-mono text-[11px] text-faint">{s.sql.replace(/\s+/g, " ").slice(0, 120)}</span>
                      </button>
                    </ContextMenu>
                  ))}
              </section>
            ));
          }}
        </Result>
      </div>
    </>
  );
}

const PAGE = 100;
export function History() {
  const lists = useApp((s) => s.lists);
  const on = useApp((s) => s.settings?.historyEnabled ?? true);
  const profiles = useApp((s) => s.profiles);
  const [search, setSearch] = useState("");
  const [profile, setProfile] = useState("");
  const [items, setItems] = useState<HistoryItem[]>([]);
  const [more, setMore] = useState(false);
  const [loaded, setLoaded] = useState(false);
  const load = (before: number | null) => call<HistoryItem[]>("history_list", { profile: profile || null, text: search.trim(), before, limit: PAGE });
  useEffect(() => {
    let live = true;
    const t = window.setTimeout(() => {
      void attempt(call<HistoryItem[]>("history_list", { profile: profile || null, text: search.trim(), before: null, limit: PAGE })).then((l) => {
        if (!live || !l) return;
        setItems(l);
        setMore(l.length === PAGE);
        setLoaded(true);
      });
    }, 150);
    return () => {
      live = false;
      window.clearTimeout(t);
    };
  }, [lists, search, profile]);
  const open = (h: HistoryItem) => {
    const id = known(h.profileId);
    newQuery({ sql: h.sql, ...(id ? { profileId: id, database: h.database } : {}) });
  };
  return (
    <>
      <div className="flex flex-col gap-1.5 border-b p-1.5">
        <div className="flex gap-1">
          <SearchInput label="Search history" value={search} onChange={setSearch} className="flex-1" />
          <IconButton
            label="Delete the whole history"
            disabled={!items.length}
            onClick={() =>
              void confirm({ title: "Delete the whole query history?", body: "Statements are removed from this computer. Saved queries stay.", action: "Delete history", danger: true }).then(async (ok) => {
                if (ok) await attempt(call("history_delete", { entry: null }));
                touchLists();
              })
            }
          >
            <Trash2 />
          </IconButton>
        </div>
        {profiles.length > 1 && <Select label="Connection" className="h-6 text-xs" value={profile} onChange={setProfile} options={[{ value: "", label: "All connections" }, ...profiles.map((p) => ({ value: p.profile.id, label: p.profile.name }))]} />}
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto py-1">
        {!on && (
          <div className="flex items-center justify-between gap-2 px-3 py-1.5 text-xs text-muted">
            The history is turned off.
            <Button size="sm" onClick={() => void saveSettings({ historyEnabled: true })}>
              Turn on
            </Button>
          </div>
        )}
        {loaded && !items.length && (
          <Empty icon={HistoryIcon} title={search ? "Nothing found" : "No history yet"}>
            {!search && "Statements you run are listed here, on this computer only. You can turn this off in the settings, or for a single tab."}
          </Empty>
        )}
        {items.map((h) => (
          <ContextMenu
            key={h.id}
            items={() => [
              { label: "Open in a new tab", onSelect: () => open(h) },
              { label: "Copy SQL", onSelect: () => void copy(h.sql) },
              { label: "Delete entry", danger: true, separated: true, onSelect: () => void attempt(call("history_delete", { entry: h.id })).then(touchLists) },
            ]}
          >
            <button type="button" className={row} title={h.error ?? h.sql.slice(0, 1000)} onClick={() => open(h)}>
              <span className="line-clamp-2 font-mono text-[11px] leading-4 break-all">{h.sql.replace(/\s+/g, " ").slice(0, 300)}</span>
              <span className="flex w-full items-center gap-1.5 text-[11px] text-faint tabular-nums">
                {h.error && <CircleAlert className="size-3 shrink-0 text-bad" aria-label="Failed" />}
                <span className="truncate">{profileName(h.profileId)}</span>
                <span className="ml-auto shrink-0">
                  {h.rows !== null ? `${plural(h.rows, "row")}, ` : ""}
                  {duration(h.durationMs)}, {ago(h.ranAt)}
                </span>
              </span>
            </button>
          </ContextMenu>
        ))}
        {more && (
          <div className="p-2 text-center">
            <Button
              size="sm"
              onClick={() =>
                void attempt(load(items.at(-1)!.id)).then((l) => {
                  if (!l) return;
                  setItems((old) => [...old, ...l]);
                  setMore(l.length === PAGE);
                })
              }
            >
              Show older
            </Button>
          </div>
        )}
      </div>
    </>
  );
}

export function Diagrams() {
  const tabs = useApp((s) => s.tabs.filter((t) => t.kind === "diagram").length);
  const lists = useApp((s) => s.lists);
  const sessions = useApp((s) => s.sessions);
  const q = useAsync(`diagrams/${tabs}/${lists}`, () => call<[string, string, string][]>("diagrams_list"));
  const open = (id: string, database: string, schema: string) => openTab({ kind: "diagram", title: `Diagram: ${schema || database}`, profileId: id, database, schema });
  const places = useMemo(
    () =>
      Object.values(sessions).flatMap((s) => {
        if (s.info.kind !== "sql") return [];
        const schema = s.info.defaultSchema ?? "";
        return schema ? [{ id: s.profile.id, name: s.profile.name, database: s.info.capabilities.databases ? (s.info.database ?? "") : "", schema }] : [];
      }),
    [sessions],
  );
  return (
    <div className="min-h-0 flex-1 overflow-y-auto py-1">
      {places.length > 0 && (
        <section>
          <h3 className="px-3 pt-1 pb-0.5 text-xs font-medium text-muted">New diagram of</h3>
          {places.map((p) => (
            <button key={p.id} type="button" className={row} onClick={() => open(p.id, p.database, p.schema)}>
              <span className="truncate">{p.schema}</span>
              <span className="truncate text-xs text-faint">{[p.name, p.database].filter(Boolean).join(" / ")}</span>
            </button>
          ))}
        </section>
      )}
      <Result of={q} empty={<Empty icon={GitFork} title="No arranged diagrams">Open the diagram of a schema from the explorer. Once you move a table, the arrangement is kept here.</Empty>}>
        {(list) => (
          <section>
            <h3 className="px-3 pt-2 pb-0.5 text-xs font-medium text-muted">Arranged by you</h3>
            {list.map(([id, database, schema]) => (
              <button key={`${id}${database}${schema}`} type="button" className={row} onClick={() => open(id, database, schema)}>
                <span className="truncate">{schema || database}</span>
                <span className="truncate text-xs text-faint">{[profileName(id), schema && database].filter(Boolean).join(" / ")}</span>
              </button>
            ))}
          </section>
        )}
      </Result>
    </div>
  );
}

export function Backups() {
  const lists = useApp((s) => s.lists);
  const q = useAsync(`backups/${lists}`, () => call<BackupItem[]>("backups_list"));
  const contents = { full: "structure and data", schemaOnly: "structure only", dataOnly: "data only" };
  return (
    <div className="min-h-0 flex-1 overflow-y-auto py-1">
      <Result of={q} empty={<Empty icon={Archive} title="No backups yet">Back up a database with its context menu in the explorer.</Empty>}>
        {(list) =>
          list.map((b) => (
            <ContextMenu
              key={b.id}
              items={() => [
                { label: "Copy path", onSelect: () => void copy(b.path) },
                { label: "Forget entry", separated: true, onSelect: () => void attempt(call("backup_forget", { entry: b.id })).then(touchLists) },
              ]}
            >
              <div tabIndex={0} className="flex flex-col gap-0.5 px-3 py-1.5 hover:bg-raised" title={[b.path, b.tool, b.message].filter(Boolean).join("\n")}>
                <span className="flex items-center gap-1.5">
                  {b.kind === "restore" && <RotateCcw className="size-3 shrink-0 text-faint" aria-hidden />}
                  <span className="truncate">{b.kind === "backup" ? baseName(b.path) : `Restored into ${baseName(b.database)}`}</span>
                  {b.status !== "done" && <Badge tone={b.status === "cancelled" ? "neutral" : "bad"}>{b.status}</Badge>}
                  {b.kind === "backup" && b.status === "done" && !b.exists && <Badge tone="warn">File is gone</Badge>}
                </span>
                <span className="truncate text-xs text-faint">
                  {[b.profileName, b.kind === "backup" ? baseName(b.database) : baseName(b.path), contents[b.content] ?? ""].filter(Boolean).join(", ")}
                </span>
                <span className="text-xs text-faint tabular-nums">
                  {[ago(b.startedAt), b.bytes === null ? null : bytes(b.bytes), duration(b.durationMs)].filter(Boolean).join(", ")}
                </span>
              </div>
            </ContextMenu>
          ))
        }
      </Result>
    </div>
  );
}

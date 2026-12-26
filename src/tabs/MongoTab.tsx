import { ChevronLeft, ChevronRight, CirclePlus, Copy, Download, Pencil, Play, Trash2 } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Bar, Code, confirm, copy, CopyButton, Empty, ErrorNote, Facts, Loading, Note, Result } from "@/components/common";
import { DataGrid, NOTHING, useGrid } from "@/components/DataGrid";
import { Editor } from "@/components/Editor";
import { Badge, Button, Dialog, Field, IconButton, Input, Select, Tabs, TabsContent, TabsList } from "@/components/ui";
import { exportDialog } from "@/dialogs/ExportDialog";
import { call, toAppError } from "@/lib/api";
import { useCommand } from "@/lib/commands";
import { bytes, count, duration, plural } from "@/lib/format";
import type { AppError, Column, Docs, Find, Row } from "@/lib/types";
import { useAsync } from "@/lib/useAsync";
import { cn } from "@/lib/utils";
import { ask, attempt, changed, toast, useApp, type Tab } from "@/store";

type Json = null | boolean | number | string | Json[] | { [k: string]: Json };
/** The type of a value in Extended JSON, where most types are objects with one key that starts with `$` */
export function bsonType(v: Json): string {
  if (v === null) return "null";
  if (Array.isArray(v)) return "array";
  if (typeof v !== "object") return typeof v === "number" ? "number" : typeof v === "boolean" ? "bool" : "string";
  const k = Object.keys(v)[0] ?? "";
  const names: Record<string, string> = { $oid: "ObjectId", $date: "date", $numberDecimal: "Decimal128", $numberLong: "int64", $numberInt: "int32", $numberDouble: "double", $binary: "binary", $timestamp: "timestamp", $regularExpression: "regex", $uuid: "UUID", $minKey: "MinKey", $maxKey: "MaxKey" };
  return names[k] ?? "object";
}
/** A value as short text for a table. The document itself always keeps the real type. */
export function bsonText(v: Json): string | null {
  if (v === null) return null;
  if (typeof v !== "object") return String(v);
  if (!Array.isArray(v)) {
    const inner = Object.values(v)[0]!;
    const t = bsonType(v);
    if (["ObjectId", "Decimal128", "int64", "int32", "double", "UUID"].includes(t)) return String(inner);
    if (t === "date") return typeof inner === "string" ? inner : new Date(Number((inner as { $numberLong?: string }).$numberLong ?? inner)).toISOString();
  }
  return JSON.stringify(v);
}
/** Fields that appear in the loaded documents. Others may exist: documents have no fixed structure. */
export function toGrid(docs: string[]): { columns: Column[]; rows: Row[] } {
  // Large numbers arrive as text inside of $numberLong, so nothing is rounded here.
  const all = docs.map((d) => JSON.parse(d) as Record<string, Json>);
  const types = new Map<string, Set<string>>();
  for (const d of all) for (const [k, v] of Object.entries(d)) types.set(k, (types.get(k) ?? new Set()).add(bsonType(v)));
  const names = [...types.keys()].sort((a, b) => (a === "_id" ? -1 : b === "_id" ? 1 : 0));
  const columns = names.map((name): Column => {
    const t = [...types.get(name)!].filter((x) => x !== "null");
    const number = t.length > 0 && t.every((x) => ["number", "int32", "int64", "double", "Decimal128"].includes(x));
    return { name, typeName: t.join(", ") || "null", category: number ? "number" : t.every((x) => x === "object" || x === "array") && t.length ? "json" : t.length === 1 && t[0] === "bool" ? "bool" : "text" };
  });
  return { columns, rows: all.map((d) => names.map((n) => (n in d ? bsonText(d[n]!) : null))) };
}

function DocDialog({ title, start, save, close }: { title: string; start: string; save: (text: string) => Promise<unknown>; close: (ok?: boolean) => void }) {
  const [text, setText] = useState(start);
  const [error, setError] = useState<AppError | null>(null);
  const [busy, setBusy] = useState(false);
  const done = async () => {
    setBusy(true);
    try {
      await save(text);
      close(true);
    } catch (e) {
      setError(toAppError(e));
      setBusy(false);
    }
  };
  return (
    <Dialog
      open
      size="xl"
      onClose={() => close(false)}
      title={title}
      description="Extended JSON keeps the types: {&quot;$oid&quot;: …}, {&quot;$date&quot;: …} and {&quot;$numberDecimal&quot;: …} stay what they are."
      footer={
        <>
          <Button onClick={() => close(false)}>Cancel</Button>
          <Button variant="primary" busy={busy} disabled={text === start && start.length > 3} onClick={() => void done()}>
            Save
          </Button>
        </>
      }
    >
      <div className="flex h-full flex-col gap-2">
        <div className="min-h-0 flex-1 overflow-hidden rounded border border-border">
          <Editor value={text} onChange={setText} language="json" label="Document" />
        </div>
        {error && <ErrorNote error={error} />}
      </div>
    </Dialog>
  );
}

function Results({ docs, menu, onOpen, view }: { docs: string[]; menu?: (i: number) => { edit: () => void; copy: () => void; remove: () => void } | null; onOpen?: (i: number) => void; view: string }) {
  const g = useMemo(() => toGrid(docs), [docs]);
  const grid = useGrid({ columns: g.columns, rows: g.rows });
  const [sel, setSel] = useState(NOTHING);
  if (!docs.length) return <Empty title="No documents found" />;
  if (view === "table")
    return (
      <DataGrid
        grid={grid}
        label="Documents"
        onSelect={setSel}
        onOpen={onOpen}
        menu={(s) => {
          const m = s.row !== null && menu ? menu(s.row) : null;
          const one = docs[sel.row ?? -1];
          return [
            ...(one ? [{ label: "Copy document", icon: <Copy />, onSelect: () => void copy(one) }] : []),
            ...(m ? [{ label: "Edit document…", icon: <Pencil />, onSelect: m.edit }, { label: "Insert a copy…", icon: <CirclePlus />, onSelect: m.copy }, { label: "Delete document", icon: <Trash2 />, danger: true, separated: true, onSelect: m.remove }] : []),
          ];
        }}
      />
    );
  return (
    <div className="flex h-full flex-col gap-2 overflow-y-auto p-2">
      {docs.map((d, i) => {
        const m = menu?.(i);
        return (
          <article key={i} className="group relative rounded border border-border bg-surface [contain-intrinsic-size:auto_160px] [content-visibility:auto]">
            <Code className="max-h-96 border-0 bg-transparent whitespace-pre-wrap">{d}</Code>
            <div className="absolute top-1 right-1 flex rounded bg-surface opacity-0 group-focus-within:opacity-100 group-hover:opacity-100">
              <CopyButton text={d} label="Copy document" />
              {m && (
                <>
                  <IconButton label="Edit document" onClick={m.edit}>
                    <Pencil />
                  </IconButton>
                  <IconButton label="Insert a copy" onClick={m.copy}>
                    <CirclePlus />
                  </IconButton>
                  <IconButton label="Delete document" onClick={m.remove}>
                    <Trash2 />
                  </IconButton>
                </>
              )}
            </div>
          </article>
        );
      })}
    </div>
  );
}

interface At {
  id: string;
  db: string;
  collection: string;
}
const withoutId = (doc: string) => {
  const d = JSON.parse(doc) as Record<string, Json>;
  delete d._id;
  return JSON.stringify(d, null, 2);
};
const ViewSelect = ({ view, set }: { view: string; set: (v: string) => void }) => <Select label="Show as" className="h-6 text-xs" value={view} onChange={set} options={[{ value: "documents", label: "Documents" }, { value: "table", label: "Table" }]} />;
const exportDocs = (name: string, docs: string[]) => void exportDialog({ engine: "mongodb", name, loaded: { ...toGrid(docs), label: `The ${plural(docs.length, "loaded document")}, one column per field` } });

function Documents({ at, focused, readOnly }: { at: At; focused: boolean; readOnly: boolean }) {
  const { id, db, collection } = at;
  const size = useApp((s) => s.settings?.pageSize ?? 100);
  const [draft, setDraft] = useState({ filter: "", sort: "", projection: "" });
  const [find, setFind] = useState<Find>({ filter: "", sort: "", projection: "", skip: 0, limit: size });
  const [page, setPage] = useState<Docs | null>(null);
  const [error, setError] = useState<AppError | null>(null);
  const [busy, setBusy] = useState(true);
  const [total, setTotal] = useState<{ of: string; n: number } | null>(null);
  const [plan, setPlan] = useState<{ text: string; measured: boolean } | null>(null);
  const [view, setView] = useState("documents");
  const op = useRef(`bakudb-${crypto.randomUUID()}`);
  const turn = useRef(0);
  const load = useCallback(async () => {
    const mine = ++turn.current;
    setBusy(true);
    try {
      const r = await call<Docs>("mongo_find", { id, db, collection, find, op: op.current });
      if (mine !== turn.current) return;
      setPage(r);
      setError(null);
    } catch (e) {
      if (mine === turn.current) setError(toAppError(e));
    }
    if (mine === turn.current) setBusy(false);
  }, [id, db, collection, find]);
  useEffect(() => {
    // eslint-disable-next-line react-hooks/set-state-in-effect
    void load();
  }, [load]);
  useCommand("refresh", () => void load(), focused);
  const cancel = () => void attempt(call("mongo_cancel", { id, op: op.current }));
  useCommand("cancel", cancel, focused && busy);
  const run = () => {
    setPlan(null);
    setFind({ ...draft, skip: 0, limit: size });
  };
  // A projection hides fields, so saving the document would lose them.
  const partial = find.projection.trim() !== "" && find.projection.trim() !== "{}";
  const change = (c: object) => call<{ count: number; id: string | null }>("mongo_change", { id, db, collection, change: c });
  const insert = (start = "{\n  \n}") =>
    void ask<boolean>((close) => <DocDialog title={`Insert into ${collection}`} start={start} save={(text) => change({ op: "insert", text }).then((r) => toast("ok", `${plural(r.count, "document")} inserted`))} close={close} />).then((ok) => (ok ? load() : undefined));
  const actions = (i: number) => {
    const original = page?.docs[i];
    if (!original || readOnly) return null;
    return {
      edit: () =>
        partial
          ? toast("info", "Clear the projection first. Otherwise the hidden fields would be lost.")
          : void ask<boolean>((close) => <DocDialog title="Edit document" start={original} save={(text) => change({ op: "replace", original, text }).then(() => toast("ok", "Document saved"))} close={close} />).then((ok) => (ok ? load() : undefined)),
      copy: () => insert(withoutId(original)),
      remove: () =>
        partial
          ? toast("info", "Clear the projection first, so that the whole document can be compared.")
          : void confirm({ title: "Delete this document?", sql: original.length > 1500 ? `${original.slice(0, 1500)}\n…` : original, action: "Delete", danger: true }).then(async (ok) => {
              if (ok && (await attempt(change({ op: "delete", original })))) {
                toast("ok", "Document deleted");
                void load();
              }
            }),
    };
  };
  const removeAll = async () => {
    const n = await attempt(call<number>("mongo_count", { id, db, collection, filter: find.filter, op: op.current }));
    if (n === undefined) return;
    if (!n) return toast("info", "No document matches the filter.");
    const ok = await confirm({ title: `Delete ${plural(n, "document")}?`, body: find.filter.trim() ? "Everything that matches this filter:" : "There is no filter, so this deletes every document of the collection.", sql: find.filter.trim() || "{}", action: "Delete", danger: true, type: collection });
    if (!ok) return;
    const r = await attempt(change({ op: "deleteMany", filter: find.filter }));
    if (r) {
      toast("ok", `${plural(r.count, "document")} deleted`);
      setTotal(null);
      void load();
    }
  };
  const explain = async (measured: boolean) => {
    const text = await attempt(call<string>("mongo_explain", { id, db, collection, find: { ...draft, skip: 0, limit: size }, pipeline: null, measured }));
    if (text !== undefined) setPlan({ text, measured });
  };
  return (
    <div className="flex h-full min-h-0 flex-col">
      <form
        className="grid grid-cols-[2fr_1fr_1fr_auto] items-end gap-1.5 border-b bg-surface p-2"
        onSubmit={(e) => {
          e.preventDefault();
          run();
        }}
      >
        <Field label="Filter">
          <Input className="font-mono text-xs" placeholder='{"status": "open"}' value={draft.filter} onChange={(e) => setDraft({ ...draft, filter: e.target.value })} />
        </Field>
        <Field label="Sort">
          <Input className="font-mono text-xs" placeholder='{"_id": -1}' value={draft.sort} onChange={(e) => setDraft({ ...draft, sort: e.target.value })} />
        </Field>
        <Field label="Projection">
          <Input className="font-mono text-xs" placeholder='{"name": 1}' value={draft.projection} onChange={(e) => setDraft({ ...draft, projection: e.target.value })} />
        </Field>
        {busy ? (
          <Button onClick={cancel}>Cancel</Button>
        ) : (
          <Button type="submit" variant="primary">
            <Play />
            Find
          </Button>
        )}
      </form>
      <Bar>
        {!readOnly && (
          <Button size="sm" onClick={() => insert()}>
            <CirclePlus />
            Insert
          </Button>
        )}
        <ViewSelect view={view} set={setView} />
        <Button size="sm" variant="ghost" onClick={() => void explain(false)}>
          Explain
        </Button>
        <Button size="sm" variant="ghost" title="Runs the query to measure it" onClick={() => void explain(true)}>
          Explain and measure
        </Button>
        <div className="ml-auto flex gap-1.5">
          <Button size="sm" variant="ghost" disabled={!page?.docs.length} onClick={() => page && exportDocs(collection, page.docs)}>
            <Download />
            Export
          </Button>
          {!readOnly && (
            <Button size="sm" variant="ghost" className="text-bad" onClick={() => void removeAll()}>
              <Trash2 />
              Delete matching
            </Button>
          )}
        </div>
      </Bar>
      {error && (
        <div className="p-2">
          <ErrorNote error={error} />
        </div>
      )}
      {plan ? (
        <div className="flex min-h-0 flex-1 flex-col">
          <Bar>
            <Badge tone={plan.measured ? "ok" : "neutral"}>{plan.measured ? "Measured" : "Planned, not run"}</Badge>
            <Button size="sm" className="ml-auto" onClick={() => setPlan(null)}>
              Back to the documents
            </Button>
          </Bar>
          <div className="min-h-0 flex-1">
            <Editor value={plan.text} language="json" label="Query plan" readOnly />
          </div>
        </div>
      ) : (
        <div className="min-h-0 flex-1">{page ? <Results docs={page.docs} view={view} menu={actions} onOpen={(i) => actions(i)?.edit()} /> : !error && <Loading />}</div>
      )}
      <div className="flex h-7 shrink-0 items-center gap-2 border-t bg-surface px-2 text-xs text-muted tabular-nums">
        <IconButton label="Previous page" className="size-5" disabled={!find.skip || busy} onClick={() => setFind({ ...find, skip: Math.max(0, find.skip - size) })}>
          <ChevronLeft />
        </IconButton>
        <span>{page?.docs.length ? `Documents ${count(find.skip + 1)} to ${count(find.skip + page.docs.length)}` : "No documents"}</span>
        <IconButton label="Next page" className="size-5" disabled={!page?.hasMore || busy} onClick={() => setFind({ ...find, skip: find.skip + size })}>
          <ChevronRight />
        </IconButton>
        {total?.of === find.filter ? (
          <span>of {count(total.n)}</span>
        ) : (
          <button type="button" className="rounded px-1 hover:bg-raised hover:text-foreground" onClick={() => void attempt(call<number>("mongo_count", { id, db, collection, filter: find.filter, op: op.current })).then((n) => n !== undefined && setTotal({ of: find.filter, n }))}>
            Count
          </button>
        )}
        {page && <span className="text-faint">{duration(page.durationMs)}</span>}
      </div>
    </div>
  );
}

function Aggregate({ at, focused }: { at: At; focused: boolean }) {
  const { id, db, collection } = at;
  const limit = useApp((s) => s.settings?.rowLimit ?? 1000);
  const [text, setText] = useState('[\n  { "$match": {} },\n  { "$limit": 20 }\n]');
  const [out, setOut] = useState<{ docs?: Docs; plan?: string; measured?: boolean } | null>(null);
  const [error, setError] = useState<AppError | null>(null);
  const [busy, setBusy] = useState(false);
  const [view, setView] = useState("documents");
  const op = useRef(`bakudb-${crypto.randomUUID()}`);
  const go = async (work: () => Promise<typeof out>) => {
    setBusy(true);
    setError(null);
    try {
      setOut(await work());
    } catch (e) {
      setError(toAppError(e));
    }
    setBusy(false);
  };
  const run = async () => {
    if (/"\$(out|merge)"/.test(text) && !(await confirm({ title: "Run a pipeline that writes?", body: "$out replaces a whole collection, and $merge changes documents of one.", sql: text, action: "Run", danger: true }))) return;
    await go(async () => ({ docs: await call<Docs>("mongo_aggregate", { id, db, collection, pipeline: text, limit, op: op.current }) }));
  };
  const explain = (measured: boolean) => go(async () => ({ plan: await call<string>("mongo_explain", { id, db, collection, find: { filter: "", projection: "", sort: "", skip: 0, limit: 1 }, pipeline: text, measured }), measured }));
  useCommand("run", () => void run(), focused && !busy);
  return (
    <div className="flex h-full min-h-0 flex-col">
      <Bar>
        {busy ? (
          <Button size="sm" onClick={() => void attempt(call("mongo_cancel", { id, op: op.current }))}>
            Cancel
          </Button>
        ) : (
          <Button size="sm" variant="primary" onClick={() => void run()}>
            <Play />
            Run
          </Button>
        )}
        <Button size="sm" variant="ghost" disabled={busy} onClick={() => void explain(false)}>
          Explain
        </Button>
        <Button size="sm" variant="ghost" disabled={busy} onClick={() => void explain(true)}>
          Explain and measure
        </Button>
        <div className="ml-auto flex items-center gap-1.5">
          {out?.docs && (
            <span className="text-xs text-muted tabular-nums">
              {plural(out.docs.docs.length, "document")}
              {out.docs.hasMore && " (more exist)"}, {duration(out.docs.durationMs)}
            </span>
          )}
          <ViewSelect view={view} set={setView} />
          <Button size="sm" variant="ghost" disabled={!out?.docs?.docs.length} onClick={() => out?.docs && exportDocs(collection, out.docs.docs)}>
            Export
          </Button>
        </div>
      </Bar>
      <div className="h-2/5 min-h-32 border-b">
        <Editor value={text} onChange={setText} language="json" label="Aggregation pipeline" />
      </div>
      {error && (
        <div className="p-2">
          <ErrorNote error={error} />
        </div>
      )}
      <div className="min-h-0 flex-1">{out?.docs ? <Results docs={out.docs.docs} view={view} /> : out?.plan ? <Editor value={out.plan} language="json" label="Query plan" readOnly /> : !error && <Empty title="Run the pipeline to see its result" />}</div>
    </div>
  );
}

function IndexDialog({ at, close }: { at: At; close: (ok?: boolean) => void }) {
  const [keys, setKeys] = useState('{"": 1}');
  const [options, setOptions] = useState("{}");
  const [error, setError] = useState<AppError | null>(null);
  const [busy, setBusy] = useState(false);
  const save = async () => {
    setBusy(true);
    try {
      await call("mongo_change", { id: at.id, db: at.db, collection: at.collection, change: { op: "createIndex", keys, options } });
      close(true);
    } catch (e) {
      setError(toAppError(e));
      setBusy(false);
    }
  };
  return (
    <Dialog
      open
      onClose={() => close(false)}
      title="Create index"
      footer={
        <>
          <Button onClick={() => close(false)}>Cancel</Button>
          <Button variant="primary" busy={busy} onClick={() => void save()}>
            Create
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-3">
        <Field label="Fields" hint="1 is ascending, -1 is descending">
          <Input autoFocus className="font-mono text-xs" value={keys} onChange={(e) => setKeys(e.target.value)} />
        </Field>
        <Field label="Options" hint='For example {"unique": true} or {"expireAfterSeconds": 3600}'>
          <Input className="font-mono text-xs" value={options} onChange={(e) => setOptions(e.target.value)} />
        </Field>
        {/expireAfterSeconds/.test(options) && <Note tone="warn">MongoDB will delete documents by itself once they are older than this.</Note>}
        {error && <ErrorNote error={error} />}
      </div>
    </Dialog>
  );
}

function Indexes({ at, readOnly }: { at: At; readOnly: boolean }) {
  const { id, db, collection } = at;
  const q = useAsync(`${id}/${db}/${collection}`, () => call<string[]>("mongo_indexes", { id, db, collection }));
  const stats = useAsync(`${id}/${db}/${collection}`, () => call<[string, number | null][]>("mongo_stats", { id, db, collection }));
  const drop = async (name: string) => {
    if (!(await confirm({ title: `Drop the index ${name}?`, body: "Queries that use it can become slow.", action: "Drop index", danger: true }))) return;
    if ((await attempt(call("mongo_change", { id, db, collection, change: { op: "dropIndex", name } }))) !== undefined) q.reload();
  };
  return (
    <div className="flex h-full flex-col gap-3 overflow-y-auto p-3">
      <Result of={stats}>{(s) => <Facts rows={s.map(([k, v]) => [k, v === null ? null : /size|bytes/i.test(k) ? bytes(v) : count(v)])} />}</Result>
      {!readOnly && (
        <Button size="sm" className="self-start" onClick={() => void ask<boolean>((close) => <IndexDialog at={at} close={close} />).then((ok) => ok && q.reload())}>
          <CirclePlus />
          Create index
        </Button>
      )}
      <Result of={q} empty={<Empty title="No indexes" />}>
        {(list) =>
          list.map((d) => {
            const name = String((JSON.parse(d) as { name?: string }).name ?? "");
            return (
              <section key={name} className="rounded border border-border bg-surface">
                <h3 className="flex h-8 items-center border-b px-3 font-medium">
                  {name}
                  {!readOnly && name !== "_id_" && (
                    <IconButton label={`Drop ${name}`} className="ml-auto size-6" onClick={() => void drop(name)}>
                      <Trash2 />
                    </IconButton>
                  )}
                </h3>
                <Code className="border-0 bg-transparent">{d}</Code>
              </section>
            );
          })
        }
      </Result>
    </div>
  );
}

function Commands({ id, db }: { id: string; db: string }) {
  const [text, setText] = useState('{ "dbStats": 1 }');
  const [out, setOut] = useState("");
  const [error, setError] = useState<AppError | null>(null);
  const [busy, setBusy] = useState(false);
  const run = async () => {
    if (/"(drop\w*|delete|update|findAndModify|insert|renameCollection|shutdown|killOp|create\w*|collMod|grant\w*|revoke\w*)"\s*:/.test(text) && !(await confirm({ title: "Run this command?", body: "It looks like it changes something. This check only reads the text and can miss commands.", sql: text, action: "Run", danger: true }))) return;
    setBusy(true);
    setError(null);
    try {
      setOut(await call<string>("mongo_command", { id, db, command: text }));
      changed(id);
    } catch (e) {
      setError(toAppError(e));
    }
    setBusy(false);
  };
  return (
    <div className="flex h-full min-h-0 flex-col">
      <Bar>
        <Button size="sm" variant="primary" busy={busy} onClick={() => void run()}>
          <Play />
          Run in {db}
        </Button>
      </Bar>
      <div className="h-1/3 min-h-28 border-b">
        <Editor value={text} onChange={setText} language="json" label="Database command" />
      </div>
      {error && (
        <div className="p-2">
          <ErrorNote error={error} />
        </div>
      )}
      <div className="min-h-0 flex-1">{out ? <Editor value={out} language="json" label="Answer" readOnly /> : !error && <Empty title="Enter a database command as JSON" />}</div>
    </div>
  );
}

export function MongoTab({ tab, focused }: { tab: Tab; focused: boolean }) {
  const id = tab.profileId!;
  const session = useApp((s) => s.sessions[id]);
  const readOnly = session?.profile.readOnly ?? false;
  const [view, setView] = useState("documents");
  // The text of a pipeline survives while other parts are shown.
  const [seen, setSeen] = useState(false);
  if (view === "aggregate" && !seen) setSeen(true);
  const at: At = { id, db: tab.database, collection: tab.schema || tab.title };
  const cell = "min-h-0 flex-1 data-[state=inactive]:hidden";
  return (
    <Tabs value={view} onValueChange={setView} className={cn("flex h-full min-h-0 flex-col")}>
      <TabsList items={[{ value: "documents", label: "Documents" }, { value: "aggregate", label: "Aggregation" }, { value: "indexes", label: "Indexes" }, { value: "command", label: "Command" }]} />
      <TabsContent value="documents" forceMount className={cell}>
        <Documents at={at} focused={focused && view === "documents"} readOnly={readOnly} />
      </TabsContent>
      <TabsContent value="aggregate" className={cell} forceMount>
        {seen && <Aggregate at={at} focused={focused && view === "aggregate"} />}
      </TabsContent>
      <TabsContent value="indexes" className={cell}>
        <Indexes at={at} readOnly={readOnly} />
      </TabsContent>
      <TabsContent value="command" className={cell}>
        <Commands id={id} db={tab.database} />
      </TabsContent>
    </Tabs>
  );
}

import { ArrowRightLeft, Check, ChevronLeft, ChevronRight, CirclePlus, Copy, Download, Eye, Link2, ListFilter, PanelRightOpen, RefreshCw, Search, Trash2, Undo2, Upload, X } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Bar, Code, confirm, Empty, ErrorNote, Loading } from "@/components/common";
import { ColumnsMenu, DataGrid, NOTHING, useGrid, type GridSelection } from "@/components/DataGrid";
import { Button, Dialog, IconButton, Input, Select, type MenuItem } from "@/components/ui";
import { ValueView } from "@/components/ValueView";
import { exportDialog } from "@/dialogs/ExportDialog";
import { importDialog } from "@/dialogs/ImportDialog";
import { call, toAppError } from "@/lib/api";
import { cellText, parseTsv } from "@/lib/cells";
import { useCommand } from "@/lib/commands";
import { count, duration, plural } from "@/lib/format";
import * as meta from "@/lib/meta";
import { copyRow, describe, nothing, overlay, pendingCount, problem, rowId, setCell, setNew, toChanges, toggleDelete, type Pending } from "@/lib/pending";
import type { AppError, Applied, Browse, Cell, Edit, Filter, FkDef, ObjectInfo, Page, Sort, TableDetail } from "@/lib/types";
import { useAsync } from "@/lib/useAsync";
import { cn } from "@/lib/utils";
import { ask, attempt, engineOf, openTab, toast, useApp, type Tab } from "@/store";

const OPS = [
  { value: "=", label: "is" },
  { value: "<>", label: "is not" },
  { value: "contains", label: "contains" },
  { value: "startsWith", label: "starts with" },
  { value: "endsWith", label: "ends with" },
  { value: "<", label: "less than" },
  { value: "<=", label: "at most" },
  { value: ">", label: "greater than" },
  { value: ">=", label: "at least" },
  { value: "in", label: "is one of" },
  { value: "isNull", label: "is NULL" },
  { value: "notNull", label: "is not NULL" },
];
const wantsValue = (op: string) => op !== "isNull" && op !== "notNull";
interface Query {
  filters: Filter[];
  any: boolean;
  condition: string;
  sort: Sort[];
  offset: number;
}

const refObject = (fk: FkDef): ObjectInfo => ({ kind: "table", schema: fk.refSchema, name: fk.refTable, id: null, detail: null });

/** Finds the record a foreign key should point to. */
function LookupDialog({ id, database, fk, close }: { id: string; database: string; fk: FkDef; close: (v?: Cell[]) => void }) {
  const [text, setText] = useState("");
  const [by, setBy] = useState("");
  const target = useAsync(`${id}/${database}/${fk.refSchema}/${fk.refTable}`, () => meta.table(id, database, fk.refSchema, fk.refTable));
  const column = by || target.data?.columns.find((c) => c.category === "text")?.name || fk.refColumns[0]!;
  const q = text.trim();
  const page = useAsync(target.data ? JSON.stringify([q, column]) : null, () =>
    call<Page>("data_browse", { id, database, browse: { schema: fk.refSchema, table: fk.refTable, columns: [], filters: q ? [{ column, op: "contains", value: q }] : [], any: false, condition: "", sort: [], limit: 100, offset: 0 }, op: null }),
  );
  const grid = useGrid({ columns: page.data?.columns ?? NO_COLS, rows: page.data?.rows ?? NO_ROWS });
  const [sel, setSel] = useState(NOTHING);
  const take = (row: number) => page.data && close(fk.refColumns.map((c) => page.data!.rows[row]![page.data!.columns.findIndex((x) => x.name === c)] ?? null));
  return (
    <Dialog
      open
      size="xl"
      onClose={() => close()}
      title={`Choose from ${fk.refTable}`}
      footer={
        <>
          <Button onClick={() => close()}>Cancel</Button>
          <Button variant="primary" disabled={sel.row === null} onClick={() => take(sel.row!)}>
            Use this record
          </Button>
        </>
      }
    >
      <div className="flex h-full flex-col gap-2">
        <div className="flex gap-2">
          <Select label="Search in" value={column} onChange={setBy} options={(target.data?.columns ?? []).map((c) => ({ value: c.name, label: c.name }))} />
          <Input autoFocus placeholder="Contains" aria-label="Contains" value={text} onChange={(e) => setText(e.target.value)} />
        </div>
        <div className="min-h-0 flex-1 border border-border">{page.error ? <ErrorNote error={page.error} /> : page.data ? <DataGrid grid={grid} label="Records" onSelect={setSel} onOpen={take} /> : <Loading />}</div>
      </div>
    </Dialog>
  );
}
const NO_COLS: Page["columns"] = [];
const NO_ROWS: Page["rows"] = [];

export function TableData({ tab, table, focused, reloadTable }: { tab: Tab; table: TableDetail; focused: boolean; reloadTable: () => void }) {
  const id = tab.profileId!;
  const { database, schema } = tab;
  const name = table.name;
  const session = useApp((s) => s.sessions[id]);
  const size = useApp((s) => s.settings?.pageSize ?? 100);
  const version = useApp((s) => s.version[id] ?? 0);
  const engine = engineOf(session) ?? "postgres";
  const [query, setQuery] = useState<Query>(() => ({ filters: tab.filters ?? [], any: false, condition: "", sort: [], offset: 0 }));
  const [draft, setDraft] = useState({ filters: query.filters, any: false, condition: "" });
  const [bar, setBar] = useState((tab.filters?.length ?? 0) > 0);
  const [quick, setQuick] = useState("");
  const [page, setPage] = useState<{ data: Page; of: string; ms: number } | null>(null);
  const [error, setError] = useState<AppError | null>(null);
  const [loading, setLoading] = useState(false);
  const [total, setTotal] = useState<{ of: string; n: number } | null>(null);
  const [pending, setPending] = useState<Pending>(nothing);
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<AppError | null>(null);
  const [sel, setSel] = useState<GridSelection>(NOTHING);
  const [inspect, setInspect] = useState(false);
  const op = useRef(crypto.randomUUID());
  const turn = useRef(0);

  const browse = useMemo<Browse>(() => ({ schema, table: name, columns: [], filters: query.filters, any: query.any, condition: query.condition, sort: query.sort, limit: size, offset: query.offset }), [schema, name, query, size]);
  const key = JSON.stringify(browse);
  const conditions = JSON.stringify([query.filters, query.any, query.condition]);
  const load = useCallback(async () => {
    const mine = ++turn.current;
    setLoading(true);
    const start = performance.now();
    try {
      const data = await call<Page>("data_browse", { id, database, browse: JSON.parse(key) as Browse, op: op.current });
      if (mine !== turn.current) return;
      setPage({ data, of: key, ms: performance.now() - start });
      setError(null);
    } catch (e) {
      if (mine === turn.current) setError(toAppError(e));
    }
    if (mine === turn.current) setLoading(false);
  }, [id, database, key]);
  useEffect(() => {
    // eslint-disable-next-line react-hooks/set-state-in-effect
    void load();
  }, [load, version]);

  const readOnly = session?.profile.readOnly ?? false;
  const keyCols = table.rowKey.columns;
  const editable = !table.notEditable && !readOnly && keyCols.length > 0;
  const byName = useMemo(() => new Map(table.columns.map((c) => [c.name, c])), [table]);
  const shown = useMemo(() => (page ? overlay(pending, page.data) : { rows: NO_ROWS, edits: [] }), [page, pending]);
  const columns = page?.data.columns ?? NO_COLS;
  const added = pending.inserts.length;
  const grid = useGrid({ columns, rows: shown.rows, sort: query.sort, onSort: (sort) => setQuery((q) => ({ ...q, sort, offset: 0 })) });
  const n = pendingCount(pending);

  // Other parts of the window know about the changes and the column in focus.
  const column = sel.col === null ? undefined : columns[sel.col]?.name;
  useEffect(() => {
    useApp.setState((s) => ({ dirty: { ...s.dirty, [tab.id]: n }, selected: { ...s.selected, [tab.id]: { column, pending: describe(pending) } } }));
  }, [tab.id, n, pending, column]);

  const edit = (row: number, col: number, v: Edit) => {
    setSaveError(null);
    setPending((p) => {
      const c = columns[col]!;
      if (row < p.inserts.length) return setNew(p, p.inserts[row]!.id, c.name, v);
      return setCell(p, page!.data, keyCols, row - p.inserts.length, col, v);
    });
  };
  const canEdit = (row: number, col: number) => {
    const c = byName.get(columns[col]?.name ?? "");
    if (!editable || !c || c.generated || (c.identity === "always" && row >= added)) return false;
    return row < added || !pending.deletes[rowId(page!.data.keys[row - added]!)];
  };
  const pageRows = (rows: number[]) => rows.filter((r) => r >= added).map((r) => r - added);
  const remove = (rows: number[]) => {
    const gone = new Set(rows.filter((r) => r < added).map((r) => pending.inserts[r]!.id));
    const old = pageRows(rows);
    setPending((p) => {
      const q = { ...p, inserts: p.inserts.filter((i) => !gone.has(i.id)) };
      return old.length ? toggleDelete(q, page!.data, keyCols, old) : q;
    });
  };
  const auto = useMemo(() => new Set(table.columns.filter((c) => c.generated || c.identity || (table.primaryKey?.columns.includes(c.name) && c.default)).map((c) => c.name)), [table]);
  const lone = table.primaryKey?.columns.length === 1 ? table.primaryKey.columns[0]! : null;
  const insert = (values: Pending["inserts"][number]["values"][] = [{}]) => setPending((p) => ({ ...p, inserts: [...values.map((v) => ({ id: crypto.randomUUID(), values: v })), ...p.inserts] }));
  const duplicate = (rows: number[]) => {
    // SQLite numbers an INTEGER key by itself, without saying so in the definition.
    const skip = new Set([...auto, ...(engine === "sqlite" && lone && /^integer$/i.test(byName.get(lone)?.typeName ?? "") ? [lone] : [])]);
    insert([...rows.filter((r) => r < added).map((r) => pending.inserts[r]!.values), ...pageRows(rows).map((r) => copyRow(page!.data, r, skip))]);
  };
  const paste = (row: number, cols: number[], text: string) => {
    const cells = parseTsv(text);
    if (!editable) return void toast("info", table.notEditable ?? "This connection is read-only.");
    cells.forEach((line, r) => line.forEach((v, c) => cols[c] !== undefined && row + r < shown.rows.length && canEdit(row + r, cols[c]!) && edit(row + r, cols[c]!, v === "" && columns[cols[c]!]!.category !== "text" ? { t: "null" } : { t: "text", v })));
  };

  const problems = useMemo(() => {
    const out: string[] = [];
    const look = (values: Record<string, Edit>, isNew: boolean) => {
      for (const c of table.columns) {
        const v = values[c.name];
        const bad = v ? problem(v, { category: c.category ?? "text", typeName: c.typeName, nullable: c.nullable }) : isNew && !c.nullable && !c.default && !c.identity && !c.generated && !(engine === "sqlite" && c.name === lone) ? "This column is required." : null;
        if (bad) out.push(`${c.name}: ${bad}`);
      }
    };
    pending.inserts.forEach((i) => look(i.values, true));
    Object.values(pending.updates).forEach((u) => look(u.values, false));
    return [...new Set(out)];
  }, [pending, table, engine, lone]);

  const args = { id, database, schema, table: name };
  const preview = async () => {
    const sql = await attempt(call<string>("data_preview", { ...args, changes: toChanges(pending) }));
    if (sql === undefined) return;
    const go = await ask<boolean>((close) => (
      <Dialog
        open
        size="lg"
        onClose={() => close(false)}
        title={`Changes to ${name}`}
        description="Everything runs in one transaction. Values are sent separately from the statements, and are written into the text here only for reading."
        footer={
          <>
            <Button onClick={() => close(false)}>Close</Button>
            <Button variant="primary" onClick={() => close(true)}>
              Commit
            </Button>
          </>
        }
      >
        <Code className="max-h-[60vh] whitespace-pre-wrap">{sql}</Code>
      </Dialog>
    ));
    if (go) await commit(true);
  };
  const commit = async (seen = false) => {
    if (!n || saving) return;
    if (problems.length) return void setSaveError({ kind: "invalid", message: `Correct these values first.\n${problems.slice(0, 8).join("\n")}` });
    const gone = Object.keys(pending.deletes).length;
    const production = session?.profile.environment === "production";
    if (!seen && (gone > 0 || production)) {
      const sql = await attempt(call<string>("data_preview", { ...args, changes: toChanges(pending) }));
      if (sql === undefined) return;
      const ok = await confirm({ title: gone ? `Delete ${plural(gone, "row")}?` : `Change data on ${session!.profile.name}? It is a production database.`, body: `${plural(n, "change")} to ${name} will be committed.`, sql, action: "Commit", danger: true, type: production && gone > 20 ? name : undefined });
      if (!ok) return;
    }
    setSaving(true);
    setSaveError(null);
    try {
      const r = await call<Applied>("data_apply", { ...args, changes: toChanges(pending), op: op.current });
      setPending(nothing);
      setTotal(null);
      toast("ok", [r.inserted && `${count(r.inserted)} inserted`, r.updated && `${count(r.updated)} updated`, r.deleted && `${count(r.deleted)} deleted`].filter(Boolean).join(", ") || "Committed");
      await load();
    } catch (e) {
      setSaveError(toAppError(e));
    }
    setSaving(false);
  };
  const refresh = () => {
    setTotal(null);
    void load();
    reloadTable();
  };
  useCommand("save", () => void commit(), focused && n > 0);
  useCommand("refresh", refresh, focused);
  useCommand("cancel", () => void call("job_cancel", { job: op.current }).catch(() => undefined), focused && loading);

  // ---- related records ----
  const fkOf = (col: number) => table.foreignKeys.find((f) => f.columns.includes(columns[col]?.name ?? ""));
  const filtersFor = (names: string[], from: string[], row: number): Filter[] | null => {
    const out = names.map((c, i) => ({ column: c, op: "=", value: cellText(shown.rows[row]?.[columns.findIndex((x) => x.name === from[i])]) }));
    return out.every((f) => f.value !== null) ? (out as Filter[]) : null;
  };
  const follow = (fk: FkDef, row: number) => {
    const filters = filtersFor(fk.refColumns, fk.columns, row);
    if (filters) openTab({ kind: "table", title: fk.refTable, profileId: id, database, schema: fk.refSchema, object: refObject(fk), view: "data", filters });
  };
  const incoming = useAsync(`${id}/${database}/${schema}/${version}`, () => meta.tables(id, database, schema));
  const children = useMemo(() => (incoming.data ?? []).flatMap((t) => t.foreignKeys.filter((f) => f.refTable === name && f.refSchema === schema).map((fk) => ({ t, fk }))), [incoming.data, name, schema]);
  const lookup = async (fk: FkDef, row: number) => {
    const v = await ask<Cell[]>((close) => <LookupDialog id={id} database={database} fk={fk} close={close} />);
    v?.forEach((c, i) => {
      const col = columns.findIndex((x) => x.name === fk.columns[i]);
      if (c !== null && canEdit(row, col)) edit(row, col, { t: "text", v: cellText(c)! });
    });
  };

  const addFilter = (f: Filter) => {
    const filters = [...query.filters, f];
    setDraft((d) => ({ ...d, filters }));
    setBar(true);
    setQuery((q) => ({ ...q, filters, offset: 0 }));
  };
  const menu = (s: GridSelection): MenuItem[] => {
    if (s.row === null || s.col === null) return [];
    const { row, col } = s;
    const c = columns[col]!;
    const v = shown.rows[row]?.[col] ?? null;
    const text = cellText(v);
    const fk = fkOf(col);
    const edits = s.rows.flatMap((r) => s.cols.map((k) => [r, k] as const)).filter(([r, k]) => canEdit(r, k));
    const marked = pageRows(s.rows);
    const back = marked.length > 0 && marked.every((r) => pending.deletes[rowId(page!.data.keys[r]!)]);
    return [
      { label: "Show value", icon: <Eye />, onSelect: () => setInspect(true) },
      ...(fk ? [{ label: `Open ${fk.refTable} record`, icon: <Link2 />, disabled: text === null, onSelect: () => follow(fk, row) }] : []),
      ...(fk && canEdit(row, col) ? [{ label: `Choose from ${fk.refTable}…`, icon: <Search />, onSelect: () => void lookup(fk, row) }] : []),
      ...(children.length && row >= added
        ? [
            {
              label: "Records that refer to this",
              icon: <ArrowRightLeft />,
              items: children.map(({ t, fk: f }) => ({
                label: `${t.name} (${f.columns.join(", ")})`,
                onSelect: () => {
                  const filters = filtersFor(f.columns, f.refColumns, row);
                  if (filters) openTab({ kind: "table", title: t.name, profileId: id, database, schema: t.schema, object: { kind: "table", schema: t.schema, name: t.name, id: null, detail: null }, view: "data", filters });
                },
              })),
            },
          ]
        : []),
      {
        label: "Filter by this value",
        icon: <ListFilter />,
        separated: true,
        items: [
          { label: "Same value", onSelect: () => addFilter(text === null ? { column: c.name, op: "isNull", value: "" } : { column: c.name, op: "=", value: text }) },
          { label: "Other values", onSelect: () => addFilter(text === null ? { column: c.name, op: "notNull", value: "" } : { column: c.name, op: "<>", value: text }) },
          ...(text !== null && ["number", "date"].includes(c.category) ? [{ label: "At least this", onSelect: () => addFilter({ column: c.name, op: ">=", value: text }) }, { label: "At most this", onSelect: () => addFilter({ column: c.name, op: "<=", value: text }) }] : []),
        ],
      },
      ...(editable
        ? [
            { label: "Set NULL", separated: true, disabled: !edits.length || edits.every(([, k]) => byName.get(columns[k]!.name)?.nullable === false), onSelect: () => edits.forEach(([r, k]) => byName.get(columns[k]!.name)?.nullable !== false && edit(r, k, { t: "null" })) },
            { label: "Set DEFAULT", disabled: !edits.length || (engine === "sqlite" && edits.some(([r]) => r >= added)), onSelect: () => edits.forEach(([r, k]) => edit(r, k, { t: "default" })) },
            { label: s.rows.length > 1 ? `Duplicate ${s.rows.length} rows` : "Duplicate row", icon: <Copy />, onSelect: () => duplicate(s.rows) },
            { label: back ? "Keep rows" : s.rows.length > 1 ? `Delete ${s.rows.length} rows` : "Delete row", icon: back ? <Undo2 /> : <Trash2 />, danger: !back, onSelect: () => remove(s.rows) },
          ]
        : []),
    ];
  };

  const applyFilters = () => setQuery((q) => ({ ...q, filters: draft.filters.filter((f) => f.column && (!wantsValue(f.op) || f.value !== "")), any: draft.any, condition: draft.condition.trim(), offset: 0 }));
  const quickFilter = () => {
    const v = quick.trim();
    // Every column is searched as text by the server.
    const filters = v ? table.columns.filter((c) => c.category !== "binary").map((c) => ({ column: c.name, op: "contains", value: v })) : [];
    setDraft({ filters: [], any: false, condition: "" });
    setBar(false);
    setQuery((q) => ({ ...q, filters, any: true, condition: "", offset: 0 }));
  };
  const narrowed = query.filters.length > 0 || query.condition !== "";
  const cell = sel.row !== null && sel.col !== null && sel.row < shown.rows.length ? { row: sel.row, col: sel.col } : null;
  const rowsHere = page?.data.rows.length ?? 0;
  const label = `Rows of ${name}`;
  const from = query.offset;

  return (
    <div className="flex h-full min-h-0 flex-col">
      <Bar>
        <form
          onSubmit={(e) => {
            e.preventDefault();
            quickFilter();
          }}
          className="relative w-52"
        >
          <Search className="absolute top-1.5 left-2 size-3 text-faint" aria-hidden />
          <Input aria-label="Search all columns" placeholder="Search all columns, press Enter" className="h-6 pl-6 text-xs" value={quick} onChange={(e) => setQuick(e.target.value)} />
        </form>
        <Button
          size="sm"
          variant="ghost"
          aria-pressed={bar}
          className={cn(bar && "bg-raised text-foreground")}
          onClick={() => {
            if (!bar && !draft.filters.length) setDraft({ ...draft, filters: [{ column: table.columns[0]?.name ?? "", op: "=", value: "" }] });
            setBar(!bar);
          }}
        >
          <ListFilter />
          Filter{narrowed && !query.any ? ` (${query.filters.length + (query.condition ? 1 : 0)})` : ""}
        </Button>
        {narrowed && (
          <Button
            size="sm"
            variant="ghost"
            onClick={() => {
              setQuick("");
              setDraft({ filters: [], any: false, condition: "" });
              setBar(false);
              setQuery((q) => ({ ...q, filters: [], any: false, condition: "", offset: 0 }));
            }}
          >
            <X />
            Clear
          </Button>
        )}
        <ColumnsMenu grid={grid} />
        {editable && (
          <>
            <span className="mx-0.5 h-4 border-l" />
            <Button size="sm" variant="ghost" onClick={() => insert()}>
              <CirclePlus />
              Add row
            </Button>
            <IconButton label="Duplicate selected rows" className="size-6" disabled={!sel.rows.length} onClick={() => duplicate(sel.rows)}>
              <Copy />
            </IconButton>
            <IconButton label="Delete selected rows" className="size-6" disabled={!sel.rows.length} onClick={() => remove(sel.rows)}>
              <Trash2 />
            </IconButton>
          </>
        )}
        <div className="ml-auto flex items-center gap-1">
          <IconButton label="Refresh" className="size-6" onClick={refresh}>
            <RefreshCw className={cn(loading && "animate-spin")} />
          </IconButton>
          {editable && (
            <IconButton label="Import" className="size-6" onClick={() => void importDialog(args)}>
              <Upload />
            </IconButton>
          )}
          <IconButton
            label="Export"
            className="size-6"
            onClick={() =>
              void exportDialog({
                engine,
                name,
                all: { id, database, what: { kind: "table", browse: { ...browse, columns: grid.cols.map((c) => columns[c.index]!.name), limit: 0, offset: 0 } }, label: narrowed ? "All rows that match the filter" : "All rows" },
                loaded: sel.rows.length > 1 && page ? { columns, rows: sel.rows.map((r) => shown.rows[r]!), label: `The ${sel.rows.length} selected rows` } : undefined,
              })
            }
          >
            <Download />
          </IconButton>
          <IconButton label="Show the selected value" aria-pressed={inspect} className={cn("size-6", inspect && "bg-raised text-foreground")} onClick={() => setInspect(!inspect)}>
            <PanelRightOpen />
          </IconButton>
        </div>
      </Bar>
      {bar && (
        <form
          className="flex flex-col gap-1.5 border-b bg-surface p-2"
          onSubmit={(e) => {
            e.preventDefault();
            applyFilters();
          }}
        >
          {draft.filters.map((f, i) => {
            const set = (c: Partial<Filter>) => setDraft({ ...draft, filters: draft.filters.map((x, j) => (j === i ? { ...x, ...c } : x)) });
            return (
              <div key={i} className="flex items-center gap-1.5">
                {i === 0 ? <span className="w-16 text-right text-xs text-muted">Where</span> : <Select label="Combine filters" className="h-6 w-16 text-xs" value={draft.any ? "or" : "and"} onChange={(v) => setDraft({ ...draft, any: v === "or" })} options={[{ value: "and", label: "and" }, { value: "or", label: "or" }]} />}
                <Select label="Column" className="h-6 w-44 text-xs" value={f.column} onChange={(column) => set({ column })} options={table.columns.map((c) => ({ value: c.name, label: c.name }))} />
                <Select label="Comparison" className="h-6 w-28 text-xs" value={f.op} onChange={(o) => set({ op: o })} options={OPS} />
                {wantsValue(f.op) && <Input aria-label="Value" autoFocus={f.value === ""} className="h-6 w-60 text-xs" placeholder={f.op === "in" ? "a, b, c" : ""} value={f.value} onChange={(e) => set({ value: e.target.value })} />}
                <IconButton label="Remove filter" className="size-6" onClick={() => setDraft({ ...draft, filters: draft.filters.filter((_, j) => j !== i) })}>
                  <X />
                </IconButton>
              </div>
            );
          })}
          <div className="flex items-center gap-1.5">
            <span className="w-16 text-right text-xs text-muted">{draft.filters.length ? "and" : "Where"}</span>
            <Input aria-label="SQL condition" className="h-6 w-[30rem] max-w-full font-mono text-xs" placeholder="SQL condition, for example price > 10 AND name IS NOT NULL" value={draft.condition} onChange={(e) => setDraft({ ...draft, condition: e.target.value })} />
          </div>
          <div className="flex gap-1.5 pl-[4.4rem]">
            <Button size="sm" onClick={() => setDraft({ ...draft, filters: [...draft.filters, { column: table.columns[0]?.name ?? "", op: "=", value: "" }] })}>
              <CirclePlus />
              Add filter
            </Button>
            <Button size="sm" variant="primary" type="submit">
              Apply
            </Button>
          </div>
        </form>
      )}
      {error && (
        <div className="border-b p-2">
          <ErrorNote error={error} retry={() => void load()} />
        </div>
      )}
      <div className="flex min-h-0 flex-1">
        <div className="min-w-0 flex-1">
          {page ? (
            <DataGrid
              grid={grid}
              label={label}
              firstNumber={from + 1 - added}
              added={added}
              target={{ engine, schema, table: name }}
              marks={(c) => ({ pk: table.primaryKey?.columns.includes(columns[c]!.name), fk: Boolean(fkOf(c)), note: byName.get(columns[c]!.name)?.comment ?? undefined })}
              onSelect={setSel}
              onOpen={() => setInspect(true)}
              onEdit={editable ? edit : undefined}
              canEdit={canEdit}
              onPaste={paste}
              rowState={(r) => (r < added ? "new" : pending.deletes[rowId(page.data.keys[r - added] ?? [])] ? "deleted" : undefined)}
              isChanged={(r, c) => r >= added && Boolean(shown.edits[r]?.[columns[c]!.name])}
              placeholder={(r, c) => {
                const e = shown.edits[r]?.[columns[c]!.name];
                if (e?.t === "default" || (r < added && !e)) {
                  const d = byName.get(columns[c]!.name);
                  return e || d?.default || d?.identity || d?.generated || (engine === "sqlite" && d?.name === lone) ? "DEFAULT" : undefined;
                }
                return undefined;
              }}
              choices={(c) => {
                const d = byName.get(columns[c]!.name);
                return d?.enumValues ?? (d?.category === "bool" ? (engine === "postgres" ? ["t", "f"] : ["1", "0"]) : undefined);
              }}
              link={(r, c) => {
                const fk = fkOf(c);
                return fk && cellText(shown.rows[r]?.[c]) !== null ? { label: `Open ${fk.refTable} record`, go: () => follow(fk, r) } : undefined;
              }}
              menu={menu}
              headMenu={(c) => [{ label: "Filter…", icon: <ListFilter />, separated: true, onSelect: () => (setBar(true), setDraft({ ...draft, filters: [...draft.filters.filter((f) => f.value !== "" || !wantsValue(f.op)), { column: columns[c]!.name, op: "=", value: "" }] })) }]}
              empty={<Empty title={narrowed ? "No row matches the filter" : "This table is empty"} />}
            />
          ) : (
            !error && <Loading label="Reading rows" />
          )}
        </div>
        {inspect && (
          <aside className="w-80 shrink-0 border-l bg-surface">
            {cell && columns[cell.col] ? (
              <ValueView
                key={`${cell.row},${cell.col},${cellText(shown.rows[cell.row]![cell.col])?.length ?? -1},${page?.of}`}
                column={columns[cell.col]!}
                value={shown.rows[cell.row]![cell.col] ?? null}
                load={
                  cell.row >= added && keyCols.length
                    ? () => call<Cell>("data_value", { id, database, schema, table: name, key: Object.fromEntries(keyCols.map((k, i) => [k, { t: "text", v: cellText(page!.data.keys[cell.row - added]![i]) }])), column: columns[cell.col]!.name })
                    : undefined
                }
                onEdit={canEdit(cell.row, cell.col) ? (v) => edit(cell.row, cell.col, v) : undefined}
              />
            ) : (
              <Empty title="Select a cell">Its complete value is shown here.</Empty>
            )}
          </aside>
        )}
      </div>
      {saveError && (
        <div className="border-t p-2">
          <ErrorNote error={saveError}>
            <p className="mt-1 text-xs text-muted">
              {saveError.kind === "connectionLost" ? "It is not known whether the changes were saved. Refresh to see what is stored." : "Nothing was saved. Your changes are still here."}
              {saveError.kind === "conflict" && (
                <Button size="sm" className="ml-2" onClick={() => void load()}>
                  Load the current rows
                </Button>
              )}
            </p>
          </ErrorNote>
        </div>
      )}
      {n > 0 && (
        <div className="flex h-9 shrink-0 items-center gap-2 border-t border-warn/40 bg-warn/8 px-2">
          <span className="font-medium">{plural(n, "change")} not committed</span>
          {problems.length > 0 && (
            <span className="min-w-0 truncate text-xs text-bad" title={problems.join("\n")}>
              {problems[0]}
              {problems.length > 1 && `, and ${problems.length - 1} more`}
            </span>
          )}
          <div className="ml-auto flex items-center gap-1.5">
            <Button size="sm" onClick={() => void preview()}>
              Preview SQL
            </Button>
            <Button size="sm" disabled={saving} onClick={() => (setPending(nothing), setSaveError(null))}>
              <Undo2 />
              Discard
            </Button>
            <Button size="sm" variant="primary" busy={saving} onClick={() => void commit()}>
              <Check />
              Commit
            </Button>
          </div>
        </div>
      )}
      <div className="flex h-7 shrink-0 items-center gap-2 border-t bg-surface px-2 text-xs text-muted tabular-nums">
        <IconButton label="Previous page" className="size-5" disabled={from === 0 || loading} onClick={() => setQuery({ ...query, offset: Math.max(0, from - size) })}>
          <ChevronLeft />
        </IconButton>
        <span>{rowsHere ? `Rows ${count(from + 1)} to ${count(from + rowsHere)}` : from ? "No more rows" : "No rows"}</span>
        <IconButton label="Next page" className="size-5" disabled={!page?.data.hasMore || loading} onClick={() => setQuery({ ...query, offset: from + size })}>
          <ChevronRight />
        </IconButton>
        {total?.of === conditions ? (
          <span>of {count(total.n)}</span>
        ) : (
          <button
            type="button"
            className="rounded px-1 hover:bg-raised hover:text-foreground"
            title="Counting reads the whole table, which can take long"
            onClick={() => void attempt(call<number>("data_count", { id, database, browse, op: op.current })).then((c) => c !== undefined && setTotal({ of: conditions, n: c }))}
          >
            Count rows
          </button>
        )}
        {total?.of !== conditions && !narrowed && table.estimatedRows !== null && table.estimatedRows >= 0 && <span className="text-faint">about {count(table.estimatedRows)}</span>}
        {page && <span className="text-faint">{duration(page.ms)}</span>}
        {loading && page && <span>Reading</span>}
        <span className="ml-auto truncate" title={table.notEditable ?? undefined}>
          {readOnly ? "Read-only connection" : table.notEditable ? table.notEditable : table.rowKey.kind === "unique" ? `Rows are identified by ${keyCols.join(", ")}` : ""}
        </span>
      </div>
    </div>
  );
}

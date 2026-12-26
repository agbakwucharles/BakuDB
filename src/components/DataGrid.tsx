import {
  columnFilteringFeature, columnOrderingFeature, columnResizingFeature, columnSizingFeature, columnVisibilityFeature, createFilteredRowModel, createSortedRowModel, globalFilteringFeature, rowSortingFeature, tableFeatures, useTable,
  type ColumnDef, type ColumnFiltersState, type ColumnSizingState, type SortingState,
} from "@tanstack/react-table";
import { useVirtualizer } from "@tanstack/react-virtual";
import { ArrowDown, ArrowUp, Columns3, Filter as FilterIcon, KeyRound, Link2 } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState, type KeyboardEvent, type MouseEvent, type ReactNode } from "react";
import { cellText, compareCells, copyText, display, isBinary, type CopyFormat } from "@/lib/cells";
import { bytes } from "@/lib/format";
import { isMac } from "@/lib/shortcuts";
import type { Cell, Column, Edit, Engine, Row, Sort } from "@/lib/types";
import { cn } from "@/lib/utils";
import { useApp } from "@/store";
import { copy, prompt } from "./common";
import { Button, ContextMenu, Menu, type MenuItem } from "./ui";

const features = tableFeatures({
  columnSizingFeature, columnResizingFeature, columnOrderingFeature, columnVisibilityFeature, rowSortingFeature, columnFilteringFeature, globalFilteringFeature,
  sortedRowModel: createSortedRowModel(),
  filteredRowModel: createFilteredRowModel(),
});
type Def = ColumnDef<typeof features, Row>;

const ROW = 26;
const HEAD = 38;

/** Room for the name and for most of the first values */
function usualWidth(c: Column, i: number, rows: Row[]) {
  let n = Math.max(c.name.length + 4, c.typeName.length + 2);
  for (const r of rows.slice(0, 60)) n = Math.max(n, Math.min(48, display(r[i] ?? null, c.category, "iso").length));
  return Math.min(360, Math.max(64, Math.round(n * 7.2 + 18)));
}
const includes = (c: Cell | undefined, text: string) => (cellText(c)?.toLowerCase() ?? "null").includes(text);

export interface GridOptions {
  columns: Column[];
  rows: Row[];
  /** Text that rows have to contain */
  search?: string;
  /** Sorting by the server. Without it, the loaded rows are sorted. */
  sort?: Sort[];
  onSort?: (s: Sort[]) => void;
}

/** Order, width, visibility, sorting and filters of a grid. It lives outside of the grid, so toolbars can use it. */
export function useGrid({ columns, rows, search = "", sort, onSort }: GridOptions) {
  // Names can appear twice in a result, so columns are known by name and position.
  const ids = useMemo(() => columns.map((c, i) => `${c.name}\u0000${columns.slice(0, i).filter((x) => x.name === c.name).length}`), [columns]);
  const shape = ids.join("\u0001");
  const [columnSizing, setSizing] = useState<ColumnSizingState>({});
  const [columnOrder, setOrder] = useState<string[]>([]);
  const [columnVisibility, setVisibility] = useState<Record<string, boolean>>({});
  const [localSort, setLocalSort] = useState<SortingState>([]);
  const [columnFilters, setFilters] = useState<ColumnFiltersState>([]);
  const [forShape, setForShape] = useState(shape);
  if (forShape !== shape) {
    // Another result: what was arranged for the old columns means nothing now.
    setForShape(shape);
    setSizing({});
    setOrder([]);
    setVisibility({});
    setLocalSort([]);
    setFilters([]);
  }
  const first = rows.length > 0;
  const defs = useMemo<Def[]>(
    () =>
      columns.map((c, i) => ({
        id: ids[i]!,
        accessorFn: (r: Row) => r[i] ?? undefined,
        size: usualWidth(c, i, rows),
        minSize: 40,
        maxSize: 2000,
        sortUndefined: "last",
        sortFn: (a, b) => compareCells(a.original[i] ?? null, b.original[i] ?? null, c.category),
        filterFn: (r, _id, v: string) => includes(r.original[i], v.toLowerCase()),
      })),
    // Widths come from the first rows only, so they do not jump while pages change.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [columns, ids, first],
  );
  const server = sort !== undefined;
  const table = useTable({
    features,
    data: rows,
    columns: defs,
    state: { columnSizing, columnOrder, columnVisibility, columnFilters, globalFilter: search, sorting: server ? [] : localSort },
    onColumnSizingChange: setSizing,
    onColumnOrderChange: setOrder,
    onColumnVisibilityChange: setVisibility,
    onColumnFiltersChange: setFilters,
    onSortingChange: setLocalSort,
    manualSorting: server,
    columnResizeMode: "onChange",
    globalFilterFn: (r, _id, v: string) => r.original.some((c) => includes(c, v.toLowerCase())),
    // The search looks at whole rows, so asking one column is enough.
    getColumnCanGlobalFilter: (c) => c.id === ids[0],
  });
  const shownSort: Sort[] = server ? sort : localSort.map((s) => ({ column: s.id, desc: s.desc }));
  const sortKey = (i: number) => (server ? columns[i]!.name : ids[i]!);
  const setSort = (i: number, desc: boolean | null, add = false) => {
    const rest = add ? shownSort.filter((s) => s.column !== sortKey(i)) : [];
    const next = desc === null ? rest : [...rest, { column: sortKey(i), desc }];
    if (server) onSort?.(next);
    else setLocalSort(next.map((s) => ({ id: s.column, desc: s.desc })));
  };
  const cols = table.getVisibleLeafColumns().map((c) => ({ id: c.id, index: ids.indexOf(c.id), size: c.getSize(), start: c.getStart() }));
  return {
    table, columns, rows, ids, cols, shownSort, setSort, sortKey, columnFilters, columnVisibility,
    visibleRows: table.getRowModel().rows,
    setFilter: (id: string, v: string) => setFilters((f) => [...f.filter((x) => x.id !== id), ...(v ? [{ id, value: v }] : [])]),
    clearFilters: () => setFilters([]),
    setVisible: (id: string, on: boolean) => setVisibility((v) => ({ ...v, [id]: on })),
    showAll: () => setVisibility({}),
    /** Puts a column in front of another one. */
    move: (id: string, before: string | null) => {
      const order = table.getAllLeafColumns().map((c) => c.id).filter((x) => x !== id);
      const at = before === null ? -1 : order.indexOf(before);
      order.splice(at < 0 ? order.length : at, 0, id);
      setOrder(order);
    },
  };
}
export type GridView = ReturnType<typeof useGrid>;

export function ColumnsMenu({ grid }: { grid: GridView }) {
  const hidden = grid.ids.filter((id) => grid.columnVisibility[id] === false).length;
  return (
    <Menu
      trigger={
        <Button variant="ghost" size="sm" aria-label="Choose columns">
          <Columns3 />
          Columns{hidden > 0 && ` (${hidden} hidden)`}
        </Button>
      }
      items={[
        { label: "Show all", disabled: hidden === 0, onSelect: grid.showAll },
        ...grid.columns.map((c, i) => ({ label: c.name || "(no name)", separated: i === 0, checked: grid.columnVisibility[grid.ids[i]!] !== false, onSelect: () => grid.setVisible(grid.ids[i]!, grid.columnVisibility[grid.ids[i]!] === false) })),
      ]}
    />
  );
}

interface Point {
  r: number;
  c: number;
}
export interface GridSelection {
  /** Positions in `rows`, in the order they are shown */
  rows: number[];
  /** Positions in `columns` */
  cols: number[];
  /** The cell with the cursor */
  row: number | null;
  col: number | null;
}
export const NOTHING: GridSelection = { rows: [], cols: [], row: null, col: null };

export interface ColumnMark {
  pk?: boolean;
  fk?: boolean;
  note?: string;
}
interface Props {
  grid: GridView;
  label: string;
  marks?: (col: number) => ColumnMark;
  /** For INSERT statements on the clipboard */
  target?: { engine: Engine; schema: string; table: string };
  firstNumber?: number;
  onSelect?: (s: GridSelection) => void;
  onOpen?: (row: number, col: number) => void;
  /** Without it, or when it returns false, the cell cannot be edited. */
  canEdit?: (row: number, col: number) => boolean;
  onEdit?: (row: number, col: number, v: Edit) => void;
  onPaste?: (row: number, col: number[], text: string) => void;
  rowState?: (row: number) => "new" | "deleted" | undefined;
  isChanged?: (row: number, col: number) => boolean;
  /** Text shown instead of the value, for example DEFAULT */
  placeholder?: (row: number, col: number) => string | undefined;
  choices?: (col: number) => string[] | undefined;
  menu?: (s: GridSelection) => MenuItem[];
  headMenu?: (col: number) => MenuItem[];
  /** Beside a value, for example a link to the related record */
  link?: (row: number, col: number) => { label: string; go: () => void } | undefined;
  empty?: ReactNode;
  /** How many rows at the top were added here. The selection moves to them, not to what slid into its place. */
  added?: number;
}

export function DataGrid({ added = 0, grid, label, marks, target, firstNumber = 1, onSelect, onOpen, canEdit, onEdit, onPaste, rowState, isChanged, placeholder, choices, menu, headMenu, link, empty }: Props) {
  const { cols, visibleRows, columns, shownSort } = grid;
  const dates = useApp((s) => s.settings?.dateFormat ?? "iso");
  const box = useRef<HTMLDivElement>(null);
  const [anchor, setAnchor] = useState<Point | null>(null);
  const [focus, setFocus] = useState<Point | null>(null);
  /** Rows chosen by their number */
  const [picked, setPicked] = useState<Set<number>>(new Set());
  const [editing, setEditing] = useState<{ at: Point; text: string } | null>(null);
  const [drag, setDrag] = useState<string | null>(null);
  const gutter = Math.max(36, String(firstNumber + visibleRows.length).length * 8 + 16);

  const rowsV = useVirtualizer({ count: visibleRows.length, getScrollElement: () => box.current, estimateSize: () => ROW, overscan: 12, paddingStart: HEAD, scrollPaddingStart: HEAD });
  const colsV = useVirtualizer({
    horizontal: true, count: cols.length, getScrollElement: () => box.current, estimateSize: (i) => cols[i]?.size ?? 100, overscan: 3, paddingStart: gutter, scrollPaddingStart: gutter,
    getItemKey: (i) => cols[i]?.id ?? i,
  });
  const widths = cols.map((c) => c.size).join();
  useEffect(() => colsV.measure(), [colsV, widths]);

  const rowCount = visibleRows.length;
  const selection = useMemo<GridSelection>(() => {
    const at = (r: number) => visibleRows[r]?.index;
    const row = focus ? (at(focus.r) ?? null) : null;
    const col = focus ? (cols[focus.c]?.index ?? null) : null;
    if (picked.size) return { rows: visibleRows.filter((r) => picked.has(r.index)).map((r) => r.index), cols: cols.map((c) => c.index), row, col };
    if (!focus || !anchor || row === null) return NOTHING;
    const [r1, r2] = [Math.min(anchor.r, focus.r), Math.max(anchor.r, focus.r)];
    const [c1, c2] = [Math.min(anchor.c, focus.c), Math.max(anchor.c, focus.c)];
    return { rows: visibleRows.slice(r1, r2 + 1).map((r) => r.index), cols: cols.slice(c1, c2 + 1).map((c) => c.index), row, col };
    // `cols` is made anew on every render. Its order is what matters.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [anchor, focus, picked, visibleRows, cols.map((c) => c.id).join("\u0001")]);
  const report = useRef(onSelect);
  useEffect(() => {
    report.current = onSelect;
  });
  useEffect(() => report.current?.(selection), [selection]);
  // Another page has other rows in the same places.
  const rowsNow = grid.rows;
  const [seen, setSeen] = useState(rowsNow);
  if (seen !== rowsNow) {
    setSeen(rowsNow);
    if (seen.length !== rowsNow.length) {
      setPicked(new Set());
      setEditing(null);
      if (focus && focus.r >= rowsNow.length) {
        setFocus(null);
        setAnchor(null);
      }
    }
  }

  const [seenAdded, setSeenAdded] = useState(added);
  if (seenAdded !== added) {
    setSeenAdded(added);
    const to = added > seenAdded ? { r: 0, c: focus?.c ?? 0 } : null;
    setFocus(to);
    setAnchor(to);
  }

  const goTo = useCallback(
    (p: Point, extend = false) => {
      const q = { r: Math.max(0, Math.min(rowCount - 1, p.r)), c: Math.max(0, Math.min(cols.length - 1, p.c)) };
      if (rowCount === 0 || cols.length === 0) return;
      setPicked(new Set());
      setFocus(q);
      if (!extend) setAnchor(q);
      rowsV.scrollToIndex(q.r);
      colsV.scrollToIndex(q.c);
    },
    [rowCount, cols.length, rowsV, colsV],
  );
  const real = (p: Point): [number, number] | null => {
    const [r, c] = [visibleRows[p.r]?.index, cols[p.c]?.index];
    return r === undefined || c === undefined ? null : [r, c];
  };
  const editable = (p: Point) => {
    const at = real(p);
    return at !== null && onEdit !== undefined && (canEdit?.(...at) ?? true);
  };
  const beginEdit = (p: Point, typed?: string) => {
    const at = real(p);
    if (!at || !editable(p)) return false;
    const v = grid.rows[at[0]]?.[at[1]] ?? null;
    // Shortened, binary and long values are edited in the value panel.
    if (typed === undefined && v !== null && (typeof v !== "string" || v.includes("\n") || v.length > 500)) return false;
    setEditing({ at: p, text: typed ?? (typeof v === "string" ? v : "") });
    return true;
  };
  const finishEdit = (text: string | null, move?: Point) => {
    const e = editing;
    setEditing(null);
    box.current?.focus();
    if (!e) return;
    const at = real(e.at);
    if (at && text !== null) {
      const old = grid.rows[at[0]]?.[at[1]] ?? null;
      // Leaving an empty field that was NULL does not turn it into an empty text.
      if (!(old === null && text === "") && old !== text) onEdit?.(at[0], at[1], { t: "text", v: text });
    }
    if (move) goTo({ r: e.at.r + move.r, c: e.at.c + move.c });
  };

  const take = (s = selection) => ({ rows: s.rows.map((r) => s.cols.map((c) => grid.rows[r]?.[c] ?? null)), columns: s.cols.map((c) => columns[c]!) });
  const copyAs = (format: CopyFormat) => {
    const t = take();
    if (t.rows.length) void copy(copyText(t.rows, t.columns, format, target), t.rows.length > 1 || t.columns.length > 1 ? `Copied ${t.rows.length} × ${t.columns.length} values` : "Copied");
  };

  const onKeyDown = (e: KeyboardEvent) => {
    if (editing || e.target !== box.current) return;
    const mod = isMac ? e.metaKey : e.ctrlKey;
    const f = focus ?? { r: 0, c: 0 };
    const page = Math.max(1, Math.floor(((box.current?.clientHeight ?? 400) - HEAD) / ROW) - 1);
    const moves: Record<string, Point> = {
      ArrowDown: { r: mod ? rowCount - 1 : f.r + 1, c: f.c },
      ArrowUp: { r: mod ? 0 : f.r - 1, c: f.c },
      ArrowRight: { r: f.r, c: mod ? cols.length - 1 : f.c + 1 },
      ArrowLeft: { r: f.r, c: mod ? 0 : f.c - 1 },
      PageDown: { r: f.r + page, c: f.c },
      PageUp: { r: f.r - page, c: f.c },
      Home: { r: mod ? 0 : f.r, c: 0 },
      End: { r: mod ? rowCount - 1 : f.r, c: cols.length - 1 },
    };
    const m = moves[e.key];
    if (m) goTo(focus ? m : f, e.shiftKey);
    else if (mod && e.key.toLowerCase() === "c") copyAs(e.shiftKey ? "tsvHeader" : "tsv");
    else if (mod && e.key.toLowerCase() === "a") {
      setAnchor({ r: 0, c: 0 });
      setFocus({ r: rowCount - 1, c: cols.length - 1 });
      setPicked(new Set());
    } else if (e.key === "Escape") {
      setPicked(new Set());
      setAnchor(focus);
    } else if ((e.key === "Enter" || e.key === "F2") && focus) {
      if (!beginEdit(focus)) {
        const at = real(focus);
        if (at) onOpen?.(...at);
      }
    } else if (e.key.length === 1 && !mod && !e.altKey && e.key !== " " && focus && editable(focus)) beginEdit(focus, e.key);
    else return;
    e.preventDefault();
  };

  const pickRow = (e: MouseEvent, r: number) => {
    const index = visibleRows[r]!.index;
    const next = new Set(e.metaKey || e.ctrlKey ? picked : []);
    if (e.shiftKey && focus) for (let i = Math.min(focus.r, r); i <= Math.max(focus.r, r); i++) next.add(visibleRows[i]!.index);
    else if (next.has(index)) next.delete(index);
    else next.add(index);
    setPicked(next);
    if (!e.shiftKey) {
      setFocus({ r, c: focus?.c ?? 0 });
      setAnchor({ r, c: focus?.c ?? 0 });
    }
    box.current?.focus();
  };
  const isPicked = (r: number, c: number) => {
    if (picked.size) return picked.has(visibleRows[r]!.index);
    return Boolean(anchor && focus && r >= Math.min(anchor.r, focus.r) && r <= Math.max(anchor.r, focus.r) && c >= Math.min(anchor.c, focus.c) && c <= Math.max(anchor.c, focus.c));
  };

  /** A drag selects cells until the button is released. */
  const dragging = useRef(false);
  useEffect(() => {
    const up = () => void (dragging.current = false);
    window.addEventListener("mouseup", up);
    return () => window.removeEventListener("mouseup", up);
  }, []);

  const [menuHead, setMenuHead] = useState<number | null>(null);
  const items = (): MenuItem[] => {
    if (menuHead !== null) {
      const col = cols[menuHead];
      if (!col) return [];
      const c = columns[col.index]!;
      const filter = grid.columnFilters.find((f) => f.id === col.id);
      return [
        { label: "Sort ascending", icon: <ArrowUp />, onSelect: () => grid.setSort(col.index, false) },
        { label: "Sort descending", icon: <ArrowDown />, onSelect: () => grid.setSort(col.index, true) },
        { label: "Remove sorting", disabled: shownSort.length === 0, onSelect: () => grid.setSort(col.index, null) },
        ...(headMenu?.(col.index) ?? [
          {
            label: filter ? "Change filter" : "Filter loaded rows",
            icon: <FilterIcon />,
            separated: true,
            onSelect: () => void prompt({ title: `Filter by ${c.name}`, label: "Contains", value: String(filter?.value ?? ""), action: "Filter" }).then((v) => v && grid.setFilter(col.id, v)),
          },
          { label: "Remove filter", disabled: !filter, onSelect: () => grid.setFilter(col.id, "") },
        ]),
        { label: "Move to the start", separated: true, onSelect: () => grid.move(col.id, cols[0]?.id ?? null) },
        { label: "Hide column", disabled: cols.length === 1, onSelect: () => grid.setVisible(col.id, false) },
        { label: "Copy name", separated: true, onSelect: () => void copy(c.name) },
      ];
    }
    return [
      ...(menu?.(selection) ?? []),
      { label: "Copy", separated: true, keys: isMac ? "⌘C" : "Ctrl+C", onSelect: () => copyAs("tsv") },
      {
        label: "Copy as",
        items: (
          [
            ["tsvHeader", "Text with column names"], ["csv", "CSV"], ["json", "JSON"], ["insert", "INSERT statements"], ["in", "Value list for IN (…)"], ["markdown", "Markdown table"],
          ] as [CopyFormat, string][]
        ).map(([f, l]) => ({ label: l, onSelect: () => copyAs(f) })),
      },
    ];
  };

  const width = colsV.getTotalSize();
  const vCols = colsV.getVirtualItems();
  return (
    <ContextMenu items={items}>
      <div
        ref={box}
        role="grid"
        aria-label={label}
        aria-rowcount={rowCount}
        aria-colcount={cols.length}
        aria-multiselectable
        aria-activedescendant={focus ? `${label}-${focus.r}-${focus.c}` : undefined}
        tabIndex={0}
        onKeyDown={onKeyDown}
        onContextMenuCapture={(e) => {
          const el = (e.target as HTMLElement).closest<HTMLElement>("[data-head],[data-cell]");
          setMenuHead(el?.dataset.head ? Number(el.dataset.head) : null);
          const at = el?.dataset.cell?.split(",").map(Number);
          if (at && !isPicked(at[0]!, at[1]!)) goTo({ r: at[0]!, c: at[1]! });
        }}
        onPaste={(e) => {
          const at = focus && real(focus);
          if (editing || !at || !onPaste) return;
          e.preventDefault();
          onPaste(at[0], cols.slice(focus.c).map((c) => c.index), e.clipboardData.getData("text/plain"));
        }}
        className="relative h-full overflow-auto bg-background font-mono text-xs outline-none focus-visible:ring-1 focus-visible:ring-accent/60 focus-visible:ring-inset"
      >
        <div style={{ height: rowsV.getTotalSize(), width }} className="relative">
          <div role="row" className="sticky top-0 z-20 bg-raised" style={{ height: HEAD, width }}>
            <div className="sticky left-0 z-10 h-full border-r border-b bg-raised" style={{ width: gutter }} />
            {vCols.map((v) => {
              const col = cols[v.index]!;
              const c = columns[col.index]!;
              const at = shownSort.findIndex((s) => s.column === grid.sortKey(col.index));
              const dir = at < 0 ? undefined : shownSort[at]!.desc ? "descending" : "ascending";
              const m = marks?.(col.index);
              const filtered = grid.columnFilters.some((f) => f.id === col.id);
              return (
                <div
                  key={col.id}
                  role="columnheader"
                  aria-sort={dir ?? "none"}
                  data-head={v.index}
                  draggable
                  title={[c.name, c.typeName, m?.note].filter(Boolean).join("\n")}
                  onDragStart={(e) => {
                    setDrag(col.id);
                    e.dataTransfer.effectAllowed = "move";
                    e.dataTransfer.setData("text/plain", c.name);
                  }}
                  onDragOver={(e) => drag && e.preventDefault()}
                  onDrop={() => {
                    if (drag && drag !== col.id) grid.move(drag, col.id);
                    setDrag(null);
                  }}
                  onDragEnd={() => setDrag(null)}
                  onClick={(e) => grid.setSort(col.index, dir === undefined ? false : dir === "ascending" ? true : null, e.shiftKey)}
                  className={cn("absolute top-0 flex h-full flex-col justify-center border-r border-b px-2 hover:bg-border/50", drag === col.id && "opacity-50")}
                  style={{ left: v.start, width: v.size }}
                >
                  <span className="flex items-center gap-1 font-sans font-medium">
                    {m?.pk && <KeyRound className="size-3 shrink-0 text-warn" aria-label="Primary key" />}
                    {m?.fk && <Link2 className="size-3 shrink-0 text-(--series-1)" aria-label="Foreign key" />}
                    <span className="truncate">{c.name || "(no name)"}</span>
                    {filtered && <FilterIcon className="size-3 shrink-0 text-accent" aria-label="Filtered" />}
                    {dir && (dir === "descending" ? <ArrowDown className="ml-auto size-3 shrink-0 text-accent" aria-hidden /> : <ArrowUp className="ml-auto size-3 shrink-0 text-accent" aria-hidden />)}
                    {dir && shownSort.length > 1 && <span className="text-[10px] text-faint">{at + 1}</span>}
                  </span>
                  {c.typeName && <span className="truncate text-[10px] leading-3 text-faint">{c.typeName}</span>}
                  <span
                    aria-hidden
                    draggable
                    onDragStart={(e) => {
                      e.preventDefault();
                      e.stopPropagation();
                    }}
                    onClick={(e) => e.stopPropagation()}
                    onMouseDown={(e) => {
                      e.stopPropagation();
                      grid.table.getFlatHeaders().find((h) => h.column.id === col.id)?.getResizeHandler()(e);
                    }}
                    onDoubleClick={() => grid.table.getColumn(col.id)?.resetSize()}
                    className="absolute top-0 -right-1 z-1 h-full w-2 cursor-col-resize hover:bg-accent/60"
                  />
                </div>
              );
            })}
          </div>
          {rowsV.getVirtualItems().map((vr) => {
            const row = visibleRows[vr.index]!;
            const state = rowState?.(row.index);
            return (
              <div key={row.id} role="row" aria-rowindex={vr.index + 1} className={cn("absolute left-0", state === "deleted" && "line-through opacity-50")} style={{ top: vr.start, height: ROW, width }}>
                <div
                  onMouseDown={(e) => pickRow(e, vr.index)}
                  className={cn(
                    "sticky left-0 z-10 flex h-full items-center justify-end border-r border-b bg-surface px-1.5 text-[11px] text-faint tabular-nums",
                    picked.has(row.index) && "bg-accent-solid text-white",
                    state === "new" && !picked.has(row.index) && "text-ok",
                    state === "deleted" && !picked.has(row.index) && "text-bad",
                  )}
                  style={{ width: gutter }}
                >
                  {state === "new" ? "+" : state === "deleted" ? "−" : firstNumber + row.index}
                </div>
                {vCols.map((v) => {
                  const col = cols[v.index]!;
                  const c = columns[col.index]!;
                  const value = row.original[col.index] ?? null;
                  const here = focus?.r === vr.index && focus.c === v.index;
                  const p = { r: vr.index, c: v.index };
                  const special = placeholder?.(row.index, col.index);
                  const go = here || value !== null ? link?.(row.index, col.index) : undefined;
                  const inEdit = editing?.at.r === p.r && editing.at.c === p.c;
                  return (
                    <div
                      key={col.id}
                      id={`${label}-${vr.index}-${v.index}`}
                      role="gridcell"
                      aria-selected={isPicked(vr.index, v.index)}
                      aria-colindex={v.index + 1}
                      data-cell={`${vr.index},${v.index}`}
                      onMouseDown={(e) => {
                        if (e.button !== 0 || inEdit) return;
                        dragging.current = true;
                        box.current?.focus();
                        goTo(p, e.shiftKey);
                      }}
                      onMouseEnter={() => dragging.current && goTo(p, true)}
                      onDoubleClick={() => {
                        if (!beginEdit(p)) onOpen?.(row.index, col.index);
                      }}
                      className={cn(
                        "group absolute top-0 flex h-full items-center border-r border-b px-2 leading-none",
                        c.category === "number" && "justify-end",
                        isPicked(vr.index, v.index) && "bg-accent/12",
                        isChanged?.(row.index, col.index) && "bg-warn/18",
                        state === "new" && "bg-ok/8",
                        here && "outline-1 -outline-offset-1 outline-accent",
                      )}
                      style={{ left: v.start, width: v.size }}
                    >
                      {inEdit ? (
                        <CellEditor text={editing.text} choices={choices?.(col.index)} numeric={c.category === "number"} label={c.name} onDone={finishEdit} />
                      ) : special ? (
                        <span className="text-(--series-1) italic">{special}</span>
                      ) : value === null ? (
                        <span className="text-faint italic">NULL</span>
                      ) : value === "" ? (
                        <span className="text-faint italic">empty</span>
                      ) : (
                        <span className={cn("truncate", isBinary(value) && "text-muted")}>
                          {display(value, c.category, dates)}
                          {isBinary(value) && <span className="text-faint"> {bytes(value.n)}</span>}
                        </span>
                      )}
                      {go && !inEdit && (
                        <button
                          type="button"
                          tabIndex={-1}
                          aria-label={go.label}
                          title={go.label}
                          onMouseDown={(e) => e.stopPropagation()}
                          onDoubleClick={(e) => e.stopPropagation()}
                          onClick={go.go}
                          className={cn("ml-auto shrink-0 rounded bg-raised p-0.5 text-(--series-1) group-hover:block", !here && "hidden")}
                        >
                          <Link2 className="size-3" />
                        </button>
                      )}
                    </div>
                  );
                })}
              </div>
            );
          })}
        </div>
        {rowCount === 0 && <div className="sticky left-0 flex w-full justify-center p-6 font-sans text-muted">{empty ?? (grid.rows.length ? "No loaded row matches the filter" : "No rows")}</div>}
      </div>
    </ContextMenu>
  );
}

function CellEditor({ text, choices, numeric, label, onDone }: { text: string; choices?: string[]; numeric: boolean; label: string; onDone: (text: string | null, move?: Point) => void }) {
  const [v, setV] = useState(text);
  const done = useRef(false);
  const finish = (t: string | null, move?: Point) => {
    if (done.current) return;
    done.current = true;
    onDone(t, move);
  };
  const keys = (e: KeyboardEvent) => {
    e.stopPropagation();
    if (e.key === "Enter") finish(v, { r: 1, c: 0 });
    else if (e.key === "Tab") finish(v, { r: 0, c: e.shiftKey ? -1 : 1 });
    else if (e.key === "Escape") finish(null);
    else return;
    e.preventDefault();
  };
  const cls = cn("absolute inset-0 z-1 bg-surface px-2 font-mono text-xs outline-2 -outline-offset-1 outline-accent", numeric && "text-right");
  return choices ? (
    <select autoFocus aria-label={`Edit ${label}`} value={v} onChange={(e) => setV(e.target.value)} onKeyDown={keys} onBlur={() => finish(v)} className={cls}>
      {!choices.includes(v) && <option value={v}>{v}</option>}
      {choices.map((c) => (
        <option key={c}>{c}</option>
      ))}
    </select>
  ) : (
    <input autoFocus aria-label={`Edit ${label}`} spellCheck={false} autoComplete="off" autoCorrect="off" autoCapitalize="off" value={v} onChange={(e) => setV(e.target.value)} onKeyDown={keys} onBlur={() => finish(v)} className={cls} />
  );
}


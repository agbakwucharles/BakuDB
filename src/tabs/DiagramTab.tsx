import { ConnectionMode, Handle, Position, ReactFlow, ReactFlowProvider, useNodesState, useReactFlow, Background, Controls, MiniMap, type Connection, type Edge, type Node, type NodeProps } from "@xyflow/react";
import "@xyflow/react/dist/style.css";
import { Image, KeyRound, LayoutGrid, Link2, PanelLeft, RefreshCw, Table2 } from "lucide-react";
import { createContext, memo, useCallback, useContext, useEffect, useMemo, useRef, useState } from "react";
import { Bar, Empty, Result, SearchInput } from "@/components/common";
import { Badge, Button, Checkbox, ContextMenu, IconButton, Menu, Select, type MenuItem } from "@/components/ui";
import { pickFile } from "@/dialogs/ProfileDialog";
import { previewChanges } from "@/dialogs/SqlPreview";
import { call, toAppError } from "@/lib/api";
import { useCommand } from "@/lib/commands";
import { arrange, emptyDoc, startHidden, guesses, KIND_LABELS, LINK_STYLE, links, nodeHeight, place, ROW, shownColumns, sides, tableId, toPng, toSvg, WIDTH, type Doc, type Kind, type Link, type Mode } from "@/lib/diagram";
import { baseName, plural } from "@/lib/format";
import * as meta from "@/lib/meta";
import { openObject } from "@/lib/objectMenu";
import type { TableDetail } from "@/lib/types";
import { useAsync } from "@/lib/useAsync";
import { cn } from "@/lib/utils";
import { attempt, fail, sqlInfo, toast, touchLists, useApp, type Tab } from "@/store";

type TableNode = Node<{ table: TableDetail; rows: TableDetail["columns"]; schema: boolean }, "table">;
type LinkEdge = Edge<{ link: Link }>;
/** Tables and columns that stand out. `null` means that nothing is singled out. */
const Focus = createContext<{ tables: Set<string> | null; columns: Set<string>; match: Set<string> }>({ tables: null, columns: new Set(), match: new Set() });

const dot = "!size-2 !rounded-full !border-0 !bg-transparent group-hover:!bg-(--series-2)";
const TableBox = memo(function TableBox({ data, id, selected }: NodeProps<TableNode>) {
  const { table: t, rows } = data;
  const focus = useContext(Focus);
  const dim = focus.tables !== null && !focus.tables.has(id);
  return (
    <div
      className={cn("h-full rounded border bg-surface text-xs shadow-sm transition-opacity", selected ? "border-accent" : "border-strong", focus.match.has(id) && "ring-2 ring-(--accent)/60", t.kind !== "table" && "border-dashed", dim && "opacity-30")}
      style={{ width: WIDTH }}
    >
      <div className="relative flex h-[30px] items-center gap-1.5 px-2.5 text-[12.5px] font-semibold">
        <Handle type="source" id="l:" position={Position.Left} isConnectable={false} />
        <Handle type="source" id="r:" position={Position.Right} isConnectable={false} />
        <span className="truncate" title={t.comment ?? tableId(t)}>
          {data.schema && <span className="font-normal text-muted">{t.schema}.</span>}
          {t.name}
        </span>
        {t.kind !== "table" && <Badge className="ml-auto">view</Badge>}
      </div>
      {rows.length > 0 && (
        <div className="border-t pb-1">
          {rows.map((c) => {
            const pk = t.primaryKey?.columns.includes(c.name);
            const fk = t.foreignKeys.some((f) => f.columns.includes(c.name));
            return (
              <div key={c.name} className={cn("group relative flex items-center gap-1.5 px-2.5", focus.columns.has(`${id}\u0000${c.name}`) && "bg-accent/12")} style={{ height: ROW }} title={`${c.name} ${c.typeName}${c.nullable ? "" : ", required"}${c.comment ? `\n${c.comment}` : ""}`}>
                <Handle type="source" id={`l:${c.name}`} position={Position.Left} className={dot} />
                <Handle type="source" id={`r:${c.name}`} position={Position.Right} className={dot} />
                <span className="w-3.5 shrink-0">{pk ? <KeyRound className="size-3 text-warn" aria-label="Primary key" /> : fk ? <Link2 className="size-3 text-(--series-1)" aria-label="Foreign key" /> : null}</span>
                <span className={cn("truncate", pk && "font-medium")}>{c.name}</span>
                <span className="ml-auto max-w-24 shrink-0 truncate pl-1 text-[10.5px] text-muted">
                  {c.typeName}
                  {c.nullable && "?"}
                </span>
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
});
const nodeTypes = { table: TableBox };

/** The ends of a line: a crow's foot for many rows, a bar for one */
const Markers = () => (
  <svg className="absolute size-0" aria-hidden>
    <defs>
      {(Object.keys(LINK_STYLE) as Kind[]).flatMap((k) => [
        <marker key={`${k}m`} id={`er-${k}-many`} viewBox="0 0 12 12" refX="0" refY="6" markerWidth="12" markerHeight="12" markerUnits="userSpaceOnUse" orient="auto-start-reverse">
          <path d="M0 1 L9 6 L0 11" fill="none" stroke={`var(${LINK_STYLE[k].color})`} strokeWidth="1.5" transform="rotate(0 6 6)" />
        </marker>,
        <marker key={`${k}o`} id={`er-${k}-one`} viewBox="0 0 12 12" refX="0" refY="6" markerWidth="12" markerHeight="12" markerUnits="userSpaceOnUse" orient="auto-start-reverse">
          <path d="M6 1 V11" fill="none" stroke={`var(${LINK_STYLE[k].color})`} strokeWidth="1.5" />
        </marker>,
      ])}
    </defs>
  </svg>
);
const Sample = ({ kind }: { kind: Kind }) => (
  <span className="flex items-center gap-1.5">
    <svg width="26" height="6" aria-hidden>
      <path d="M0 3 H26" stroke={`var(${LINK_STYLE[kind].color})`} strokeWidth={LINK_STYLE[kind].width + 0.25} strokeDasharray={LINK_STYLE[kind].dash} />
    </svg>
    {KIND_LABELS[kind]}
  </span>
);

function Canvas({ tab, focused, tables, first }: { tab: Tab; focused: boolean; tables: TableDetail[]; first: Doc | null }) {
  const id = tab.profileId!;
  const { database, schema } = tab;
  const flow = useReactFlow();
  const session = useApp((s) => s.sessions[id]);
  const cap = sqlInfo(session)?.capabilities;
  const [doc, setDoc] = useState<Doc>(() => ({ ...emptyDoc, ...(first ?? { hidden: startHidden(tables) }) }));
  const [side, setSide] = useState(false);
  const [guess, setGuess] = useState(false);
  const [search, setSearch] = useState("");
  const [filter, setFilter] = useState("");
  const [picked, setPicked] = useState<{ node?: string; edge?: string }>({});
  const at = useRef(0);

  const extraNames = doc.schemas.filter((s) => s !== schema);
  const version = useApp((s) => s.version[id] ?? 0);
  const more = useAsync(extraNames.length ? `${id}/${database}/${extraNames.join("\u0000")}/${version}` : null, async () => (await Promise.all(extraNames.map((s) => meta.tables(id, database, s)))).flat());
  const all = useMemo(() => [...tables, ...(extraNames.length ? (more.data ?? []) : [])], [tables, more.data, extraNames.length]);
  const names = useAsync(cap?.schemas ? `${id}/${database}` : null, () => meta.schemas(id, database));

  // Changes made by the user are kept, but only for connections that are saved.
  const timer = useRef(0);
  const change = useCallback(
    (f: (d: Doc) => Doc) =>
      setDoc((old) => {
        const next = f(old);
        window.clearTimeout(timer.current);
        if (!id.startsWith("quick-")) timer.current = window.setTimeout(() => void call("diagram_set", { id, database, schema, data: next }).then(touchLists, fail), 500);
        return next;
      }),
    [id, database, schema],
  );

  const visible = useMemo(() => all.filter((t) => !doc.hidden.includes(tableId(t))), [all, doc.hidden]);
  const known = useMemo(() => links(all, doc.relations), [all, doc.relations]);
  const maybe = useMemo(() => guesses(all, known), [all, known]);
  const shownLinks = useMemo(() => {
    const on = new Set(visible.map(tableId));
    return [...known, ...(guess ? maybe : [])].filter((l) => on.has(l.from) && on.has(l.to));
  }, [known, maybe, guess, visible]);
  const extra = useMemo(() => new Set(shownLinks.flatMap((l) => [...l.fromColumns.map((c) => `${l.from}\u0000${c}`), ...l.toColumns.map((c) => `${l.to}\u0000${c}`)])), [shownLinks]);
  const several = extraNames.length > 0;
  const boxes = useMemo(() => visible.map((t) => ({ t, id: tableId(t), rows: shownColumns(t, doc.columns, extra) })).map((b) => ({ ...b, height: nodeHeight(b.rows.length) })), [visible, doc.columns, extra]);
  const positions = useMemo(() => place(boxes, known, doc.positions), [boxes, known, doc.positions]);

  const built = useMemo<TableNode[]>(() => boxes.map((b) => ({ id: b.id, type: "table", position: positions[b.id]!, width: WIDTH, height: b.height, data: { table: b.t, rows: b.rows, schema: several } })), [boxes, positions, several]);
  const [nodes, setNodes, onNodesChange] = useNodesState<TableNode>(built);
  const [from, setFrom] = useState(built);
  if (from !== built) {
    setFrom(built);
    const selected = new Set(nodes.filter((n) => n.selected).map((n) => n.id));
    setNodes(built.map((n) => ({ ...n, selected: selected.has(n.id) })));
  }

  const edges = useMemo<LinkEdge[]>(() => {
    const at = new Map(nodes.map((n) => [n.id, n]));
    return shownLinks.flatMap((l): LinkEdge[] => {
      const [a, b] = [at.get(l.from), at.get(l.to)];
      if (!a || !b) return [];
      const [sa, sb] = l.from === l.to ? (["r", "r"] as const) : sides(a.position, b.position);
      const has = (n: TableNode, c?: string) => (n.data.rows.some((r) => r.name === c) ? c : "");
      const s = LINK_STYLE[l.kind];
      const hot = picked.edge === l.id || picked.node === l.from || picked.node === l.to;
      const quiet = (picked.edge !== undefined || picked.node !== undefined) && !hot;
      return [
        {
          id: l.id,
          source: l.from,
          target: l.to,
          sourceHandle: `${sa}:${has(a, l.fromColumns[0])}`,
          targetHandle: `${sb}:${has(b, l.toColumns[0])}`,
          data: { link: l },
          selected: picked.edge === l.id,
          markerStart: `er-${l.kind}-${l.single ? "one" : "many"}`,
          markerEnd: `er-${l.kind}-one`,
          interactionWidth: 14,
          style: { stroke: `var(${s.color})`, strokeWidth: hot ? s.width + 1 : s.width, strokeDasharray: s.dash || undefined, opacity: quiet ? 0.2 : 1 },
          ariaLabel: `${KIND_LABELS[l.kind]}: ${l.from} (${l.fromColumns.join(", ")}) refers to ${l.to} (${l.toColumns.join(", ")})`,
        },
      ];
    });
  }, [nodes, shownLinks, picked]);

  const chosen = shownLinks.find((l) => l.id === picked.edge);
  const q = search.trim().toLowerCase();
  const matches = useMemo(() => (q ? visible.filter((t) => t.name.toLowerCase().includes(q) || t.columns.some((c) => c.name.toLowerCase().includes(q))).map(tableId) : []), [q, visible]);
  const focus = useMemo(() => {
    const near = picked.node ? new Set([picked.node, ...shownLinks.filter((l) => l.from === picked.node || l.to === picked.node).flatMap((l) => [l.from, l.to])]) : chosen ? new Set([chosen.from, chosen.to]) : null;
    const columns = new Set((chosen ? [chosen] : picked.node ? shownLinks.filter((l) => l.from === picked.node || l.to === picked.node) : []).flatMap((l) => [...l.fromColumns.map((c) => `${l.from}\u0000${c}`), ...l.toColumns.map((c) => `${l.to}\u0000${c}`)]));
    return { tables: near, columns, match: new Set(matches) };
  }, [picked, chosen, shownLinks, matches]);

  const show = useCallback((ids: string[]) => void flow.fitView({ nodes: ids.map((x) => ({ id: x })), duration: 250, maxZoom: 1.1, padding: 0.4 }), [flow]);
  const wanted = tab.view;
  useEffect(() => {
    if (!wanted) return;
    const target = `${schema}.${wanted}`;
    const t = window.setTimeout(() => {
      setPicked({ node: target });
      show([target]);
    }, 120);
    return () => window.clearTimeout(t);
  }, [wanted, schema, show]);

  const tidy = () => {
    change((d) => ({ ...d, positions: arrange(boxes, known) }));
    window.setTimeout(() => void flow.fitView({ duration: 250 }), 60);
  };
  const connect = (c: Connection) => {
    const [a, b] = [c.sourceHandle?.slice(2), c.targetHandle?.slice(2)];
    if (!a || !b || (c.source === c.target && a === b)) return;
    if (known.some((l) => l.from === c.source && l.to === c.target && l.fromColumns.join() === a && l.toColumns.join() === b)) return toast("info", "These columns are already related.");
    change((d) => ({ ...d, relations: [...d.relations, { id: crypto.randomUUID(), from: { table: c.source, column: a }, to: { table: c.target, column: b } }] }));
  };
  const removeOwn = (l: Link) => change((d) => ({ ...d, relations: d.relations.filter((r) => `own:${r.id}` !== l.id) }));
  const tableOf = (x: string) => all.find((t) => tableId(t) === x);
  const createFk = async (l: Link) => {
    const [a, b] = [tableOf(l.from), tableOf(l.to)];
    if (!a || !b) return;
    const ok = await previewChanges([{ op: "addForeignKey", schema: a.schema, table: a.name, key: { name: null, columns: l.fromColumns, refSchema: b.schema, refTable: b.name, refColumns: l.toColumns, onUpdate: null, onDelete: null } }], { id, database, title: `Add foreign key to ${a.name}`, done: "Foreign key added" });
    if (ok && l.kind === "own") removeOwn(l);
  };
  const open = (x: string, view: string) => {
    const t = tableOf(x);
    if (t) openObject(id, database, { kind: t.kind === "view" ? "view" : t.kind === "materializedView" ? "materializedView" : "table", schema: t.schema, name: t.name, id: null, detail: null }, view);
  };
  const hide = (list: string[]) => change((d) => ({ ...d, hidden: [...new Set([...d.hidden, ...list])] }));

  const save = async (kind: "png" | "svg") => {
    const drawn = nodes.map((n) => ({ table: n.data.table, rows: n.data.rows, ...n.position }));
    const css = getComputedStyle(document.documentElement);
    const image = toSvg(drawn, shownLinks, `${session?.profile.name ?? ""}${database ? ` / ${database}` : ""}${schema ? ` / ${schema}` : ""}`, (name) => css.getPropertyValue(name).trim(), several);
    const path = await pickFile("Save diagram", "save", `${schema || database || "diagram"}.${kind}`);
    if (!path) return;
    try {
      await call("file_save", { path, content: kind === "png" ? await toPng(image) : image.svg, base64: kind === "png" });
      toast("ok", `Saved ${baseName(path)}`);
    } catch (e) {
      fail(toAppError(e));
    }
  };
  useCommand("refresh", () => meta.forget(id), focused);

  const alter = cap?.alterConstraints && !session?.profile.readOnly;
  const menu = (): MenuItem[] => {
    if (chosen)
      return [
        ...(chosen.kind === "declared" ? [{ label: `Open ${chosen.from.split(".").pop()}`, onSelect: () => open(chosen.from, "relationships") }] : []),
        ...(chosen.kind === "guess" ? [{ label: "Keep as a relation of the diagram", onSelect: () => connect({ source: chosen.from, target: chosen.to, sourceHandle: `r:${chosen.fromColumns[0]}`, targetHandle: `l:${chosen.toColumns[0]}` }) }] : []),
        ...(chosen.kind !== "declared" && alter ? [{ label: "Create a foreign key…", onSelect: () => void createFk(chosen) }] : []),
        ...(chosen.kind === "own" ? [{ label: "Remove relation", danger: true, onSelect: () => removeOwn(chosen) }] : []),
      ];
    const some = nodes.filter((n) => n.selected).map((n) => n.id);
    const x = picked.node;
    if (!x) return [{ label: "Arrange automatically", onSelect: tidy }, { label: "Show everything", onSelect: () => void flow.fitView({ duration: 250 }) }];
    const list = some.includes(x) ? some : [x];
    const near = [...(focus.tables ?? [])];
    return [
      { label: "Open data", onSelect: () => open(x, "data") },
      { label: "Open structure", onSelect: () => open(x, "structure") },
      { label: list.length > 1 ? `Hide ${list.length} tables` : "Hide table", separated: true, onSelect: () => hide(list) },
      { label: "Show only this and related tables", onSelect: () => change((d) => ({ ...d, hidden: all.map(tableId).filter((t) => !near.includes(t)) })) },
    ];
  };

  const schemaNames = (names.data ?? []).filter((s) => !s.system && s.name !== schema);
  return (
    <div className="flex h-full min-h-0 flex-col">
      <Bar>
        <IconButton label="Choose tables" aria-pressed={side} className={cn("size-6", side && "bg-raised text-foreground")} onClick={() => setSide(!side)}>
          <PanelLeft />
        </IconButton>
        <form
          onSubmit={(e) => {
            e.preventDefault();
            const m = matches[at.current++ % Math.max(1, matches.length)];
            if (!m) return;
            setPicked({ node: m });
            show([m]);
          }}
        >
          <SearchInput label="Find table or column" value={search} onChange={(v) => (setSearch(v), (at.current = 0))} className="w-48 [&_input]:h-6" />
        </form>
        {q && <span className="text-xs text-muted">{plural(matches.length, "table")}</span>}
        <Select label="Columns" className="h-6 text-xs" value={doc.columns} onChange={(v) => change((d) => ({ ...d, columns: v as Mode }))} options={[{ value: "all", label: "All columns" }, { value: "keys", label: "Only keys" }, { value: "none", label: "Only names" }]} />
        {schemaNames.length > 0 && (
          <Menu
            align="start"
            items={schemaNames.map((s) => ({ label: s.name, checked: doc.schemas.includes(s.name), onSelect: () => change((d) => ({ ...d, schemas: d.schemas.includes(s.name) ? d.schemas.filter((x) => x !== s.name) : [...d.schemas, s.name] })) }))}
            trigger={
              <Button size="sm">
                Schemas{doc.schemas.length ? ` (${doc.schemas.length + 1})` : ""}
              </Button>
            }
          />
        )}
        <Button size="sm" variant="ghost" aria-pressed={guess} className={cn(guess && "bg-raised text-foreground")} disabled={!maybe.length} title="Shows relations that column names suggest. The database does not know them." onClick={() => setGuess(!guess)}>
          Guesses ({maybe.length})
        </Button>
        <div className="ml-auto flex items-center gap-1">
          <Button size="sm" variant="ghost" onClick={tidy}>
            <LayoutGrid />
            Arrange
          </Button>
          <Menu
            items={[{ label: "PNG image", onSelect: () => void save("png") }, { label: "SVG image", onSelect: () => void save("svg") }]}
            trigger={
              <Button size="sm" variant="ghost" disabled={!nodes.length}>
                <Image />
                Save image
              </Button>
            }
          />
        </div>
      </Bar>
      <div className="flex min-h-0 flex-1">
        {side && (
          <aside className="flex w-56 shrink-0 flex-col gap-1.5 border-r bg-surface p-2">
            <SearchInput label="Search tables" value={filter} onChange={setFilter} />
            <div className="flex gap-1.5">
              <Button size="sm" onClick={() => change((d) => ({ ...d, hidden: [] }))}>
                All
              </Button>
              <Button size="sm" onClick={() => change((d) => ({ ...d, hidden: all.map(tableId) }))}>
                None
              </Button>
              <span className="ml-auto self-center text-xs text-muted tabular-nums">
                {visible.length} of {all.length}
              </span>
            </div>
            <div className="flex min-h-0 flex-1 flex-col gap-1 overflow-y-auto">
              {all
                .filter((t) => tableId(t).toLowerCase().includes(filter.toLowerCase()))
                .map((t) => {
                  const x = tableId(t);
                  return (
                    <Checkbox key={x} checked={!doc.hidden.includes(x)} onCheckedChange={(v) => change((d) => ({ ...d, hidden: v === true ? d.hidden.filter((h) => h !== x) : [...d.hidden, x] }))}>
                      <span className="break-all">{several ? x : t.name}</span>
                    </Checkbox>
                  );
                })}
            </div>
          </aside>
        )}
        <ContextMenu items={menu}>
          <div className="relative min-w-0 flex-1">
            <Focus.Provider value={focus}>
              <Markers />
              <ReactFlow
                nodes={nodes}
                edges={edges}
                nodeTypes={nodeTypes}
                connectionMode={ConnectionMode.Loose}
                fitView
                minZoom={0.05}
                maxZoom={2}
                onlyRenderVisibleElements={nodes.length > 80}
                deleteKeyCode={null}
                multiSelectionKeyCode={["Shift", "Meta", "Control"]}
                onNodesChange={onNodesChange}
                onNodeDragStop={(_, __, moved) => change((d) => ({ ...d, positions: { ...positions, ...Object.fromEntries(moved.map((n) => [n.id, { x: Math.round(n.position.x), y: Math.round(n.position.y) }])) } }))}
                onNodeClick={(_, n) => setPicked({ node: n.id })}
                onNodeContextMenu={(_, n) => setPicked({ node: n.id })}
                onNodeDoubleClick={(_, n) => open(n.id, "structure")}
                onEdgeClick={(_, e) => setPicked({ edge: e.id })}
                onEdgeContextMenu={(_, e) => setPicked({ edge: e.id })}
                onPaneClick={() => setPicked({})}
                onPaneContextMenu={() => setPicked({})}
                onConnect={connect}
              >
                <Background gap={24} color="var(--border)" />
                <Controls showInteractive={false} />
                {nodes.length > 12 && <MiniMap pannable zoomable nodeColor="var(--strong)" maskColor="color-mix(in srgb, var(--background) 70%, transparent)" bgColor="var(--surface)" />}
              </ReactFlow>
            </Focus.Provider>
            {!nodes.length && (
              <div className="pointer-events-none absolute inset-0">
                <Empty icon={Table2} title="All tables are hidden" />
              </div>
            )}
          </div>
        </ContextMenu>
      </div>
      <div className="flex min-h-7 shrink-0 flex-wrap items-center gap-x-4 gap-y-1 border-t bg-surface px-3 py-1 text-xs text-muted">
        {(["declared", ...(doc.relations.length ? ["own"] : []), ...(guess ? ["guess"] : [])] as Kind[]).map((k) => (
          <Sample key={k} kind={k} />
        ))}
        <span className="min-w-0 truncate">
          {chosen ? `${chosen.from} (${chosen.fromColumns.join(", ")}) refers to ${chosen.to} (${chosen.toColumns.join(", ")})${chosen.name ? `, ${chosen.name}` : ""}` : "Drag from the edge of one column to another to draw a relation of your own."}
        </span>
        {chosen && chosen.kind !== "declared" && (
          <span className="flex gap-1.5">
            {menu().map((m) => (
              <button key={m.label} type="button" className="text-(--series-1) hover:underline" onClick={m.onSelect}>
                {m.label}
              </button>
            ))}
          </span>
        )}
        <span className="ml-auto tabular-nums">
          {plural(visible.length, "table")}{visible.length < all.length && ` (${all.length - visible.length} hidden)`}, {plural(shownLinks.length, "relation")}
        </span>
      </div>
    </div>
  );
}

export function DiagramTab({ tab, focused }: { tab: Tab; focused: boolean }) {
  const id = tab.profileId!;
  const { database, schema } = tab;
  const version = useApp((s) => s.version[id] ?? 0);
  const kept = useAsync(`${id}/${database}/${schema}`, () => call<Doc | null>("diagram_get", { id, database, schema }));
  const tables = useAsync(`${id}/${database}/${schema}/${version}`, () => meta.tables(id, database, schema));
  const [last, setLast] = useState<TableDetail[] | null>(null);
  if (tables.data && tables.data !== last) setLast(tables.data);
  const list = tables.data ?? (tables.error ? null : last);
  if (!list) return <Result of={tables}>{() => null}</Result>;
  if (kept.data === undefined) return <Result of={kept}>{() => null}</Result>;
  if (!list.length)
    return (
      <Empty
        icon={Table2}
        title="This schema has no tables"
        action={
          <Button onClick={() => void attempt(Promise.resolve(meta.forget(id))).then(tables.reload)}>
            <RefreshCw />
            Look again
          </Button>
        }
      />
    );
  return (
    <ReactFlowProvider>
      <Canvas tab={tab} focused={focused} tables={list} first={kept.data} />
    </ReactFlowProvider>
  );
}

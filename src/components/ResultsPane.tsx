import { CircleAlert, CircleCheck, Download, PanelRightOpen } from "lucide-react";
import { useMemo, useState } from "react";
import { count, duration, plural } from "@/lib/format";
import type { Engine, RunOutput, StatementResult } from "@/lib/types";
import { cn } from "@/lib/utils";
import { exportDialog } from "@/dialogs/ExportDialog";
import type { Run, Tab } from "@/store";
import { CopyButton, Empty, ErrorNote, Note, SearchInput } from "./common";
import { ColumnsMenu, DataGrid, NOTHING, useGrid, type GridSelection } from "./DataGrid";
import { PlanView } from "./PlanView";
import { Badge, Button, IconButton } from "./ui";
import { ValueView } from "./ValueView";

const VERBS: Partial<Record<string, string>> = { INSERT: "inserted", UPDATE: "updated", DELETE: "deleted", MERGE: "changed", REPLACE: "replaced" };
export function outcome(r: StatementResult) {
  if (r.error) return r.error.kind === "cancelled" ? "Cancelled" : r.error.message;
  const o = r.output;
  if (!o) return "Done";
  if (o.columns.length) return `${plural(o.rows.length, "row")}${o.truncated ? " (more exist)" : ""}`;
  if (o.affected !== null && r.class === "write") return `${plural(o.affected, "row")} ${VERBS[r.verb.split(" ")[0]!] ?? "affected"}`;
  return "Done";
}

export function ResultGrid({ output, engine, r, tab, once }: { output: RunOutput; engine: Engine; r: StatementResult; tab: Tab; once?: boolean }) {
  const [search, setSearch] = useState("");
  const [sel, setSel] = useState<GridSelection>(NOTHING);
  const [inspect, setInspect] = useState(false);
  const grid = useGrid({ columns: output.columns, rows: output.rows, search });
  const cell = sel.row !== null && sel.col !== null ? { row: sel.row, col: sel.col } : null;
  const filtered = grid.visibleRows.length !== output.rows.length;
  const several = sel.rows.length * sel.cols.length;
  const sum = useMemo(() => {
    if (several < 2 || several > 100_000 || !sel.cols.every((c) => output.columns[c]?.category === "number")) return null;
    const n = sel.rows.flatMap((x) => sel.cols.map((c) => output.rows[x]?.[c])).filter((v): v is string => typeof v === "string").map(Number);
    return n.length ? { sum: n.reduce((a, b) => a + b, 0), avg: n.reduce((a, b) => a + b, 0) / n.length } : null;
  }, [sel, several, output]);
  const query = r.class === "read" && tab.profileId ? { id: tab.profileId, database: tab.database, what: { kind: "query" as const, sql: r.text, schema: tab.schema || null }, label: "All rows: the query runs again" } : undefined;
  // The backend shortens very long statements in its answer, so those cannot run again from here.
  const all = r.text.length < 2000 && !once ? query : undefined;
  return (
    <div className="flex h-full min-h-0 flex-col">
      <div className="flex h-8 shrink-0 items-center gap-2 border-b px-2 text-xs">
        <SearchInput label="Search loaded rows" value={search} onChange={setSearch} className="w-52 [&_input]:h-6" />
        <span className="truncate text-muted tabular-nums">
          {filtered ? `${count(grid.visibleRows.length)} of ` : ""}
          {plural(output.rows.length, "row")}, {duration(r.durationMs)}
          {several > 1 && `. Selected ${count(several)} cells`}
          {sum && `, sum ${count(sum.sum)}, average ${count(sum.avg)}`}
        </span>
        {output.truncated && <Badge tone="warn">Only the first {count(output.rows.length)} rows are loaded</Badge>}
        <div className="ml-auto flex items-center gap-1">
          <ColumnsMenu grid={grid} />
          <Button variant="ghost" size="sm" onClick={() => void exportDialog({ engine, name: "result", all, loaded: { columns: output.columns, rows: output.rows, label: `The ${count(output.rows.length)} loaded rows` } })}>
            <Download />
            Export
          </Button>
          <IconButton label="Show the selected value" aria-pressed={inspect} className={cn("size-6", inspect && "bg-raised text-foreground")} onClick={() => setInspect(!inspect)}>
            <PanelRightOpen />
          </IconButton>
        </div>
      </div>
      <div className="flex min-h-0 flex-1">
        <div className="min-w-0 flex-1">
          <DataGrid grid={grid} label="Query result" onSelect={setSel} onOpen={() => setInspect(true)} target={{ engine, schema: "", table: "table_name" }} />
        </div>
        {inspect && (
          <aside className="w-80 shrink-0 border-l bg-surface">
            {cell && output.columns[cell.col] ? <ValueView key={`${cell.row},${cell.col}`} column={output.columns[cell.col]!} value={output.rows[cell.row]?.[cell.col] ?? null} /> : <Empty title="Select a cell">Its complete value is shown here.</Empty>}
          </aside>
        )}
      </div>
    </div>
  );
}

function Messages({ run, onShow }: { run: Run; onShow: (r: StatementResult) => void }) {
  const list = run.result?.results ?? [];
  return (
    <div className="h-full overflow-auto p-2 text-xs">
      {run.error && <ErrorNote error={run.error} className="mb-2" />}
      {run.result?.newSession && (
        <Note tone="warn" className="mb-2">
          The previous session of this tab had ended, so a new one was opened. Its settings and temporary tables are gone, and what was not committed was rolled back.
        </Note>
      )}
      {(run.result?.skipped ?? 0) > 0 && <Note className="mb-2">{plural(run.result!.skipped, "more statement")} succeeded and are not listed.</Note>}
      <ol className="flex flex-col">
        {list.map((r) => (
          <li key={r.index} className="border-b py-1.5 last:border-0">
            <div className="flex items-start gap-2">
              {r.error ? <CircleAlert className="mt-0.5 size-3.5 shrink-0 text-bad" aria-label="Failed" /> : <CircleCheck className="mt-0.5 size-3.5 shrink-0 text-ok" aria-label="Succeeded" />}
              <div className="min-w-0 flex-1">
                <button type="button" className="block w-full truncate text-left font-mono hover:underline" title="Show in the editor" onClick={() => onShow(r)}>
                  {r.text.replace(/\s+/g, " ").slice(0, 300)}
                </button>
                <div className={cn("selectable whitespace-pre-wrap", r.error ? "text-bad" : "text-muted")}>{outcome(r)}</div>
                {r.error?.detail && <div className="selectable text-muted">{r.error.detail}</div>}
                {r.error?.hint && <div className="selectable text-muted">{r.error.hint}</div>}
                {r.error?.code && <div className="font-mono text-faint">{r.error.code}</div>}
                {r.output?.notices.map((n, i) => (
                  <div key={i} className="selectable whitespace-pre-wrap">
                    <span className={/warn/i.test(n.severity) ? "text-warn" : "text-faint"}>{n.severity}:</span> {n.message}
                  </div>
                ))}
              </div>
              <span className="shrink-0 text-faint tabular-nums">{duration(r.durationMs)}</span>
              {r.error && <CopyButton text={[r.error.message, r.error.detail, r.error.hint, r.error.code].filter(Boolean).join("\n")} label="Copy error" />}
            </div>
          </li>
        ))}
      </ol>
    </div>
  );
}

/** Results, messages and plans of an editor tab */
export function ResultsPane({ run, tab, engine, onShow }: { run: Run | undefined; tab: Tab; engine: Engine; onShow: (r: StatementResult) => void }) {
  const [chosen, setChosen] = useState<{ of: unknown; key: string } | null>(null);
  const results = run?.result?.results ?? [];
  const grids = results.filter((r) => r.output && r.output.columns.length > 0);
  if (!run || (!run.result && !run.error && !run.plan)) return <Empty title={run?.running ? "Running" : "No results yet"}>{run?.running ? undefined : "Run a statement to see its rows, messages and timing here."}</Empty>;
  const failed = run.error ?? results.find((r) => r.error);
  const notices = results.some((r) => r.output?.notices.length);
  const of = run.plan ?? run.result ?? run.error;
  const usual = run.what === "explain" && run.plan ? "plan" : failed || !grids.length ? "messages" : `g${grids.at(-1)!.index}`;
  const key = chosen && chosen.of === of ? chosen.key : usual;
  const shown = grids.find((r) => `g${r.index}` === key);
  const tabs = [
    ...grids.map((r, i) => ({ key: `g${r.index}`, label: grids.length === 1 ? "Result" : `Result ${i + 1}`, title: r.text })),
    ...(run.plan ? [{ key: "plan", label: "Plan", title: "" }] : []),
    { key: "messages", label: "Messages", title: "" },
  ];
  return (
    <div className="flex h-full min-h-0 flex-col bg-background">
      <div role="tablist" aria-label="Results" className="flex h-7 shrink-0 items-stretch overflow-x-auto border-b bg-surface text-xs [scrollbar-width:none]">
        {tabs.map((t) => (
          <button
            key={t.key}
            role="tab"
            type="button"
            aria-selected={key === t.key}
            title={t.title}
            onClick={() => setChosen({ of, key: t.key })}
            className={cn("flex items-center gap-1.5 border-b-2 border-transparent px-3 whitespace-nowrap text-muted hover:text-foreground", key === t.key && "border-accent text-foreground")}
          >
            {t.label}
            {t.key === "messages" && failed && <CircleAlert className="size-3 text-bad" aria-label="Has errors" />}
            {t.key === "messages" && !failed && notices && <span className="size-1.5 rounded-full bg-warn" aria-label="Has notices" />}
          </button>
        ))}
      </div>
      <div className="min-h-0 flex-1">
        {shown ? <ResultGrid key={`${run.startedAt}-${shown.index}`} output={shown.output!} engine={engine} r={shown} tab={tab} once={run.params} /> : key === "plan" && run.plan ? <PlanView key={run.startedAt} plan={run.plan} /> : <Messages run={run} onShow={onShow} />}
      </div>
    </div>
  );
}

import { CircleStop, Pause, Play, Power, RefreshCw } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { TimeChart, type Row as ChartRow } from "@/components/charts";
import { Bar, confirm, Empty, ErrorNote, Loading, Panel } from "@/components/common";
import { ColumnsMenu, DataGrid, NOTHING, useGrid } from "@/components/DataGrid";
import { Badge, Button, IconButton, Select, Tabs, TabsContent, TabsList } from "@/components/ui";
import { exportDialog } from "@/dialogs/ExportDialog";
import { call, toAppError } from "@/lib/api";
import { cellText } from "@/lib/cells";
import { useCommand } from "@/lib/commands";
import { ago, bytes, metric } from "@/lib/format";
import type { AppError, Cell, Column, Engine, Grid, Metric, Row } from "@/lib/types";
import { useAsync } from "@/lib/useAsync";
import { cn } from "@/lib/utils";
import { attempt, engineOf, toast, useApp, type Tab } from "@/store";

const REPORTS: Partial<Record<Engine, [string, string][]>> = {
  postgres: [["sessions", "Sessions"], ["longRunning", "Long transactions"], ["locks", "Locks"], ["slowQueries", "Slow queries"], ["tableSizes", "Tables"], ["indexSizes", "Indexes"], ["databases", "Databases"], ["replication", "Replication"]],
  mysql: [["sessions", "Sessions"], ["longRunning", "Long queries"], ["locks", "Locks"], ["slowQueries", "Slow queries"], ["tableSizes", "Tables"], ["replication", "Replication"]],
  mariadb: [["sessions", "Sessions"], ["longRunning", "Long queries"], ["slowQueries", "Slow queries"], ["tableSizes", "Tables"], ["replication", "Replication"]],
  sqlite: [["tableSizes", "Tables"], ["settings", "Settings"], ["integrity", "Integrity check"]],
};
const RANGES = [
  { value: "900", label: "Last 15 minutes" },
  { value: "3600", label: "Last hour" },
  { value: "86400", label: "Last 24 hours" },
  { value: "604800", label: "Last 7 days" },
];
/** Measurements kept in memory for one tab */
const KEEP = 3000;
type Sample = { ts: number; values: Record<string, number | null> };

/** Counters that only grow say little. What matters is how fast they do. */
export function rates(samples: Sample[], key: string): ChartRow[] {
  return samples.slice(1).map((s, i) => {
    const before = samples[i]!;
    const a = before.values[key];
    const b = s.values[key];
    // A counter that became smaller started again with its server.
    return { ts: s.ts, v: a === null || a === undefined || b === null || b === undefined || b < a || s.ts <= before.ts ? null : ((b - a) * 1000) / (s.ts - before.ts) };
  });
}
/** At most `max` points, each the mean of its neighbors */
export function thin(rows: ChartRow[], max: number): ChartRow[] {
  if (rows.length <= max) return rows;
  const size = Math.ceil(rows.length / max);
  return Array.from({ length: Math.ceil(rows.length / size) }, (_, i) => {
    const part = rows.slice(i * size, (i + 1) * size);
    const v = part.map((r) => r.v).filter((x): x is number => typeof x === "number");
    return { ts: part[0]!.ts, v: v.length ? v.reduce((a, b) => a + b, 0) / v.length : null };
  });
}

function Report({ tab, name, label, on }: { tab: Tab; name: string; label: string; on: boolean }) {
  const id = tab.profileId!;
  const { database } = tab;
  const session = useApp((s) => s.sessions[id]);
  const engine = engineOf(session) ?? "postgres";
  const [op] = useState(() => crypto.randomUUID());
  const q = useAsync(`${id}/${database}/${name}`, () => call<Grid>("report_get", { id, database, name, op }));
  useCommand("refresh", q.reload, on);
  const raw = q.data;
  // Sizes are easier to read with units. The columns still sort by their real value.
  const units = useMemo(() => new Set((raw?.columns ?? []).flatMap((c, i) => (/bytes$/.test(c.name) ? [i] : []))), [raw]);
  // Every value of a report arrives as text, which says nothing about the column.
  const columns = useMemo(() => raw?.columns.map((c) => ({ ...c, typeName: "" })) ?? NO_COLS, [raw]);
  const grid = useGrid({ columns, rows: raw?.rows ?? NO_ROWS });
  const [sel, setSel] = useState(NOTHING);
  const pid = raw?.columns.findIndex((c) => c.name === "pid") ?? -1;
  const picked = pid >= 0 && sel.row !== null ? cellText(raw?.rows[sel.row]?.[pid]) : null;
  const stop = async (terminate: boolean) => {
    if (picked === null) return;
    const ok = await confirm({
      title: terminate ? `End session ${picked}?` : `Cancel the query of session ${picked}?`,
      body: terminate ? "Its connection is closed, and its open transaction is rolled back. The program behind it may fail or connect again." : "The running statement stops with an error. The session stays connected.",
      action: terminate ? "End session" : "Cancel query",
      danger: true,
    });
    if (!ok) return;
    if ((await attempt(call("session_stop", { id, session: picked, terminate }))) !== undefined) {
      toast("ok", terminate ? "Session ended" : "Query cancelled");
      q.reload();
    }
  };
  const sizes = raw && sel.cols.length === 1 && units.has(sel.cols[0]!) ? sel.rows.reduce((a, r) => a + Number(cellText(raw.rows[r]![sel.cols[0]!]) ?? 0), 0) : null;
  return (
    <div className="flex h-full min-h-0 flex-col">
      <Bar>
        <Button size="sm" onClick={q.reload}>
          <RefreshCw className={cn(q.loading && "animate-spin")} />
          Refresh
        </Button>
        {q.loading && (
          <Button size="sm" variant="ghost" onClick={() => void call("job_cancel", { job: op }).catch(() => undefined)}>
            Cancel
          </Button>
        )}
        {pid >= 0 && ["sessions", "longRunning", "locks"].includes(name) && !session?.profile.readOnly && (
          <>
            <Button size="sm" disabled={picked === null} onClick={() => void stop(false)}>
              <CircleStop />
              Cancel query
            </Button>
            <Button size="sm" variant="danger" disabled={picked === null} onClick={() => void stop(true)}>
              <Power />
              End session
            </Button>
          </>
        )}
        <span className="min-w-0 truncate text-xs text-muted">{raw?.note}</span>
        <div className="ml-auto flex items-center gap-1">
          {sizes !== null && <span className="text-xs text-muted tabular-nums">Selected: {bytes(sizes)}</span>}
          <ColumnsMenu grid={grid} />
          <Button size="sm" variant="ghost" disabled={!raw?.rows.length} onClick={() => raw && void exportDialog({ engine, name, loaded: { ...raw, label: "The rows shown here" } })}>
            Export
          </Button>
        </div>
      </Bar>
      {q.error && (
        <div className="p-2">
          <ErrorNote error={q.error} retry={q.reload} />
        </div>
      )}
      <div className="min-h-0 flex-1">{raw ? <DataGrid grid={grid} label={label} onSelect={setSel} empty={<Empty title="Nothing to show" />} /> : !q.error && <Loading />}</div>
    </div>
  );
}
const NO_COLS: Column[] = [];
const NO_ROWS: Row[] = [];

export function MonitorTab({ tab, focused }: { tab: Tab; focused: boolean }) {
  const id = tab.profileId!;
  const { database } = tab;
  const engine = engineOf(useApp((s) => s.sessions[id])) ?? "postgres";
  const every = useApp((s) => s.settings?.monitorIntervalSecs ?? 5);
  const stored = useApp((s) => s.settings?.monitorHistory ?? false);
  const onScreen = useApp((s) => s.active[tab.pane] === tab.id);
  const [paused, setPaused] = useState(false);
  const [range, setRange] = useState("900");
  const [samples, setSamples] = useState<Sample[]>([]);
  const [list, setList] = useState<Metric[] | null>(null);
  const [error, setError] = useState<AppError | null>(null);
  const busy = useRef(false);
  const view = tab.view ?? "overview";
  const [part, setPart] = useState(view);

  const measure = useCallback(async () => {
    // A slow server is not asked again before it answered.
    if (busy.current) return;
    busy.current = true;
    const start = performance.now();
    try {
      const got = await call<Metric[]>("metrics_get", { id, database });
      const all = got.some((m) => m.key === "latency") ? got : [...got, { key: "latency", label: "Time to read these values", value: performance.now() - start, unit: "ms" as const, unavailable: null }];
      setList(all);
      setError(null);
      setSamples((s) => [...s.slice(-KEEP + 1), { ts: Date.now(), values: Object.fromEntries(all.map((m) => [m.key, m.value])) }]);
    } catch (e) {
      setError(toAppError(e));
    }
    busy.current = false;
  }, [id, database]);
  const polling = onScreen && !paused && part === "overview";
  useEffect(() => {
    if (!polling) return;
    // eslint-disable-next-line react-hooks/set-state-in-effect
    void measure();
    const t = window.setInterval(() => void measure(), Math.max(1, every) * 1000);
    return () => window.clearInterval(t);
  }, [polling, every, measure]);
  useCommand("refresh", () => void measure(), focused && part === "overview");

  const secs = Number(range);
  const old = useAsync(stored ? `${id}/${range}` : null, async () => {
    const rows = await call<[number, string, number][]>("metrics_history", { id, since: Date.now() - secs * 1000 });
    const by = new Map<number, Sample>();
    for (const [ts, k, v] of rows) by.set(ts, { ts, values: { ...by.get(ts)?.values, [k]: v } });
    return [...by.values()].sort((a, b) => a.ts - b.ts);
  });
  const latest = samples.at(-1)?.ts ?? 0;
  const all = useMemo(() => {
    const first = samples[0]?.ts ?? Infinity;
    return [...(old.data ?? []).filter((s) => s.ts < first - 500), ...samples].filter((s) => s.ts >= latest - secs * 1000);
  }, [old.data, samples, latest, secs]);

  const limit = list?.find((m) => m.key === "maxConnections")?.value ?? null;
  const shown = (list ?? []).filter((m) => m.key !== "maxConnections");
  const reports = REPORTS[engine] ?? [];
  const cell = "min-h-0 flex-1 data-[state=inactive]:hidden";
  return (
    <Tabs value={part} onValueChange={setPart} className="flex h-full min-h-0 flex-col">
      <TabsList items={[{ value: "overview", label: "Overview" }, ...reports.map(([value, label]) => ({ value, label }))]} />
      <TabsContent value="overview" className={cn(cell, "flex flex-col")}>
        <Bar>
          <IconButton label={paused ? "Continue measuring" : "Pause measuring"} className="size-6" onClick={() => setPaused(!paused)}>
            {paused ? <Play /> : <Pause />}
          </IconButton>
          <Badge tone={error ? "bad" : paused ? "warn" : "ok"}>{error ? "Not answering" : paused ? "Paused" : `Every ${every} s`}</Badge>
          <Select label="Period" className="h-6 text-xs" value={range} onChange={setRange} options={stored ? RANGES : RANGES.slice(0, 2)} />
          <span className="truncate text-xs text-muted">
            {stored ? "Measurements are kept on this computer." : "Measurements are only kept while this tab is open."} {latest > 0 && error && `Last answer ${ago(latest)}.`}
          </span>
        </Bar>
        {error && (
          <div className="p-2">
            <ErrorNote error={error} retry={() => void measure()} />
          </div>
        )}
        {list ? (
          <div className="grid min-h-0 flex-1 auto-rows-min grid-cols-[repeat(auto-fill,minmax(17rem,1fr))] gap-2 overflow-y-auto p-2">
            {shown.map((m) => {
              const rate = m.unit === "total";
              const unit = rate ? ("rate" as const) : m.unit;
              const rows: ChartRow[] = rate ? rates(all, m.key) : all.map((s) => ({ ts: s.ts, v: s.values[m.key] ?? null }));
              const now: Cell | number | null = rate ? ((rows.at(-1)?.v as number | null | undefined) ?? null) : m.value;
              return (
                <Panel key={m.key} title={m.label} bodyClass="flex flex-col gap-1 p-2.5">
                  {m.value === null ? (
                    <div className="flex h-[8.5rem] flex-col justify-center gap-0.5">
                      <span className="font-medium text-muted">Not available</span>
                      <span className="text-xs text-faint">{m.unavailable ?? "The server did not report it."}</span>
                    </div>
                  ) : (
                    <>
                      <div className="flex items-baseline gap-1.5">
                        <span className="text-lg leading-6 font-semibold tabular-nums">{now === null ? "Measuring" : metric(now, unit)}</span>
                        {m.key === "connections" && limit !== null && <span className="text-xs text-muted">of {metric(limit, "count")}</span>}
                      </div>
                      <TimeChart label={rate ? "Per second" : "Over time"} rows={thin(rows, 240)} series={[{ key: "v", label: m.label, slot: 1, area: true }]} unit={unit} format={(v) => metric(v, unit)} height={92} step={every * 1000 * Math.ceil(Math.max(1, rows.length / 240))} max={m.unit === "percent" ? 100 : undefined} />
                    </>
                  )}
                </Panel>
              );
            })}
          </div>
        ) : (
          !error && <Loading label="Measuring" />
        )}
      </TabsContent>
      {reports.map(([value, label]) => (
        <TabsContent key={value} value={value} className={cell}>
          <Report tab={tab} name={value} label={label} on={focused && part === value} />
        </TabsContent>
      ))}
    </Tabs>
  );
}

import { Table2 } from "lucide-react";
import { useMemo, useState, type ReactNode } from "react";
import { Area, CartesianGrid, ComposedChart, Line, ResponsiveContainer, Tooltip, XAxis, YAxis } from "recharts";
import { clock, dateTime } from "@/lib/format";
import { cn } from "@/lib/utils";
import { IconButton } from "./ui";
import { Empty } from "./common";

export interface Series {
  key: string;
  label: string;
  /** Color of the palette. It belongs to what is measured, not to its place in the list. */
  slot: 1 | 2 | 3;
  area?: boolean;
}
export type Row = { ts: number } & Record<string, number | null | undefined>;

/**
 * Insert an empty row wherever samples are missing, so the line breaks
 * instead of drawing a value nobody measured.
 */
export function withGaps(rows: Row[], step: number): Row[] {
  const out: Row[] = [];
  rows.forEach((r, i) => {
    const prev = rows[i - 1];
    if (prev && r.ts - prev.ts > step * 2.5) out.push({ ts: prev.ts + step });
    out.push(r);
  });
  return out;
}

/** A line needs two points. Mark a measurement that has no neighbor, or it would be invisible. */
export const isLonely = (rows: Row[], i: number, key: string) => rows[i]?.[key] != null && rows[i - 1]?.[key] == null && rows[i + 1]?.[key] == null;
const lonely = (rows: Row[], key: string, slot: number) =>
  function LonelyDot({ cx, cy, index = 0 }: { cx?: number; cy?: number; index?: number }) {
    return isLonely(rows, index, key) ? <circle key={index} cx={cx} cy={cy} r={2.5} fill={`var(--series-${slot})`} /> : <g key={index} />;
  };

function Swatch({ slot }: { slot: number }) {
  return <span className="inline-block h-0.5 w-3 shrink-0 rounded" style={{ background: `var(--series-${slot})` }} aria-hidden />;
}

function Tooltipish({ title, rows }: { title: string; rows: { label: string; value: string; slot?: number }[] }) {
  return (
    <div className="rounded border border-border bg-raised px-2 py-1.5 text-xs shadow-lg">
      <div className="mb-1 text-muted">{title}</div>
      {rows.map((r) => (
        <div key={r.label} className="flex items-center gap-2">
          {r.slot && <Swatch slot={r.slot} />}
          <span className="text-muted">{r.label}</span>
          <span className="ml-auto pl-3 font-medium tabular-nums">{r.value}</span>
        </div>
      ))}
    </div>
  );
}

/** Legend, unit label and a table alternative around any chart. */
function Frame({ label, series, height, head, rows, empty, children }: { label: string; series: Series[]; height: number; head: string[]; rows: () => ReactNode[][]; empty: boolean; children: ReactNode }) {
  const [table, setTable] = useState(false);
  return (
    <figure className="flex min-w-0 flex-col gap-1.5" aria-label={label}>
      <figcaption className="flex h-6 items-center gap-3 text-xs text-muted">
        <span className="truncate">{label}</span>
        {series.length > 1 &&
          series.map((s) => (
            <span key={s.key} className="flex items-center gap-1.5 whitespace-nowrap">
              <Swatch slot={s.slot} />
              {s.label}
            </span>
          ))}
        <IconButton label={table ? "Show chart" : "Show as table"} className="ml-auto size-6" aria-pressed={table} onClick={() => setTable(!table)}>
          <Table2 />
        </IconButton>
      </figcaption>
      <div style={{ height }} className={cn("min-w-0", table && "overflow-auto")}>
        {empty ? (
          <Empty title="No measurements in this period" />
        ) : table ? (
          <table className="w-full text-xs tabular-nums">
            <thead className="sticky top-0 bg-surface">
              <tr>
                {head.map((h) => (
                  <th key={h} scope="col" className="h-6 px-2 text-left font-medium text-muted">
                    {h}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {rows().map((r, i) => (
                <tr key={i} className="border-t">
                  {r.map((c, j) => (
                    <td key={j} className="h-6 px-2 whitespace-nowrap">
                      {c}
                    </td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        ) : (
          children
        )}
      </div>
    </figure>
  );
}

/** Round marks from zero to just above the highest value. Things that are counted get no fractions. */
export function ticks(top: number, unit?: string): number[] {
  const whole = unit === "count" || unit === "bytes";
  if (!(top > 0)) return unit === "percent" ? [0, 50, 100] : [0, 1];
  // Bytes are shown in units of 1024.
  const base = unit === "bytes" ? 1024 ** Math.floor(Math.log(Math.max(1, top)) / Math.log(1024)) : 1;
  const rough = top / base / 3;
  const ten = 10 ** Math.floor(Math.log10(rough));
  const step = Math.max((([1, 2, 5].find((m) => m * ten >= rough * 0.999) ?? 10) * ten) * base, whole ? 1 : 0);
  const n = Math.ceil(top / step - 1e-9);
  return Array.from({ length: n + 1 }, (_, i) => Number((i * step).toPrecision(12)));
}

const axis = { tick: { fill: "var(--faint)", fontSize: 11 }, tickLine: false, axisLine: false } as const;
const grid = <CartesianGrid vertical={false} stroke="var(--border)" />;

function spanLabel(rows: Row[], seconds: boolean) {
  const span = (rows.at(-1)?.ts ?? 0) - (rows[0]?.ts ?? 0);
  return (ts: number) => (span > 36 * 3600e3 ? new Date(ts).toLocaleDateString(undefined, { month: "short", day: "numeric" }) : clock(ts, seconds && span < 600e3));
}

export function TimeChart({ label, rows, series, format, height = 180, step, max, unit }: { label: string; rows: Row[]; series: Series[]; format: (v: number | null | undefined) => string; height?: number; step?: number; max?: number; unit?: string }) {
  const data = useMemo(() => (step ? withGaps(rows, step) : rows), [rows, step]);
  const tick = spanLabel(rows, true);
  const marks = ticks(max ?? Math.max(0, ...rows.flatMap((r) => series.map((s) => r[s.key] ?? 0))), unit);
  return (
    <Frame
      label={label}
      series={series}
      height={height}
      head={["Time", ...series.map((s) => s.label)]}
      rows={() => [...rows].reverse().map((r) => [`${dateTime(r.ts).slice(0, 10)} ${clock(r.ts, true)}`, ...series.map((s) => format(r[s.key]))])}
      empty={rows.length === 0}
    >
      <ResponsiveContainer width="100%" height="100%">
        <ComposedChart data={data} margin={{ top: 6, right: 8, bottom: 0, left: 0 }}>
          {grid}
          <XAxis dataKey="ts" type="number" scale="time" domain={["dataMin", "dataMax"]} tickFormatter={tick} minTickGap={48} {...axis} />
          <YAxis tickFormatter={(v: number) => format(v)} width={74} domain={[0, marks.at(-1)!]} ticks={marks} interval={0} {...axis} />
          <Tooltip
            isAnimationActive={false}
            cursor={{ stroke: "var(--strong)" }}
            content={({ active, payload }) => {
              const row = payload?.[0]?.payload as Row | undefined;
              return active && row ? <Tooltipish title={`${dateTime(row.ts).slice(0, 10)}, ${clock(row.ts, true)}`} rows={series.map((s) => ({ label: s.label, slot: s.slot, value: format(row[s.key]) }))} /> : null;
            }}
          />
          {series.map((s) =>
            s.area ? (
              <Area key={s.key} dataKey={s.key} stroke={`var(--series-${s.slot})`} fill={`var(--series-${s.slot})`} fillOpacity={0.12} strokeWidth={2} isAnimationActive={false} dot={lonely(data, s.key, s.slot)} activeDot={{ r: 4, stroke: "var(--surface)", strokeWidth: 2 }} />
            ) : (
              <Line key={s.key} dataKey={s.key} stroke={`var(--series-${s.slot})`} strokeWidth={2} isAnimationActive={false} dot={lonely(data, s.key, s.slot)} activeDot={{ r: 4, stroke: "var(--surface)", strokeWidth: 2 }} />
            ),
          )}
        </ComposedChart>
      </ResponsiveContainer>
    </Frame>
  );
}

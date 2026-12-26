import { ChevronDown, ChevronRight, TriangleAlert } from "lucide-react";
import { useMemo, useState } from "react";
import { count, duration } from "@/lib/format";
import type { Plan, PlanNode } from "@/lib/types";
import { cn } from "@/lib/utils";
import { Code, CopyButton, Notes } from "./common";
import { Badge, Tip } from "./ui";

/** Time or cost of a step without its children. `null` if the server did not report enough. */
export function ownShare(n: PlanNode, measured: boolean): number | null {
  const total = (x: PlanNode) => (measured ? (x.actualMs === null ? null : x.actualMs * (x.loops ?? 1)) : x.totalCost);
  const all = total(n);
  if (all === null) return null;
  // With parallel workers, children can add up to more than their parent.
  return Math.max(0, all - n.children.reduce((a, c) => a + (total(c) ?? 0), 0));
}
/** How far the estimate was off, as a factor of at least 1 */
export function misestimate(n: PlanNode): number | null {
  if (n.estimatedRows === null || n.actualRows === null) return null;
  const [a, b] = [Math.max(1, n.estimatedRows), Math.max(1, n.actualRows)];
  return Math.max(a / b, b / a);
}
const flat = (n: PlanNode): PlanNode[] => [n, ...n.children.flatMap(flat)];

function Step({ node, depth, plan, sum }: { node: PlanNode; depth: number; plan: Plan; sum: number }) {
  const [open, setOpen] = useState(true);
  const [more, setMore] = useState(false);
  const own = ownShare(node, plan.measured);
  const share = own !== null && sum > 0 ? own / sum : null;
  const off = misestimate(node);
  return (
    <li role="treeitem" aria-expanded={node.children.length ? open : undefined}>
      <div className="grid grid-cols-[minmax(16rem,1fr)_9rem_8rem_8rem] items-center gap-3 border-b px-2 py-1 hover:bg-raised/60">
        <div className="flex min-w-0 items-center gap-1" style={{ paddingLeft: depth * 18 }}>
          <button type="button" aria-label={open ? "Collapse" : "Expand"} className={cn("shrink-0 text-faint", !node.children.length && "invisible")} onClick={() => setOpen(!open)}>
            {open ? <ChevronDown className="size-3.5" /> : <ChevronRight className="size-3.5" />}
          </button>
          <button type="button" className="min-w-0 truncate text-left" aria-expanded={more} onClick={() => setMore(!more)}>
            <span className="font-medium">{node.title}</span>
            {node.joinType && <span className="text-muted"> {node.joinType}</span>}
            {node.target && <span className="text-(--series-1)"> {node.target}</span>}
          </button>
        </div>
        <div className="flex items-center gap-2 text-xs tabular-nums">
          {share === null ? (
            <span className="text-faint">n/a</span>
          ) : (
            <>
              <span className="h-1.5 w-14 overflow-hidden rounded-full bg-raised">
                <span className="block h-full rounded-full bg-(--series-1)" style={{ width: `${share * 100}%` }} />
              </span>
              {(share * 100).toFixed(0)}%
            </>
          )}
        </div>
        <div className="text-right text-xs tabular-nums">{plan.measured ? (own === null ? "n/a" : duration(own)) : node.totalCost === null ? "n/a" : count(node.totalCost)}</div>
        <div className="flex items-center justify-end gap-1 text-right text-xs tabular-nums">
          {off !== null && off >= 10 && (
            <Tip text={`The planner expected ${count(node.estimatedRows!)} rows. The step returned ${count(node.actualRows!)}.`}>
              <span tabIndex={0} className="text-warn">
                <TriangleAlert className="size-3" aria-label="Estimate far off" />
              </span>
            </Tip>
          )}
          {node.actualRows !== null ? count(node.actualRows) : node.estimatedRows !== null ? `~${count(node.estimatedRows)}` : "n/a"}
        </div>
      </div>
      {more && (
        <dl className="selectable grid grid-cols-[10rem_1fr] gap-x-3 gap-y-0.5 border-b bg-background px-2 py-2 text-xs" style={{ paddingLeft: depth * 18 + 30 }}>
          {[
            ...(node.startupCost !== null ? [["Startup cost", count(node.startupCost)]] : []),
            ...(node.totalCost !== null ? [["Total cost", count(node.totalCost)]] : []),
            ...(node.estimatedRows !== null ? [["Estimated rows", count(node.estimatedRows)]] : []),
            ...(node.actualRows !== null ? [["Measured rows per loop", count(node.actualRows)]] : []),
            ...(node.loops !== null ? [["Loops", count(node.loops)]] : []),
            ...(node.actualMs !== null ? [["Time per loop, with children", duration(node.actualMs)]] : []),
            ...(node.sharedHit !== null ? [["Blocks from cache", count(node.sharedHit)]] : []),
            ...(node.sharedRead !== null ? [["Blocks read", count(node.sharedRead)]] : []),
            ...node.details,
          ].map(([k, v], i) => (
            <div key={i} className="contents">
              <dt className="text-muted">{k}</dt>
              <dd className="break-words">{v}</dd>
            </div>
          ))}
        </dl>
      )}
      {open && node.children.length > 0 && (
        <ul role="group">
          {node.children.map((c, i) => (
            <Step key={i} node={c} depth={depth + 1} plan={plan} sum={sum} />
          ))}
        </ul>
      )}
    </li>
  );
}

export function PlanView({ plan }: { plan: Plan }) {
  const [raw, setRaw] = useState(plan.root === null);
  const sum = useMemo(() => (plan.root ? flat(plan.root).reduce((a, n) => a + (ownShare(n, plan.measured) ?? 0), 0) : 0), [plan]);
  return (
    <div className="flex h-full min-h-0 flex-col">
      <div className="flex h-8 shrink-0 items-center gap-3 border-b px-2 text-xs">
        <Badge tone={plan.measured ? "ok" : "neutral"}>{plan.measured ? "Measured" : "Estimated"}</Badge>
        {plan.planningMs !== null && <span className="text-muted">Planning {duration(plan.planningMs)}</span>}
        {plan.executionMs !== null && <span className="text-muted">Execution {duration(plan.executionMs)}</span>}
        <div className="ml-auto flex items-center gap-1">
          {plan.root && (
            <button type="button" aria-pressed={raw} className="rounded px-2 py-0.5 text-muted hover:bg-raised" onClick={() => setRaw(!raw)}>
              {raw ? "Show tree" : "Show server output"}
            </button>
          )}
          <CopyButton text={plan.raw} label="Copy server output" />
        </div>
      </div>
      <div className="min-h-0 flex-1 overflow-auto">
        <Notes list={plan.notes} className="p-2" />
        {raw || !plan.root ? (
          <Code className="m-2">{plan.raw}</Code>
        ) : (
          <div className="min-w-[44rem]">
            <div className="sticky top-0 z-1 grid grid-cols-[minmax(16rem,1fr)_9rem_8rem_8rem] gap-3 border-b bg-surface px-2 py-1 text-xs text-muted">
              <span>Step</span>
              <span>{plan.measured ? "Share of the time" : "Share of the cost"}</span>
              <span className="text-right">{plan.measured ? "Own time" : "Total cost"}</span>
              <span className="text-right">{plan.measured ? "Rows" : "Rows (estimate)"}</span>
            </div>
            <ul role="tree" aria-label="Execution plan">
              <Step node={plan.root} depth={0} plan={plan} sum={sum} />
            </ul>
          </div>
        )}
      </div>
    </div>
  );
}

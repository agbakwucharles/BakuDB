import { useEffect, useRef, useState, type ReactNode } from "react";
import { Code, CopyButton, ErrorNote, Note, Notes } from "@/components/common";
import { Button, Dialog, Input } from "@/components/ui";
import { call, toAppError } from "@/lib/api";
import type { AppError, Change, DdlDone, DdlPlan } from "@/lib/types";
import { ask, attempt, changed, newQuery, toast, useApp } from "@/store";

export interface PreviewPlan {
  statements: string[];
  before?: string[];
  after?: string[];
  warnings: string[];
  transactional: boolean;
  destructive: boolean;
}
interface Options {
  id: string;
  database: string;
  title: string;
  body?: ReactNode;
  /** Name to type before something is destroyed */
  type?: string;
  done?: string;
}

function Body({ plan, o, close }: { plan: PreviewPlan; o: Options; close: (ok?: boolean) => void }) {
  const session = useApp((s) => s.sessions[o.id]);
  const [error, setError] = useState<AppError | null>(null);
  const [done, setDone] = useState<DdlDone | null>(null);
  const [busy, setBusy] = useState<"run" | "trial" | null>(null);
  const [text, setText] = useState("");
  const production = session?.profile.environment === "production";
  const readOnly = session?.profile.readOnly;
  const type = plan.destructive ? (o.type ?? (production ? session.profile.name : undefined)) : undefined;
  const all = [...(plan.before ?? []), ...plan.statements, ...(plan.after ?? [])];
  const sql = all.map((s) => (s.trimEnd().endsWith(";") ? s : `${s};`)).join("\n\n");
  // Long scripts push the answer out of sight.
  const answer = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (error || done) void answer.current?.scrollIntoView({ block: "nearest" });
  }, [error, done]);
  const run = async (trial: boolean) => {
    setBusy(trial ? "trial" : "run");
    setError(null);
    setDone(null);
    try {
      const r = await call<DdlDone>("ddl_run", { id: o.id, database: o.database, plan: { before: plan.before ?? [], statements: plan.statements, after: plan.after ?? [], transactional: plan.transactional, trial }, op: null });
      if (!trial) changed(o.id);
      if (!trial && !r.error) {
        toast("ok", o.done ?? "Done");
        close(true);
        return;
      }
      setDone(r);
    } catch (e) {
      setError(toAppError(e));
    }
    setBusy(null);
  };
  return (
    <Dialog
      open
      size="lg"
      onClose={() => busy === null && close(false)}
      title={o.title}
      description={session ? `${session.profile.name}${o.database ? `, ${o.database}` : ""}${production ? " (production)" : ""}` : undefined}
      footer={
        <>
          <Button
            className="mr-auto"
            onClick={() => {
              newQuery({ profileId: o.id, database: o.database, title: o.title, sql });
              close(false);
            }}
          >
            Open in editor
          </Button>
          {plan.transactional && (
            <Button busy={busy === "trial"} disabled={readOnly || busy !== null} title="Runs everything in a transaction and undoes it" onClick={() => void run(true)}>
              Dry run
            </Button>
          )}
          <Button onClick={() => close(false)}>Cancel</Button>
          <Button variant="primary" busy={busy === "run"} disabled={readOnly || busy !== null || (type !== undefined && text !== type)} onClick={() => void run(false)}>
            Run
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-3">
        {o.body}
        {readOnly && <Note tone="warn">This connection is read-only, so the statements cannot run through it.</Note>}
        <div className="relative">
          <Code className="max-h-[45vh] pr-9 whitespace-pre-wrap">{sql}</Code>
          <div className="absolute top-1 right-1">
            <CopyButton text={sql} label="Copy SQL" />
          </div>
        </div>
        <Notes list={plan.warnings} tone="warn" />
        {!plan.transactional && all.length > 1 && <Note tone="warn">These statements cannot run as one transaction here. If one fails, those before it stay in effect.</Note>}
        {type !== undefined && (
          <label className="flex flex-col gap-1">
            <span className="text-xs text-muted">
              Type <strong className="selectable text-foreground">{type}</strong> to confirm
            </span>
            <Input value={text} onChange={(e) => setText(e.target.value)} />
          </label>
        )}
        <div aria-live="polite" ref={answer}>
          {error && <ErrorNote error={error} />}
          {done?.error && (
            <ErrorNote error={done.error}>
              {done.failed && <Code className="mt-2 max-h-32">{done.failed}</Code>}
              <p className="mt-1 text-xs text-muted">{done.rolledBack ? "Everything was undone. Nothing has changed." : done.partial ? `The first ${done.ran} statements stay in effect.` : "Nothing has changed."}</p>
            </ErrorNote>
          )}
          {done && !done.error && <Note>The dry run succeeded: all {done.ran} statements worked, and everything was undone. Statements can still behave differently when the data has changed.</Note>}
        </div>
      </div>
    </Dialog>
  );
}
/** Shows statements before they run. Exactly what is shown is what runs. */
export const previewSql = async (plan: PreviewPlan, o: Options) => (await ask<boolean>((close) => <Body plan={plan} o={o} close={close} />)) === true;

export async function previewChanges(changes: Change[], o: Options): Promise<boolean> {
  const plan = await attempt(call<DdlPlan>("ddl_plan", { id: o.id, changes }));
  return plan ? previewSql(plan, o) : false;
}

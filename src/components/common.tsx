import { CircleAlert, CircleHelp, Copy, LoaderCircle, Search, TriangleAlert, type LucideIcon } from "lucide-react";
import { useEffect, useState, type ComponentProps, type ReactNode } from "react";
import { call } from "@/lib/api";
import type { AppError } from "@/lib/types";
import type { Loaded } from "@/lib/useAsync";
import { cn } from "@/lib/utils";
import { ask, attempt, toast } from "@/store";
import { Button, Dialog, IconButton, Input } from "./ui";

export function Panel({ title, actions, children, className, bodyClass }: { title?: ReactNode; actions?: ReactNode; children: ReactNode; className?: string; bodyClass?: string }) {
  return (
    <section className={cn("flex min-w-0 flex-col rounded border border-border bg-surface", className)}>
      {title && (
        <header className="flex min-h-9 shrink-0 items-center justify-between gap-2 border-b px-3">
          <h2 className="truncate text-xs font-semibold">{title}</h2>
          <div className="flex items-center gap-1">{actions}</div>
        </header>
      )}
      <div className={cn("min-h-0 flex-1 p-3", bodyClass)}>{children}</div>
    </section>
  );
}

/** A tab's toolbar above its content */
export function Bar({ children, className }: { children: ReactNode; className?: string }) {
  return <div className={cn("flex min-h-9 shrink-0 flex-wrap items-center gap-1.5 border-b bg-surface px-2 py-1", className)}>{children}</div>;
}

export function Empty({ icon: Icon = CircleHelp, title, children, action }: { icon?: LucideIcon; title: string; children?: ReactNode; action?: ReactNode }) {
  return (
    <div className="flex h-full min-h-28 w-full flex-col items-center justify-center gap-1 p-4 text-center">
      <Icon className="mb-1 size-5 text-faint" aria-hidden />
      <p className="font-medium">{title}</p>
      {children && <div className="max-w-md text-xs text-muted">{children}</div>}
      {action && <div className="mt-2">{action}</div>}
    </div>
  );
}
export const Loading = ({ label = "Loading" }: { label?: string }) => (
  <div role="status" className="flex h-full min-h-20 items-center justify-center gap-2 text-muted">
    <LoaderCircle className="size-4 animate-spin" aria-hidden />
    {label}
  </div>
);

export function ErrorNote({ error, retry, className, children }: { error: AppError | string; retry?: () => void; className?: string; children?: ReactNode }) {
  const e = typeof error === "string" ? { message: error } : error;
  return (
    <div role="alert" className={cn("flex items-start gap-2 rounded border border-bad/40 bg-bad/8 px-3 py-2", className)}>
      <CircleAlert className="mt-px size-4 shrink-0 text-bad" aria-hidden />
      <div className="selectable min-w-0 flex-1 break-words whitespace-pre-wrap">
        {e.message}
        {"detail" in e && e.detail && <div className="mt-1 text-xs text-muted">{e.detail}</div>}
        {"hint" in e && e.hint && <div className="mt-1 text-xs text-muted">{e.hint}</div>}
        {"code" in e && e.code && <div className="mt-1 font-mono text-xs text-faint">{e.code}</div>}
        {children}
      </div>
      {retry && (
        <Button size="sm" onClick={retry}>
          Retry
        </Button>
      )}
    </div>
  );
}
export function Note({ children, tone = "neutral", className }: { children: ReactNode; tone?: "neutral" | "warn"; className?: string }) {
  const Icon = tone === "warn" ? TriangleAlert : CircleHelp;
  return (
    <div className={cn("flex items-start gap-2 rounded border border-border bg-raised/50 px-3 py-2 text-xs text-muted", className)}>
      <Icon className={cn("mt-px size-3.5 shrink-0", tone === "warn" ? "text-warn" : "text-faint")} aria-hidden />
      <div className="selectable min-w-0 flex-1">{children}</div>
    </div>
  );
}
export const Notes = ({ list, tone, className }: { list: string[]; tone?: "neutral" | "warn"; className?: string }) =>
  list.length > 0 && (
    <div className={cn("flex flex-col gap-1.5", className)}>
      {list.map((n) => (
        <Note key={n} tone={tone}>
          {n}
        </Note>
      ))}
    </div>
  );

/** The states of a request, in the order users meet them */
export function Result<T>({ of: r, empty, children }: { of: Loaded<T>; empty?: ReactNode; children: (data: T) => ReactNode }) {
  if (r.error && r.data === undefined)
    return (
      <div className="p-3">
        <ErrorNote error={r.error} retry={r.reload} />
      </div>
    );
  if (r.data === undefined) return <Loading />;
  if (empty && Array.isArray(r.data) && r.data.length === 0) return empty;
  return children(r.data);
}

export function SearchInput({ value, onChange, label, className, ...props }: { value: string; onChange: (v: string) => void; label: string } & Omit<ComponentProps<"input">, "value" | "onChange">) {
  return (
    <div className={cn("relative min-w-0", className)}>
      <Search className="pointer-events-none absolute top-1/2 left-2 size-3.5 -translate-y-1/2 text-faint" aria-hidden />
      <Input type="search" aria-label={label} placeholder={label} value={value} onChange={(e) => onChange(e.target.value)} className="pl-7" {...props} />
    </div>
  );
}

/** Label and value rows. A missing value says so. */
export function Facts({ rows, className }: { rows: ([string, ReactNode] | false | null | undefined)[]; className?: string }) {
  return (
    <dl className={cn("grid grid-cols-[minmax(6rem,auto)_1fr] gap-x-4 gap-y-1", className)}>
      {rows.map(
        (r) =>
          r && (
            <div key={r[0]} className="contents">
              <dt className="text-muted">{r[0]}</dt>
              <dd className="selectable min-w-0 break-words tabular-nums">{r[1] === null || r[1] === undefined || r[1] === "" ? <span className="text-faint">n/a</span> : r[1]}</dd>
            </div>
          ),
      )}
    </dl>
  );
}

export function Progress({ done, total, label }: { done: number; total: number | null; label: string }) {
  return (
    <div role="progressbar" aria-label={label} aria-valuemin={0} aria-valuemax={total ?? undefined} aria-valuenow={total ? done : undefined} className="h-1.5 w-full overflow-hidden rounded bg-raised">
      <div className={cn("h-full bg-accent-solid transition-[width]", !total && "w-1/3 animate-pulse")} style={total ? { width: `${Math.min(100, (done / total) * 100)}%` } : undefined} />
    </div>
  );
}

export async function copy(text: string, what = "Copied") {
  if ((await attempt(call("clipboard_copy", { text }))) !== undefined) toast("ok", what);
}
export const CopyButton = ({ text, label = "Copy" }: { text: string; label?: string }) => (
  <IconButton label={label} onClick={() => void copy(text)}>
    <Copy />
  </IconButton>
);
export const Code = ({ children, className }: { children: string; className?: string }) => (
  <pre className={cn("selectable overflow-auto rounded border border-border bg-background p-2 font-mono text-xs leading-5 whitespace-pre", className)}>{children}</pre>
);

export interface ConfirmOptions {
  title: string;
  body?: ReactNode;
  action: string;
  danger?: boolean;
  /** Text the user has to type, for what cannot be undone */
  type?: string;
  sql?: string;
}
function ConfirmDialog({ title, body, action, danger, type, sql, close }: ConfirmOptions & { close: (v?: boolean) => void }) {
  const [text, setText] = useState("");
  const ok = !type || text === type;
  return (
    <Dialog
      open
      onClose={() => close(false)}
      title={title}
      size={sql ? "lg" : "md"}
      footer={
        <>
          <Button autoFocus={!type} onClick={() => close(false)}>
            Cancel
          </Button>
          <Button variant="primary" className={danger ? "bg-bad text-background" : undefined} disabled={!ok} onClick={() => close(true)}>
            {action}
          </Button>
        </>
      }
    >
      <form
        className="flex flex-col gap-3"
        onSubmit={(e) => {
          e.preventDefault();
          if (ok) close(true);
        }}
      >
        {body && <div className="text-muted">{body}</div>}
        {sql && <Code className="max-h-80">{sql}</Code>}
        {type && (
          <label className="flex flex-col gap-1">
            <span className="text-xs text-muted">
              Type <strong className="selectable text-foreground">{type}</strong> to confirm
            </span>
            <Input autoFocus value={text} onChange={(e) => setText(e.target.value)} />
          </label>
        )}
      </form>
    </Dialog>
  );
}
export const confirm = async (o: ConfirmOptions) => (await ask<boolean>((close) => <ConfirmDialog {...o} close={close} />)) === true;

function PromptDialog({ title, label, value, action, optional, close }: { title: string; label: string; value: string; action: string; optional?: boolean; close: (v?: string) => void }) {
  const [text, setText] = useState(value);
  const ok = optional || text.trim() !== "";
  return (
    <Dialog
      open
      onClose={() => close()}
      title={title}
      footer={
        <>
          <Button onClick={() => close()}>Cancel</Button>
          <Button variant="primary" disabled={!ok} onClick={() => close(text.trim())}>
            {action}
          </Button>
        </>
      }
    >
      <form
        onSubmit={(e) => {
          e.preventDefault();
          if (ok) close(text.trim());
        }}
      >
        <label className="flex flex-col gap-1">
          <span className="text-xs font-medium text-muted">{label}</span>
          <Input autoFocus value={text} onChange={(e) => setText(e.target.value)} onFocus={(e) => e.target.select()} />
        </label>
      </form>
    </Dialog>
  );
}
export const prompt = (o: { title: string; label: string; value?: string; action: string; optional?: boolean }) => ask<string>((close) => <PromptDialog {...o} value={o.value ?? ""} close={close} />);

/** Current time, refreshed so running times stay honest */
export function useNow(every: number, on = true) {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!on) return;
    const t = window.setInterval(() => setNow(Date.now()), every);
    return () => window.clearInterval(t);
  }, [every, on]);
  return now;
}

export const th = "h-7 px-2 text-left text-xs font-medium text-muted whitespace-nowrap";
export function Table({ head, children, className }: { head: ReactNode[]; children: ReactNode; className?: string }) {
  return (
    <div className={cn("overflow-x-auto", className)}>
      <table className="w-full border-collapse tabular-nums">
        <thead className="sticky top-0 z-1 bg-surface">
          <tr className="border-b">
            {head.map((h, i) => (
              <th key={i} scope="col" className={th}>
                {h}
              </th>
            ))}
          </tr>
        </thead>
        <tbody className="[&_td]:h-7 [&_td]:px-2 [&_td]:py-0.5 [&>tr]:border-b [&>tr:last-child]:border-0">{children}</tbody>
      </table>
    </div>
  );
}

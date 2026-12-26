import { X } from "lucide-react";
import { ConnectionFacts } from "@/dialogs/connect";
import { ENGINES, bytes, count, duration, plural } from "@/lib/format";
import * as meta from "@/lib/meta";
import type { TableDetail } from "@/lib/types";
import { useAsync } from "@/lib/useAsync";
import { currentTab, engineOf, useApp, type Tab } from "@/store";
import { Empty, Facts, Loading } from "./common";
import { outcome } from "./ResultsPane";
import { IconButton } from "./ui";

const heading = "mt-4 mb-1.5 text-xs font-semibold first:mt-0";

/** The optional sidebar on the right: what is known about the thing in focus */
export function Details() {
  const tab = useApp((s) => currentTab(s));
  const session = useApp((s) => (tab?.profileId ? s.sessions[tab.profileId] : undefined));
  return (
    <aside aria-label="Details" className="flex h-full flex-col bg-surface">
      <div className="flex h-8 shrink-0 items-center justify-between border-b pr-1 pl-3">
        <h2 className="text-xs font-semibold">Details</h2>
        <IconButton label="Close details" className="size-6" onClick={() => useApp.setState({ details: false })}>
          <X />
        </IconButton>
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto p-3 text-xs">
        {!tab || !session ? (
          <Empty title="Nothing selected">Open a table or run a query to see more about it here.</Empty>
        ) : (
          <>
            {tab.kind === "table" && <AboutTable tab={tab} />}
            {tab.kind === "sql" && <AboutRun tab={tab} />}
            <h3 className={heading}>Connection</h3>
            <p className="mb-1.5">
              {session.profile.name}, {ENGINES[engineOf(session)!].label}
            </p>
            <ConnectionFacts info={session.info} />
            {session.profile.notes && <p className="selectable mt-2 whitespace-pre-wrap text-muted">{session.profile.notes}</p>}
          </>
        )}
      </div>
    </aside>
  );
}

function AboutTable({ tab }: { tab: Tab }) {
  const version = useApp((s) => s.version[tab.profileId!] ?? 0);
  const selected = useApp((s) => s.selected[tab.id]);
  const t = useAsync(`${tab.profileId}/${tab.database}/${tab.schema}/${tab.object!.name}/${version}`, () => meta.table(tab.profileId!, tab.database, tab.schema, tab.object!.name));
  if (!t.data) return t.error ? <p className="text-bad">{t.error.message}</p> : <Loading />;
  const d = t.data;
  const c = d.columns.find((x) => x.name === selected?.column);
  return (
    <>
      {(selected?.pending?.length ?? 0) > 0 && (
        <>
          <h3 className={heading}>Pending changes</h3>
          <ul className="flex flex-col gap-1">
            {selected!.pending!.slice(0, 200).map((p, i) => (
              <li key={i} className="flex gap-1.5">
                <span className={p.kind === "delete" ? "text-bad" : p.kind === "insert" ? "text-ok" : "text-warn"}>{p.kind}</span>
                <span className="selectable min-w-0 break-words text-muted">{p.text}</span>
              </li>
            ))}
          </ul>
        </>
      )}
      {c && (
        <>
          <h3 className={heading}>Column {c.name}</h3>
          <Facts
            rows={[
              ["Type", c.typeName],
              ["Required", c.nullable ? "No" : "Yes"],
              c.default !== null && ["Default", <code key="d">{c.default}</code>],
              c.identity !== null && ["Numbering", c.identity],
              c.generated !== null && ["Computed", <code key="g">{c.generated}</code>],
              c.enumValues !== null && ["Values", c.enumValues.join(", ")],
              ["Used by", uses(d, c.name) || "No key or index"],
            ]}
          />
          {c.comment && <p className="selectable mt-1.5 text-muted">{c.comment}</p>}
        </>
      )}
      <h3 className={heading}>{d.name}</h3>
      <Facts
        rows={[
          ["Kind", d.kind.replace(/([A-Z])/g, " $1").toLowerCase()],
          d.owner !== null && ["Owner", d.owner],
          ["Columns", count(d.columns.length)],
          d.estimatedRows !== null && ["Rows, estimated", count(d.estimatedRows)],
          d.sizeBytes !== null && ["Size", bytes(d.sizeBytes)],
          ["Primary key", d.primaryKey?.columns.join(", ")],
        ]}
      />
      {(d.comment || d.columns.some((x) => x.comment)) && (
        <>
          <h3 className={heading}>Documentation</h3>
          {d.comment && <p className="selectable mb-1.5 whitespace-pre-wrap">{d.comment}</p>}
          <Facts rows={d.columns.filter((x) => x.comment).map((x) => [x.name, x.comment])} />
        </>
      )}
    </>
  );
}
function uses(d: TableDetail, name: string) {
  return [
    d.primaryKey?.columns.includes(name) && "primary key",
    ...d.foreignKeys.filter((f) => f.columns.includes(name)).map((f) => `foreign key to ${f.refTable}`),
    ...d.indexes.filter((i) => !i.constraint && i.columns.includes(name)).map((i) => `index ${i.name}`),
  ]
    .filter(Boolean)
    .join(", ");
}

function AboutRun({ tab }: { tab: Tab }) {
  const run = useApp((s) => s.runs[tab.id]);
  const list = run?.result?.results ?? [];
  if (!run || (!list.length && !run.error)) return null;
  return (
    <>
      <h3 className={heading}>Last run</h3>
      <Facts
        rows={[
          ["Statements", count(list.length + (run.result?.skipped ?? 0))],
          ["Time", duration(list.reduce((a, r) => a + r.durationMs, 0))],
          ["Transaction", run.tx.state === "none" ? "None" : run.tx.state],
          ["Notices", count(list.reduce((a, r) => a + (r.output?.notices.length ?? 0), 0))],
        ]}
      />
      {run.error && <p className="mt-1.5 text-bad">{run.error.message}</p>}
      <ol className="mt-2 flex flex-col gap-1.5">
        {list.slice(-20).map((r) => (
          <li key={r.index}>
            <span className="block truncate font-mono text-muted">{r.verb}</span>
            <span className={r.error ? "text-bad" : ""}>{outcome(r)}</span>, {duration(r.durationMs)}
            {r.output && r.output.columns.length > 0 && <span className="block text-faint">{plural(r.output.columns.length, "column")}: {r.output.columns.slice(0, 12).map((c) => c.name).join(", ")}</span>}
          </li>
        ))}
      </ol>
    </>
  );
}

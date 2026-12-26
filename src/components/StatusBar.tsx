import { CircleAlert, CircleDot, Lock, LockOpen, PlugZap } from "lucide-react";
import { connect } from "@/dialogs/connect";
import { EngineMark } from "@/sidebar/Connections";
import { duration } from "@/lib/format";
import { isMysql } from "@/lib/sql";
import { TxBadge } from "./TxBadge";
import { currentTab, engineOf, NO_TX, sqlInfo, useApp } from "@/store";
import { Badge, Tip } from "./ui";
import { useNow } from "./common";

function Elapsed({ since }: { since: number }) {
  const now = useNow(100);
  return <>Running {duration(Math.max(0, now - since))}</>;
}
/** Connection, place, transaction and what is running, for the tab in focus */
export function StatusBar() {
  const s = useApp();
  const tab = currentTab(s);
  const session = tab?.profileId ? s.sessions[tab.profileId] : undefined;
  const run = tab ? s.runs[tab.id] : undefined;
  const info = sqlInfo(session);
  const tx = run?.tx ?? NO_TX;
  const dirty = tab ? (s.dirty[tab.id] ?? 0) : 0;
  const last = run && !run.running ? (run.error ?? run.result?.results.find((r) => r.error)?.error) : null;
  const ms = run?.result?.results.reduce((a, r) => a + r.durationMs, 0);
  const others = Object.entries(s.runs).filter(([id, r]) => id !== tab?.id && r.tx.state === "active").length;
  const encrypted = info ? info.encrypted : session?.info.kind !== "sql" ? session?.info.encrypted : null;
  return (
    <footer className="flex h-6 shrink-0 items-center gap-3 overflow-hidden border-t bg-surface px-2 text-xs whitespace-nowrap text-muted">
      {session && tab ? (
        <>
          <span className="flex items-center gap-1.5">
            <EngineMark engine={engineOf(session)!} on={!session.lost} />
            <span className="text-foreground">{session.profile.name}</span>
          </span>
          {session.lost ? (
            <button type="button" className="flex items-center gap-1 text-bad hover:underline" title={session.lost} onClick={() => void connect(s.profiles.some((p) => p.profile.id === session.profile.id) ? session.profile.id : session.profile)}>
              <PlugZap className="size-3" />
              Connection lost. Reconnect
            </button>
          ) : (
            <span className="flex items-center gap-1">
              <CircleDot className="size-3 text-ok" aria-hidden />
              Connected
            </span>
          )}
          {encrypted !== null && encrypted !== undefined && (
            <Tip text={encrypted ? "The connection is encrypted" : "The connection is not encrypted"}>
              <span tabIndex={0} aria-label={encrypted ? "Encrypted" : "Not encrypted"}>
                {encrypted ? <Lock className="size-3 text-ok" /> : <LockOpen className="size-3 text-warn" />}
              </span>
            </Tip>
          )}
          {tab.database && <span>{tab.kind === "redis" ? `Database ${tab.database}` : tab.database}</span>}
          {tab.schema && tab.kind !== "mongo" && (
            <span>
              {info && !isMysql(info.engine) && "Schema "}
              {tab.schema}
            </span>
          )}
          {session.profile.environment === "production" && <Badge tone="bad">Production</Badge>}
          {session.profile.readOnly && <Badge>Read-only</Badge>}
          {tab.kind === "sql" && (tx.state === "none" ? <span>{(tab.autocommit ?? true) ? "Autocommit" : "No transaction"}</span> : <TxBadge since={tx.since} failed={tx.state === "failed"} limit={s.settings?.longTransactionSecs ?? 60} />)}
          {dirty > 0 && <Badge tone="warn">{dirty} not committed</Badge>}
        </>
      ) : (
        <span>{Object.keys(s.sessions).length ? "No connection in this tab" : "Not connected"}</span>
      )}
      <span className="ml-auto flex items-center gap-3 tabular-nums">
        {others > 0 && <span className="text-warn">{others === 1 ? "Another tab has an open transaction" : `${others} other tabs have open transactions`}</span>}
        {run?.running ? (
          <Elapsed since={run.startedAt} />
        ) : last ? (
          <span className="flex items-center gap-1 text-bad">
            <CircleAlert className="size-3" aria-hidden />
            {last.kind === "cancelled" ? "Cancelled" : "Failed"}
          </span>
        ) : ms !== undefined ? (
          <span>Finished in {duration(ms)}</span>
        ) : (
          tab?.kind === "sql" && session && <span>Ready</span>
        )}
      </span>
    </footer>
  );
}

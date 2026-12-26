
import { useState } from "react";
import { call, toAppError } from "@/lib/api";
import { databases } from "@/lib/meta";
import type { AppError, Info, Profile } from "@/lib/types";
import { Code, Facts, Note } from "@/components/common";
import { Button, Checkbox, Dialog, Field, Input } from "@/components/ui";
import { ask, changed, fail, loadProfiles, newQuery, openTab, patchRun, patchTab, setSession, sqlInfo, startDatabase, toast, useApp } from "@/store";

export interface Given {
  password?: string;
  sshSecret?: string;
}
interface HostKey {
  host: string;
  port: number;
  fingerprint: string;
  keyType: string;
  key: string;
  state: "unknown" | "changed" | "revoked";
}

function SecretDialog({ name, what, again, canSave, close }: { name: string; what: "password" | "ssh"; again: string; canSave: boolean; close: (v?: { value: string; remember: boolean }) => void }) {
  const [value, setValue] = useState("");
  const [remember, setRemember] = useState(false);
  return (
    <Dialog
      open
      onClose={() => close()}
      title={what === "password" ? `Password for ${name}` : `SSH password or key passphrase for ${name}`}
      description={again}
      footer={
        <>
          <Button onClick={() => close()}>Cancel</Button>
          <Button variant="primary" onClick={() => close({ value, remember })}>
            Connect
          </Button>
        </>
      }
    >
      <form
        className="flex flex-col gap-3"
        onSubmit={(e) => {
          e.preventDefault();
          close({ value, remember });
        }}
      >
        <Field label={what === "password" ? "Password" : "SSH password or passphrase"}>
          <Input autoFocus type="password" value={value} onChange={(e) => setValue(e.target.value)} />
        </Field>
        {canSave && (
          <Checkbox checked={remember} onCheckedChange={(v) => setRemember(v === true)}>
            Save in the system credential store
          </Checkbox>
        )}
      </form>
    </Dialog>
  );
}

function HostKeyDialog({ k, close }: { k: HostKey; close: (v?: boolean) => void }) {
  const bad = k.state !== "unknown";
  return (
    <Dialog
      open
      onClose={() => close(false)}
      title={k.state === "unknown" ? "Unknown SSH server" : k.state === "changed" ? "The SSH server's key has changed" : "This SSH key was revoked"}
      footer={
        <>
          <Button onClick={() => close(false)}>Do not connect</Button>
          {k.state === "unknown" && (
            <Button variant="primary" onClick={() => close(true)}>
              Trust and connect
            </Button>
          )}
        </>
      }
    >
      <div className="flex flex-col gap-3">
        <p className={bad ? "text-bad" : "text-muted"}>
          {k.state === "unknown"
            ? "BakuDB has not connected to this server before. Compare the fingerprint with one you got from its administrator."
            : k.state === "changed"
              ? "Someone could be intercepting the connection, or the server was set up again. BakuDB does not connect. If the change is expected, remove the old key from your known_hosts file first."
              : "The known_hosts file marks this key as revoked, so BakuDB does not connect."}
        </p>
        <Facts
          rows={[
            ["Server", `${k.host}:${k.port}`],
            ["Key type", k.keyType],
          ]}
        />
        <Code>{k.fingerprint}</Code>
      </div>
    </Dialog>
  );
}

/**
 * Runs something that connects. Asks for a missing password, and whether to trust an unknown host key,
 * then tries again. Returns `undefined` if the user gave up.
 */
export async function withSecrets<T>(profile: Pick<Profile, "name" | "id">, given: Given, canSave: boolean, work: (given: Given, remember: boolean) => Promise<T>): Promise<T | undefined> {
  let remember = false;
  const tried: Given = { ...given };
  for (;;) {
    try {
      return await work(tried, remember);
    } catch (e) {
      const err: AppError = toAppError(e);
      if (err.kind === "needsSecret") {
        const what = (err.data as { secret?: string } | undefined)?.secret === "ssh" ? "ssh" : "password";
        const field = what === "ssh" ? "sshSecret" : "password";
        const r = await ask<{ value: string; remember: boolean }>((close) => <SecretDialog name={profile.name || "this connection"} what={what} again={err.message} canSave={canSave} close={close} />);
        if (!r) return undefined;
        tried[field] = r.value;
        remember ||= r.remember;
      } else if (err.kind === "hostKey") {
        const k = err.data as HostKey;
        const ok = await ask<boolean>((close) => <HostKeyDialog k={k} close={close} />);
        if (!ok) return undefined;
        await call("host_trust", { host: k.host, port: k.port, key: k.key });
      } else throw err;
    }
  }
}

/** Opens a saved profile by its id, or an unsaved one. Returns the id of the connection. */
export async function connect(target: string | Profile, given: Given = {}): Promise<string | undefined> {
  const saved = typeof target === "string";
  const profile = saved ? useApp.getState().profiles.find((p) => p.profile.id === target)?.profile : target;
  if (!profile) return undefined;
  if (useApp.getState().connecting[profile.id]) return undefined;
  const busy = (on: boolean) => useApp.setState((s) => ({ connecting: { ...s.connecting, [profile.id]: on } }));
  busy(true);
  try {
    const r = await withSecrets(profile, given, saved, (g, remember) =>
      call<{ profile: Profile; info: Info; warning: string | null }>("connection_open", {
        id: saved ? target : null,
        profile: saved ? null : target,
        password: g.password ?? null,
        sshSecret: g.sshSecret ?? null,
        remember,
      }),
    );
    if (!r) return undefined;
    const id = r.profile.id;
    setSession(id, { profile: r.profile, info: r.info });
    changed(id);
    // Sessions of editor tabs start anew, and tabs that were open without a database get one.
    const info = r.info.kind === "sql" ? r.info : undefined;
    for (const t of useApp.getState().tabs.filter((t) => t.profileId === id && t.kind === "sql")) {
      if (useApp.getState().runs[t.id]) patchRun(t.id, { tx: { state: "none", since: null } });
      if (info && !t.database && startDatabase(info)) patchTab(t.id, { database: startDatabase(info), schema: t.schema || info.defaultSchema || "" });
    }
    if (r.warning) toast("info", r.warning);
    void loadProfiles();
    return id;
  } catch (e) {
    fail(e);
    return undefined;
  } finally {
    busy(false);
  }
}

/** Connects, and shows what the server has. */
export async function openConnection(id: string, given: Given = {}) {
  const s = useApp.getState();
  if (!s.sessions[id] && !(await connect(id, given))) return;
  useApp.setState({ section: "explorer" });
  const session = useApp.getState().sessions[id]!;
  if (useApp.getState().tabs.some((t) => t.profileId === id)) return;
  if (session.info.kind === "redis") openTab({ kind: "redis", title: session.profile.name, profileId: id, database: String(session.profile.database || "0") });
  else if (session.info.kind === "sql") newQuery({ profileId: id });
}

export async function disconnect(id: string) {
  const s = useApp.getState();
  const open = s.tabs.filter((t) => t.profileId === id && s.runs[t.id]?.tx.state === "active");
  if (open.length) {
    const ok = await ask<boolean>((close) => (
      <Dialog
        open
        onClose={() => close(false)}
        title="Disconnect with an open transaction?"
        footer={
          <>
            <Button onClick={() => close(false)}>Cancel</Button>
            <Button variant="primary" onClick={() => close(true)}>
              Roll back and disconnect
            </Button>
          </>
        }
      >
        <p className="text-muted">{open.map((t) => t.title).join(", ")} did not commit yet. The server rolls these changes back when the connection closes.</p>
      </Dialog>
    ));
    if (!ok) return;
  }
  await call("connection_close", { id }).catch(fail);
  setSession(id, null);
  useApp.setState((s) => ({ runs: Object.fromEntries(Object.entries(s.runs).filter(([t]) => s.tabs.find((x) => x.id === t)?.profileId !== id)) }));
}

/** Notes about the server and how safe the connection is */
export function ConnectionFacts({ info, ms }: { info: Info; ms?: number }) {
  const sql = info.kind === "sql" ? info : undefined;
  return (
    <div className="flex flex-col gap-2">
      <Facts
        rows={[
          ["Server", `${sql ? "" : info.kind === "redis" ? "Redis " : "MongoDB "}${info.version}`],
          sql?.user ? ["User", `${sql.user}${sql.superuser ? " (superuser)" : ""}`] : null,
          info.kind === "redis" && ["Mode", `${info.mode}, ${info.role}`],
          info.kind === "mongodb" && ["Topology", info.topology],
          info.kind !== "sql" || info.encrypted !== null ? ["Encryption", info.encrypted ? "On" : <span className="text-warn">Off</span>] : null,
          sql?.readOnly ? ["Access", "Read-only session"] : null,
          ms !== undefined && ["Connected in", `${Math.round(ms)} ms`],
        ]}
      />
      {info.notes.map((n) => (
        <Note key={n}>{n}</Note>
      ))}
    </div>
  );
}

/** Names for the database chooser of a tab. Empty if the engine has only one. */
export async function databaseNames(id: string) {
  const info = sqlInfo(useApp.getState().sessions[id]);
  return info?.capabilities.databases ? databases(id) : [];
}

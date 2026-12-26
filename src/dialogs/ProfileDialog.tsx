import { FolderOpen, Link2, PlugZap } from "lucide-react";
import { useState } from "react";
import { ErrorNote, Note } from "@/components/common";
import { Button, Checkbox, Dialog, Field, IconButton, Input, NumberInput, Select, Tabs, TabsContent, TabsList, Textarea } from "@/components/ui";
import { call, toAppError } from "@/lib/api";
import { ENGINES } from "@/lib/format";
import { emptyProfile, hostHint, usualTls } from "@/lib/profile";
import type { AppError, Engine, Info, Profile, SavedProfile, SshConfig, TlsConfig, TlsMode } from "@/lib/types";
import { ask, attempt, loadProfiles, useApp } from "@/store";
import { connect, ConnectionFacts, openConnection, withSecrets, type Given } from "./connect";

const TLS: { value: TlsMode; label: string }[] = [
  { value: "verify", label: "Verify certificate and host name" },
  { value: "verifyCa", label: "Verify certificate only" },
  { value: "require", label: "Encrypt without verification" },
  { value: "prefer", label: "Encrypt if the server can" },
  { value: "disable", label: "Do not encrypt" },
];

export const pickFile = (title: string, mode: "open" | "save" | "folder" = "open", name = "", filters: [string, string[]][] = []) => attempt(call<string | null>("file_pick", { request: { title, mode, name, filters } }));

export function FileInput({ label, value, onChange, hint, placeholder, title }: { label: string; value: string | null; onChange: (v: string) => void; hint?: string; placeholder?: string; title?: string }) {
  return (
    <div className="flex items-end gap-1.5">
      <Field label={label} hint={hint} className="flex-1">
        <Input value={value ?? ""} placeholder={placeholder} onChange={(e) => onChange(e.target.value)} />
      </Field>
      <IconButton
        label={`Choose: ${label}`}
        variant="default"
        className={hint ? "mb-5" : ""}
        onClick={async () => {
          const p = await pickFile(title ?? label);
          if (p) onChange(p);
        }}
      >
        <FolderOpen />
      </IconButton>
    </div>
  );
}

function Body({ saved, quick, close }: { saved?: SavedProfile; quick: boolean; close: (id?: string) => void }) {
  const groups = useApp((s) => s.groups);
  const [p, setP] = useState<Profile>(() => saved?.profile ?? { ...emptyProfile(), tls: { ...emptyProfile().tls, mode: "prefer" } });
  const [url, setUrl] = useState("");
  const [urlError, setUrlError] = useState<string | null>(null);
  const [password, setPassword] = useState("");
  const [ssh, setSsh] = useState("");
  const [keep, setKeep] = useState(true);
  const [forget, setForget] = useState(false);
  const [tab, setTab] = useState("general");
  const [error, setError] = useState<AppError | null>(null);
  const [tested, setTested] = useState<{ info: Info; ms: number } | null>(null);
  const [busy, setBusy] = useState<"test" | "save" | null>(null);
  const [tlsChosen, setTlsChosen] = useState(Boolean(saved));

  const change = (c: Partial<Profile>) => {
    setTested(null);
    setError(null);
    setP((old) => {
      const n = { ...old, ...c };
      if (!tlsChosen && ("host" in c || "socket" in c)) n.tls = { ...n.tls, mode: usualTls(n) };
      return n;
    });
  };
  const tls = (c: Partial<TlsConfig>) => {
    if (c.mode) setTlsChosen(true);
    change({ tls: { ...p.tls, ...c } });
  };
  const tunnel = (c: Partial<SshConfig>) => p.ssh && change({ ssh: { ...p.ssh, ...c } });
  const setEngine = (engine: Engine) => {
    const d = emptyProfile(engine);
    const old = emptyProfile(p.engine);
    change({ engine, port: p.port === old.port || p.port === 0 ? d.port : p.port, username: p.username === old.username ? d.username : p.username, database: p.database === old.database ? d.database : p.database });
  };
  const readUrl = async (text: string) => {
    setUrl(text);
    setUrlError(null);
    if (!text.includes("://")) return;
    try {
      const r = await call<{ profile: Profile; password: string | null }>("url_parse", { url: text.trim() });
      setTlsChosen(true);
      setTested(null);
      setError(null);
      setP((old) => ({ ...r.profile, id: old.id, name: old.name, groupId: old.groupId, favorite: old.favorite, environment: old.environment, notes: old.notes, readOnly: old.readOnly }));
      if (r.password) setPassword(r.password);
      // The address is taken over, so its password does not have to stay on screen.
      setUrl("");
    } catch (e) {
      setUrlError(toAppError(e).message);
    }
  };

  const given: Given = { ...(password || !saved?.hasPassword ? { password: password || undefined } : {}), ...(ssh ? { sshSecret: ssh } : {}) };
  const run = async (what: "test" | "save", work: () => Promise<void>) => {
    setBusy(what);
    setError(null);
    try {
      await work();
    } catch (e) {
      setError(toAppError(e));
    }
    setBusy(null);
  };
  const test = () =>
    run("test", async () => {
      setTested(null);
      const r = await withSecrets(p, given, false, (g) => call<{ info: Info; ms: number }>("connection_test", { profile: p, password: g.password ?? null, sshSecret: g.sshSecret ?? null }));
      if (r) setTested(r);
    });
  const save = (open: boolean) =>
    run("save", async () => {
      if (quick) {
        const id = await connect({ ...p, name: p.name || p.file || p.host }, given);
        if (id) close(id);
        return;
      }
      const r = await call<SavedProfile>("profile_save", {
        profile: p,
        password: forget ? "" : keep && password ? password : null,
        sshSecret: forget ? "" : keep && ssh ? ssh : null,
      });
      await loadProfiles();
      close(r.profile.id);
      if (open) void openConnection(r.profile.id, given);
    });

  const lite = p.engine === "sqlite";
  const hint = lite ? null : hostHint(p.host, p.port);
  const title = quick ? "Quick connect" : saved ? "Edit connection" : "New connection";
  return (
    <Dialog
      open
      onClose={() => close()}
      title={title}
      description={quick ? "Nothing about this connection is saved." : undefined}
      size="lg"
      footer={
        <>
          <Button className="mr-auto" busy={busy === "test"} onClick={() => void test()}>
            <PlugZap />
            Test connection
          </Button>
          <Button onClick={() => close()}>Cancel</Button>
          {!quick && (
            <Button busy={busy === "save"} onClick={() => void save(false)}>
              Save
            </Button>
          )}
          <Button variant="primary" disabled={busy !== null} onClick={() => void save(true)}>
            {quick ? "Connect" : "Save and connect"}
          </Button>
        </>
      }
    >
      <Tabs value={tab} onValueChange={setTab}>
        <TabsList
          className="-mx-4 -mt-3 mb-3"
          items={[
            { value: "general", label: "General" },
            ...(lite
              ? []
              : [
                  { value: "tls", label: "Encryption" },
                  { value: "ssh", label: "SSH tunnel" },
                ]),
            { value: "options", label: "Options" },
          ]}
        />
        <TabsContent value="general" className="flex flex-col gap-3">
          <div className="grid grid-cols-2 gap-3">
            <Field label="Database system">
              <Select label="Database system" value={p.engine} onChange={(v) => setEngine(v as Engine)} options={Object.entries(ENGINES).map(([value, e]) => ({ value, label: e.label }))} />
            </Field>
            <Field label="Name">
              <Input value={p.name} placeholder="Shown in the list of connections" onChange={(e) => change({ name: e.target.value })} />
            </Field>
          </div>
          <Field label="Connection URL" error={urlError} hint="Optional. Paste a URL to fill in the form.">
            <div className="relative">
              <Link2 className="absolute top-1.5 left-2 size-4 text-faint" aria-hidden />
              <Input className="pl-8" value={url} placeholder={lite ? "sqlite:///path/to/file.db" : `${p.engine}://user:password@host:${ENGINES[p.engine].port}/database`} onChange={(e) => void readUrl(e.target.value)} />
            </div>
          </Field>
          {lite ? (
            <div className="flex items-end gap-1.5">
              <div className="flex-1">
                <FileInput label="Database file" title="Open an SQLite database" value={p.file} onChange={(file) => change({ file })} />
              </div>
              <Button
                onClick={async () => {
                  const path = await pickFile("New SQLite database", "save", "database.sqlite");
                  // An empty file is a valid, empty database.
                  if (path && (await attempt(call("file_save", { path, content: "", base64: false }))) !== undefined) change({ file: path });
                }}
              >
                New file
              </Button>
            </div>
          ) : (
            <>
              <div className="grid grid-cols-[1fr_7rem] gap-3">
                <Field label="Host">
                  <Input value={p.host} disabled={p.socket !== null} onChange={(e) => change({ host: e.target.value })} />
                </Field>
                <Field label="Port">
                  <NumberInput aria-label="Port" className="w-full" min={0} max={65535} value={p.port} disabled={p.socket !== null} onCommit={(port) => change({ port })} />
                </Field>
              </div>
              <div className="grid grid-cols-2 gap-3">
                <Field label="User">
                  <Input value={p.username} onChange={(e) => change({ username: e.target.value })} />
                </Field>
                <Field label="Password">
                  <Input type="password" value={password} disabled={forget} placeholder={saved?.hasPassword ? "Saved in the credential store" : ""} onChange={(e) => setPassword(e.target.value)} />
                </Field>
              </div>
              <div className="grid grid-cols-2 items-end gap-3">
                <Field label={p.engine === "redis" ? "Database number" : "Database"}>
                  <Input value={p.database} placeholder={p.engine === "postgres" ? "Same as the user" : p.engine === "redis" ? "0" : "Optional"} onChange={(e) => change({ database: e.target.value })} />
                </Field>
                {!quick && (
                  <div className="flex flex-col gap-1.5 pb-1">
                    <Checkbox checked={keep && !forget} disabled={forget} onCheckedChange={(v) => setKeep(v === true)}>
                      Save the password in the system credential store
                    </Checkbox>
                    {(saved?.hasPassword || saved?.hasSshSecret) && (
                      <Checkbox checked={forget} onCheckedChange={(v) => setForget(v === true)}>
                        Forget the saved password
                      </Checkbox>
                    )}
                  </div>
                )}
              </div>
              {hint && <Note>{hint}</Note>}
            </>
          )}
          <div className="flex flex-wrap gap-x-6 gap-y-2">
            <Checkbox checked={p.readOnly} onCheckedChange={(v) => change({ readOnly: v === true })}>
              Read-only
            </Checkbox>
            <Checkbox checked={p.environment === "production"} onCheckedChange={(v) => change({ environment: v === true ? "production" : "" })}>
              Production: mark clearly, and confirm every change
            </Checkbox>
          </div>
        </TabsContent>
        <TabsContent value="tls" className="flex flex-col gap-3">
          <Field label="Encryption">
            <Select label="Encryption" value={p.tls.mode} onChange={(v) => tls({ mode: v as TlsMode })} options={TLS} />
          </Field>
          {(p.tls.mode === "require" || p.tls.mode === "prefer") && <Note tone="warn">The certificate is not checked, so someone between you and the server could read and change everything.</Note>}
          {p.tls.mode === "disable" && <Note tone="warn">The password and all data are sent without encryption. Use this only on your own computer or through an SSH tunnel.</Note>}
          {p.tls.mode !== "disable" && (
            <>
              <FileInput label="CA certificate" hint="Leave empty to trust the certificates of your system." value={p.tls.caFile} onChange={(caFile) => tls({ caFile })} />
              <FileInput label="Client certificate" value={p.tls.certFile} onChange={(certFile) => tls({ certFile })} />
              <FileInput label="Client key" hint="PEM format, without a passphrase." value={p.tls.keyFile} onChange={(keyFile) => tls({ keyFile })} />
            </>
          )}
        </TabsContent>
        <TabsContent value="ssh" className="flex flex-col gap-3">
          <Checkbox checked={p.ssh !== null} onCheckedChange={(v) => change({ ssh: v === true ? { host: "", port: 22, username: "", auth: "agent", keyFile: null } : null })}>
            Connect through an SSH server
          </Checkbox>
          {p.ssh && (
            <>
              <div className="grid grid-cols-[1fr_7rem] gap-3">
                <Field label="SSH host">
                  <Input value={p.ssh.host} onChange={(e) => tunnel({ host: e.target.value })} />
                </Field>
                <Field label="SSH port">
                  <NumberInput aria-label="SSH port" className="w-full" min={1} max={65535} value={p.ssh.port} onCommit={(port) => tunnel({ port })} />
                </Field>
              </div>
              <div className="grid grid-cols-2 gap-3">
                <Field label="SSH user">
                  <Input value={p.ssh.username} onChange={(e) => tunnel({ username: e.target.value })} />
                </Field>
                <Field label="Sign in with">
                  <Select
                    label="Sign in with"
                    value={p.ssh.auth}
                    onChange={(v) => tunnel({ auth: v as SshConfig["auth"] })}
                    options={[
                      { value: "agent", label: "SSH agent" },
                      { value: "key", label: "Private key" },
                      { value: "password", label: "Password" },
                    ]}
                  />
                </Field>
              </div>
              {p.ssh.auth === "key" && <FileInput label="Private key" value={p.ssh.keyFile} placeholder="~/.ssh/id_ed25519" onChange={(keyFile) => tunnel({ keyFile })} />}
              {p.ssh.auth !== "agent" && (
                <Field label={p.ssh.auth === "key" ? "Key passphrase" : "SSH password"}>
                  <Input type="password" value={ssh} disabled={forget} placeholder={saved?.hasSshSecret ? "Saved in the credential store" : p.ssh.auth === "key" ? "Empty if the key has none" : ""} onChange={(e) => setSsh(e.target.value)} />
                </Field>
              )}
              <Note>The host and port under General are then reached from the SSH server. The tunnel listens on this computer only.</Note>
            </>
          )}
        </TabsContent>
        <TabsContent value="options" className="flex flex-col gap-3">
          <div className="grid grid-cols-3 gap-3">
            <Field label="Connect timeout (s)">
              <NumberInput aria-label="Connect timeout" className="w-full" min={1} max={300} value={p.connectTimeoutSecs} onCommit={(connectTimeoutSecs) => change({ connectTimeoutSecs })} />
            </Field>
            <Field label="Query timeout (s)" hint="0 means no limit.">
              <NumberInput aria-label="Query timeout" className="w-full" min={0} max={86400} value={p.queryTimeoutSecs} onCommit={(queryTimeoutSecs) => change({ queryTimeoutSecs })} />
            </Field>
            <Field label="Connections" hint="For browsing, and again for editor tabs.">
              <NumberInput aria-label="Connections" className="w-full" min={1} max={20} value={p.maxConnections} onCommit={(maxConnections) => change({ maxConnections })} />
            </Field>
          </div>
          {["postgres", "mysql", "mariadb", "redis"].includes(p.engine) && (
            <FileInput
              label={p.engine === "postgres" ? "Socket directory" : "Unix socket"}
              hint="Used instead of host and port. Not available on Windows."
              placeholder={p.engine === "postgres" ? "/var/run/postgresql" : p.engine === "redis" ? "/run/redis/redis.sock" : "/var/run/mysqld/mysqld.sock"}
              value={p.socket}
              onChange={(v) => change({ socket: v || null })}
            />
          )}
          {p.engine === "mongodb" && (
            <Field label="URI options" hint="For example authSource=admin&replicaSet=rs0">
              <Input value={p.options} onChange={(e) => change({ options: e.target.value })} />
            </Field>
          )}
          {!quick && (
            <Field label="Group">
              <Select label="Group" value={p.groupId ?? ""} onChange={(v) => change({ groupId: v || null })} options={[{ value: "", label: "No group" }, ...groups.map((g) => ({ value: g.id, label: g.name }))]} />
            </Field>
          )}
          <Field label="Notes">
            <Textarea value={p.notes} onChange={(e) => change({ notes: e.target.value })} />
          </Field>
        </TabsContent>
      </Tabs>
      {(error || tested) && (
        <div className="mt-3" aria-live="polite">
          {error && <ErrorNote error={error} />}
          {tested && (
            <div className="rounded border border-ok/40 bg-ok/8 px-3 py-2">
              <p className="mb-1.5 font-medium text-ok">The connection works</p>
              <ConnectionFacts info={tested.info} ms={tested.ms} />
            </div>
          )}
        </div>
      )}
    </Dialog>
  );
}
export const editProfile = (saved?: SavedProfile) => ask<string>((close) => <Body saved={saved} quick={false} close={close} />);
export const quickConnect = () => ask<string>((close) => <Body quick close={close} />);

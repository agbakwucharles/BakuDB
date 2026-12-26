import { Archive, FolderOpen, RotateCcw } from "lucide-react";
import { useState } from "react";
import { Code, ErrorNote, Facts, Note, Notes, Panel, Result, SearchInput, Table } from "@/components/common";
import { Badge, Button, Checkbox, Field, Input, Select, Tabs, TabsContent, TabsList } from "@/components/ui";
import { JobProgress, useJob } from "@/dialogs/ExportDialog";
import { pickFile } from "@/dialogs/ProfileDialog";
import { ScriptOutcome } from "@/dialogs/ScriptDialog";
import { call, toAppError } from "@/lib/api";
import { baseName, bytes, dateTime, duration, plural } from "@/lib/format";
import * as meta from "@/lib/meta";
import { isMysql } from "@/lib/sql";
import type { AppError, BackupDone, BackupItem, Content, Engine, Inspection, Restored, Tool } from "@/lib/types";
import { useAsync } from "@/lib/useAsync";
import { cn } from "@/lib/utils";
import { attempt, changed, engineOf, openTab, sqlInfo, touchLists, useApp, type Tab } from "@/store";

const CONTENT: { value: Content; label: string }[] = [
  { value: "full", label: "Structure and data" },
  { value: "schemaOnly", label: "Structure only" },
  { value: "dataOnly", label: "Data only" },
];
const FORMATS: Partial<Record<Engine, { value: string; label: string; extension: string }[]>> = {
  postgres: [
    { value: "custom", label: "PostgreSQL archive (compressed)", extension: "dump" },
    { value: "sql", label: "SQL script", extension: "sql" },
  ],
  mysql: [{ value: "sql", label: "SQL script", extension: "sql" }],
  mariadb: [{ value: "sql", label: "SQL script", extension: "sql" }],
  sqlite: [
    { value: "sqlite", label: "Copy of the database", extension: "sqlite" },
    { value: "sql", label: "SQL script", extension: "sql" },
  ],
};
const stamp = () => dateTime(Date.now()).replace(/\D+/g, "-");

function Tools({ engine }: { engine: Engine }) {
  const settings = useApp((s) => s.settings);
  const q = useAsync(`${engine}/${settings?.postgresTools}/${settings?.mysqlTools}`, () => call<Tool[]>("backup_tools", { engine }));
  if (engine === "sqlite") return <Note>SQLite databases are copied while they are in use. No other program is needed.</Note>;
  return (
    <Result of={q}>
      {(list) =>
        list.length ? (
          <Facts rows={list.map((t) => [t.name, <span key={t.path} title={t.path}>{t.version} <span className="text-xs text-faint">{t.path}</span></span>])} />
        ) : (
          <ErrorNote error={`The command line tools of ${engine === "postgres" ? "PostgreSQL (pg_dump, pg_restore)" : "MySQL or MariaDB (mysqldump)"} were not found on this computer.`}>
            <Button size="sm" className="mt-2" onClick={() => openTab({ kind: "settings", title: "Settings", profileId: null })}>
              Choose their folder in the settings
            </Button>
          </ErrorNote>
        )
      }
    </Result>
  );
}

function Backup({ tab, engine }: { tab: Tab; engine: Engine }) {
  const id = tab.profileId!;
  const { database } = tab;
  const session = useApp((s) => s.sessions[id]);
  const info = sqlInfo(session);
  const formats = FORMATS[engine] ?? [];
  const [content, setContent] = useState<Content>("full");
  const [format, setFormat] = useState(formats[0]?.value ?? "sql");
  const [scope, setScope] = useState<"all" | "schemas" | "tables">("all");
  const [schemas, setSchemas] = useState<string[]>([]);
  const [schema, setSchema] = useState(isMysql(engine) ? database : (info?.defaultSchema ?? "main"));
  const [tables, setTables] = useState<[string, string][]>([]);
  const [search, setSearch] = useState("");
  const [done, setDone] = useState<{ r: BackupDone; path: string } | null>(null);
  const job = useJob();
  const names = useAsync(engine === "postgres" ? `${id}/${database}` : null, () => meta.schemas(id, database));
  const list = useAsync(scope === "tables" ? `${id}/${database}/${schema}` : null, () => meta.objects(id, database, schema, "table"));
  const copy = format === "sqlite";
  const own = (names.data ?? []).filter((s) => !s.system).map((s) => s.name);
  const base = (engine === "sqlite" ? baseName(session?.profile.file ?? "database").replace(/\.\w+$/, "") : database || session?.profile.database || "database").replace(/[^\w.-]+/g, "_");
  const run = async () => {
    const f = formats.find((x) => x.value === format)!;
    const path = await pickFile("Save backup", "save", `${base}-${stamp()}.${f.extension}`);
    if (!path) return;
    setDone(null);
    const options = { content: copy ? "full" : content, format, schemas: !copy && scope === "schemas" ? schemas : [], tables: !copy && scope === "tables" ? tables : [], toolDir: null };
    const r = await job.start((j) => call<BackupDone>("backup_run", { id, database, options, path, job: j }));
    touchLists();
    if (r) setDone({ r, path });
  };
  const missing = !copy && ((scope === "schemas" && !schemas.length) || (scope === "tables" && !tables.length));
  return (
    <div className="flex max-w-3xl flex-col gap-3 p-3">
      <Panel title="What to back up">
        <div className="flex flex-col gap-3">
          <Facts rows={[["Connection", session?.profile.name], ["Database", engine === "sqlite" ? session?.profile.file : database || session?.profile.database]]} />
          <div className="grid grid-cols-2 gap-3">
            <Field label="Format">
              <Select label="Format" value={format} onChange={setFormat} options={formats} />
            </Field>
            {!copy && (
              <Field label="Content">
                <Select label="Content" value={content} onChange={(v) => setContent(v as Content)} options={CONTENT} />
              </Field>
            )}
          </div>
          {!copy && (
            <Field label="Scope">
              <Select label="Scope" value={scope} onChange={(v) => setScope(v as typeof scope)} options={[{ value: "all", label: "The whole database" }, ...(engine === "postgres" ? [{ value: "schemas", label: "Only some schemas" }] : []), { value: "tables", label: "Only some tables" }]} />
            </Field>
          )}
          {!copy && scope === "schemas" && (
            <div className="flex flex-wrap gap-x-4 gap-y-1.5">
              {own.map((s) => (
                <Checkbox key={s} checked={schemas.includes(s)} onCheckedChange={(v) => setSchemas(v === true ? [...schemas, s] : schemas.filter((x) => x !== s))}>
                  {s}
                </Checkbox>
              ))}
            </div>
          )}
          {!copy && scope === "tables" && (
            <div className="flex flex-col gap-2">
              <div className="flex gap-2">
                {engine === "postgres" && <Select label="Schema" value={schema} onChange={setSchema} options={[...new Set([schema, ...own])].map((s) => ({ value: s, label: s }))} />}
                <SearchInput label="Search tables" value={search} onChange={setSearch} className="flex-1" />
              </div>
              <div className="max-h-52 overflow-y-auto rounded border border-border p-2">
                <Result of={list}>
                  {(all) => (
                    <div className="grid grid-cols-2 gap-1.5">
                      {all
                        .filter((t) => t.name.toLowerCase().includes(search.toLowerCase()))
                        .map((t) => {
                          const on = tables.some(([s, n]) => s === schema && n === t.name);
                          return (
                            <Checkbox key={t.name} checked={on} onCheckedChange={(v) => setTables(v === true ? [...tables, [schema, t.name]] : tables.filter(([s, n]) => s !== schema || n !== t.name))}>
                              {t.name}
                            </Checkbox>
                          );
                        })}
                    </div>
                  )}
                </Result>
              </div>
              <span className="text-xs text-muted">{plural(tables.length, "table")} chosen. Objects they depend on are not included.</span>
            </div>
          )}
        </div>
      </Panel>
      <Panel title="Tools on this computer">
        <Tools engine={engine} />
      </Panel>
      <div className="flex items-center gap-2">
        {job.running ? (
          <Button onClick={job.cancel}>Cancel</Button>
        ) : (
          <Button variant="primary" disabled={missing} onClick={() => void run()}>
            <Archive />
            Back up
          </Button>
        )}
      </div>
      {job.running && <JobProgress job={job} unit={copy ? "pages" : "bytes"} />}
      {job.error && <ErrorNote error={job.error} />}
      {done && (
        <Panel title="Backup finished">
          <Facts rows={[["File", done.path], ["Size", bytes(done.r.bytes)], ["Written by", done.r.tool]]} />
          <Notes list={done.r.notes} tone="warn" className="mt-2" />
          <p className="mt-2 text-xs text-muted">The file is not encrypted. Keep it where only the right people can read it.</p>
        </Panel>
      )}
    </div>
  );
}

function Restore({ tab, engine }: { tab: Tab; engine: Engine }) {
  const id = tab.profileId!;
  const { database } = tab;
  const session = useApp((s) => s.sessions[id]);
  const lists = useApp((s) => s.lists);
  const history = useAsync(`${lists}`, () => call<BackupItem[]>("backups_list"));
  const [file, setFile] = useState<{ path: string; about: Inspection } | null>(null);
  const [error, setError] = useState<AppError | null>(null);
  const [busy, setBusy] = useState(false);
  const [o, setO] = useState({ content: "full" as Content, clean: false, noOwner: false, noPrivileges: false, singleTransaction: true, stopOnError: true, encoding: "utf-8" });
  const [typed, setTyped] = useState("");
  const [done, setDone] = useState<Restored | null>(null);
  const job = useJob();
  const target = useAsync(file ? `${id}/${database}/${file.path}/${done ? 1 : 0}` : null, () => call<[string, number]>("restore_target", { id, database }));
  const open = async (path: string | null | undefined) => {
    if (!path) return;
    setBusy(true);
    setError(null);
    setDone(null);
    setTyped("");
    try {
      setFile({ path, about: await call<Inspection>("backup_inspect", { path }) });
    } catch (e) {
      setFile(null);
      setError(toAppError(e));
    }
    setBusy(false);
  };
  const about = file?.about;
  const fits = !about || (about.format === "sql" ? true : about.engine === engine);
  const custom = about?.format === "custom";
  const name = target.data?.[0] ?? "";
  const readOnly = session?.profile.readOnly;
  const run = async () => {
    const r = await job.start((j) => call<Restored>("restore_run", { id, database, format: about!.format, path: file!.path, options: { ...o, toolDir: null }, confirm: typed, job: j }));
    setTyped("");
    touchLists();
    changed(id);
    if (r) setDone(r);
  };
  const usable = (history.data ?? []).filter((b) => b.kind === "backup" && b.status === "done" && b.exists);
  return (
    <div className="flex max-w-3xl flex-col gap-3 p-3">
      <Panel
        title="Backup to restore"
        actions={
          <Button size="sm" busy={busy} disabled={job.running} onClick={() => void pickFile("Open a backup").then(open)}>
            <FolderOpen />
            Choose file
          </Button>
        }
      >
        {about && file ? (
          <div className="flex flex-col gap-2">
            <Facts rows={[["File", file.path], ["Kind", about.format === "custom" ? "PostgreSQL archive" : about.format === "sqlite" ? "SQLite database" : "SQL script"], ["Size", bytes(about.bytes)]]} />
            {about.about.length > 0 && <Code className="max-h-32 whitespace-pre-wrap">{about.about.join("\n")}</Code>}
            {about.entries.length > 0 && (
              <details open>
                <summary className="cursor-default text-xs font-medium text-muted">Contents{about.more ? " (the beginning)" : ""}</summary>
                <Code className="mt-1 max-h-56">{about.entries.join("\n")}</Code>
              </details>
            )}
          </div>
        ) : (
          <div className="flex flex-col gap-1">
            <p className="text-xs text-muted">Choose a file, or one of your backups:</p>
            {usable.slice(0, 8).map((b) => (
              <button key={b.id} type="button" className="flex items-center gap-2 rounded px-2 py-1 text-left hover:bg-raised" onClick={() => void attempt(call<string>("backup_reopen", { entry: b.id })).then(open)}>
                <span className="truncate">{baseName(b.path)}</span>
                <span className="ml-auto shrink-0 text-xs text-faint tabular-nums">
                  {b.profileName}, {dateTime(b.startedAt)}
                </span>
              </button>
            ))}
            {!usable.length && <span className="text-xs text-faint">No backups were made on this computer yet.</span>}
          </div>
        )}
      </Panel>
      {error && <ErrorNote error={error} />}
      {about && !fits && <ErrorNote error={`This backup belongs to another kind of database and cannot be restored into ${session?.profile.name}.`} />}
      {about && fits && (
        <>
          <Panel title="Options">
            <div className="flex flex-col gap-2">
              {custom && (
                <Field label="Content">
                  <Select label="Content" value={o.content} onChange={(v) => setO({ ...o, content: v as Content })} options={CONTENT} />
                </Field>
              )}
              {about.format === "sqlite" ? (
                <p className="text-muted">The whole destination is replaced by the backup.</p>
              ) : (
                <>
                  <Checkbox checked={o.singleTransaction} onCheckedChange={(v) => setO({ ...o, singleTransaction: v === true })}>
                    All or nothing: an error undoes everything{isMysql(engine) && ", except for changes to the structure, which MySQL commits at once"}
                  </Checkbox>
                  <Checkbox checked={o.stopOnError || o.singleTransaction} disabled={o.singleTransaction} onCheckedChange={(v) => setO({ ...o, stopOnError: v === true })}>
                    Stop at the first error
                  </Checkbox>
                </>
              )}
              {custom && (
                <>
                  <Checkbox checked={o.clean} onCheckedChange={(v) => setO({ ...o, clean: v === true })}>
                    Delete existing objects of the backup first
                  </Checkbox>
                  <Checkbox checked={o.noOwner} onCheckedChange={(v) => setO({ ...o, noOwner: v === true })}>
                    Leave out owners, so everything belongs to you
                  </Checkbox>
                  <Checkbox checked={o.noPrivileges} onCheckedChange={(v) => setO({ ...o, noPrivileges: v === true })}>
                    Leave out privileges
                  </Checkbox>
                </>
              )}
            </div>
          </Panel>
          <Panel title="Destination" className={cn((target.data?.[1] ?? 0) > 0 && "border-warn/60")}>
            <Result of={target}>
              {([dest, n]) => (
                <div className="flex flex-col gap-3">
                  <Facts rows={[["Connection", <span key="c" className="flex items-center gap-1.5">{session?.profile.name}{session?.profile.environment === "production" && <Badge tone="bad">production</Badge>}</span>], ["Database", dest], ["Tables in it now", String(n)]]} />
                  {n > 0 && <Note tone="warn">{about.format === "sqlite" ? "Everything in this database will be overwritten." : o.clean && custom ? "Existing tables that are also in the backup will be deleted, with their rows." : "This database is not empty. Existing objects can make the restore fail, or the rows can be added to theirs."} Make a backup of it first if you may need it again.</Note>}
                  {readOnly ? (
                    <Note tone="warn">This connection is read-only, so nothing can be restored into it.</Note>
                  ) : (
                    <label className="flex flex-col gap-1">
                      <span className="text-xs text-muted">
                        Type <strong className="selectable text-foreground">{dest}</strong> to confirm the destination
                      </span>
                      <Input value={typed} disabled={job.running} onChange={(e) => setTyped(e.target.value)} />
                    </label>
                  )}
                </div>
              )}
            </Result>
          </Panel>
          <div>
            {job.running ? (
              <Button onClick={job.cancel}>Cancel</Button>
            ) : (
              <Button variant="primary" disabled={readOnly || !name || typed.trim() !== name} onClick={() => void run()}>
                <RotateCcw />
                Restore
              </Button>
            )}
          </div>
          {job.running && <JobProgress job={job} unit={about.format === "sqlite" ? "pages" : "bytes"} />}
          {job.error && <ErrorNote error={job.error} />}
          {done && <ScriptOutcome statements={done.statements} errors={done.errors} partial={done.partial} />}
          {done && <Notes list={done.notes} tone="warn" />}
        </>
      )}
    </div>
  );
}

function History({ id }: { id: string }) {
  const lists = useApp((s) => s.lists);
  const q = useAsync(`${lists}`, () => call<BackupItem[]>("backups_list"));
  return (
    <Result of={q}>
      {(all) => {
        const list = all.filter((b) => b.profileId === id);
        return list.length ? (
          <Table head={["When", "What", "File", "Size", "Took", "Result"]}>
            {list.map((b) => (
              <tr key={b.id}>
                <td className="whitespace-nowrap">{dateTime(b.startedAt)}</td>
                <td>{b.kind === "backup" ? "Backup" : "Restore"}</td>
                <td className="selectable max-w-80 truncate" title={b.path}>
                  {b.path}
                </td>
                <td>{b.bytes === null ? <span className="text-faint">n/a</span> : bytes(b.bytes)}</td>
                <td>{duration(b.durationMs)}</td>
                <td title={b.message ?? undefined}>
                  <Badge tone={b.status === "done" ? "ok" : b.status === "cancelled" ? "neutral" : "bad"}>{b.status}</Badge>
                </td>
              </tr>
            ))}
          </Table>
        ) : (
          <p className="p-3 text-muted">Nothing was backed up or restored through this connection yet.</p>
        );
      }}
    </Result>
  );
}

export function BackupTab({ tab }: { tab: Tab; focused: boolean }) {
  const engine = engineOf(useApp((s) => s.sessions[tab.profileId!])) ?? "postgres";
  return (
    <Tabs defaultValue="backup" className="flex h-full min-h-0 flex-col">
      <TabsList items={[{ value: "backup", label: "Back up" }, { value: "restore", label: "Restore" }, { value: "history", label: "History" }]} />
      <TabsContent value="backup" forceMount className="min-h-0 flex-1 overflow-y-auto data-[state=inactive]:hidden">
        <Backup tab={tab} engine={engine} />
      </TabsContent>
      <TabsContent value="restore" forceMount className="min-h-0 flex-1 overflow-y-auto data-[state=inactive]:hidden">
        <Restore tab={tab} engine={engine} />
      </TabsContent>
      <TabsContent value="history" className="min-h-0 flex-1 overflow-y-auto">
        <History id={tab.profileId!} />
      </TabsContent>
    </Tabs>
  );
}

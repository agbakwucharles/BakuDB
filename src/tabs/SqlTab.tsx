import { BookmarkPlus, Check, ChevronDown, EyeOff, Milestone, Play, Square, Undo2, WandSparkles } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { Group, Panel, Separator, useDefaultLayout } from "react-resizable-panels";
import { format } from "sql-formatter";
import { confirm, Bar, Empty, Loading, prompt, useNow } from "@/components/common";
import { Editor, type CodeEditor } from "@/components/Editor";
import { TxBadge } from "@/components/TxBadge";
import { ResultsPane } from "@/components/ResultsPane";
import { Button, Dialog, Field, IconButton, Input, Menu, Select, Switch } from "@/components/ui";
import { connect } from "@/dialogs/connect";
import { call, toAppError } from "@/lib/api";
import type { Known } from "@/lib/complete";
import { duration } from "@/lib/format";
import * as meta from "@/lib/meta";
import { monaco } from "@/lib/monaco";
import { dialect, isMysql } from "@/lib/sql";
import type { Engine, Plan, SavedQuery, ScriptResult, Statement, StatementResult } from "@/lib/types";
import { useAsync } from "@/lib/useAsync";
import { ask, attempt, changed, NO_TX, patchRun, startRun, patchTab, profileName, setSession, sqlInfo, startDatabase, toast, touchLists, useApp, type Tab } from "@/store";
import { useCommand } from "@/lib/commands";

/** Positions in errors count characters, the editor counts UTF-16 units. */
export const unitOffset = (text: string, chars: number) => {
  let units = 0;
  for (const c of text) {
    if (chars-- <= 0) break;
    units += c.length;
  }
  return units;
};
/** The statement at the cursor: the one it is in, or else the one just before it on the same line */
export function statementAt(list: Statement[], offset: number, text: string): Statement | undefined {
  const inside = list.find((s) => offset >= s.start && offset <= s.end);
  if (inside) return inside;
  const before = list.filter((s) => s.end <= offset).at(-1);
  const after = list.find((s) => s.start > offset);
  if (before && !text.slice(before.end, offset).includes("\n")) return before;
  return after ?? before;
}

type Param = { text: string; type: "text" | "number" | "null" };
/** Values entered before, per tab */
const lastParams = new Map<string, Record<string, Param>>();

function ParamsDialog({ names, first, close }: { names: string[]; first: Record<string, Param>; close: (v?: Record<string, Param>) => void }) {
  const [v, setV] = useState<Record<string, Param>>(() => Object.fromEntries(names.map((n) => [n, first[n] ?? { text: "", type: "text" }])));
  const bad = names.find((n) => v[n]!.type === "number" && !/^\s*(-?\d+(\.\d+)?([eE][+-]?\d+)?|true|false)\s*$/i.test(v[n]!.text));
  return (
    <Dialog
      open
      onClose={() => close()}
      title="Parameters"
      footer={
        <>
          <Button onClick={() => close()}>Cancel</Button>
          <Button variant="primary" disabled={bad !== undefined} onClick={() => close(v)}>
            Run
          </Button>
        </>
      }
    >
      <form
        className="flex flex-col gap-2"
        onSubmit={(e) => {
          e.preventDefault();
          if (!bad) close(v);
        }}
      >
        {names.map((n, i) => (
          <div key={n} className="grid grid-cols-[1fr_10rem] items-end gap-2">
            <Field label={n} error={bad === n ? "Enter a number, true or false." : null}>
              <Input autoFocus={i === 0} disabled={v[n]!.type === "null"} value={v[n]!.text} onChange={(e) => setV({ ...v, [n]: { ...v[n]!, text: e.target.value } })} />
            </Field>
            <Select
              label={`Type of ${n}`}
              className={bad === n ? "mb-5" : ""}
              value={v[n]!.type}
              onChange={(t) => setV({ ...v, [n]: { ...v[n]!, type: t as Param["type"] } })}
              options={[
                { value: "text", label: "Text or date" },
                { value: "number", label: "Number or Boolean" },
                { value: "null", label: "NULL" },
              ]}
            />
          </div>
        ))}
        <button type="submit" hidden />
      </form>
    </Dialog>
  );
}

const FORMATTER = { postgres: "postgresql", mysql: "mysql", mariadb: "mariadb", sqlite: "sqlite", redis: "sql", mongodb: "sql" } as const;

export function SqlTab({ tab, visible, focused }: { tab: Tab; visible: boolean; focused: boolean }) {
  const session = useApp((s) => (tab.profileId ? s.sessions[tab.profileId] : undefined));
  const sessions = useApp((s) => s.sessions);
  const profiles = useApp((s) => s.profiles);
  const settings = useApp((s) => s.settings);
  const run = useApp((s) => s.runs[tab.id]);
  const version = useApp((s) => (tab.profileId ? (s.version[tab.profileId] ?? 0) : 0));
  const info = sqlInfo(session);
  const engine: Engine = info?.engine ?? "postgres";
  const editor = useRef<CodeEditor | null>(null);
  const marks = useRef<monaco.editor.IEditorDecorationsCollection | null>(null);
  const statements = useRef<Statement[]>([]);
  const id = tab.profileId;
  const layout = useDefaultLayout({ id: "sql-split", panelIds: ["editor", "results"], storage: localStorage });

  const dbs = useAsync(id && info?.capabilities.databases ? `${id}/${version}` : null, () => meta.databases(id!));
  const schemas = useAsync(id && info?.capabilities.schemas ? `${id}/${tab.database}/${version}` : null, () => meta.schemas(id!, tab.database));

  const known = useCallback(async (): Promise<Known | null> => {
    if (!id || !info) return null;
    const list = info.capabilities.schemas ? await meta.schemas(id, tab.database).catch(() => []) : [];
    const own = tab.schema || info.defaultSchema || "";
    // Small databases are known completely. In large ones, only the current schema is read.
    const names = list.filter((s) => !s.system).map((s) => s.name);
    const read = new Set([own, ...(names.length <= 8 && !isMysql(engine) ? names : [])].filter(Boolean));
    const tables = (await Promise.all([...read].map((s) => meta.tables(id, tab.database, s).catch(() => [])))).flat();
    return { engine, schema: own, schemas: names, tables, keywordCase: useApp.getState().settings?.keywordCase ?? "upper" };
  }, [id, info, engine, tab.database, tab.schema]);
  // Reading the names ahead makes the first suggestion quick.
  useEffect(() => {
    if (visible && settings?.autocomplete) void known();
  }, [known, visible, settings?.autocomplete, version]);

  const draw = useCallback(() => {
    const e = editor.current;
    const model = e?.getModel();
    const pos = e?.getPosition();
    if (!e || !model || !pos) return;
    const s = statementAt(statements.current, model.getOffsetAt(pos), model.getValue());
    const [a, b] = s ? [model.getPositionAt(s.start), model.getPositionAt(s.end)] : [];
    marks.current?.set(a && b && statements.current.length > 1 ? [{ range: new monaco.Range(a.lineNumber, 1, b.lineNumber, 1), options: { isWholeLine: true, linesDecorationsClassName: "statement-gutter" } }] : []);
  }, []);
  /** Marks the statement that would run. The backend decides where it starts and ends. */
  const mark = useCallback(async () => {
    const e = editor.current;
    const model = e?.getModel();
    if (!e || !model) return;
    const text = model.getValue();
    const list = text.trim() ? await call<Statement[]>("sql_split", { engine, sql: text }).catch(() => []) : [];
    if (model.isDisposed() || model.getValue() !== text) return;
    statements.current = list;
    draw();
  }, [engine, draw]);
  const timer = useRef(0);
  useEffect(() => {
    void mark();
  }, [mark]);

  const showErrors = (base: number, results: StatementResult[]) => {
    const model = editor.current?.getModel();
    if (!model) return;
    const list = results.flatMap((r) => {
      if (!r.error || r.error.kind === "cancelled") return [];
      const at = base + r.start + (r.error.position === undefined ? 0 : unitOffset(r.text, r.error.position));
      const p = model.getPositionAt(at);
      const word = r.error.position === undefined ? null : model.getWordAtPosition(p);
      const end = word ? { lineNumber: p.lineNumber, column: word.endColumn } : model.getPositionAt(r.error.position === undefined ? base + r.end : at + 1);
      return [{ severity: monaco.MarkerSeverity.Error, message: r.error.message, startLineNumber: p.lineNumber, startColumn: p.column, endLineNumber: end.lineNumber, endColumn: end.column }];
    });
    monaco.editor.setModelMarkers(model, "bakudb", list);
  };

  /** What the user means: the selection, the whole text, or the statement at the cursor */
  const target = async (what: "current" | "all"): Promise<{ sql: string; base: number } | null> => {
    const e = editor.current;
    const model = e?.getModel();
    const sel = e?.getSelection();
    if (!e || !model || !sel) return null;
    const text = model.getValue();
    if (what === "all") return { sql: text, base: 0 };
    if (!sel.isEmpty()) return { sql: model.getValueInRange(sel), base: model.getOffsetAt(sel.getStartPosition()) };
    const list = await call<Statement[]>("sql_split", { engine, sql: text });
    const s = statementAt(list, model.getOffsetAt(e.getPosition()!), text);
    return s ? { sql: text.slice(s.start, s.end), base: s.start } : null;
  };

  const ready = async () => {
    if (!id) {
      toast("info", "Choose a connection for this tab first.");
      return false;
    }
    return session && !session.lost ? true : (await connect(id)) !== undefined;
  };

  const send = async (sql: string, base: number, params: Record<string, Param> = {}) => {
    const s = useApp.getState();
    const t = s.tabs.find((x) => x.id === tab.id);
    if (!t || !id || s.runs[tab.id]?.running) return null;
    startRun(tab.id, "run", { base, params: Object.keys(params).length > 0 });
    try {
      const result = await call<ScriptResult>("sql_run", {
        id,
        private: t.private ?? false,
        request: {
          tab: tab.id,
          database: t.database,
          schema: t.schema || null,
          sql,
          params: Object.fromEntries(Object.entries(params).map(([k, p]) => [k, { value: p.type === "null" ? null : p.type === "number" ? p.text.trim() : p.text, bare: p.type === "number" }])),
          limit: s.settings?.rowLimit ?? 1000,
          autocommit: t.autocommit ?? true,
          stopOnError: s.settings?.stopOnError ?? true,
        },
      });
      patchRun(tab.id, { running: false, result, tx: result.tx, plan: undefined });
      const lost = result.results.find((r) => r.error?.kind === "connectionLost");
      const now = useApp.getState().sessions[id];
      if (lost && now) setSession(id, { ...now, lost: lost.error!.message });
      if (result.results.some((r) => r.class === "ddl" && !r.error)) changed(id);
      return result;
    } catch (e) {
      const error = toAppError(e);
      patchRun(tab.id, { running: false, error, result: undefined, plan: undefined, ...(error.kind === "connectionLost" ? { tx: NO_TX } : {}) });
      const now = useApp.getState().sessions[id];
      if (error.kind === "connectionLost" && now) setSession(id, { ...now, lost: error.message });
      return null;
    } finally {
      touchLists();
    }
  };

  const start = async (what: "current" | "all") => {
    if (useApp.getState().runs[tab.id]?.running) return;
    const t = await target(what);
    if (!t || !(await ready())) return;
    const list = await attempt(call<Statement[]>("sql_split", { engine, sql: t.sql }));
    if (!list) return;
    if (!list.length) {
      toast("info", "There is no statement to run.");
      return;
    }
    const warnings = [...new Set(list.flatMap((s) => s.warnings))];
    const production = session?.profile.environment === "production";
    const writes = list.filter((s) => s.class === "write" || s.class === "ddl");
    if (warnings.length || (production && writes.length)) {
      const ok = await confirm({
        title: production ? `Run this on ${session.profile.name}? It is a production database.` : "Run this statement?",
        body: (
          <ul className="flex list-disc flex-col gap-1 pl-4">
            {warnings.map((w) => (
              <li key={w}>{w}</li>
            ))}
            {!warnings.length && <li>It changes data or structure.</li>}
          </ul>
        ),
        sql: (warnings.length ? list.filter((s) => s.warnings.length) : writes).map((s) => s.text).join("\n\n").slice(0, 4000),
        action: "Run anyway",
        danger: true,
      });
      if (!ok) return;
    }
    const names = [...new Set(list.flatMap((s) => s.params))];
    let params: Record<string, Param> = {};
    if (names.length) {
      const given = await ask<Record<string, Param>>((close) => <ParamsDialog names={names} first={lastParams.get(tab.id) ?? {}} close={close} />);
      if (!given) return;
      lastParams.set(tab.id, { ...lastParams.get(tab.id), ...given });
      params = given;
    }
    monaco.editor.setModelMarkers(editor.current!.getModel()!, "bakudb", []);
    const r = await send(t.sql, t.base, params);
    if (r) showErrors(t.base, r.results);
  };

  const cancel = async () => {
    if (!id || !useApp.getState().runs[tab.id]?.running) return;
    await attempt(run?.what === "explain" ? call("job_cancel", { job: tab.id }) : call("sql_cancel", { id, tab: tab.id }));
  };

  const explain = async (analyze: boolean) => {
    if (useApp.getState().runs[tab.id]?.running) return;
    const t = await target("current");
    if (!t || !id || !(await ready())) return;
    if (analyze) {
      const list = await attempt(call<Statement[]>("sql_split", { engine, sql: t.sql }));
      const reads = list?.every((s) => s.class === "read");
      const ok = await confirm({
        title: "Run the statement to measure it?",
        body: (
          <div className="flex flex-col gap-2">
            <p>EXPLAIN ANALYZE really runs the statement, with all of its cost.</p>
            {!reads && <p className="text-warn">This statement may change data. BakuDB runs it in a transaction and rolls it back, but sequences and effects outside of the database, such as those of triggers that call other services, are not undone.</p>}
          </div>
        ),
        sql: t.sql.slice(0, 4000),
        action: "Run and measure",
        danger: !reads,
      });
      if (!ok) return;
    }
    startRun(tab.id, "explain", { base: t.base });
    try {
      const plan = await call<Plan>("explain_run", { id, database: tab.database, schema: tab.schema || null, sql: t.sql, analyze, op: tab.id });
      patchRun(tab.id, { running: false, plan, result: undefined });
    } catch (e) {
      patchRun(tab.id, { running: false, error: toAppError(e), result: undefined, plan: undefined });
    }
  };

  const formatSql = () => {
    const e = editor.current;
    const model = e?.getModel();
    const sel = e?.getSelection();
    if (!e || !model || !sel) return;
    const range = sel.isEmpty() ? model.getFullModelRange() : sel;
    try {
      const text = format(model.getValueInRange(range), {
        language: FORMATTER[engine],
        keywordCase: settings?.keywordCase ?? "upper",
        tabWidth: settings?.editorTabSize ?? 2,
        linesBetweenQueries: 1,
        paramTypes: { named: [":"], numbered: engine === "postgres" ? ["$"] : ["?"], positional: engine !== "postgres" },
      });
      e.executeEdits("format", [{ range, text }]);
      e.pushUndoStop();
    } catch {
      toast("info", "This text could not be formatted. It was left as it is.");
    }
  };

  const save = async () => {
    const sql = editor.current?.getValue() ?? tab.sql ?? "";
    if (!sql.trim()) return;
    const old = tab.savedId ? (await attempt(call<SavedQuery[]>("saved_list")))?.find((q) => q.id === tab.savedId) : undefined;
    const name = old?.name ?? (await prompt({ title: "Save query", label: "Name. Use “Folder / Name” to sort it into a folder.", value: tab.title, action: "Save" }));
    if (!name) return;
    const cut = old ? -1 : name.indexOf("/");
    const query = { id: old?.id ?? "", name: cut > 0 ? name.slice(cut + 1).trim() : name, folder: old?.folder ?? (cut > 0 ? name.slice(0, cut).trim() : ""), engine: info?.engine ?? null, profileId: id?.startsWith("quick-") ? null : id, sql, updatedAt: 0 };
    const q = await attempt(call<SavedQuery>("saved_save", { query }));
    if (!q) return;
    patchTab(tab.id, { savedId: q.id, title: q.name });
    touchLists();
    toast("ok", "Query saved");
  };

  const tx = run?.tx ?? NO_TX;
  const running = run?.running ?? false;
  const command = (sql: string) => async () => {
    if (await ready()) await send(sql, 0);
  };
  const begin = (level?: string) => command(isMysql(engine) && level ? `SET TRANSACTION ISOLATION LEVEL ${level}; START TRANSACTION` : level ? `BEGIN ISOLATION LEVEL ${level}` : "BEGIN");
  const on = focused;
  useCommand("run", () => void start("current"), on);
  useCommand("runAll", () => void start("all"), on);
  useCommand("cancel", () => void cancel(), on && running);
  useCommand("explain", () => void explain(false), on && (info?.capabilities.explain ?? false));
  useCommand("format", formatSql, on);
  useCommand("save", () => void save(), on);
  useCommand("commit", () => void command("COMMIT")(), on && tx.state === "active" && !running);
  useCommand("rollback", () => void command("ROLLBACK")(), on && tx.state !== "none" && !running);

  /** Another place means another session, so an open transaction would be lost. */
  const leave = async (patch: Partial<Tab>) => {
    if (tx.state !== "none") {
      const ok = await confirm({ title: "Leave the open transaction?", body: "Changes that were not committed are rolled back.", action: "Roll back and switch", danger: true });
      if (!ok) return;
    }
    if (id && session) await call("tab_close", { id, tab: tab.id }).catch(() => undefined);
    patchRun(tab.id, { tx: NO_TX });
    patchTab(tab.id, patch);
  };
  const choices = [
    ...Object.values(sessions).filter((s) => sqlInfo(s)).map((s) => ({ value: s.profile.id, label: s.profile.name })),
    ...profiles.filter((p) => !sessions[p.profile.id] && !["redis", "mongodb"].includes(p.profile.engine)).map((p) => ({ value: p.profile.id, label: `${p.profile.name} (not connected)` })),
  ];
  if (id && !choices.some((c) => c.value === id)) choices.push({ value: id, label: profileName(id) });

  return (
    <div className="flex h-full min-h-0 flex-col">
      <Bar>
        {running ? (
          <Button size="sm" variant="danger" onClick={() => void cancel()}>
            <Square />
            Cancel
          </Button>
        ) : (
          <div className="flex">
            <Button size="sm" variant="primary" className="rounded-r-none" onClick={() => void start("current")}>
              <Play />
              Run
            </Button>
            <Menu
              align="start"
              trigger={
                <Button size="sm" variant="primary" className="rounded-l-none border-l border-l-white/25 px-1" aria-label="More ways to run">
                  <ChevronDown />
                </Button>
              }
              items={[
                { label: "Run selection or current statement", icon: <Play />, onSelect: () => void start("current") },
                { label: "Run whole script", onSelect: () => void start("all") },
                { label: "Explain", separated: true, disabled: !info?.capabilities.explain, onSelect: () => void explain(false) },
                { label: "Explain and measure…", disabled: !info?.capabilities.explainAnalyze, onSelect: () => void explain(true) },
              ]}
            />
          </div>
        )}
        <Select label="Connection" className="h-6 max-w-52 text-xs" value={id ?? ""} onChange={(v) => v !== (id ?? "") && void leave({ profileId: v || null, database: startDatabase(sqlInfo(sessions[v])), schema: sqlInfo(sessions[v])?.defaultSchema ?? "" })} options={[...(id ? [] : [{ value: "", label: "No connection" }]), ...choices]} />
        {info?.capabilities.databases && <Select label="Database" className="h-6 max-w-44 text-xs" value={tab.database} onChange={(database) => database !== tab.database && void leave({ database, schema: info.defaultSchema ?? "" })} options={[...new Set([tab.database, ...(dbs.data ?? [])])].map((d) => ({ value: d, label: d }))} />}
        {info?.capabilities.schemas && <Select label={isMysql(engine) ? "Database" : "Schema"} className="h-6 max-w-44 text-xs" value={tab.schema} onChange={(schema) => patchTab(tab.id, { schema })} options={[...new Set([tab.schema, ...(schemas.data ?? []).map((s) => s.name)])].map((s) => ({ value: s, label: s || "No database" }))} />}
        {info?.capabilities.transactions && (
          <div className="flex items-center gap-1.5 border-l pl-2">
            <label className="flex items-center gap-1.5 text-xs text-muted">
              <Switch label="Autocommit" checked={tab.autocommit ?? true} disabled={running} onCheckedChange={(autocommit) => patchTab(tab.id, { autocommit })} />
              Autocommit
            </label>
            {tx.state === "none" ? (
              <Menu
                align="start"
                trigger={
                  <Button size="sm" variant="ghost" disabled={running || !session}>
                    Begin
                    <ChevronDown />
                  </Button>
                }
                items={[{ label: "Begin transaction", onSelect: () => void begin()() }, ...info.capabilities.isolationLevels.map((l, i) => ({ label: `Begin, ${l.toLowerCase()}`, separated: i === 0, onSelect: () => void begin(l)() }))]}
              />
            ) : (
              <>
                <TxBadge since={tx.since} failed={tx.state === "failed"} limit={settings?.longTransactionSecs ?? 60} />
                <Button size="sm" disabled={running || tx.state === "failed"} onClick={() => void command("COMMIT")()}>
                  <Check />
                  Commit
                </Button>
                <Button size="sm" disabled={running} onClick={() => void command("ROLLBACK")()}>
                  <Undo2 />
                  Roll back
                </Button>
                {info.capabilities.savepoints && (
                  <Menu
                    trigger={
                      <IconButton label="Savepoints" className="size-6" disabled={running}>
                        <Milestone />
                      </IconButton>
                    }
                    items={[
                      { label: "Set savepoint", disabled: tx.state === "failed", onSelect: () => void prompt({ title: "Set savepoint", label: "Name", value: "sp1", action: "Set" }).then((n) => (n ? command(`SAVEPOINT ${n.replace(/\W/g, "_")}`)() : undefined)) },
                      { label: "Roll back to savepoint", onSelect: () => void prompt({ title: "Roll back to savepoint", label: "Name", value: "sp1", action: "Roll back" }).then((n) => (n ? command(`ROLLBACK TO SAVEPOINT ${n.replace(/\W/g, "_")}`)() : undefined)) },
                    ]}
                  />
                )}
              </>
            )}
          </div>
        )}
        <div className="ml-auto flex items-center gap-1">
          <IconButton label={tab.private ? "Private: statements are not added to the history" : "Keep statements of this tab out of the history"} aria-pressed={tab.private ?? false} className={tab.private ? "size-6 bg-raised text-accent" : "size-6"} onClick={() => patchTab(tab.id, { private: !tab.private })}>
            <EyeOff />
          </IconButton>
          <IconButton label="Format SQL" className="size-6" onClick={formatSql}>
            <WandSparkles />
          </IconButton>
          <IconButton label="Save query" className="size-6" onClick={() => void save()}>
            <BookmarkPlus />
          </IconButton>
        </div>
      </Bar>
      <Group orientation="vertical" defaultLayout={layout.defaultLayout} onLayoutChanged={layout.onLayoutChanged} className="min-h-0 flex-1">
        <Panel id="editor" defaultSize="45%" minSize="15%">
          <Editor
            value={tab.sql ?? ""}
            language={dialect(engine)}
            label="SQL editor"
            known={known}
            onChange={(sql) => {
              patchTab(tab.id, { sql });
              // The error belonged to the text before this edit.
              monaco.editor.setModelMarkers(editor.current!.getModel()!, "bakudb", []);
              window.clearTimeout(timer.current);
              timer.current = window.setTimeout(() => void mark(), 250);
            }}
            onReady={(e) => {
              editor.current = e;
              marks.current = e.createDecorationsCollection();
              e.onDidChangeCursorPosition(draw);
              if (focused) e.focus();
            }}
          />
        </Panel>
        <Separator className="h-1 border-y bg-surface transition-colors hover:bg-accent focus-visible:bg-accent" />
        <Panel id="results" defaultSize="55%" minSize="10%">
          <div className="relative h-full">
            {running && !run?.result && !run?.plan ? (
              <Running since={run!.startedAt} />
            ) : info || run ? (
              <ResultsPane
                run={run}
                tab={tab}
                engine={engine}
                onShow={(r) => {
                  const e = editor.current;
                  const m = e?.getModel();
                  if (!e || !m || !run) return;
                  const [a, b] = [m.getPositionAt(run.base + r.start), m.getPositionAt(run.base + r.end)];
                  e.setSelection(monaco.Range.fromPositions(a, b));
                  e.revealRangeInCenterIfOutsideViewport(monaco.Range.fromPositions(a, b));
                  e.focus();
                }}
              />
            ) : (
              <Empty title={id ? "Not connected" : "No connection"} action={id && <Button onClick={() => void connect(id)}>Connect</Button>}>
                {id ? `This tab belongs to ${profileName(id)}. Running a statement connects first.` : "Choose a connection above to run statements."}
              </Empty>
            )}
            {running && (run?.result || run?.plan) && (
              <div className="absolute inset-0 z-30 bg-background/70">
                <Running since={run.startedAt} />
              </div>
            )}
          </div>
        </Panel>
      </Group>
    </div>
  );
}

function Running({ since }: { since: number }) {
  const now = useNow(100);
  return <Loading label={`Running for ${duration(Math.max(0, now - since))}`} />;
}

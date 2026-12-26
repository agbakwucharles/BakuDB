import { ArrowRight, ArrowRightLeft, Code2, Download, GitCompareArrows, TriangleAlert } from "lucide-react";
import { useMemo, useState } from "react";
import { Code, CopyButton, Empty, ErrorNote, Loading, Note, Notes } from "@/components/common";
import { Badge, Button, Checkbox, Field, IconButton, Select, Tabs, TabsContent, TabsList } from "@/components/ui";
import { saveText } from "@/dialogs/saveText";
import { previewSql } from "@/dialogs/SqlPreview";
import { call, toAppError } from "@/lib/api";
import { plural } from "@/lib/format";
import * as meta from "@/lib/meta";
import type { AppError, Difference, Migration } from "@/lib/types";
import { useAsync } from "@/lib/useAsync";
import { newQuery, sqlInfo, startDatabase, useApp, type Tab } from "@/store";

interface Side {
  id: string;
  database: string;
  schema: string;
}
const blank: Side = { id: "", database: "", schema: "" };

function SidePicker({ title, hint, value, onChange }: { title: string; hint: string; value: Side; onChange: (s: Side) => void }) {
  const sessions = useApp((s) => s.sessions);
  const info = sqlInfo(sessions[value.id]);
  const databases = useAsync(info?.capabilities.databases ? value.id : null, () => meta.databases(value.id));
  const schemas = useAsync(info ? `${value.id}/${value.database}` : null, () => meta.schemas(value.id, value.database));
  const start = (id: string): Side => ({ id, database: startDatabase(sqlInfo(sessions[id])), schema: sqlInfo(sessions[id])?.defaultSchema ?? "" });
  const names = (list: string[] | undefined, now: string) => [...new Set([...(now ? [now] : []), ...(list ?? [])])].map((v) => ({ value: v, label: v }));
  return (
    <fieldset className="min-w-0 flex-1 rounded border border-border bg-surface p-3">
      <legend className="px-1 font-semibold">{title}</legend>
      <p className="mb-2 text-xs text-muted">{hint}</p>
      <div className="flex flex-col gap-2">
        <Field label="Connection">
          <Select label={`${title}: connection`} value={value.id} onChange={(id) => onChange(start(id))} options={[{ value: "", label: "Choose an open connection" }, ...Object.values(sessions).filter((s) => sqlInfo(s)).map((s) => ({ value: s.profile.id, label: s.profile.name }))]} />
        </Field>
        {info?.capabilities.databases && (
          <Field label="Database">
            <Select label={`${title}: database`} value={value.database} onChange={(database) => onChange({ ...value, database })} options={names(databases.data, value.database)} />
          </Field>
        )}
        {value.id && (info?.capabilities.schemas || (info && info.engine !== "sqlite")) && (
          <Field label={info?.capabilities.databases ? "Schema" : "Database"}>
            <Select label={`${title}: schema`} value={value.schema} onChange={(schema) => onChange({ ...value, schema })} options={[...(value.schema ? [] : [{ value: "", label: "Choose" }]), ...names(schemas.data?.filter((s) => !s.system).map((s) => s.name), value.schema)]} />
          </Field>
        )}
        {(databases.error ?? schemas.error) && <ErrorNote error={(databases.error ?? schemas.error)!} />}
      </div>
    </fieldset>
  );
}

const STATE = {
  missing: { label: "Only in source", tone: "ok" as const },
  additional: { label: "Only in target", tone: "bad" as const },
  changed: { label: "Different", tone: "warn" as const },
};
const OBJECTS: Record<string, string> = { primaryKey: "primary key", foreignKey: "foreign key", unique: "unique constraint" };

function Differences({ list }: { list: Difference[] }) {
  const [only, setOnly] = useState("");
  const groups = new Map<string, Difference[]>();
  for (const d of list.filter((x) => !only || x.state === only)) {
    const k = d.table ?? (d.object === "table" || d.object === "view" ? d.name : "Schema");
    groups.set(k, [...(groups.get(k) ?? []), d]);
  }
  return (
    <div className="flex flex-col gap-2 p-3">
      <Select label="Show" className="self-start" value={only} onChange={setOnly} options={[{ value: "", label: `All differences (${list.length})` }, ...Object.entries(STATE).map(([value, s]) => ({ value, label: `${s.label} (${list.filter((d) => d.state === value).length})` }))]} />
      {[...groups].map(([name, items]) => (
        <section key={name} className="rounded border border-border bg-surface">
          <h3 className="border-b px-3 py-1.5 font-medium">{name}</h3>
          {items.map((d, i) => (
            <div key={i} className="border-b px-3 py-1.5 last:border-0">
              <div className="flex items-center gap-2">
                <Badge tone={STATE[d.state].tone}>{STATE[d.state].label}</Badge>
                <span className="text-muted">{OBJECTS[d.object] ?? d.object}</span>
                <span className="selectable font-medium">{d.name}</span>
              </div>
              {(d.source ?? d.target) && (
                <div className="selectable mt-1 grid grid-cols-2 gap-3 font-mono text-xs break-words whitespace-pre-wrap">
                  <div>
                    <span className="font-sans text-faint">Source: </span>
                    {d.source ?? <span className="text-faint">none</span>}
                  </div>
                  <div>
                    <span className="font-sans text-faint">Target: </span>
                    {d.target ?? <span className="text-faint">none</span>}
                  </div>
                </div>
              )}
            </div>
          ))}
        </section>
      ))}
    </div>
  );
}

const line = (s: string) => (s.trimEnd().endsWith(";") ? s : `${s};`);

export function CompareTab({ tab }: { tab: Tab; focused: boolean }) {
  const [source, setSource] = useState<Side>({ id: tab.profileId ?? "", database: tab.database, schema: tab.schema });
  const [target, setTarget] = useState<Side>(blank);
  const [result, setResult] = useState<{ m: Migration; target: Side } | null>(null);
  const [error, setError] = useState<AppError | null>(null);
  const [busy, setBusy] = useState(false);
  const [skipped, setSkipped] = useState<Set<number>>(new Set());
  const same = JSON.stringify(source) === JSON.stringify(target);
  const run = async (a = source, b = target) => {
    setBusy(true);
    setError(null);
    try {
      setResult({ m: await call<Migration>("compare_run", { source: a, target: b }), target: b });
      setSkipped(new Set());
    } catch (e) {
      setError(toAppError(e));
      setResult(null);
    }
    setBusy(false);
  };
  const m = result?.m;
  const script = useMemo(() => {
    if (!m) return "";
    if (!skipped.size) return m.script;
    const steps = m.steps.filter((_, i) => !skipped.has(i));
    return [
      "-- Generated by BakuDB. Review it before you run it.",
      `-- ${plural(skipped.size, "step")} left out, so the schemas will still differ.`,
      ...m.notes.map((n) => `-- Note: ${n}`),
      ...m.before.map(line),
      ...(m.transactional ? ["BEGIN;"] : []),
      ...steps.flatMap((s) => [`-- ${s.summary}`, ...s.sql.map(line)]),
      ...(m.transactional ? ["COMMIT;"] : []),
      ...m.after.map(line),
    ].join("\n");
  }, [m, skipped]);
  const apply = async () => {
    if (!m || !result) return;
    const steps = m.steps.filter((_, i) => !skipped.has(i));
    const ok = await previewSql(
      { before: m.before, statements: steps.flatMap((s) => s.sql), after: m.after, warnings: [...new Set(steps.flatMap((s) => s.warnings))], transactional: m.transactional, destructive: steps.some((s) => s.destructive) },
      { id: result.target.id, database: result.target.database, title: `Change ${result.target.schema || result.target.database}`, done: "Migration applied", type: steps.some((s) => s.destructive) ? result.target.schema || result.target.database || "main" : undefined },
    );
    if (ok) await run(source, result.target);
  };
  const destructive = m?.steps.flatMap((s, i) => (s.destructive ? [i] : [])) ?? [];
  return (
    <div className="flex h-full min-h-0 flex-col">
      <div className="flex items-stretch gap-2 border-b p-3">
        <SidePicker title="Source" hint="How the structure should be" value={source} onChange={setSource} />
        <div className="flex flex-col items-center justify-center gap-1">
          <ArrowRight className="size-4 text-faint" aria-hidden />
          <IconButton label="Swap the sides" onClick={() => (setSource(target), setTarget(source))}>
            <ArrowRightLeft />
          </IconButton>
        </div>
        <SidePicker title="Target" hint="What a migration would change" value={target} onChange={setTarget} />
        <div className="flex flex-col justify-end gap-1.5">
          <Button variant="primary" busy={busy} disabled={!source.id || !target.id || same} onClick={() => void run()}>
            <GitCompareArrows />
            Compare
          </Button>
        </div>
      </div>
      {error && (
        <div className="p-3">
          <ErrorNote error={error} retry={() => void run()} />
        </div>
      )}
      {busy && !m ? (
        <Loading label="Reading both structures" />
      ) : m && m.differences.length === 0 ? (
        <Empty icon={GitCompareArrows} title="No differences found">
          {m.notes.length > 0 && <Notes list={m.notes} className="text-left" />}
        </Empty>
      ) : m ? (
        <Tabs defaultValue="differences" className="flex min-h-0 flex-1 flex-col">
          <TabsList items={[{ value: "differences", label: "Differences", count: m.differences.length }, { value: "steps", label: "Migration steps", count: m.steps.length }, { value: "script", label: "Script" }]} />
          <TabsContent value="differences" className="min-h-0 flex-1 overflow-y-auto data-[state=inactive]:hidden">
            <Differences list={m.differences} />
          </TabsContent>
          <TabsContent value="steps" className="min-h-0 flex-1 overflow-y-auto data-[state=inactive]:hidden">
            <div className="flex flex-col gap-2 p-3">
              <Notes list={m.notes} />
              {destructive.length > 0 && (
                <Note tone="warn">
                  {plural(destructive.length, "step")} can destroy data.{" "}
                  <button type="button" className="font-medium text-(--series-1) hover:underline" onClick={() => setSkipped(destructive.every((i) => skipped.has(i)) ? new Set() : new Set(destructive))}>
                    {destructive.every((i) => skipped.has(i)) ? "Include them again" : "Leave them out"}
                  </button>
                </Note>
              )}
              <ol className="flex flex-col gap-2">
                {m.steps.map((s, i) => (
                  <li key={i} className="rounded border border-border bg-surface p-2.5">
                    <div className="flex items-start gap-2">
                      <Checkbox
                        checked={!skipped.has(i)}
                        onCheckedChange={(v) => {
                          const next = new Set(skipped);
                          if (v === true) next.delete(i);
                          else next.add(i);
                          setSkipped(next);
                        }}
                      >
                        <span className="font-medium">{s.summary}</span>
                      </Checkbox>
                      {s.destructive && (
                        <Badge tone="bad" className="ml-auto">
                          <TriangleAlert aria-hidden />
                          Destructive
                        </Badge>
                      )}
                    </div>
                    <Code className="mt-2 whitespace-pre-wrap">{s.sql.map(line).join("\n")}</Code>
                    <Notes list={s.warnings} tone="warn" className="mt-2" />
                  </li>
                ))}
              </ol>
              {skipped.size > 0 && <Note>A step can depend on one that was left out. Use a dry run to find out.</Note>}
            </div>
          </TabsContent>
          <TabsContent value="script" className="min-h-0 flex-1 data-[state=inactive]:hidden">
            <Code className="h-full rounded-none border-0">{script}</Code>
          </TabsContent>
          <div className="flex items-center gap-2 border-t bg-surface p-2">
            <span className="text-xs text-muted">Nothing runs until you confirm it. {m.transactional ? "The steps run in one transaction." : "This engine commits each step by itself."}</span>
            <div className="ml-auto flex items-center gap-1.5">
              <CopyButton text={script} label="Copy script" />
              <Button onClick={() => void saveText("Save migration", "migration.sql", script)}>
                <Download />
                Save
              </Button>
              <Button onClick={() => newQuery({ profileId: result.target.id, database: result.target.database, schema: result.target.schema, title: "Migration", sql: script })}>
                <Code2 />
                Open in editor
              </Button>
              <Button variant="primary" disabled={skipped.size === m.steps.length} onClick={() => void apply()}>
                Review and run
              </Button>
            </div>
          </div>
        </Tabs>
      ) : (
        !error && (
          <Empty icon={GitCompareArrows} title="Compare two structures">
            Both sides need an open connection of the same kind of database. Comparing only reads.
          </Empty>
        )
      )}
    </div>
  );
}

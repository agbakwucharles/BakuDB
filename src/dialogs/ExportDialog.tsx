import { useState, type ReactNode } from "react";
import { ErrorNote, Note, Notes, Progress } from "@/components/common";
import { Button, Checkbox, Dialog, Field, Input, Select } from "@/components/ui";
import { call, on, toAppError } from "@/lib/api";
import { cellText, isBinary, isShortened } from "@/lib/cells";
import { baseName, bytes, count, plural } from "@/lib/format";
import type { AppError, Browse, Column, Engine, Exported, ExportOptions, FileFormat, Row } from "@/lib/types";
import { ask } from "@/store";
import { pickFile } from "./ProfileDialog";

export const FORMATS: { value: FileFormat; label: string; extension: string }[] = [
  { value: "csv", label: "CSV", extension: "csv" },
  { value: "json", label: "JSON", extension: "json" },
  { value: "jsonl", label: "JSON lines", extension: "jsonl" },
  { value: "xlsx", label: "Excel", extension: "xlsx" },
  { value: "sql", label: "SQL INSERT statements", extension: "sql" },
];
export const ENCODINGS = [
  { value: "utf-8", label: "UTF-8" },
  { value: "utf-8-bom", label: "UTF-8 with byte order mark (Excel)" },
  { value: "windows-1252", label: "Windows-1252 (Western)" },
  { value: "iso-8859-2", label: "ISO 8859-2 (Central European)" },
  { value: "shift_jis", label: "Shift JIS" },
  { value: "gbk", label: "GBK" },
];
export const DELIMITERS = [
  { value: ",", label: "Comma" },
  { value: ";", label: "Semicolon" },
  { value: "\t", label: "Tab" },
  { value: "|", label: "Vertical bar" },
];

export interface JobState {
  done: number;
  total: number | null;
  text: string;
}
export interface JobHandle {
  id: string;
  state: JobState;
  running: boolean;
  start: <T>(work: (job: string) => Promise<T>) => Promise<T | undefined>;
  cancel: () => void;
  error: AppError | null;
}
/** Runs one long task at a time, with its progress. */
export function useJob(): JobHandle {
  const [id] = useState(() => crypto.randomUUID());
  const [state, setState] = useState<JobState>({ done: 0, total: null, text: "" });
  const [running, setRunning] = useState(false);
  const [error, setError] = useState<AppError | null>(null);
  return {
    id,
    state,
    running,
    error,
    start: async (work) => {
      setRunning(true);
      setError(null);
      setState({ done: 0, total: null, text: "" });
      const off = on<JobState & { job: string }>("job", (e) => e.job === id && setState(e));
      try {
        return await work(id);
      } catch (e) {
        setError(toAppError(e));
        return undefined;
      } finally {
        off();
        setRunning(false);
      }
    },
    cancel: () => void call("job_cancel", { job: id }).catch(() => undefined),
  };
}
export const JobProgress = ({ job, unit = "rows" }: { job: JobHandle; unit?: string }) => (
  <div className="flex flex-col gap-1.5" aria-live="polite">
    <Progress done={job.state.done} total={job.state.total} label="Progress" />
    <p className="text-xs text-muted tabular-nums">
      {unit === "bytes" ? bytes(job.state.done) : `${count(job.state.done)} ${unit}`}
      {job.state.total ? ` of ${unit === "bytes" ? bytes(job.state.total) : count(job.state.total)}` : ""}
      {job.state.text && `, ${job.state.text}`}
    </p>
  </div>
);

export interface ExportSource {
  engine: Engine;
  name: string;
  /** Reads everything again from the database */
  all?: { id: string; database: string; what: { kind: "table"; browse: Browse } | { kind: "query"; sql: string; schema: string | null }; label: string };
  loaded?: { columns: Column[]; rows: Row[]; label: string };
}

function Body({ source, close }: { source: ExportSource; close: () => void }) {
  const [from, setFrom] = useState<"all" | "loaded">(source.all ? "all" : "loaded");
  const [o, setO] = useState<ExportOptions>({ format: "csv", delimiter: ",", header: true, nullText: "", table: source.name, encoding: "utf-8" });
  const [done, setDone] = useState<(Exported & { path: string }) | null>(null);
  const job = useJob();
  const f = FORMATS.find((x) => x.value === o.format)!;
  const cut = from === "loaded" ? (source.loaded?.rows.reduce((a, r) => a + r.filter(isShortened).length, 0) ?? 0) : 0;
  const run = async () => {
    const path = await pickFile("Export", "save", `${source.name || "result"}.${f.extension}`, [[f.label, [f.extension]]]);
    if (!path) return;
    const r = await job.start((id) =>
      from === "all" && source.all
        ? call<Exported>("export_run", { id: source.all.id, database: source.all.database, what: source.all.what, options: o, path, job: id })
        : call<Exported>("export_rows", { engine: source.engine, columns: source.loaded!.columns, rows: source.loaded!.rows.map((r) => r.map((c) => (isBinary(c) ? c.b : cellText(c)))), options: o, path }),
    );
    if (r) setDone({ ...r, path });
  };
  const sources: [string, ReactNode][] = [...(source.all ? ([["all", source.all.label]] as [string, ReactNode][]) : []), ...(source.loaded ? ([["loaded", source.loaded.label]] as [string, ReactNode][]) : [])];
  return (
    <Dialog
      open
      onClose={() => !job.running && close()}
      title={`Export ${source.name || "result"}`}
      footer={
        job.running ? (
          <Button onClick={job.cancel}>Cancel export</Button>
        ) : (
          <>
            <Button onClick={close}>{done ? "Close" : "Cancel"}</Button>
            {!done && (
              <Button variant="primary" onClick={() => void run()}>
                Choose file and export
              </Button>
            )}
          </>
        )
      }
    >
      {done ? (
        <div className="flex flex-col gap-2">
          <p>
            Exported {plural(done.rows, "row")} to <span className="selectable font-medium break-all">{baseName(done.path)}</span> ({bytes(done.bytes)}).
          </p>
          <Notes list={done.notes} tone="warn" />
        </div>
      ) : job.running ? (
        <JobProgress job={job} />
      ) : (
        <div className="flex flex-col gap-3">
          {sources.length > 1 && (
            <fieldset className="flex flex-col gap-1.5">
              <legend className="mb-1 text-xs font-medium text-muted">Rows</legend>
              {sources.map(([v, l]) => (
                <label key={v} className="flex items-center gap-2">
                  <input type="radio" name="from" className="accent-(--accent-solid)" checked={from === v} onChange={() => setFrom(v as "all" | "loaded")} />
                  {l}
                </label>
              ))}
            </fieldset>
          )}
          <Field label="Format">
            <Select label="Format" value={o.format} onChange={(v) => setO({ ...o, format: v as FileFormat })} options={FORMATS} />
          </Field>
          {o.format === "csv" && (
            <>
              <div className="grid grid-cols-2 gap-3">
                <Field label="Separator">
                  <Select label="Separator" value={o.delimiter} onChange={(delimiter) => setO({ ...o, delimiter })} options={DELIMITERS} />
                </Field>
                <Field label="Text for NULL" hint="Empty by default">
                  <Input value={o.nullText} onChange={(e) => setO({ ...o, nullText: e.target.value })} />
                </Field>
              </div>
              <Checkbox checked={o.header} onCheckedChange={(v) => setO({ ...o, header: v === true })}>
                Column names in the first row
              </Checkbox>
            </>
          )}
          {o.format === "sql" && (
            <Field label="Table name in the statements">
              <Input value={o.table} onChange={(e) => setO({ ...o, table: e.target.value })} />
            </Field>
          )}
          {(o.format === "csv" || o.format === "sql") && (
            <Field label="Encoding">
              <Select label="Encoding" value={o.encoding} onChange={(encoding) => setO({ ...o, encoding })} options={ENCODINGS} />
            </Field>
          )}
          {cut > 0 && <Note tone="warn">{plural(cut, "loaded value")} are longer than the grid keeps, and would be cut off. Export all rows to get complete values.</Note>}
          {job.error && <ErrorNote error={job.error} />}
        </div>
      )}
    </Dialog>
  );
}
export const exportDialog = (source: ExportSource) => ask<undefined>((close) => <Body source={source} close={() => close()} />);

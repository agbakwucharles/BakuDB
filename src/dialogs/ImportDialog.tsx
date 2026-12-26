import { useEffect, useRef, useState } from "react";
import { ErrorNote, Loading, Note, Table } from "@/components/common";
import { Button, Checkbox, Dialog, Field, Input, NumberInput, Select } from "@/components/ui";
import { call, toAppError } from "@/lib/api";
import { baseName, count, plural } from "@/lib/format";
import * as meta from "@/lib/meta";
import type { AppError, FileFormat, Imported, ImportPreview, ImportSource, Mapping } from "@/lib/types";
import { useAsync } from "@/lib/useAsync";
import { ask, changed, useApp } from "@/store";
import { DELIMITERS, ENCODINGS, FORMATS, JobProgress, useJob } from "./ExportDialog";
import { pickFile } from "./ProfileDialog";

interface At {
  id: string;
  database: string;
  schema: string;
  table: string;
}
const formatOf = (path: string): FileFormat => ({ json: "json", jsonl: "jsonl", ndjson: "jsonl", xlsx: "xlsx", xlsm: "xlsx", xls: "xlsx", ods: "xlsx" })[path.split(".").pop()?.toLowerCase() ?? ""] as FileFormat | undefined ?? "csv";
const plain = (s: string) => s.toLowerCase().replace(/[^\p{L}\p{N}]/gu, "");

function Body({ id, database, schema, table, path, close }: At & { path: string; close: () => void }) {
  const profile = useApp((s) => s.sessions[id]?.profile);
  const detail = useAsync(`${id}/${database}/${schema}/${table}`, () => meta.table(id, database, schema, table));
  const [src, setSrc] = useState<ImportSource>({ path, format: formatOf(path), delimiter: /\.tsv$/i.test(path) ? "\t" : ",", header: true, encoding: "utf-8", nullText: "", sheet: "" });
  const [preview, setPreview] = useState<{ of: string; data?: ImportPreview; error?: AppError } | null>(null);
  const [map, setMap] = useState<Record<string, number | null>>({});
  const [batch, setBatch] = useState(1000);
  const [mode, setMode] = useState<"all" | "stop" | "skip">("all");
  const [problems, setProblems] = useState<[number, string, string][]>([]);
  const [result, setResult] = useState<Imported | null>(null);
  const job = useJob();
  const key = JSON.stringify(src);
  const guessed = useRef(false);

  useEffect(() => {
    let live = true;
    call<ImportPreview>("import_preview", { source: JSON.parse(key) as ImportSource }).then(
      (data) => {
        if (!live) return;
        // A single column full of another separator was cut at the wrong places.
        const only = data.columns.length === 1 ? data.columns[0]! : "";
        const better = guessed.current ? undefined : [";", "\t", "|"].find((d) => only.includes(d));
        guessed.current = true;
        if (better && (JSON.parse(key) as ImportSource).format === "csv") setSrc((s) => ({ ...s, delimiter: better }));
        else setPreview({ of: key, data });
      },
      (e: unknown) => live && setPreview({ of: key, error: toAppError(e) }),
    );
    return () => {
      live = false;
    };
  }, [key]);

  // Columns are matched by name, or by position if the file has no names.
  const names = preview?.data?.columns.join("\u0000");
  const targets = detail.data?.columns.filter((c) => !c.generated);
  const [matched, setMatched] = useState("");
  if (names !== undefined && targets && matched !== names + src.header) {
    setMatched(names + src.header);
    const cols = names.split("\u0000");
    setMap(
      Object.fromEntries(
        targets.map((t, i) => {
          const at = src.header || src.format === "json" || src.format === "jsonl" ? cols.findIndex((c) => plain(c) === plain(t.name)) : i < cols.length ? i : -1;
          return [t.name, at < 0 ? null : at];
        }),
      ),
    );
  }
  const mapping: Mapping[] = Object.entries(map).flatMap(([column, source]) => (source === null ? [] : [{ source, column }]));
  const mapKey = JSON.stringify(mapping);
  const rows = preview?.data?.rows;
  useEffect(() => {
    if (!rows) return;
    let live = true;
    void call<[number, string, string][]>("import_check", { id, database, schema, table, rows, mapping: JSON.parse(mapKey) as Mapping[] }).then(
      (p) => live && setProblems(p),
      () => live && setProblems([]),
    );
    return () => {
      live = false;
    };
  }, [id, database, schema, table, rows, mapKey]);

  const run = async () => {
    const r = await job.start((j) => call<Imported>("import_run", { id, database, schema, table, source: src, options: { mapping, batch, allOrNothing: mode === "all", skipErrors: mode === "skip" }, job: j }));
    if (r) {
      setResult(r);
      if (r.inserted) changed(id);
    }
  };
  const csv = src.format === "csv";
  const failed = preview?.error;
  return (
    <Dialog
      open
      size="xl"
      onClose={() => !job.running && close()}
      title={`Import into ${table}`}
      description={`${baseName(path)} to ${[profile?.name, database, schema].filter(Boolean).join(" / ")}`}
      footer={
        job.running ? (
          <Button onClick={job.cancel}>Cancel import</Button>
        ) : result ? (
          <>
            {result.stopped && (
              <Button className="mr-auto" onClick={() => setResult(null)}>
                Back to the settings
              </Button>
            )}
            <Button onClick={close}>Close</Button>
          </>
        ) : (
          <>
            <Button onClick={close}>Cancel</Button>
            <Button variant="primary" disabled={!mapping.length || !rows} onClick={() => void run()}>
              Import into {profile?.name}
            </Button>
          </>
        )
      }
    >
      {job.running ? (
        <JobProgress job={job} />
      ) : result ? (
        <div className="flex flex-col gap-2">
          <p className="font-medium">
            {plural(result.inserted, "row")} imported{result.skipped ? `, ${count(result.skipped)} left out` : ""}.
          </p>
          {result.stopped && (
            <ErrorNote error={result.stopped}>
              <p className="mt-1 text-xs text-muted">{result.partial ? `The import stopped early. The ${count(result.inserted)} rows before the problem were saved and stay in the table.` : "Nothing was saved."}</p>
            </ErrorNote>
          )}
          {result.errors.length > 0 && (
            <Table head={["Row", "Problem"]}>
              {result.errors.map(([n, m], i) => (
                <tr key={i}>
                  <td>{count(n)}</td>
                  <td className="selectable">{m}</td>
                </tr>
              ))}
            </Table>
          )}
        </div>
      ) : (
        <div className="flex flex-col gap-3">
          <div className="grid grid-cols-4 gap-3">
            <Field label="Format">
              <Select label="Format" value={src.format} onChange={(v) => setSrc({ ...src, format: v as FileFormat })} options={FORMATS.filter((f) => f.value !== "sql")} />
            </Field>
            {csv && (
              <>
                <Field label="Separator">
                  <Select label="Separator" value={src.delimiter} onChange={(delimiter) => setSrc({ ...src, delimiter })} options={DELIMITERS} />
                </Field>
                <Field label="Text that means NULL">
                  <Input value={src.nullText} placeholder="Empty" onChange={(e) => setSrc({ ...src, nullText: e.target.value })} />
                </Field>
              </>
            )}
            {src.format !== "xlsx" && (
              <Field label="Encoding">
                <Select label="Encoding" value={src.encoding} onChange={(encoding) => setSrc({ ...src, encoding })} options={[ENCODINGS[0]!, { value: "utf-16le", label: "UTF-16" }, ...ENCODINGS.slice(2)]} />
              </Field>
            )}
            {src.format === "xlsx" && (preview?.data?.sheets.length ?? 0) > 1 && (
              <Field label="Sheet">
                <Select label="Sheet" value={src.sheet || preview!.data!.sheets[0]!} onChange={(sheet) => setSrc({ ...src, sheet })} options={preview!.data!.sheets.map((s) => ({ value: s, label: s }))} />
              </Field>
            )}
          </div>
          {(csv || src.format === "xlsx") && (
            <Checkbox checked={src.header} onCheckedChange={(v) => setSrc({ ...src, header: v === true })}>
              The first row contains column names
            </Checkbox>
          )}
          {failed ? (
            <ErrorNote error={failed} />
          ) : !preview?.data || !targets ? (
            detail.error ? <ErrorNote error={detail.error} /> : <Loading label="Reading the file" />
          ) : (
            <>
              <div className="rounded border border-border">
                <Table head={["Column", "Type", "From the file", "First values", "Check"]}>
                  {targets.map((c) => {
                    const at = map[c.name] ?? null;
                    const bad = problems.filter((p) => p[1] === c.name);
                    return (
                      <tr key={c.name}>
                        <td className="font-medium">{c.name}</td>
                        <td className="text-xs text-muted">
                          {c.typeName}
                          {!c.nullable && ", required"}
                        </td>
                        <td>
                          <Select label={`Source of ${c.name}`} className="h-6 w-48" value={at === null ? "" : String(at)} onChange={(v) => setMap({ ...map, [c.name]: v === "" ? null : Number(v) })} options={[{ value: "", label: c.default || c.identity ? "Default" : "Leave out" }, ...preview.data!.columns.map((n, i) => ({ value: String(i), label: n || `Column ${i + 1}` }))]} />
                        </td>
                        <td className="max-w-64 truncate font-mono text-xs text-muted">{at === null ? "" : rows!.slice(0, 4).map((r) => r[at] ?? "NULL").join(", ")}</td>
                        <td className="text-xs">{bad.length ? <span className="text-warn" title={bad.slice(0, 10).map((b) => (b[0] ? `Row ${b[0]}: ${b[2]}` : b[2])).join("\n")}>{bad[0]![0] ? `Row ${bad[0]![0]}: ` : ""}{bad[0]![2]}</span> : at !== null && <span className="text-ok">Looks right</span>}</td>
                      </tr>
                    );
                  })}
                </Table>
              </div>
              <p className="text-xs text-faint">The check covers the first {plural(rows!.length, "row")}. The database has the last word.</p>
              <div className="grid grid-cols-[1fr_8rem] gap-3">
                <Field label="If a row is refused">
                  <Select
                    label="If a row is refused"
                    value={mode}
                    onChange={(v) => setMode(v as typeof mode)}
                    options={[
                      { value: "all", label: "Import nothing: one transaction for the whole file" },
                      { value: "stop", label: "Stop, and keep the batches that were saved before" },
                      { value: "skip", label: "Leave the row out and go on" },
                    ]}
                  />
                </Field>
                <Field label="Rows per batch">
                  <NumberInput aria-label="Rows per batch" className="w-full" min={1} max={10000} value={batch} onCommit={setBatch} />
                </Field>
              </div>
              {mode !== "all" && <Note tone="warn">Rows are saved batch by batch. If the import stops or is cancelled, those that were saved stay in the table.</Note>}
            </>
          )}
          {job.error && <ErrorNote error={job.error} />}
        </div>
      )}
    </Dialog>
  );
}
export async function importDialog(at: At) {
  const path = await pickFile(`Import into ${at.table}`, "open", "", [["Data files", ["csv", "tsv", "txt", "json", "jsonl", "ndjson", "xlsx", "xls", "ods"]]]);
  if (path) await ask<undefined>((close) => <Body {...at} path={path} close={() => close()} />);
}

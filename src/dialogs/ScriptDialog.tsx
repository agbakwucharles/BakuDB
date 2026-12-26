import { useState } from "react";
import { Code, ErrorNote, Note } from "@/components/common";
import { Button, Checkbox, Dialog, Field, Select } from "@/components/ui";
import { call } from "@/lib/api";
import { baseName, count } from "@/lib/format";
import type { ScriptReport } from "@/lib/types";
import { ask, changed, useApp } from "@/store";
import { ENCODINGS, JobProgress, useJob } from "./ExportDialog";
import { pickFile } from "./ProfileDialog";

export function ScriptOutcome({ statements, errors, partial }: { statements: number | null; errors: string[]; partial: boolean }) {
  return errors.length ? (
    <ErrorNote error={`${count(errors.length)} ${errors.length === 1 ? "problem was" : "problems were"} reported.`}>
      <Code className="mt-2 max-h-52 whitespace-pre-wrap">{errors.join("\n")}</Code>
      <p className="mt-1 text-xs text-muted">{partial ? "What ran before stays in effect." : "Everything was undone."}</p>
    </ErrorNote>
  ) : (
    <Note>{statements === null ? "Finished without errors." : `${count(statements)} statements ran without errors.`}</Note>
  );
}

function Body({ id, database, path, close }: { id: string; database: string; path: string; close: () => void }) {
  const session = useApp((s) => s.sessions[id]);
  const [encoding, setEncoding] = useState("utf-8");
  const [singleTransaction, setSingle] = useState(true);
  const [stopOnError, setStop] = useState(true);
  const [report, setReport] = useState<ScriptReport | null>(null);
  const job = useJob();
  const production = session?.profile.environment === "production";
  const run = async () => {
    setReport(null);
    const r = await job.start((j) => call<ScriptReport>("script_run", { id, database, path, options: { encoding, singleTransaction, stopOnError }, job: j }));
    changed(id);
    if (r) setReport(r);
  };
  return (
    <Dialog
      open
      size="lg"
      onClose={() => !job.running && close()}
      title={`Run ${baseName(path)}`}
      description={[session?.profile.name, database, production && "production"].filter(Boolean).join(" / ")}
      footer={
        job.running ? (
          <Button onClick={job.cancel}>Cancel</Button>
        ) : (
          <>
            <Button onClick={close}>{report ? "Close" : "Cancel"}</Button>
            {!report && (
              <Button variant="primary" disabled={session?.profile.readOnly} onClick={() => void run()}>
                Run file
              </Button>
            )}
          </>
        )
      }
    >
      <div className="flex flex-col gap-3">
        <Note tone="warn">Every statement in the file runs with the rights of your connection. Only run files that you trust.</Note>
        {session?.profile.readOnly && <Note tone="warn">This connection is read-only.</Note>}
        <Field label="Encoding">
          <Select label="Encoding" value={encoding} onChange={setEncoding} options={[...ENCODINGS.filter((e) => e.value !== "utf-8-bom"), { value: "utf-16le", label: "UTF-16" }]} />
        </Field>
        <Checkbox checked={singleTransaction} onCheckedChange={(v) => setSingle(v === true)}>
          Run as one transaction, so that an error undoes everything
        </Checkbox>
        <Checkbox checked={stopOnError || singleTransaction} disabled={singleTransaction} onCheckedChange={(v) => setStop(v === true)}>
          Stop at the first error
        </Checkbox>
        {job.running && <JobProgress job={job} unit="bytes" />}
        {job.error && <ErrorNote error={job.error} />}
        {report && <ScriptOutcome statements={report.statements} errors={report.errors.map(([sql, e]) => `${e.message}\n    ${sql.split("\n")[0]}`)} partial={report.partial} />}
      </div>
    </Dialog>
  );
}
/** Runs a SQL file without loading it into the editor. It may be larger than the memory. */
export async function runScript(id: string, database: string) {
  const path = await pickFile("Run a SQL file", "open", "", [["SQL", ["sql"]]]);
  if (path) await ask<undefined>((close) => <Body id={id} database={database} path={path} close={() => close()} />);
}

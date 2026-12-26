import { Download, RefreshCw } from "lucide-react";
import { useState } from "react";
import { Bar, CopyButton, Notes, Result, SearchInput } from "@/components/common";
import { Editor } from "@/components/Editor";
import { Button, Checkbox, Select } from "@/components/ui";
import { saveText } from "@/dialogs/saveText";
import { call } from "@/lib/api";
import * as meta from "@/lib/meta";
import type { Code, CodeTarget } from "@/lib/types";
import { useAsync } from "@/lib/useAsync";
import { useApp, type Tab } from "@/store";

const TARGETS: { value: CodeTarget | "connection"; label: string }[] = [
  { value: "prisma", label: "Prisma schema" },
  { value: "typescript", label: "TypeScript interfaces" },
  { value: "python", label: "Python dataclasses" },
  { value: "sqlalchemy", label: "SQLAlchemy models" },
  { value: "sql", label: "CREATE statements" },
  { value: "queries", label: "Queries with parameters" },
  { value: "connection", label: "Connection strings" },
];

/** Templates for one connection. The password is always a placeholder. */
export function connectionTemplates(templates: [string, string][]) {
  return templates.map(([name, text]) => `# ${name}\n${text}\n`).join("\n");
}

function CodeView({ code, name }: { code: Code; name: string }) {
  const [text, setText] = useState(code.text);
  return (
    <div className="flex h-full min-h-0 flex-col">
      <Bar>
        <span className="text-xs text-muted">{text === code.text ? "You can change the text before you copy it." : "Changed by you"}</span>
        <div className="ml-auto flex items-center gap-1.5">
          <CopyButton text={text} label="Copy" />
          <Button size="sm" onClick={() => void saveText("Save code", `${name}.${code.extension}`, text)}>
            <Download />
            Save
          </Button>
        </div>
      </Bar>
      {code.notes.length > 0 && <Notes list={code.notes} tone="warn" className="max-h-32 overflow-y-auto border-b p-2" />}
      <div className="min-h-0 flex-1">
        <Editor value={text} onChange={setText} language={code.language} label="Generated code" />
      </div>
    </div>
  );
}

export function CodeTab({ tab }: { tab: Tab; focused: boolean }) {
  const id = tab.profileId!;
  const { database, schema } = tab;
  const version = useApp((s) => s.version[id] ?? 0);
  const [target, setTarget] = useState<CodeTarget | "connection">("typescript");
  const [picked, setPicked] = useState<string[]>(tab.object ? [tab.object.name] : []);
  const [search, setSearch] = useState("");
  const names = useAsync(`${id}/${database}/${schema}/${version}`, () => meta.objects(id, database, schema, "table"));
  const code = useAsync(`${id}/${database}/${schema}/${version}/${target}/${picked.join("\u0000")}`, async () => {
    if (target !== "connection") return call<Code>("code_generate", { id, database, schema, tables: picked, target });
    const list = await call<[string, string][]>("connection_templates", { id });
    return { text: connectionTemplates(list), language: "shell", extension: "txt", notes: ["Replace the placeholders. Keep real passwords out of files that you share."] } satisfies Code;
  });
  return (
    <div className="flex h-full min-h-0">
      <div className="flex w-60 shrink-0 flex-col gap-2 border-r bg-surface p-2">
        <Select label="Kind of code" value={target} onChange={(v) => setTarget(v as CodeTarget)} options={TARGETS} />
        {target !== "connection" && (
          <>
            <SearchInput label="Search tables" value={search} onChange={setSearch} />
            <Checkbox checked={picked.length === 0} onCheckedChange={() => setPicked([])}>
              All tables
            </Checkbox>
            <div className="min-h-0 flex-1 overflow-y-auto">
              <Result of={names}>
                {(list) => (
                  <div className="flex flex-col gap-1">
                    {list
                      .filter((t) => t.name.toLowerCase().includes(search.toLowerCase()))
                      .map((t) => (
                        <Checkbox key={t.name} checked={picked.includes(t.name)} onCheckedChange={(v) => setPicked(v === true ? [...picked, t.name] : picked.filter((x) => x !== t.name))}>
                          <span className="break-all">{t.name}</span>
                        </Checkbox>
                      ))}
                  </div>
                )}
              </Result>
            </div>
          </>
        )}
        <Button size="sm" className="mt-auto" onClick={code.reload}>
          <RefreshCw />
          Generate again
        </Button>
      </div>
      <div className="min-w-0 flex-1">
        <Result of={code}>{(c) => <CodeView key={`${target}${c.text}`} code={c} name={schema || "schema"} />}</Result>
      </div>
    </div>
  );
}

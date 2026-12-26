import { Save } from "lucide-react";
import { useState } from "react";
import { cellText, hexDump, isBinary, isShortened, prettyJson } from "@/lib/cells";
import { bytes } from "@/lib/format";
import type { Cell, Column, Edit } from "@/lib/types";
import { attempt } from "@/store";
import { CopyButton, Empty, Note } from "./common";
import { Button, Select, Textarea } from "./ui";

interface Props {
  column: Column;
  value: Cell;
  /** Reads the complete value of a shortened one */
  load?: () => Promise<Cell>;
  onEdit?: (v: Edit) => void;
}
/** Give it a `key` that changes with the cell. */
export function ValueView({ column, value: first, load, onEdit }: Props) {
  const [full, setFull] = useState<Cell | undefined>();
  const value = full !== undefined ? full : first;
  const text = cellText(value) ?? "";
  const json = !isBinary(value) && !isShortened(value) && /^\s*[[{"]/.test(text) ? prettyJson(text) : null;
  const [mode, setMode] = useState(json !== null && (column.category === "json" || /^\s*[[{]/.test(text)) ? "json" : isBinary(first) ? "hex" : "text");
  const [draft, setDraft] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const cut = isShortened(value);
  const shown = isBinary(value) ? (mode === "hex" ? hexDump(value.b) : value.b) : mode === "json" ? (json ?? text) : text;
  const problem = draft !== null && column.category === "json" && prettyJson(draft) === null ? "This is not valid JSON." : draft !== null && isBinary(value) && !/^([0-9a-f]{2})*$/i.test(draft.replace(/\s/g, "")) ? "Enter pairs of hexadecimal digits." : null;
  const editable = onEdit && !cut;
  const size = value === null ? 0 : typeof value === "object" ? value.n : new TextEncoder().encode(value).length;

  return (
    <div className="flex h-full min-h-0 flex-col gap-2 p-2">
      <div className="flex items-center gap-1.5">
        <span className="min-w-0 truncate font-medium">{column.name}</span>
        <span className="shrink-0 text-xs text-faint">
          {column.typeName}
          {value !== null && `, ${bytes(size)}`}
        </span>
        <div className="ml-auto flex items-center gap-1">
          {value !== null && !isBinary(value) && json !== null && (
            <Select
              label="Show as"
              className="h-6"
              value={mode}
              onChange={setMode}
              options={[
                { value: "json", label: "Formatted" },
                { value: "text", label: "As stored" },
              ]}
            />
          )}
          {value !== null && <CopyButton text={isBinary(value) ? value.b : text} label="Copy value" />}
        </div>
      </div>
      {cut && (
        <Note tone="warn">
          Only the beginning is shown.{" "}
          {load ? (
            <Button
              size="sm"
              busy={busy}
              onClick={async () => {
                setBusy(true);
                const v = await attempt(load());
                setBusy(false);
                if (v !== undefined) setFull(v);
              }}
            >
              Load all
            </Button>
          ) : (
            "Export the result to get complete values."
          )}
        </Note>
      )}
      {value === null && draft === null ? (
        <Empty title="NULL">There is no value in this cell.</Empty>
      ) : (
        <Textarea
          aria-label={`Value of ${column.name}`}
          spellCheck={false}
          readOnly={!editable}
          aria-invalid={problem !== null}
          className="min-h-0 flex-1 resize-none font-mono text-xs leading-5"
          value={draft ?? shown}
          onChange={(e) => setDraft(e.target.value)}
          onFocus={() => {
            // The dump is for reading. Digits can be edited.
            if (editable && isBinary(value) && mode === "hex") setMode("digits");
          }}
        />
      )}
      {problem && <p className="text-xs text-bad">{problem}</p>}
      {editable && (
        <div className="flex gap-1.5">
          {value === null && draft === null && (
            <Button size="sm" onClick={() => setDraft("")}>
              Enter a value
            </Button>
          )}
          {value !== null && (
            <Button size="sm" onClick={() => onEdit({ t: "null" })}>
              Set NULL
            </Button>
          )}
          {draft !== null && (
            <>
              <Button size="sm" onClick={() => setDraft(null)}>
                Undo
              </Button>
              <Button
                size="sm"
                variant="primary"
                disabled={problem !== null}
                onClick={() => {
                  onEdit(isBinary(value) || column.category === "binary" ? { t: "hex", v: draft.replace(/\s/g, "") } : { t: "text", v: draft });
                  setDraft(null);
                }}
              >
                <Save />
                Use this value
              </Button>
            </>
          )}
        </div>
      )}
    </div>
  );
}

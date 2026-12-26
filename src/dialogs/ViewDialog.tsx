import { lazy, Suspense, useState } from "react";
import { Loading, Note } from "@/components/common";
import { Button, Checkbox, Dialog, Field, Input } from "@/components/ui";
import * as meta from "@/lib/meta";
import { dialect, isMysql } from "@/lib/sql";
import type { ObjectInfo } from "@/lib/types";
import { ask, attempt, engineOf, useApp } from "@/store";
import { previewChanges } from "./SqlPreview";

// The menus of the explorer lead here, and the editor is too large to load at the start.
const Editor = lazy(() => import("@/components/Editor").then((m) => ({ default: m.Editor })));

interface At {
  id: string;
  database: string;
  schema: string;
  /** The view to change. Without it a new one is made. */
  view?: ObjectInfo;
}

/** SQLite and MySQL store the whole statement. Only the query is edited. */
export const viewQuery = (definition: string) => definition.replace(/^\s*CREATE\s[\s\S]*?\sAS\s+(?=\(*\s*(?:SELECT|WITH|VALUES|TABLE)\b)/i, "").replace(/;\s*$/, "").trim();

function Body({ id, database, schema, view, query, close }: At & { query: string; close: () => void }) {
  const session = useApp((s) => s.sessions[id]);
  const engine = engineOf(session) ?? "postgres";
  const [name, setName] = useState(view?.name ?? "");
  const [sql, setSql] = useState(query);
  const [materialized, setMaterialized] = useState(view?.kind === "materializedView");
  const preview = async () => {
    const ok = await previewChanges([{ op: "createView", schema, name: name.trim(), query: sql.trim().replace(/;\s*$/, ""), materialized, replace: view !== undefined }], { id, database, title: view ? `Change ${view.name}` : `Create ${name.trim()}`, done: view ? "View changed" : "View created" });
    if (ok) close();
  };
  return (
    <Dialog
      open
      size="xl"
      onClose={close}
      title={view ? `Edit ${view.name}` : "New view"}
      description={[session?.profile.name, database, schema].filter(Boolean).join(" / ")}
      footer={
        <>
          <Button onClick={close}>Cancel</Button>
          <Button variant="primary" disabled={!name.trim() || !sql.trim()} onClick={() => void preview()}>
            Preview SQL
          </Button>
        </>
      }
    >
      <div className="flex h-full flex-col gap-3">
        <div className="flex items-end gap-4">
          <Field label="Name" className="w-80">
            <Input autoFocus={!view} disabled={view !== undefined} value={name} onChange={(e) => setName(e.target.value)} />
          </Field>
          {engine === "postgres" && !view && (
            <Checkbox className="pb-1.5" checked={materialized} onCheckedChange={(v) => setMaterialized(v === true)}>
              Materialized: the result is stored until it is refreshed
            </Checkbox>
          )}
        </div>
        <div className="min-h-64 flex-1 overflow-hidden rounded border border-border">
          <Suspense fallback={<Loading />}>
            <Editor label="Query of the view" value={sql} language={dialect(engine)} onChange={setSql} />
          </Suspense>
        </div>
        {view && !isMysql(engine) && engine !== "sqlite" && view.kind === "view" && <Note>PostgreSQL keeps the existing columns of a view: new ones can only be added at the end. For other changes, drop the view and create it again.</Note>}
      </div>
    </Dialog>
  );
}
export async function newView(at: At) {
  let query = "";
  if (at.view) {
    const t = await attempt(meta.table(at.id, at.database, at.schema, at.view.name));
    if (!t) return;
    query = viewQuery(t.definition ?? "");
  }
  await ask<undefined>((close) => <Body {...at} query={query} close={() => close()} />);
}

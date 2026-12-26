import { CirclePlus, Trash2 } from "lucide-react";
import { useId, useState } from "react";
import { Empty, Note } from "@/components/common";
import { Button, Checkbox, Dialog, Field, IconButton, Input, Select, Tabs, TabsContent, TabsList } from "@/components/ui";
import * as meta from "@/lib/meta";
import type { CheckDef, ColumnDef, Engine, FkDef, KeyDef, ObjectInfo } from "@/lib/types";
import { ACTIONS, autoIdentity, emptyColumn, usualTypes } from "@/lib/types-list";
import { useAsync } from "@/lib/useAsync";
import { ask, engineOf, openTab, sqlInfo, useApp } from "@/store";
import { previewChanges } from "./SqlPreview";

export function TypeInput({ engine, value, onChange, label }: { engine: Engine; value: string; onChange: (v: string) => void; label: string }) {
  const id = useId();
  return (
    <>
      <Input aria-label={label} list={id} value={value} onChange={(e) => onChange(e.target.value)} className="font-mono text-xs" />
      <datalist id={id}>
        {usualTypes(engine).map((t) => (
          <option key={t} value={t} />
        ))}
      </datalist>
    </>
  );
}

/** Chooses columns in the order in which they are clicked. */
export function ColumnPicker({ names, value, onChange, label }: { names: string[]; value: string[]; onChange: (v: string[]) => void; label: string }) {
  return (
    <div role="group" aria-label={label} className="flex min-h-7 flex-wrap gap-1 rounded border border-border bg-background p-1">
      {names.filter(Boolean).map((n) => {
        const at = value.indexOf(n);
        return (
          <button key={n} type="button" aria-pressed={at >= 0} onClick={() => onChange(at >= 0 ? value.filter((x) => x !== n) : [...value, n])} className={`rounded px-1.5 py-0.5 text-xs ${at >= 0 ? "bg-accent-solid text-white" : "bg-raised text-muted hover:text-foreground"}`}>
            {n}
            {at >= 0 && value.length > 1 && <span className="ml-1 opacity-80">{at + 1}</span>}
          </button>
        );
      })}
      {!names.some(Boolean) && <span className="px-1 text-xs text-faint">Name the columns first</span>}
    </div>
  );
}

export function ForeignKeyForm({ id, database, schema, names, value, onChange }: { id: string; database: string; schema: string; names: string[]; value: FkDef; onChange: (v: FkDef) => void }) {
  const cap = useApp((s) => sqlInfo(s.sessions[id])?.capabilities);
  const schemas = useAsync(cap?.schemas ? `${id}/${database}` : null, () => meta.schemas(id, database));
  const list = useAsync(`${id}/${database}/${value.refSchema}`, () => meta.objects(id, database, value.refSchema || schema, "table"));
  const target = useAsync(value.refTable ? `${id}/${database}/${value.refSchema}/${value.refTable}` : null, () => meta.table(id, database, value.refSchema || schema, value.refTable));
  const set = (c: Partial<FkDef>) => onChange({ ...value, ...c });
  return (
    <div className="flex flex-col gap-2">
      <Field label="Columns of this table">
        <ColumnPicker label="Columns of this table" names={names} value={value.columns} onChange={(columns) => set({ columns })} />
      </Field>
      <div className="grid grid-cols-2 gap-2">
        {cap?.schemas && (
          <Field label="Schema">
            <Select label="Schema of the referenced table" value={value.refSchema} onChange={(refSchema) => set({ refSchema, refTable: "", refColumns: [] })} options={[...new Set([value.refSchema, ...(schemas.data ?? []).filter((s) => !s.system).map((s) => s.name)])].map((s) => ({ value: s, label: s }))} />
          </Field>
        )}
        <Field label="References table">
          <Select
            label="Referenced table"
            value={value.refTable}
            onChange={(refTable) => {
              set({ refTable, refColumns: [] });
              // Most keys point at the primary key.
              void meta.table(id, database, value.refSchema || schema, refTable).then((t) => onChange({ ...value, refTable, refColumns: t.primaryKey?.columns ?? [] }), () => undefined);
            }}
            options={[...(value.refTable ? [] : [{ value: "", label: "Choose" }]), ...(list.data ?? []).map((t) => ({ value: t.name, label: t.name }))]}
          />
        </Field>
      </div>
      {target.data && (
        <Field label="Referenced columns, in the same order">
          <ColumnPicker label="Referenced columns" names={target.data.columns.map((c) => c.name)} value={value.refColumns} onChange={(refColumns) => set({ refColumns })} />
        </Field>
      )}
      <div className="grid grid-cols-2 gap-2">
        {(["onDelete", "onUpdate"] as const).map((k) => (
          <Field key={k} label={k === "onDelete" ? "When the referenced row is deleted" : "When its key changes"}>
            <Select label={k} value={value[k] ?? "NO ACTION"} onChange={(v) => set({ [k]: v === "NO ACTION" ? null : v })} options={ACTIONS.map((a) => ({ value: a, label: a.toLowerCase() }))} />
          </Field>
        ))}
      </div>
    </div>
  );
}
export const emptyFk = (schema: string): FkDef => ({ name: null, columns: [], refSchema: schema, refTable: "", refColumns: [], onUpdate: null, onDelete: null });

type Draft = ColumnDef & { key: string; pk: boolean; unique: boolean };
interface At {
  id: string;
  database: string;
  schema: string;
}

function Body({ id, database, schema, close }: At & { close: () => void }) {
  const session = useApp((s) => s.sessions[id]);
  const engine = engineOf(session) ?? "postgres";
  const cap = sqlInfo(session)?.capabilities;
  const auto = autoIdentity(engine);
  const make = (c: Partial<Draft> = {}): Draft => ({ ...emptyColumn(engine), key: crypto.randomUUID(), pk: false, unique: false, ...c });
  const [name, setName] = useState("");
  const [comment, setComment] = useState("");
  const [cols, setCols] = useState<Draft[]>(() => [make({ name: "id", typeName: engine === "sqlite" ? "INTEGER" : "bigint", nullable: false, pk: true, identity: auto }), make()]);
  const [fks, setFks] = useState<FkDef[]>([]);
  const [checks, setChecks] = useState<CheckDef[]>([]);
  const [uniques, setUniques] = useState<KeyDef[]>([]);
  const used = cols.filter((c) => c.name.trim());
  const names = used.map((c) => c.name.trim());
  const twice = names.find((n, i) => names.indexOf(n) !== i);
  const problem = !name.trim() ? "Name the table." : !used.length ? "Add at least one column." : twice ? `The column “${twice}” exists twice.` : fks.some((f) => !f.columns.length || !f.refTable || f.columns.length !== f.refColumns.length) ? "A foreign key is not complete." : checks.some((c) => !c.expression.trim()) ? "A check has no condition." : null;
  const patch = (key: string, c: Partial<Draft>) => setCols(cols.map((x) => (x.key === key ? { ...x, ...c } : x)));
  const preview = async () => {
    const ok = await previewChanges(
      [
        {
          op: "createTable",
          table: {
            schema,
            name: name.trim(),
            comment: comment.trim() || null,
            columns: used.map(({ key: _k, pk, unique: _u, ...c }) => ({ ...c, name: c.name.trim(), nullable: pk ? false : c.nullable, default: c.default?.trim() || null })),
            primaryKey: used.some((c) => c.pk) ? { name: null, columns: used.filter((c) => c.pk).map((c) => c.name.trim()) } : null,
            uniques: [...used.filter((c) => c.unique).map((c) => ({ name: null, columns: [c.name.trim()] })), ...uniques.filter((u) => u.columns.length)],
            checks,
            foreignKeys: fks,
          },
        },
      ],
      { id, database, title: `Create ${name.trim()}`, done: `${name.trim()} created` },
    );
    if (!ok) return;
    close();
    const object: ObjectInfo = { kind: "table", schema, name: name.trim(), id: null, detail: null };
    openTab({ kind: "table", title: object.name, profileId: id, database, schema, object, view: "structure" });
  };
  return (
    <Dialog
      open
      size="xl"
      onClose={close}
      title="New table"
      description={[session?.profile.name, database, schema].filter(Boolean).join(" / ")}
      footer={
        <>
          {problem && <span className="mr-auto self-center text-xs text-muted">{problem}</span>}
          <Button onClick={close}>Cancel</Button>
          <Button variant="primary" disabled={problem !== null} onClick={() => void preview()}>
            Preview SQL
          </Button>
        </>
      }
    >
      <div className="grid grid-cols-2 gap-3">
        <Field label="Name">
          <Input autoFocus value={name} onChange={(e) => setName(e.target.value)} />
        </Field>
        {cap?.comments && (
          <Field label="Comment">
            <Input value={comment} onChange={(e) => setComment(e.target.value)} />
          </Field>
        )}
      </div>
      <Tabs defaultValue="columns" className="mt-3">
        <TabsList
          className="-mx-4 mb-3 px-4"
          items={[
            { value: "columns", label: "Columns", count: used.length },
            { value: "fks", label: "Foreign keys", count: fks.length },
            { value: "rules", label: "Unique and checks", count: checks.length + uniques.length },
          ]}
        />
        <TabsContent value="columns">
          <table className="w-full">
            <thead>
              <tr className="text-left text-xs text-muted [&_th]:pb-1 [&_th]:font-medium">
                <th>Name</th>
                <th className="w-48">Type</th>
                <th className="w-44">Default</th>
                <th className="w-12 text-center">Key</th>
                <th className="w-16 text-center">Required</th>
                <th className="w-14 text-center">Unique</th>
                {auto && <th className="w-14 text-center">Auto</th>}
                <th className="w-8" />
              </tr>
            </thead>
            <tbody className="[&_td]:py-0.5 [&_td]:pr-1.5">
              {cols.map((c, i) => (
                <tr key={c.key}>
                  <td>
                    <Input aria-label={`Name of column ${i + 1}`} value={c.name} onChange={(e) => patch(c.key, { name: e.target.value })} />
                  </td>
                  <td>
                    <TypeInput engine={engine} label={`Type of column ${i + 1}`} value={c.typeName} onChange={(typeName) => patch(c.key, { typeName })} />
                  </td>
                  <td>
                    <Input aria-label={`Default of column ${i + 1}`} placeholder="SQL expression" disabled={c.identity !== null} value={c.default ?? ""} onChange={(e) => patch(c.key, { default: e.target.value })} className="font-mono text-xs" />
                  </td>
                  {(
                    [
                      ["Primary key", c.pk, (v) => patch(c.key, { pk: v }), false],
                      ["Required", c.pk || !c.nullable, (v) => patch(c.key, { nullable: !v }), c.pk],
                      ["Unique", c.unique, (v) => patch(c.key, { unique: v }), c.pk],
                      ...(auto ? [["Counts up by itself", c.identity !== null, (v: boolean) => patch(c.key, { identity: v ? auto : null, default: null }), false]] : []),
                    ] as [string, boolean, (v: boolean) => void, boolean][]
                  ).map(([l, v, on, off]) => (
                    <td key={l}>
                      <Checkbox className="justify-center" aria-label={`${l}: column ${i + 1}`} checked={v} disabled={off} onCheckedChange={(x) => on(x === true)} />
                    </td>
                  ))}
                  <td>
                    <IconButton label="Remove column" onClick={() => setCols(cols.filter((x) => x.key !== c.key))}>
                      <Trash2 />
                    </IconButton>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
          <Button size="sm" className="mt-2" onClick={() => setCols([...cols, make()])}>
            <CirclePlus />
            Add column
          </Button>
          {engine === "sqlite" && <Note className="mt-3">In SQLite, a single INTEGER primary key numbers new rows by itself.</Note>}
        </TabsContent>
        <TabsContent value="fks" className="flex flex-col gap-3">
          {!fks.length && <Empty title="No foreign keys">A foreign key makes sure that a value exists in another table.</Empty>}
          {fks.map((f, i) => (
            <div key={i} className="relative rounded border border-border p-3 pr-10">
              <ForeignKeyForm id={id} database={database} schema={schema} names={names} value={f} onChange={(v) => setFks((l) => l.map((x, j) => (j === i ? v : x)))} />
              <IconButton label="Remove foreign key" className="absolute top-2 right-2" onClick={() => setFks(fks.filter((_, j) => j !== i))}>
                <Trash2 />
              </IconButton>
            </div>
          ))}
          <Button size="sm" className="self-start" onClick={() => setFks([...fks, emptyFk(schema)])}>
            <CirclePlus />
            Add foreign key
          </Button>
        </TabsContent>
        <TabsContent value="rules" className="flex flex-col gap-2">
          {uniques.map((u, i) => (
            <div key={i} className="flex items-end gap-1.5">
              <Field label="Unique together" className="flex-1">
                <ColumnPicker label="Unique together" names={names} value={u.columns} onChange={(columns) => setUniques(uniques.map((x, j) => (j === i ? { ...x, columns } : x)))} />
              </Field>
              <IconButton label="Remove unique constraint" onClick={() => setUniques(uniques.filter((_, j) => j !== i))}>
                <Trash2 />
              </IconButton>
            </div>
          ))}
          {checks.map((c, i) => (
            <div key={i} className="flex items-end gap-1.5">
              <Field label="Every row has to satisfy" className="flex-1">
                <Input className="font-mono text-xs" placeholder="price >= 0" value={c.expression} onChange={(e) => setChecks(checks.map((x, j) => (j === i ? { ...x, expression: e.target.value } : x)))} />
              </Field>
              <IconButton label="Remove check" onClick={() => setChecks(checks.filter((_, j) => j !== i))}>
                <Trash2 />
              </IconButton>
            </div>
          ))}
          <div className="flex gap-1.5">
            <Button size="sm" onClick={() => setUniques([...uniques, { name: null, columns: [] }])}>
              <CirclePlus />
              Add unique constraint
            </Button>
            <Button size="sm" onClick={() => setChecks([...checks, { name: null, expression: "" }])}>
              <CirclePlus />
              Add check
            </Button>
          </div>
        </TabsContent>
      </Tabs>
    </Dialog>
  );
}
export const tableDesigner = (at: At) => ask<undefined>((close) => <Body {...at} close={() => close()} />);

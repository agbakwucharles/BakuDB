import { CirclePlus, Pencil, Trash2 } from "lucide-react";
import { useState, type ReactNode } from "react";
import { Bar, Code, CopyButton, Empty, Facts, Note, Panel, Result, Table } from "@/components/common";
import { Badge, Button, Checkbox, Dialog, Field, IconButton, Input, Select, Tabs, TabsContent, TabsList } from "@/components/ui";
import { previewChanges } from "@/dialogs/SqlPreview";
import { ColumnPicker, emptyFk, ForeignKeyForm, TypeInput } from "@/dialogs/TableDesigner";
import { useCommand } from "@/lib/commands";
import { bytes, count } from "@/lib/format";
import * as meta from "@/lib/meta";
import type { Change, ColumnDef, FkDef, TableDetail } from "@/lib/types";
import { autoIdentity, emptyColumn, METHODS } from "@/lib/types-list";
import { useAsync } from "@/lib/useAsync";
import { ask, engineOf, openTab, patchTab, sqlInfo, useApp, type Tab } from "@/store";
import { TableData } from "./TableData";

interface At {
  id: string;
  database: string;
  schema: string;
}

function ColumnDialog({ at, table, from, close }: { at: At; table: TableDetail; from?: ColumnDef; close: (c?: Change) => void }) {
  const session = useApp((s) => s.sessions[at.id]);
  const engine = engineOf(session) ?? "postgres";
  const cap = sqlInfo(session)?.capabilities;
  const [c, setC] = useState<ColumnDef>(from ?? emptyColumn(engine));
  const [using, setUsing] = useState("");
  const set = (x: Partial<ColumnDef>) => setC({ ...c, ...x });
  const auto = autoIdentity(engine);
  const on = { schema: at.schema, table: table.name };
  // SQLite can only rename a column.
  const nameOnly = from !== undefined && !cap?.alterColumn;
  const name = c.name.trim();
  const problem = !name ? "Name the column." : table.columns.some((x) => x.name === name && x.name !== from?.name) ? "This name is used by another column." : !c.typeName.trim() ? "Choose a type." : null;
  const done = () => {
    const to = { ...c, name, typeName: c.typeName.trim(), default: c.default?.trim() || null, comment: c.comment?.trim() || null };
    close(from ? { op: "alterColumn", ...on, from, to, using: using.trim() || null } : { op: "addColumn", ...on, column: to });
  };
  return (
    <Dialog
      open
      size="lg"
      onClose={() => close()}
      title={from ? `Edit column ${from.name}` : "Add column"}
      footer={
        <>
          {problem && <span className="mr-auto self-center text-xs text-muted">{problem}</span>}
          <Button onClick={() => close()}>Cancel</Button>
          <Button variant="primary" disabled={problem !== null} onClick={done}>
            Preview SQL
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-3">
        {nameOnly && <Note>SQLite can rename a column, but it cannot change its type or rules. For that, a new table has to be made and the rows copied.</Note>}
        <div className="grid grid-cols-2 gap-3">
          <Field label="Name">
            <Input autoFocus value={c.name} onChange={(e) => set({ name: e.target.value })} />
          </Field>
          {!nameOnly && (
            <Field label="Type">
              <TypeInput engine={engine} label="Type" value={c.typeName} onChange={(typeName) => set({ typeName })} />
            </Field>
          )}
        </div>
        {!nameOnly && (
          <>
            <Field label="Default" hint="A SQL expression, such as 0, 'new' or now()">
              <Input className="font-mono text-xs" disabled={c.identity !== null || c.generated !== null} value={c.default ?? ""} onChange={(e) => set({ default: e.target.value })} />
            </Field>
            <div className="flex gap-5">
              <Checkbox checked={!c.nullable} onCheckedChange={(v) => set({ nullable: v !== true })}>
                Required (NOT NULL)
              </Checkbox>
              {auto && (
                <Checkbox checked={c.identity !== null} onCheckedChange={(v) => set({ identity: v === true ? (from?.identity ?? auto) : null, default: null })}>
                  Counts up by itself
                </Checkbox>
              )}
            </div>
            {cap?.comments && (
              <Field label="Comment">
                <Input value={c.comment ?? ""} onChange={(e) => set({ comment: e.target.value })} />
              </Field>
            )}
            {engine === "postgres" && from && from.typeName !== c.typeName && (
              <Field label="Convert existing values with" hint="Needed when PostgreSQL cannot convert the values by itself">
                <Input className="font-mono text-xs" placeholder={`${from.name}::${c.typeName}`} value={using} onChange={(e) => setUsing(e.target.value)} />
              </Field>
            )}
          </>
        )}
      </div>
    </Dialog>
  );
}

function IndexDialog({ at, table, close }: { at: At; table: TableDetail; close: (c?: Change) => void }) {
  const engine = engineOf(useApp((s) => s.sessions[at.id])) ?? "postgres";
  const methods = METHODS[engine];
  const [columns, setColumns] = useState<string[]>([]);
  const [name, setName] = useState("");
  const [unique, setUnique] = useState(false);
  const [method, setMethod] = useState(methods?.[0] ?? "");
  const [filter, setFilter] = useState("");
  const [concurrently, setConcurrently] = useState(false);
  const auto = [table.name, ...columns, "idx"].join("_").slice(0, 63);
  return (
    <Dialog
      open
      size="lg"
      onClose={() => close()}
      title="Add index"
      footer={
        <>
          <Button onClick={() => close()}>Cancel</Button>
          <Button variant="primary" disabled={!columns.length} onClick={() => close({ op: "createIndex", schema: at.schema, table: table.name, name: name.trim() || auto, unique, method: method && method !== methods?.[0] ? method : null, columns, filter: filter.trim() || null, concurrently })}>
            Preview SQL
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-3">
        <Field label="Columns, in the order you choose them">
          <ColumnPicker label="Columns" names={table.columns.map((c) => c.name)} value={columns} onChange={setColumns} />
        </Field>
        <div className="grid grid-cols-2 gap-3">
          <Field label="Name">
            <Input value={name} placeholder={auto} onChange={(e) => setName(e.target.value)} />
          </Field>
          {methods && (
            <Field label="Method">
              <Select label="Method" value={method} onChange={setMethod} options={methods.map((m) => ({ value: m, label: m }))} />
            </Field>
          )}
        </div>
        {(engine === "postgres" || engine === "sqlite") && (
          <Field label="Only rows where" hint="Optional. Makes a partial index.">
            <Input className="font-mono text-xs" value={filter} onChange={(e) => setFilter(e.target.value)} />
          </Field>
        )}
        <Checkbox checked={unique} onCheckedChange={(v) => setUnique(v === true)}>
          Values must be unique
        </Checkbox>
        {engine === "postgres" && (
          <Checkbox checked={concurrently} onCheckedChange={(v) => setConcurrently(v === true)}>
            Build without blocking writes (CONCURRENTLY). It takes longer and cannot run in a transaction.
          </Checkbox>
        )}
      </div>
    </Dialog>
  );
}

function FkDialog({ at, table, close }: { at: At; table: TableDetail; close: (c?: Change) => void }) {
  const [v, setV] = useState<FkDef>(emptyFk(at.schema));
  const ok = v.columns.length > 0 && v.refTable !== "" && v.columns.length === v.refColumns.length;
  return (
    <Dialog
      open
      size="lg"
      onClose={() => close()}
      title="Add foreign key"
      footer={
        <>
          {!ok && <span className="mr-auto self-center text-xs text-muted">Choose the same number of columns on both sides.</span>}
          <Button onClick={() => close()}>Cancel</Button>
          <Button variant="primary" disabled={!ok} onClick={() => close({ op: "addForeignKey", schema: at.schema, table: table.name, key: v })}>
            Preview SQL
          </Button>
        </>
      }
    >
      <ForeignKeyForm {...at} names={table.columns.map((c) => c.name)} value={v} onChange={setV} />
    </Dialog>
  );
}

function ConstraintDialog({ at, table, close }: { at: At; table: TableDetail; close: (c?: Change) => void }) {
  const [kind, setKind] = useState("unique");
  const [columns, setColumns] = useState<string[]>([]);
  const [expression, setExpression] = useState("");
  const [name, setName] = useState("");
  const on = { schema: at.schema, table: table.name };
  const key = { name: name.trim() || null, columns };
  const change: Change = kind === "check" ? { op: "addCheck", ...on, check: { name: key.name, expression: expression.trim() } } : kind === "unique" ? { op: "addUnique", ...on, key } : { op: "addPrimaryKey", ...on, key };
  return (
    <Dialog
      open
      size="lg"
      onClose={() => close()}
      title="Add constraint"
      footer={
        <>
          <Button onClick={() => close()}>Cancel</Button>
          <Button variant="primary" disabled={kind === "check" ? !expression.trim() : !columns.length} onClick={() => close(change)}>
            Preview SQL
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-3">
        <div className="grid grid-cols-2 gap-3">
          <Field label="Kind">
            <Select label="Kind" value={kind} onChange={setKind} options={[{ value: "unique", label: "Unique" }, { value: "check", label: "Check" }, ...(table.primaryKey ? [] : [{ value: "primaryKey", label: "Primary key" }])]} />
          </Field>
          <Field label="Name">
            <Input placeholder="Chosen by the database" value={name} onChange={(e) => setName(e.target.value)} />
          </Field>
        </div>
        {kind === "check" ? (
          <Field label="Every row has to satisfy">
            <Input className="font-mono text-xs" placeholder="price >= 0" value={expression} onChange={(e) => setExpression(e.target.value)} />
          </Field>
        ) : (
          <Field label="Columns">
            <ColumnPicker label="Columns" names={table.columns.map((c) => c.name)} value={columns} onChange={setColumns} />
          </Field>
        )}
      </div>
    </Dialog>
  );
}

const mono = "selectable font-mono text-xs";
const None = () => <span className="text-faint">none</span>;

function Section({ hint, action, children }: { hint?: ReactNode; action?: ReactNode; children: ReactNode }) {
  return (
    <div className="flex h-full min-h-0 flex-col">
      {(action || hint) && (
        <Bar>
          {action}
          {hint && <span className="text-xs text-muted">{hint}</span>}
        </Bar>
      )}
      <div className="min-h-0 flex-1 overflow-auto">{children}</div>
    </div>
  );
}

function Body({ tab, table: t, focused, reload }: { tab: Tab; table: TableDetail; focused: boolean; reload: () => void }) {
  const at: At = { id: tab.profileId!, database: tab.database, schema: tab.schema };
  const session = useApp((s) => s.sessions[at.id]);
  const version = useApp((s) => s.version[at.id] ?? 0);
  const cap = sqlInfo(session)?.capabilities;
  const engine = engineOf(session) ?? "postgres";
  const isTable = t.kind === "table";
  const ddl = isTable && !session?.profile.readOnly;
  // SQLite cannot change the constraints of a table that exists.
  const rules = ddl && cap?.alterConstraints === true;
  const view = tab.view ?? "data";
  const [seen, setSeen] = useState(view === "data");
  if (view === "data" && !seen) setSeen(true);
  const others = useAsync(view === "relationships" ? `${at.id}/${at.database}/${at.schema}/${version}` : null, () => meta.tables(at.id, at.database, at.schema));
  const incoming = (others.data ?? []).flatMap((o) => o.foreignKeys.filter((f) => f.refTable === t.name && f.refSchema === at.schema).map((fk) => ({ o, fk })));
  useCommand("refresh", reload, focused && view !== "data");

  const on = { schema: at.schema, table: t.name };
  const run = (change: Change, title: string, type?: string) => void previewChanges([change], { id: at.id, database: at.database, title, type });
  const design = async (title: string, render: (close: (c?: Change) => void) => ReactNode) => {
    const change = await ask<Change>(render);
    if (change) run(change, title);
  };
  const dropConstraint = (name: string | null, kind: "primaryKey" | "unique" | "check" | "foreignKey") =>
    rules && name !== null ? (
      <IconButton label={`Drop ${name}`} className="size-6" onClick={() => run({ op: "dropConstraint", ...on, name, kind }, `Drop ${name}`)}>
        <Trash2 />
      </IconButton>
    ) : null;
  const go = (schema: string, name: string) => openTab({ kind: "table", title: name, profileId: at.id, database: at.database, schema, object: { kind: "table", schema, name, id: null, detail: null }, view: "structure" });
  const link = (schema: string, name: string) => (
    <button type="button" className="text-(--series-1) hover:underline" onClick={() => go(schema, name)}>
      {schema && schema !== at.schema ? `${schema}.${name}` : name}
    </button>
  );
  const constraints = t.uniques.length + t.checks.length + t.otherConstraints.length + (t.primaryKey ? 1 : 0);
  const cell = "min-h-0 flex-1 data-[state=inactive]:hidden";

  return (
    <Tabs value={view} onValueChange={(v) => patchTab(tab.id, { view: v })} className="flex h-full min-h-0 flex-col">
      <TabsList
        items={[
          { value: "data", label: "Data" },
          { value: "structure", label: "Structure", count: t.columns.length },
          ...(isTable || t.indexes.length ? [{ value: "indexes", label: "Indexes", count: t.indexes.length }] : []),
          ...(isTable
            ? [
                { value: "relationships", label: "Relationships", count: t.foreignKeys.length },
                { value: "constraints", label: "Constraints", count: constraints },
              ]
            : []),
          { value: "triggers", label: "Triggers", count: t.triggers.length },
          { value: "definition", label: "Definition" },
        ]}
      />
      {/* Kept while other parts are shown, because it can hold changes. */}
      <TabsContent value="data" forceMount className={cell}>
        {seen && <TableData tab={tab} table={t} focused={focused && view === "data"} reloadTable={reload} />}
      </TabsContent>
      <TabsContent value="structure" className={cell}>
        <Section
          action={
            ddl && (
              <Button size="sm" onClick={() => void design("Add column", (close) => <ColumnDialog at={at} table={t} close={close} />)}>
                <CirclePlus />
                Add column
              </Button>
            )
          }
        >
          <Table head={["Column", "Type", "Required", "Default", ...(cap?.comments ? ["Comment"] : []), ""]}>
            {t.columns.map((c) => (
              <tr key={c.name}>
                <td className="font-medium">
                  <span className="flex items-center gap-1.5">
                    <span className="selectable">{c.name}</span>
                    {t.primaryKey?.columns.includes(c.name) && <Badge tone="warn">PK</Badge>}
                    {t.foreignKeys.some((f) => f.columns.includes(c.name)) && <Badge>FK</Badge>}
                  </span>
                </td>
                <td className={mono} title={c.enumValues?.join(", ")}>
                  {c.typeName}
                </td>
                <td>{c.nullable ? <span className="text-faint">no</span> : "yes"}</td>
                <td className={mono}>{c.generated ? `generated: ${c.generated}` : c.identity ? (c.identity === "auto_increment" ? "auto increment" : `identity ${c.identity}`) : (c.default ?? <None />)}</td>
                {cap?.comments && <td className="selectable max-w-80 truncate text-muted">{c.comment}</td>}
                <td className="w-16 text-right whitespace-nowrap">
                  {ddl && (
                    <>
                      <IconButton label={`Edit ${c.name}`} className="size-6" onClick={() => void design(`Change ${c.name}`, (close) => <ColumnDialog at={at} table={t} from={c} close={close} />)}>
                        <Pencil />
                      </IconButton>
                      <IconButton label={`Drop ${c.name}`} className="size-6" onClick={() => run({ op: "dropColumn", ...on, column: c.name, cascade: false }, `Drop column ${c.name}`, c.name)}>
                        <Trash2 />
                      </IconButton>
                    </>
                  )}
                </td>
              </tr>
            ))}
          </Table>
          <Facts
            className="border-t p-3"
            rows={[
              t.owner !== null && ["Owner", t.owner],
              ["Estimated rows", t.estimatedRows !== null && t.estimatedRows >= 0 ? count(t.estimatedRows) : null],
              ["Size", t.sizeBytes === null ? null : bytes(t.sizeBytes)],
              t.comment !== null && ["Comment", t.comment],
              isTable && ["Rows are identified by", t.rowKey.columns.length ? t.rowKey.columns.join(", ") : "nothing, so they cannot be edited here"],
            ]}
          />
        </Section>
      </TabsContent>
      <TabsContent value="indexes" className={cell}>
        <Section
          action={
            ddl && (
              <Button size="sm" onClick={() => void design("Add index", (close) => <IndexDialog at={at} table={t} close={close} />)}>
                <CirclePlus />
                Add index
              </Button>
            )
          }
        >
          {t.indexes.length ? (
            <Table head={["Index", "Columns", "Kind", "Size", ...(engine === "postgres" ? ["Scans"] : []), "Definition", ""]}>
              {t.indexes.map((i) => (
                <tr key={i.name}>
                  <td className="selectable font-medium">{i.name}</td>
                  <td className="selectable">{i.columns.join(", ")}</td>
                  <td>
                    <span className="flex gap-1">
                      {i.method && <Badge>{i.method}</Badge>}
                      {i.unique && <Badge>unique</Badge>}
                      {i.constraint && <Badge>constraint</Badge>}
                    </span>
                  </td>
                  <td>{i.sizeBytes === null ? <span className="text-faint">n/a</span> : bytes(i.sizeBytes)}</td>
                  {engine === "postgres" && <td title="Since the statistics of the server were last reset">{i.scans === null ? <span className="text-faint">n/a</span> : count(i.scans)}</td>}
                  <td className={`${mono} max-w-96 truncate`} title={i.definition}>
                    {i.definition}
                  </td>
                  <td className="w-9 text-right">
                    {ddl && !i.constraint && (
                      <IconButton label={`Drop ${i.name}`} className="size-6" onClick={() => run({ op: "dropObject", kind: "index", schema: at.schema, name: i.name, table: t.name, cascade: false }, `Drop index ${i.name}`)}>
                        <Trash2 />
                      </IconButton>
                    )}
                  </td>
                </tr>
              ))}
            </Table>
          ) : (
            <Empty title="No indexes" />
          )}
        </Section>
      </TabsContent>
      <TabsContent value="relationships" className={cell}>
        <Section
          action={
            <>
              {rules && (
                <Button size="sm" onClick={() => void design("Add foreign key", (close) => <FkDialog at={at} table={t} close={close} />)}>
                  <CirclePlus />
                  Add foreign key
                </Button>
              )}
              <Button size="sm" onClick={() => openTab({ kind: "diagram", title: `Diagram: ${at.schema || at.database}`, profileId: at.id, database: at.database, schema: at.schema, view: t.name })}>
                Show in diagram
              </Button>
            </>
          }
          hint={ddl && !rules ? "SQLite can only define foreign keys when a table is created." : undefined}
        >
          <div className="flex flex-col gap-3 p-3">
            <Panel title="This table refers to" bodyClass="p-0">
              {t.foreignKeys.length ? (
                <Table head={["Name", "Columns", "Refers to", "On delete", "On update", ""]}>
                  {t.foreignKeys.map((f, i) => (
                    <tr key={i}>
                      <td className="selectable font-medium">{f.name ?? <span className="text-faint">unnamed</span>}</td>
                      <td>{f.columns.join(", ")}</td>
                      <td>
                        {link(f.refSchema, f.refTable)} ({f.refColumns.join(", ")})
                      </td>
                      <td>{(f.onDelete ?? "no action").toLowerCase()}</td>
                      <td>{(f.onUpdate ?? "no action").toLowerCase()}</td>
                      <td className="w-9 text-right">{dropConstraint(f.name, "foreignKey")}</td>
                    </tr>
                  ))}
                </Table>
              ) : (
                <p className="p-3 text-muted">No foreign keys.</p>
              )}
            </Panel>
            <Panel title="Tables that refer to this one" bodyClass="p-0">
              <Result of={others}>
                {() =>
                  incoming.length ? (
                    <Table head={["Table", "Columns", "Refers to", "On delete"]}>
                      {incoming.map(({ o, fk }, i) => (
                        <tr key={i}>
                          <td>{link(o.schema, o.name)}</td>
                          <td>{fk.columns.join(", ")}</td>
                          <td>{fk.refColumns.join(", ")}</td>
                          <td>{(fk.onDelete ?? "no action").toLowerCase()}</td>
                        </tr>
                      ))}
                    </Table>
                  ) : (
                    <p className="p-3 text-muted">None{cap?.schemas ? " in this schema" : ""}.</p>
                  )
                }
              </Result>
            </Panel>
          </div>
        </Section>
      </TabsContent>
      <TabsContent value="constraints" className={cell}>
        <Section
          action={
            rules && (
              <Button size="sm" onClick={() => void design("Add constraint", (close) => <ConstraintDialog at={at} table={t} close={close} />)}>
                <CirclePlus />
                Add constraint
              </Button>
            )
          }
          hint={ddl && !rules ? "SQLite can only define constraints when a table is created. A unique index can be added at any time." : undefined}
        >
          {constraints ? (
            <Table head={["Name", "Kind", "Rule", ""]}>
              {[
                ...(t.primaryKey ? [{ name: t.primaryKey.name, kind: "primaryKey" as const, label: "Primary key", rule: t.primaryKey.columns.join(", ") }] : []),
                ...t.uniques.map((u) => ({ name: u.name, kind: "unique" as const, label: "Unique", rule: u.columns.join(", ") })),
                ...t.checks.map((c) => ({ name: c.name, kind: "check" as const, label: "Check", rule: c.expression })),
                ...t.otherConstraints.map((c) => ({ name: c.name, kind: null, label: "Other", rule: c.definition })),
              ].map((c, i) => (
                <tr key={i}>
                  <td className="selectable font-medium">{c.name ?? <span className="text-faint">unnamed</span>}</td>
                  <td>{c.label}</td>
                  <td className={mono}>{c.rule}</td>
                  <td className="w-9 text-right">{c.kind && dropConstraint(c.name, c.kind)}</td>
                </tr>
              ))}
            </Table>
          ) : (
            <Empty title="No constraints" />
          )}
        </Section>
      </TabsContent>
      <TabsContent value="triggers" className={cell}>
        <Section>
          {t.triggers.length ? (
            <div className="flex flex-col gap-3 p-3">
              {t.triggers.map((x) => (
                <Panel
                  key={x.name}
                  title={x.name}
                  actions={
                    ddl && (
                      <IconButton label={`Drop ${x.name}`} className="size-6" onClick={() => run({ op: "dropObject", kind: "trigger", schema: at.schema, name: x.name, table: t.name, cascade: false }, `Drop trigger ${x.name}`)}>
                        <Trash2 />
                      </IconButton>
                    )
                  }
                >
                  <Code className="whitespace-pre-wrap">{x.definition}</Code>
                </Panel>
              ))}
            </div>
          ) : (
            <Empty title="No triggers" />
          )}
        </Section>
      </TabsContent>
      <TabsContent value="definition" className={cell}>
        {t.definition ? (
          <Section action={<CopyButton text={t.definition} label="Copy definition" />} hint={engine === "postgres" && isTable ? "Written by BakuDB from the catalog. Use a schema backup for an exact copy." : undefined}>
            <Code className="min-h-full rounded-none border-0 whitespace-pre-wrap">{t.definition}</Code>
          </Section>
        ) : (
          <Empty title="No definition available" />
        )}
      </TabsContent>
    </Tabs>
  );
}

export function TableTab({ tab, focused }: { tab: Tab; focused: boolean }) {
  const id = tab.profileId!;
  const version = useApp((s) => s.version[id] ?? 0);
  // The last known structure stays on screen while a new one is read, so that unsaved changes survive.
  const [last, setLast] = useState<TableDetail | null>(null);
  const r = useAsync(`${id}/${tab.database}/${tab.schema}/${tab.title}/${version}`, () => meta.table(id, tab.database, tab.schema, tab.object?.name ?? tab.title));
  if (r.data && r.data !== last) setLast(r.data);
  const table = r.data ?? (r.error ? null : last);
  return table ? (
    <Body
      tab={tab}
      table={table}
      focused={focused}
      reload={() => {
        meta.forget(id);
        r.reload();
      }}
    />
  ) : (
    <Result of={r}>{() => null}</Result>
  );
}

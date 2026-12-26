import { CirclePlus, KeyRound, Pencil, RefreshCw, Trash2, UserPlus } from "lucide-react";
import { useState } from "react";
import { Bar, Empty, Facts, Note, Panel, Result, SearchInput, Table } from "@/components/common";
import { DataGrid, useGrid } from "@/components/DataGrid";
import { Badge, Button, Checkbox, Dialog, Field, IconButton, Input, Select, Tabs, TabsContent, TabsList } from "@/components/ui";
import { previewSql } from "@/dialogs/SqlPreview";
import { call } from "@/lib/api";
import { useCommand } from "@/lib/commands";
import * as meta from "@/lib/meta";
import type { DdlPlan, Grid, Privilege, Role, RoleAttributes, RoleChange } from "@/lib/types";
import { useAsync } from "@/lib/useAsync";
import { cn } from "@/lib/utils";
import { ask, attempt, engineOf, sqlInfo, toast, useApp, type Tab } from "@/store";

const FLAGS: [keyof RoleAttributes & keyof Role, string][] = [
  ["login", "Can log in"],
  ["createDb", "Can create databases"],
  ["createRole", "Can create roles"],
  ["inherit", "Uses the privileges of its groups"],
  ["replication", "Can start replication"],
  ["superuser", "Superuser: skips every permission check"],
];
const TABLE_PRIVILEGES = ["SELECT", "INSERT", "UPDATE", "DELETE", "TRUNCATE", "REFERENCES", "TRIGGER"];
const SCHEMA_PRIVILEGES = ["USAGE", "CREATE"];

function RoleDialog({ role, close }: { role?: Role; close: (c?: RoleChange) => void }) {
  const [name, setName] = useState(role?.name ?? "");
  const [a, setA] = useState<Record<string, boolean>>(() => Object.fromEntries(FLAGS.map(([k]) => [k, role ? Boolean(role[k]) : k === "inherit" || k === "login"])));
  const [limit, setLimit] = useState(role && role.connectionLimit >= 0 ? String(role.connectionLimit) : "");
  const [until, setUntil] = useState(role?.validUntil ?? "");
  const done = () => {
    const attributes: RoleAttributes = {};
    // Only what differs, so a change does not touch what somebody else set meanwhile.
    for (const [k] of FLAGS) if (role ? a[k] !== role[k] : a[k] !== (k === "inherit")) (attributes as Record<string, boolean>)[k] = a[k]!;
    const n = limit.trim() === "" ? -1 : Number(limit);
    if (n !== (role?.connectionLimit ?? -1)) attributes.connectionLimit = n;
    if (until.trim() !== (role?.validUntil ?? "")) attributes.validUntil = until.trim() || "infinity";
    close({ op: role ? "alter" : "create", name: name.trim(), attributes });
  };
  const bad = limit.trim() !== "" && !/^\d+$/.test(limit.trim());
  return (
    <Dialog
      open
      onClose={() => close()}
      title={role ? `Edit role ${role.name}` : "New role"}
      footer={
        <>
          <Button onClick={() => close()}>Cancel</Button>
          <Button variant="primary" disabled={!name.trim() || bad} onClick={done}>
            Preview SQL
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-3">
        <Field label="Name">
          <Input autoFocus disabled={role !== undefined} value={name} onChange={(e) => setName(e.target.value)} />
        </Field>
        <div className="flex flex-col gap-1.5">
          {FLAGS.map(([k, label]) => (
            <Checkbox key={k} checked={a[k]} onCheckedChange={(v) => setA({ ...a, [k]: v === true })}>
              {label}
            </Checkbox>
          ))}
        </div>
        {a.superuser && !role?.superuser && <Note tone="warn">A superuser can read and change everything on this server. Only a superuser can create one.</Note>}
        <div className="grid grid-cols-2 gap-3">
          <Field label="Connection limit" error={bad ? "Enter a whole number." : null}>
            <Input placeholder="No limit" value={limit} onChange={(e) => setLimit(e.target.value)} />
          </Field>
          <Field label="Password valid until">
            <Input placeholder="2027-01-31" value={until} onChange={(e) => setUntil(e.target.value)} />
          </Field>
        </div>
        {!role && <Note>Set the password after the role exists. It is sent as a hash, so it does not appear in the SQL.</Note>}
      </div>
    </Dialog>
  );
}

function PasswordDialog({ name, close }: { name: string; close: (v?: string) => void }) {
  const [a, setA] = useState("");
  const [b, setB] = useState("");
  return (
    <Dialog
      open
      onClose={() => close()}
      title={`Set the password of ${name}`}
      description="It is hashed on this computer. The server never receives the password itself."
      footer={
        <>
          <Button onClick={() => close()}>Cancel</Button>
          <Button variant="primary" disabled={!a || a !== b} onClick={() => close(a)}>
            Set password
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-3">
        <Field label="New password">
          <Input autoFocus type="password" autoComplete="new-password" value={a} onChange={(e) => setA(e.target.value)} />
        </Field>
        <Field label="Repeat it" error={b && a !== b ? "The passwords differ." : null}>
          <Input type="password" autoComplete="new-password" value={b} onChange={(e) => setB(e.target.value)} />
        </Field>
      </div>
    </Dialog>
  );
}

function GrantDialog({ id, database, role, close }: { id: string; database: string; role: string; close: (c?: RoleChange) => void }) {
  const [schema, setSchema] = useState(sqlInfo(useApp((s) => s.sessions[id]))?.defaultSchema ?? "public");
  const [on, setOn] = useState<"schema" | "table" | "*">("table");
  const [table, setTable] = useState("");
  const [set, setSet] = useState<string[]>([]);
  const [grantable, setGrantable] = useState(false);
  const schemas = useAsync(`${id}/${database}`, () => meta.schemas(id, database));
  const tables = useAsync(`${id}/${database}/${schema}`, async () => (await Promise.all([meta.objects(id, database, schema, "table"), meta.objects(id, database, schema, "view")])).flat());
  const options = on === "schema" ? SCHEMA_PRIVILEGES : TABLE_PRIVILEGES;
  return (
    <Dialog
      open
      onClose={() => close()}
      title={`Grant privileges to ${role}`}
      footer={
        <>
          <Button onClick={() => close()}>Cancel</Button>
          <Button variant="primary" disabled={!set.length || (on === "table" && !table)} onClick={() => close({ op: "grant", role, schema, object: on === "schema" ? "" : on === "*" ? "*" : table, privileges: set, grantable })}>
            Preview SQL
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-3">
        <div className="grid grid-cols-2 gap-3">
          <Field label="Schema">
            <Select label="Schema" value={schema} onChange={(v) => (setSchema(v), setTable(""))} options={[...new Set([schema, ...(schemas.data ?? []).filter((s) => !s.system).map((s) => s.name)])].map((s) => ({ value: s, label: s }))} />
          </Field>
          <Field label="On">
            <Select label="On" value={on} onChange={(v) => (setOn(v as typeof on), setSet([]))} options={[{ value: "table", label: "One table or view" }, { value: "*", label: "All tables of the schema" }, { value: "schema", label: "The schema itself" }]} />
          </Field>
        </div>
        {on === "table" && (
          <Field label="Table or view">
            <Select label="Table or view" value={table} onChange={setTable} options={[{ value: "", label: "Choose" }, ...(tables.data ?? []).map((t) => ({ value: t.name, label: t.name }))]} />
          </Field>
        )}
        <div className="grid grid-cols-2 gap-1.5">
          {options.map((p) => (
            <Checkbox key={p} checked={set.includes(p)} onCheckedChange={(v) => setSet(v === true ? [...set, p] : set.filter((x) => x !== p))}>
              {p}
            </Checkbox>
          ))}
        </div>
        <Checkbox checked={grantable} onCheckedChange={(v) => setGrantable(v === true)}>
          May pass these privileges on
        </Checkbox>
        {on !== "schema" && <Note>To use a table, a role also needs USAGE on its schema.</Note>}
      </div>
    </Dialog>
  );
}

function Postgres({ tab, focused }: { tab: Tab; focused: boolean }) {
  const id = tab.profileId!;
  const session = useApp((s) => s.sessions[id]);
  const database = tab.database || sqlInfo(session)?.database || "";
  const version = useApp((s) => s.version[id] ?? 0);
  const [name, setName] = useState<string | null>(null);
  const [search, setSearch] = useState("");
  const [system, setSystem] = useState(false);
  const roles = useAsync(`${id}/${version}`, () => call<Role[]>("roles_list", { id }));
  const role = roles.data?.find((r) => r.name === name);
  const grants = useAsync(role ? `${id}/${database}/${role.name}/${version}` : null, () => call<Privilege[]>("role_privileges", { id, database, role: role!.name }));
  useCommand("refresh", () => (roles.reload(), grants.reload()), focused);
  const manage = sqlInfo(session)?.capabilities.manageRoles && !session?.profile.readOnly;
  const run = async (c: RoleChange | undefined, title: string, type?: string) => {
    if (!c) return;
    const plan = await attempt(call<DdlPlan>("role_plan", { change: c }));
    if (plan && (await previewSql(plan, { id, database, title, type })) && c.op === "create") setName(c.name);
  };
  const by = new Map<string, Privilege[]>();
  for (const p of grants.data ?? []) by.set(`${p.schema}\u0000${p.kind === "schema" ? "" : p.object}`, [...(by.get(`${p.schema}\u0000${p.kind === "schema" ? "" : p.object}`) ?? []), p]);
  const members = roles.data?.filter((r) => role && r.memberOf.includes(role.name)) ?? [];
  const others = roles.data?.filter((r) => role && r.name !== role.name && !role.memberOf.includes(r.name)) ?? [];
  const setPassword = async () => {
    const password = await ask<string>((close) => <PasswordDialog name={role!.name} close={close} />);
    if (password && (await attempt(call("role_password", { id, role: role!.name, password }))) !== undefined) toast("ok", "Password set");
  };
  return (
    <Result of={roles}>
      {(all) => (
        <div className="flex h-full min-h-0">
          <div className="flex w-64 shrink-0 flex-col border-r bg-surface">
            <div className="flex items-center gap-1 border-b p-1.5">
              <SearchInput label="Search roles" value={search} onChange={setSearch} className="flex-1" />
              {manage && (
                <IconButton label="New role" onClick={() => void ask<RoleChange>((close) => <RoleDialog close={close} />).then((c) => run(c, "Create role"))}>
                  <UserPlus />
                </IconButton>
              )}
              <IconButton label="Refresh" onClick={() => (roles.reload(), grants.reload())}>
                <RefreshCw />
              </IconButton>
            </div>
            <ul className="min-h-0 flex-1 overflow-y-auto py-1">
              {all
                .filter((r) => (system || !r.system) && r.name.toLowerCase().includes(search.toLowerCase()))
                .map((r) => (
                  <li key={r.name}>
                    <button type="button" aria-current={r.name === name} onClick={() => setName(r.name)} className={cn("flex h-7 w-full items-center gap-1.5 px-3 text-left hover:bg-raised", r.name === name && "bg-raised font-medium")}>
                      <span className="truncate">{r.name}</span>
                      <span className="ml-auto flex gap-1">
                        {r.superuser && <Badge tone="warn">super</Badge>}
                        {!r.login && <Badge>group</Badge>}
                      </span>
                    </button>
                  </li>
                ))}
            </ul>
            <div className="border-t p-2">
              <Checkbox checked={system} onCheckedChange={(v) => setSystem(v === true)}>
                Show built-in roles
              </Checkbox>
            </div>
          </div>
          {role ? (
            <div className="min-w-0 flex-1 overflow-y-auto">
              <Bar>
                <span className="selectable font-medium">{role.name}</span>
                {manage && !role.system && (
                  <div className="ml-auto flex gap-1.5">
                    <Button size="sm" onClick={() => void ask<RoleChange>((close) => <RoleDialog role={role} close={close} />).then((c) => run(c, `Change ${role.name}`))}>
                      <Pencil />
                      Edit
                    </Button>
                    <Button size="sm" onClick={() => void setPassword()}>
                      <KeyRound />
                      Set password
                    </Button>
                    <Button size="sm" variant="danger" onClick={() => void run({ op: "drop", name: role.name }, `Drop ${role.name}`, role.name)}>
                      <Trash2 />
                      Drop
                    </Button>
                  </div>
                )}
              </Bar>
              <div className="flex flex-col gap-3 p-3">
                {!manage && <Note>{session?.profile.readOnly ? "This connection is read-only, so roles cannot be changed here." : "Your role may not create or change other roles."}</Note>}
                <Panel title="Attributes">
                  <Facts
                    rows={[
                      ...FLAGS.map(([k, label]): [string, string] => [label.split(":")[0]!, role[k] ? "yes" : "no"]),
                      ["Skips row-level security", role.bypassRls ? "yes" : "no"],
                      ["Connection limit", role.connectionLimit < 0 ? "none" : String(role.connectionLimit)],
                      ["Password valid until", role.validUntil ?? "no end"],
                      role.comment !== null && ["Comment", role.comment],
                    ]}
                  />
                </Panel>
                <Panel
                  title="Groups and members"
                  actions={
                    manage &&
                    others.length > 0 && (
                      <Select label="Add to a group" className="h-6 text-xs" value="" onChange={(g) => g && void run({ op: "join", role: g, member: role.name }, `Add ${role.name} to ${g}`)} options={[{ value: "", label: "Add to a group" }, ...others.map((r) => ({ value: r.name, label: r.name }))]} />
                    )
                  }
                >
                  <Facts
                    rows={[
                      [
                        "Belongs to",
                        role.memberOf.length ? (
                          <span className="flex flex-wrap gap-1.5">
                            {role.memberOf.map((g) => (
                              <span key={g} className="inline-flex items-center gap-1 rounded border border-border bg-raised pl-1.5">
                                {g}
                                {manage && (
                                  <IconButton label={`Remove from ${g}`} className="size-5" onClick={() => void run({ op: "leave", role: g, member: role.name }, `Remove ${role.name} from ${g}`)}>
                                    <Trash2 />
                                  </IconButton>
                                )}
                              </span>
                            ))}
                          </span>
                        ) : (
                          "no group"
                        ),
                      ],
                      ["Members", members.length ? members.map((m) => m.name).join(", ") : "none"],
                    ]}
                  />
                </Panel>
                <Panel
                  title={`Privileges in ${database}`}
                  bodyClass="p-0"
                  actions={
                    manage && (
                      <Button size="sm" onClick={() => void ask<RoleChange>((close) => <GrantDialog id={id} database={database} role={role.name} close={close} />).then((c) => run(c, `Grant to ${role.name}`))}>
                        <CirclePlus />
                        Grant
                      </Button>
                    )
                  }
                >
                  <Result of={grants} empty={<Empty title="No direct privileges">It may still have access as an owner, through a group, or through PUBLIC.</Empty>}>
                    {() => (
                      <Table head={["Object", "Privileges", ""]}>
                        {[...by].map(([k, list]) => {
                          const p = list[0]!;
                          return (
                            <tr key={k}>
                              <td className="selectable">
                                {p.kind === "schema" ? (
                                  <>
                                    Schema <strong className="font-medium">{p.schema}</strong>
                                  </>
                                ) : (
                                  <>
                                    {p.schema}.<strong className="font-medium">{p.object}</strong>
                                  </>
                                )}
                              </td>
                              <td>
                                <span className="flex flex-wrap gap-1">
                                  {list.map((x) => (
                                    <Badge key={x.privilege + x.grantor}>
                                      {x.privilege}
                                      {x.grantable && " (may pass on)"}
                                    </Badge>
                                  ))}
                                </span>
                              </td>
                              <td className="w-9 text-right">
                                {manage && (
                                  <IconButton label={`Revoke on ${p.kind === "schema" ? p.schema : p.object}`} className="size-6" onClick={() => void run({ op: "revoke", role: role.name, schema: p.schema, object: p.kind === "schema" ? "" : p.object, privileges: [...new Set(list.map((x) => x.privilege))] }, `Revoke from ${role.name}`)}>
                                    <Trash2 />
                                  </IconButton>
                                )}
                              </td>
                            </tr>
                          );
                        })}
                      </Table>
                    )}
                  </Result>
                </Panel>
              </div>
            </div>
          ) : (
            <Empty title="Choose a role" />
          )}
        </div>
      )}
    </Result>
  );
}

function Report({ id, name, label }: { id: string; name: string; label: string }) {
  const q = useAsync(`${id}/${name}`, () => call<Grid>("report_get", { id, database: "", name, op: null }));
  const grid = useGrid({ columns: q.data?.columns ?? NONE.columns, rows: q.data?.rows ?? NONE.rows });
  return (
    <Result of={q}>
      {(g) => (
        <div className="flex h-full flex-col">
          {g.note && <p className="border-b px-3 py-1.5 text-xs text-muted">{g.note}</p>}
          <div className="min-h-0 flex-1">
            <DataGrid grid={grid} label={label} />
          </div>
        </div>
      )}
    </Result>
  );
}
const NONE: Grid = { columns: [], rows: [], note: null };

export function RolesTab({ tab, focused }: { tab: Tab; focused: boolean }) {
  const id = tab.profileId!;
  const engine = engineOf(useApp((s) => s.sessions[id]));
  if (engine === "postgres") return <Postgres tab={tab} focused={focused} />;
  return (
    <Tabs defaultValue="users" className="flex h-full min-h-0 flex-col">
      <TabsList items={[{ value: "users", label: "Users" }, { value: "grants", label: "Your privileges" }]} />
      <Note className="m-2">Users of MySQL and MariaDB can be viewed here. To change them, use CREATE USER and GRANT in the SQL editor.</Note>
      <TabsContent value="users" className="min-h-0 flex-1">
        <Report id={id} name="users" label="Users" />
      </TabsContent>
      <TabsContent value="grants" className="min-h-0 flex-1">
        <Report id={id} name="grants" label="Your privileges" />
      </TabsContent>
    </Tabs>
  );
}

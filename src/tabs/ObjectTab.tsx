import { Code2, Trash2 } from "lucide-react";
import { Bar, CopyButton, Result } from "@/components/common";
import { Editor } from "@/components/Editor";
import { Badge, Button, Menu } from "@/components/ui";
import { call } from "@/lib/api";
import { useCommand } from "@/lib/commands";
import { objectMenu } from "@/lib/objectMenu";
import { dialect, KINDS } from "@/lib/sql";
import { useAsync } from "@/lib/useAsync";
import { engineOf, newQuery, useApp, type Tab } from "@/store";

/** The definition of an object that has no rows, such as a function */
export function ObjectTab({ tab, focused }: { tab: Tab; focused: boolean }) {
  const id = tab.profileId!;
  const o = tab.object!;
  const { database } = tab;
  const engine = engineOf(useApp((s) => s.sessions[id]));
  const version = useApp((s) => s.version[id] ?? 0);
  const q = useAsync(`${id}/${database}/${o.schema}/${o.kind}/${o.id ?? o.name}/${version}`, () => call<string>("definition_get", { id, database, object: o }));
  useCommand("refresh", q.reload, focused);
  const drop = objectMenu(id, database, o).filter((i) => i.danger);
  return (
    <div className="flex h-full flex-col">
      <Bar>
        <Badge>{KINDS[o.kind].one}</Badge>
        <span className="selectable truncate font-medium">{o.schema ? `${o.schema}.${o.name}` : o.name}</span>
        {o.detail && <span className="selectable truncate text-xs text-muted">{o.detail}</span>}
        <div className="ml-auto flex items-center gap-1">
          {q.data !== undefined && (
            <>
              <CopyButton text={q.data} label="Copy definition" />
              <Button size="sm" onClick={() => newQuery({ profileId: id, database, schema: o.schema, title: o.name, sql: q.data })}>
                <Code2 />
                Edit in editor
              </Button>
            </>
          )}
          {drop.length > 0 && (
            <Menu
              items={drop}
              trigger={
                <Button size="sm" variant="ghost" aria-label="Drop">
                  <Trash2 />
                </Button>
              }
            />
          )}
        </div>
      </Bar>
      <div className="min-h-0 flex-1">
        <Result of={q}>{(text) => <Editor value={text} language={dialect(engine)} label={`Definition of ${o.name}`} readOnly />}</Result>
      </div>
    </div>
  );
}

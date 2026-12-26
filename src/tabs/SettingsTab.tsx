import { RotateCcw } from "lucide-react";
import { useState, type ReactNode } from "react";
import { confirm, Facts, Note, Panel } from "@/components/common";
import { Button, IconButton, NumberInput, Select, Switch, Tabs, TabsContent, TabsList } from "@/components/ui";
import { pickFile } from "@/dialogs/ProfileDialog";
import { call } from "@/lib/api";
import { COMMANDS, eventKeys, isUsable, normal, shown, type CommandId } from "@/lib/shortcuts";
import type { Settings } from "@/lib/types";
import { attempt, saveSettings, toast, touchLists, useApp } from "@/store";

function Row({ label, hint, children }: { label: string; hint?: ReactNode; children: ReactNode }) {
  return (
    <div className="flex min-h-8 items-center justify-between gap-6 border-b py-1.5 last:border-0">
      <div className="min-w-0">
        <div>{label}</div>
        {hint && <div className="text-xs text-muted">{hint}</div>}
      </div>
      <div className="shrink-0">{children}</div>
    </div>
  );
}

function Shortcut({ id, label, standard, custom }: { id: CommandId; label: string; standard: string; custom: Record<string, string> }) {
  const [recording, setRecording] = useState(false);
  const now = custom[id] ?? standard;
  const save = (keys: string | null) => {
    const next = { ...custom };
    if (keys === null || keys === standard) delete next[id];
    else next[id] = keys;
    void saveSettings({ shortcuts: next });
  };
  const other = now ? COMMANDS.find((c) => c.id !== id && normal(custom[c.id] ?? c.keys) === normal(now)) : undefined;
  return (
    <Row label={label} hint={other && <span className="text-bad">Also used for “{other.label}”</span>}>
      <span className="flex items-center gap-1">
        {now !== standard && (
          <IconButton label={`Reset to ${shown(standard)}`} onClick={() => save(null)}>
            <RotateCcw />
          </IconButton>
        )}
        <button
          type="button"
          data-keys
          aria-label={`Shortcut for ${label}: ${now ? shown(now) : "none"}`}
          className={`h-7 min-w-28 rounded border px-2 text-center font-mono text-xs ${recording ? "border-accent text-accent" : "border-border bg-background"}`}
          onClick={() => setRecording(true)}
          onBlur={() => setRecording(false)}
          onKeyDown={(e) => {
            if (!recording) return;
            e.preventDefault();
            e.stopPropagation();
            if (e.key === "Escape") return setRecording(false);
            if (e.key === "Backspace" && !e.metaKey && !e.ctrlKey && !e.altKey) return (save(""), setRecording(false));
            const keys = eventKeys(e.nativeEvent);
            if (!keys) return;
            if (!isUsable(keys)) return toast("info", "Use a function key, or a combination with Ctrl, Alt or ⌘.");
            save(keys);
            setRecording(false);
          }}
        >
          {recording ? "Press keys" : now ? shown(now) : "None"}
        </button>
      </span>
    </Row>
  );
}

export function SettingsTab() {
  const s = useApp((x) => x.settings);
  const info = useApp((x) => x.info);
  if (!s) return null;
  const toggle = (key: keyof Settings, label: string, hint?: ReactNode) => (
    <Row label={label} hint={hint}>
      <Switch label={label} checked={s[key] as boolean} onCheckedChange={(v) => void saveSettings({ [key]: v })} />
    </Row>
  );
  const number = (key: keyof Settings, label: string, min: number, max: number, hint?: ReactNode, off = false) => (
    <Row label={label} hint={hint}>
      <NumberInput aria-label={label} value={s[key] as number} min={min} max={max} disabled={off} onCommit={(v) => void saveSettings({ [key]: v })} />
    </Row>
  );
  const choice = (key: keyof Settings, label: string, options: [string, string][], hint?: ReactNode) => (
    <Row label={label} hint={hint}>
      <Select label={label} className="w-44" value={s[key] as string} onChange={(v) => void saveSettings({ [key]: v })} options={options.map(([value, l]) => ({ value, label: l }))} />
    </Row>
  );
  const folder = (key: "postgresTools" | "mysqlTools", label: string, hint: string) => (
    <Row label={label} hint={s[key] ? <span className="selectable break-all">{s[key]}</span> : hint}>
      <span className="flex gap-1.5">
        {s[key] && (
          <Button size="sm" onClick={() => void saveSettings({ [key]: "" })}>
            Find automatically
          </Button>
        )}
        <Button size="sm" onClick={() => void pickFile(label, "folder").then((p) => (p ? saveSettings({ [key]: p }) : undefined))}>
          Choose folder
        </Button>
      </span>
    </Row>
  );
  const clear = async () => {
    if (!(await confirm({ title: "Delete the whole query history?", body: "Saved queries are kept.", action: "Delete history", danger: true }))) return;
    if ((await attempt(call("history_delete", { entry: null }))) !== undefined) {
      touchLists();
      toast("ok", "History deleted");
    }
  };
  const content = "min-h-0 flex-1 overflow-y-auto p-4";
  return (
    <Tabs defaultValue="general" className="flex h-full min-h-0 flex-col">
      <TabsList
        items={[
          { value: "general", label: "General" },
          { value: "editor", label: "Editor" },
          { value: "data", label: "Queries and data" },
          { value: "privacy", label: "History and privacy" },
          { value: "tools", label: "Tools" },
          { value: "shortcuts", label: "Shortcuts" },
          { value: "about", label: "About" },
        ]}
      />
      <TabsContent value="general" className={content}>
        <Panel title="Appearance" className="max-w-2xl" bodyClass="py-1">
          {choice("theme", "Theme", [["system", "Like the system"], ["dark", "Dark"], ["light", "Light"]])}
          {choice("dateFormat", "Dates in tables", [["iso", "As the database sends them"], ["local", "In your format and time zone"]])}
        </Panel>
        <Panel title="Monitoring" className="mt-3 max-w-2xl" bodyClass="py-1">
          {number("monitorIntervalSecs", "Seconds between measurements", 1, 3600)}
          {toggle("monitorHistory", "Keep measurements on this computer", "Lets you look back further than the tab was open")}
          {number("monitorHistoryDays", "Days to keep them", 1, 90, undefined, !s.monitorHistory)}
        </Panel>
      </TabsContent>
      <TabsContent value="editor" className={content}>
        <Panel title="SQL editor" className="max-w-2xl" bodyClass="py-1">
          {choice("editorTheme", "Colors", [["auto", "Like the app"], ["dark", "Dark"], ["light", "Light"], ["contrast", "High contrast"]])}
          {number("editorFontSize", "Font size", 9, 32)}
          {number("editorTabSize", "Tab size", 1, 8)}
          {toggle("editorWordWrap", "Wrap long lines")}
          {toggle("editorMinimap", "Show the overview at the right edge")}
          {toggle("autocomplete", "Suggest names and keywords while you type")}
          {choice("keywordCase", "Keywords when formatting", [["upper", "UPPER CASE"], ["lower", "lower case"], ["preserve", "As they are"]])}
        </Panel>
      </TabsContent>
      <TabsContent value="data" className={content}>
        <Panel title="Running queries" className="max-w-2xl" bodyClass="py-1">
          {number("rowLimit", "Rows kept for one result", 1, 100000, "Results with more rows are marked. An export is not limited.")}
          {toggle("autocommit", "New SQL tabs commit each statement", "Turn this off to start a transaction with the first statement")}
          {toggle("stopOnError", "Stop a script at the first error")}
          {number("longTransactionSecs", "Warn about transactions older than (seconds)", 5, 86400)}
        </Panel>
        <Panel title="Table data" className="mt-3 max-w-2xl" bodyClass="py-1">
          {number("pageSize", "Rows per page", 10, 5000)}
        </Panel>
      </TabsContent>
      <TabsContent value="privacy" className={content}>
        <Panel title="Query history" className="max-w-2xl" bodyClass="py-1">
          {toggle("historyEnabled", "Keep a history of queries", "Queries can contain sensitive values. They are stored on this computer only.")}
          {number("historyDays", "Days to keep them", 1, 3650, undefined, !s.historyEnabled)}
          {number("historyMax", "Most entries to keep", 1, 100000, undefined, !s.historyEnabled)}
          <Row label="Delete the history">
            <Button size="sm" variant="danger" onClick={() => void clear()}>
              Delete history
            </Button>
          </Row>
        </Panel>
        <Panel title="Tabs" className="mt-3 max-w-2xl" bodyClass="py-1">
          {toggle("restoreTabs", "Open the last tabs again", "Their SQL text is stored on this computer. Results never are.")}
        </Panel>
        <Note className="mt-3 max-w-2xl">BakuDB sends nothing to anyone except the servers you connect to. Passwords are kept in the credential store of your system.</Note>
      </TabsContent>
      <TabsContent value="tools" className={content}>
        <Panel title="Backup tools" className="max-w-2xl" bodyClass="py-1">
          {folder("postgresTools", "PostgreSQL tools", "Folder with pg_dump and pg_restore. Usual places are searched.")}
          {folder("mysqlTools", "MySQL or MariaDB tools", "Folder with mysqldump or mariadb-dump. Usual places are searched.")}
        </Panel>
        <Panel title="Problems" className="mt-3 max-w-2xl" bodyClass="py-1">
          {choice("logLevel", "Detail of the log file", [["error", "Errors"], ["warn", "Warnings"], ["info", "Normal"], ["debug", "Everything"]], "The log contains neither passwords nor the text of your queries.")}
        </Panel>
      </TabsContent>
      <TabsContent value="shortcuts" className={content}>
        <Panel title="Keyboard shortcuts" className="max-w-2xl" bodyClass="py-1">
          {COMMANDS.map((c) => (
            <Shortcut key={c.id} id={c.id} label={c.label} standard={c.keys} custom={s.shortcuts} />
          ))}
        </Panel>
        <p className="mt-2 max-w-2xl text-xs text-muted">Click a shortcut and press the new keys. Backspace removes it, and Escape keeps the old one.</p>
      </TabsContent>
      <TabsContent value="about" className={content}>
        <Panel title="BakuDB" className="max-w-2xl">
          <Facts rows={[["Version", info?.version], ["System", info?.os], ["Data folder", info?.dataDir], ["License", "MIT"], ["Made by", "TechWithBaku, as part of Baku Tools"]]} />
        </Panel>
      </TabsContent>
    </Tabs>
  );
}

import { useVirtualizer } from "@tanstack/react-virtual";
import { CirclePlus, Clock, Copy, Pencil, RefreshCw, Trash2 } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Bar, Code, confirm, copy, CopyButton, Empty, ErrorNote, Facts, Loading, Note, prompt, Result, SearchInput, Table } from "@/components/common";
import { Badge, Button, Checkbox, Dialog, Field, IconButton, Input, Select, Tabs, TabsContent, TabsList, Textarea } from "@/components/ui";
import { call, toAppError } from "@/lib/api";
import { hexDump, prettyJson } from "@/lib/cells";
import { useCommand } from "@/lib/commands";
import { bytes, count, duration, plural } from "@/lib/format";
import type { AppError, Bin, CommandCheck, RedisChange, RedisInfo, RedisKey, RedisValue } from "@/lib/types";
import { useAsync } from "@/lib/useAsync";
import { cn } from "@/lib/utils";
import { ask, attempt, patchTab, toast, useApp, type Tab } from "@/store";

const TYPES = ["string", "hash", "list", "set", "zset", "stream"];
const NAMES: Record<string, string> = { string: "string", hash: "hash", list: "list", set: "set", zset: "sorted set", stream: "stream" };
/** What the first two columns of each type mean */
const COLUMNS: Record<string, [string | null, string]> = { hash: ["Field", "Value"], list: ["Position", "Value"], set: [null, "Member"], zset: ["Score", "Member"], stream: ["Id", "Fields"] };
const text = (b: Bin | null) => (b ? (b.hex ? `0x${b.v}` : b.v) : "");
const plain = (v: string): Bin => ({ v, hex: false });
const same = (a: Bin, b: Bin) => a.v === b.v && a.hex === b.hex;
const PAGE = 200;

/** “90”, “15m”, “2 h” or “7d” as milliseconds */
export function parseTtl(s: string): number | null {
  const m = /^(\d+(?:\.\d+)?)\s*(ms|s|m|min|h|d)?$/i.exec(s.trim());
  if (!m) return null;
  const unit = { ms: 1, s: 1000, m: 60e3, min: 60e3, h: 3600e3, d: 86400e3 }[(m[2] ?? "s").toLowerCase()]!;
  const ms = Math.round(Number(m[1]) * unit);
  return ms > 0 ? ms : null;
}

interface EntryValues {
  key: string;
  kind: string;
  name: string;
  value: string;
  front: boolean;
  ttl: string;
}
/** “field: value” per line */
const pairs = (s: string): [Bin, Bin][] => s.split("\n").filter((l) => l.trim()).map((l) => { const i = l.indexOf(":"); return i < 0 ? [plain(l.trim()), plain("")] : [plain(l.slice(0, i).trim()), plain(l.slice(i + 1).trim())]; });
export function addChange(e: EntryValues, create: boolean): RedisChange {
  const value = plain(e.value);
  switch (e.kind) {
    case "hash":
      return { op: "hashSet", field: plain(e.name), value, create };
    case "list":
      return { op: "listPush", value, front: e.front, create };
    case "set":
      return { op: "setAdd", member: value, create };
    case "zset":
      return { op: "sortedAdd", member: value, score: e.name, create };
    case "stream":
      return { op: "streamAdd", fields: pairs(e.value), create };
    default:
      return { op: "setString", value, create };
  }
}

function EntryDialog({ title, kind, isNew, start, save, close }: { title: string; kind?: string; isNew: boolean; start?: Partial<EntryValues>; save: (e: EntryValues) => Promise<void>; close: (ok?: boolean) => void }) {
  const [e, setE] = useState<EntryValues>({ key: "", kind: kind ?? "string", name: "", value: "", front: false, ttl: "", ...start });
  const [error, setError] = useState<AppError | null>(null);
  const [busy, setBusy] = useState(false);
  const set = (c: Partial<EntryValues>) => setE({ ...e, ...c });
  const first = COLUMNS[e.kind]?.[0];
  const editing = start?.value !== undefined;
  const badScore = e.kind === "zset" && !/^[+-]?(\d+(\.\d*)?([eE][+-]?\d+)?|\.\d+|inf(inity)?)$/i.test(e.name.trim());
  const ttl = e.ttl.trim() ? parseTtl(e.ttl) : 0;
  const problem = isNew && !e.key ? "Name the key." : e.kind === "hash" && !e.name ? "Name the field." : badScore ? "The score has to be a number." : e.kind === "stream" && !pairs(e.value).length ? "Enter at least one field." : ttl === null ? "Enter a time such as 90, 15m, 2h or 7d." : null;
  const done = async () => {
    setBusy(true);
    try {
      await save(e);
      close(true);
    } catch (x) {
      setError(toAppError(x));
      setBusy(false);
    }
  };
  return (
    <Dialog
      open
      size="lg"
      onClose={() => close(false)}
      title={title}
      footer={
        <>
          {problem && <span className="mr-auto self-center text-xs text-muted">{problem}</span>}
          <Button onClick={() => close(false)}>Cancel</Button>
          <Button variant="primary" busy={busy} disabled={problem !== null} onClick={() => void done()}>
            Save
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-3">
        {isNew && (
          <div className="grid grid-cols-[1fr_9rem_8rem] gap-2">
            <Field label="Key">
              <Input autoFocus value={e.key} onChange={(x) => set({ key: x.target.value })} />
            </Field>
            <Field label="Type">
              <Select label="Type" value={e.kind} onChange={(k) => set({ kind: k, name: "" })} options={TYPES.map((t) => ({ value: t, label: NAMES[t]! }))} />
            </Field>
            <Field label="Expires after">
              <Input placeholder="never" value={e.ttl} onChange={(x) => set({ ttl: x.target.value })} />
            </Field>
          </div>
        )}
        {first && e.kind !== "list" && e.kind !== "stream" && (
          <Field label={first}>
            <Input value={e.name} disabled={editing && e.kind === "hash"} onChange={(x) => set({ name: x.target.value })} />
          </Field>
        )}
        <Field label={e.kind === "stream" ? "Fields, one “name: value” per line" : (COLUMNS[e.kind]?.[1] ?? "Value")}>
          <Textarea className="min-h-40 font-mono text-xs" value={e.value} disabled={editing && e.kind === "zset"} onChange={(x) => set({ value: x.target.value })} />
        </Field>
        {e.kind === "list" && !isNew && !editing && (
          <Checkbox checked={e.front} onCheckedChange={(v) => set({ front: v === true })}>
            Add at the beginning
          </Checkbox>
        )}
        {error && <ErrorNote error={error} />}
      </div>
    </Dialog>
  );
}

function Value({ id, db, k, readOnly, gone, renamed }: { id: string; db: number; k: Bin; readOnly: boolean; gone: () => void; renamed: (to: Bin) => void }) {
  const q = useAsync(`${id}/${db}/${k.hex}/${k.v}`, () => call<RedisValue>("redis_get", { id, db, key: k, next: null, count: PAGE }));
  const [more, setMore] = useState<{ of: RedisValue; list: RedisValue["entries"]; next: string | null } | null>(null);
  const [draft, setDraft] = useState<string | null>(null);
  const [mode, setMode] = useState("text");
  const v = q.data;
  const extra = more && more.of === v ? more : null;
  const entries = [...(v?.entries ?? []), ...(extra?.list ?? [])];
  const next = extra ? extra.next : (v?.next ?? null);
  const run = (change: RedisChange) => call("redis_change", { id, db, key: k, change });
  const act = async (change: RedisChange, done: string) => {
    if ((await attempt(run(change))) === undefined) return false;
    toast("ok", done);
    q.reload();
    return true;
  };
  if (q.error) return <div className="p-3">{q.error.kind === "notFound" ? <Empty title="This key does not exist any more" action={<Button onClick={gone}>Remove from the list</Button>} /> : <ErrorNote error={q.error} retry={q.reload} />}</div>;
  if (!v) return <Loading />;
  const known = v.kind in NAMES;
  const [first, second] = COLUMNS[v.kind] ?? [null, "Value"];
  const add = () =>
    void ask<boolean>((close) => <EntryDialog title={`Add to ${text(k)}`} kind={v.kind} isNew={false} save={(e) => run(addChange(e, false)).then(q.reload)} close={close} />);
  const editEntry = (e: RedisValue["entries"][number], i: number) =>
    void ask<boolean>((close) => (
      <EntryDialog
        title="Edit entry"
        kind={v.kind}
        isNew={false}
        start={{ name: text(e.name), value: e.value.v }}
        save={(x) => run(v.kind === "list" ? { op: "listSet", index: Number(e.name?.v ?? i), expected: e.value, value: plain(x.value) } : v.kind === "hash" ? { op: "hashSet", field: e.name!, value: plain(x.value), create: false } : { op: "sortedAdd", member: e.value, score: x.name, create: false }).then(q.reload)}
        close={close}
      />
    ));
  const removeEntry = async (e: RedisValue["entries"][number], i: number) => {
    const change: RedisChange = v.kind === "hash" ? { op: "hashDelete", field: e.name! } : v.kind === "list" ? { op: "listDelete", index: Number(e.name?.v ?? i), expected: e.value } : v.kind === "stream" ? { op: "streamDelete", id: e.name!.v } : { op: v.kind === "set" ? "setDelete" : "sortedDelete", member: e.value };
    if (await confirm({ title: "Delete this entry?", body: v.length === 1 ? "It is the last one, so the key disappears too." : `From ${text(k)}`, action: "Delete", danger: true })) await act(change, "Entry deleted");
  };
  const expire = async () => {
    const s = await prompt({ title: "Time to live", label: "Expires after, for example 90, 15m, 2h or 7d. Empty means never.", value: v.ttlMs === null ? "" : `${Math.max(1, Math.round(v.ttlMs / 1000))}s`, action: "Set", optional: true });
    if (s === undefined) return;
    const ttlMs = s ? parseTtl(s) : null;
    if (s && ttlMs === null) return toast("bad", "Enter a time such as 90, 15m, 2h or 7d.");
    await act({ op: "expire", ttlMs }, ttlMs === null ? "The key does not expire any more" : "Time to live set");
  };
  const json = v.text && !v.text.hex ? prettyJson(v.text.v) : null;
  const isJson = json !== null && /^\s*[[{]/.test(v.text!.v);
  return (
    <div className="flex h-full min-h-0 flex-col">
      <Bar>
        <Badge>{NAMES[v.kind] ?? v.kind}</Badge>
        <span className="selectable min-w-0 truncate font-medium" title={text(k)}>
          {text(k)}
        </span>
        <div className="ml-auto flex items-center gap-1">
          <CopyButton text={k.v} label="Copy key" />
          <IconButton label="Refresh" onClick={q.reload}>
            <RefreshCw className={cn(q.loading && "animate-spin")} />
          </IconButton>
          {!readOnly && (
            <>
              <IconButton label="Rename" onClick={() => void prompt({ title: "Rename key", label: "New name", value: k.v, action: "Rename" }).then(async (to) => to && to !== k.v && (await act({ op: "rename", to: plain(to) }, "Renamed")) && renamed(plain(to)))}>
                <Pencil />
              </IconButton>
              <IconButton
                label="Delete key"
                onClick={() =>
                  void confirm({ title: `Delete ${text(k)}?`, body: "This cannot be undone.", action: "Delete key", danger: true }).then(async (ok) => {
                    if (ok && (await attempt(run({ op: "delete" }))) !== undefined) {
                      toast("ok", "Key deleted");
                      gone();
                    }
                  })
                }
              >
                <Trash2 />
              </IconButton>
            </>
          )}
        </div>
      </Bar>
      <div className="flex flex-wrap items-center gap-x-5 gap-y-1 border-b px-3 py-1.5 text-xs text-muted tabular-nums">
        <button type="button" disabled={readOnly} className="inline-flex items-center gap-1 enabled:hover:text-foreground" onClick={() => void expire()}>
          <Clock className="size-3" aria-hidden />
          {v.ttlMs === null ? "Never expires" : `Expires in ${duration(v.ttlMs)}`}
        </button>
        <span>{v.kind === "string" ? bytes(v.length) : plural(v.length, "entry", "entries")}</span>
        {v.encoding && <span>Stored as {v.encoding}</span>}
        {v.memory !== null && <span>{bytes(v.memory)} of memory</span>}
      </div>
      {!known ? (
        <Empty title={`BakuDB cannot show the type “${v.kind}”`}>It belongs to a module. Use its commands in the console.</Empty>
      ) : v.kind === "string" ? (
        <div className="flex min-h-0 flex-1 flex-col gap-2 p-2">
          <div className="flex items-center gap-1.5">
            <Select label="Show as" value={mode} onChange={setMode} options={[{ value: "text", label: v.text?.hex ? "Hexadecimal digits" : "Text" }, ...(isJson ? [{ value: "json", label: "Formatted JSON" }] : []), ...(v.text?.hex ? [{ value: "dump", label: "Hex dump" }] : [])]} />
            {v.text === null && <Badge tone="warn">Only the first part is shown. It is too long to edit here.</Badge>}
            {draft !== null && (
              <span className="ml-auto flex gap-1.5">
                <Button size="sm" onClick={() => setDraft(null)}>
                  Discard
                </Button>
                <Button size="sm" variant="primary" onClick={() => void act({ op: "setString", value: { v: draft, hex: v.text?.hex ?? false }, create: false }, "Saved").then((ok) => ok && setDraft(null))}>
                  Save
                </Button>
              </span>
            )}
          </div>
          <Textarea
            aria-label="Value"
            className="min-h-0 flex-1 resize-none font-mono text-xs"
            readOnly={readOnly || v.text === null || mode !== "text"}
            value={mode === "json" ? (json ?? "") : mode === "dump" ? hexDump(v.text?.v ?? "") : (draft ?? text(v.text ? { ...v.text, hex: false } : (v.entries[0]?.value ?? null)))}
            onChange={(e) => setDraft(e.target.value)}
          />
        </div>
      ) : (
        <>
          {!readOnly && (
            <Bar>
              <Button size="sm" onClick={add}>
                <CirclePlus />
                Add entry
              </Button>
            </Bar>
          )}
          <div className="min-h-0 flex-1 overflow-auto">
            <Table head={[...(first ? [first] : []), second, ""]}>
              {entries.map((e, i) => (
                <tr key={`${text(e.name)}\u0000${v.kind === "hash" || v.kind === "stream" ? "" : i}`}>
                  {first && <td className="selectable max-w-64 truncate font-mono text-xs">{text(e.name)}</td>}
                  <td className="selectable max-w-0 truncate font-mono text-xs whitespace-pre" title={text(e.value).slice(0, 2000)} onDoubleClick={() => !readOnly && !e.value.hex && ["hash", "list", "zset"].includes(v.kind) && editEntry(e, i)}>
                    {v.kind === "stream" ? text(e.value) : text(e.value).slice(0, 1000)}
                  </td>
                  <td className="w-24 text-right align-top whitespace-nowrap">
                    <IconButton label="Copy value" className="size-6" onClick={() => void copy(e.value.v)}>
                      <Copy />
                    </IconButton>
                    {!readOnly && (
                      <>
                        {["hash", "list", "zset"].includes(v.kind) && (
                          <IconButton label="Edit entry" className="size-6" disabled={e.value.hex && v.kind !== "zset"} onClick={() => editEntry(e, i)}>
                            <Pencil />
                          </IconButton>
                        )}
                        <IconButton label="Delete entry" className="size-6" onClick={() => void removeEntry(e, i)}>
                          <Trash2 />
                        </IconButton>
                      </>
                    )}
                  </td>
                </tr>
              ))}
            </Table>
            {next !== null && (
              <div className="p-2 text-center">
                <Button size="sm" onClick={() => void attempt(call<RedisValue>("redis_get", { id, db, key: k, next, count: PAGE })).then((r) => r && setMore({ of: v, list: [...(extra?.list ?? []), ...r.entries], next: r.next }))}>
                  Load more ({count(entries.length)} of {count(v.length)})
                </Button>
              </div>
            )}
          </div>
        </>
      )}
    </div>
  );
}

function Keys({ id, db, readOnly, focused, changed }: { id: string; db: number; readOnly: boolean; focused: boolean; changed: () => void }) {
  const [pattern, setPattern] = useState("");
  const [kind, setKind] = useState("");
  const [asked, setAsked] = useState({ pattern: "", kind: "", tick: 0 });
  const [keys, setKeys] = useState<RedisKey[]>([]);
  const [cursor, setCursor] = useState("0");
  const [state, setState] = useState<"busy" | "idle">("busy");
  const [error, setError] = useState<AppError | null>(null);
  const [picked, setPicked] = useState<Bin | null>(null);
  const turn = useRef(0);
  const scan = useCallback(
    async (from: string, old: RedisKey[]) => {
      const mine = ++turn.current;
      setState("busy");
      setError(null);
      try {
        // Without wildcards people look for a part of the name.
        const p = asked.pattern && !/[*?[]/.test(asked.pattern) ? `*${asked.pattern}*` : asked.pattern;
        const r = await call<{ keys: RedisKey[]; cursor: string }>("redis_scan", { id, db, pattern: p, kind: asked.kind, cursor: from, count: 1000 });
        if (mine !== turn.current) return;
        const all = new Map([...old, ...r.keys].map((k) => [`${k.key.hex}${k.key.v}`, k]));
        setKeys([...all.values()].sort((a, b) => (a.key.v < b.key.v ? -1 : a.key.v > b.key.v ? 1 : 0)));
        setCursor(r.cursor);
      } catch (e) {
        if (mine === turn.current) setError(toAppError(e));
      }
      if (mine === turn.current) setState("idle");
    },
    [id, db, asked],
  );
  useEffect(() => {
    void scan("0", []);
  }, [scan]);
  const refresh = () => {
    setAsked((a) => ({ ...a, tick: a.tick + 1 }));
    changed();
  };
  useCommand("refresh", refresh, focused);
  const box = useRef<HTMLDivElement>(null);
  const rows = useVirtualizer({ count: keys.length, getScrollElement: () => box.current, estimateSize: () => 26, overscan: 20 });
  const add = () =>
    void ask<boolean>((close) => (
      <EntryDialog
        title="New key"
        isNew
        save={async (e) => {
          const key = plain(e.key);
          await call("redis_change", { id, db, key, change: addChange(e, true) });
          const ttlMs = e.ttl.trim() ? parseTtl(e.ttl) : null;
          if (ttlMs !== null) await call("redis_change", { id, db, key, change: { op: "expire", ttlMs } });
          setPicked(key);
          refresh();
        }}
        close={close}
      />
    ));
  return (
    <div className="flex h-full min-h-0">
      <div className="flex w-80 shrink-0 flex-col border-r bg-surface">
        <form
          className="flex items-center gap-1 border-b p-1.5"
          onSubmit={(e) => {
            e.preventDefault();
            setAsked({ pattern: pattern.trim(), kind, tick: asked.tick + 1 });
          }}
        >
          <SearchInput label="Search keys" title="A part of the name, or a pattern such as user:*" value={pattern} onChange={setPattern} className="flex-1" />
          <Select label="Type" className="w-26 text-xs" value={kind} onChange={(k) => (setKind(k), setAsked({ pattern: pattern.trim(), kind: k, tick: asked.tick + 1 }))} options={[{ value: "", label: "All types" }, ...TYPES.map((t) => ({ value: t, label: NAMES[t]! }))]} />
          {!readOnly && (
            <IconButton label="New key" onClick={add}>
              <CirclePlus />
            </IconButton>
          )}
          <IconButton label="Refresh" onClick={refresh}>
            <RefreshCw className={cn(state === "busy" && "animate-spin")} />
          </IconButton>
        </form>
        {error && (
          <div className="p-2">
            <ErrorNote error={error} retry={() => void scan("0", [])} />
          </div>
        )}
        <div ref={box} className="min-h-0 flex-1 overflow-y-auto" role="listbox" aria-label="Keys">
          <div className="relative" style={{ height: rows.getTotalSize() }}>
            {rows.getVirtualItems().map((r) => {
              const k = keys[r.index]!;
              const on = picked !== null && same(picked, k.key);
              return (
                <button
                  key={r.key}
                  type="button"
                  role="option"
                  aria-selected={on}
                  className={cn("absolute inset-x-0 flex h-[26px] items-center gap-2 px-2 text-left hover:bg-raised", on && "bg-raised font-medium")}
                  style={{ transform: `translateY(${r.start}px)` }}
                  onClick={() => setPicked(k.key)}
                >
                  <span className="w-11 shrink-0 text-[10.5px] text-faint">{k.kind.slice(0, 6)}</span>
                  <span className="truncate font-mono text-xs">{text(k.key)}</span>
                  {k.ttlMs !== null && <Clock className="ml-auto size-3 shrink-0 text-faint" aria-label={`Expires in ${duration(k.ttlMs)}`} />}
                </button>
              );
            })}
          </div>
          {!keys.length && state === "idle" && !error && <Empty title={cursor === "0" ? "No keys found" : "Nothing found yet"} />}
        </div>
        <div className="flex h-8 items-center gap-2 border-t px-2 text-xs text-muted tabular-nums">
          {plural(keys.length, "key")}
          {cursor !== "0" && (
            <Button size="sm" className="ml-auto" busy={state === "busy"} onClick={() => void scan(cursor, keys)}>
              {keys.length ? "Load more" : "Keep searching"}
            </Button>
          )}
        </div>
      </div>
      <div className="min-w-0 flex-1">
        {picked ? (
          <Value
            key={`${picked.hex}${picked.v}${db}`}
            id={id}
            db={db}
            k={picked}
            readOnly={readOnly}
            gone={() => {
              setKeys((l) => l.filter((x) => !same(x.key, picked)));
              setPicked(null);
              changed();
            }}
            renamed={(to) => {
              setKeys((l) => l.map((x) => (same(x.key, picked) ? { ...x, key: to } : x)));
              setPicked(to);
            }}
          />
        ) : (
          <Empty title="Choose a key">Keys are read with SCAN in small steps, so a large database is not blocked.</Empty>
        )}
      </div>
    </div>
  );
}

function Console({ id, db }: { id: string; db: number }) {
  const [line, setLine] = useState("");
  const [log, setLog] = useState<{ line: string; out: string; bad?: boolean }[]>([]);
  const [busy, setBusy] = useState(false);
  const at = useRef(-1);
  const end = useRef<HTMLDivElement>(null);
  useEffect(() => {
    void end.current?.scrollIntoView({ block: "end" });
  }, [log]);
  const run = async () => {
    const l = line.trim();
    if (!l || busy) return;
    setBusy(true);
    const put = (out: string, bad = false) => setLog((x) => [...x.slice(-200), { line: l, out, bad }]);
    try {
      const c = await call<CommandCheck>("redis_check", { id, line: l });
      if (c.refused) put(c.refused, true);
      else if (!c.warning || (await confirm({ title: "Run this command?", body: c.warning, sql: l, action: "Run", danger: true }))) {
        put(await call<string>("redis_command", { id, db, line: l }));
        setLine("");
      }
    } catch (e) {
      put(toAppError(e).message, true);
    }
    at.current = -1;
    setBusy(false);
  };
  return (
    <div className="flex h-full min-h-0 flex-col">
      <div className="min-h-0 flex-1 overflow-auto p-3 font-mono text-xs" role="log" aria-label="Answers">
        {log.length === 0 && <p className="font-sans text-muted">Enter a Redis command, for example GET user:1. Quote values that contain spaces.</p>}
        {log.map((x, i) => (
          <div key={i} className="mb-2">
            <div className="text-muted">
              <span className="text-accent">{db}&gt;</span> {x.line}
            </div>
            <pre className={cn("selectable break-words whitespace-pre-wrap", x.bad && "text-bad")}>{x.out}</pre>
          </div>
        ))}
        <div ref={end} />
      </div>
      <form
        className="flex gap-1.5 border-t bg-surface p-2"
        onSubmit={(e) => {
          e.preventDefault();
          void run();
        }}
      >
        <Input
          autoFocus
          aria-label="Command"
          className="font-mono text-xs"
          value={line}
          onChange={(e) => setLine(e.target.value)}
          onKeyDown={(e) => {
            if (e.key !== "ArrowUp" && e.key !== "ArrowDown") return;
            e.preventDefault();
            const n = Math.max(-1, Math.min(log.length - 1, at.current + (e.key === "ArrowUp" ? 1 : -1)));
            at.current = n;
            setLine(n < 0 ? "" : log[log.length - 1 - n]!.line);
          }}
        />
        <Button type="submit" variant="primary" busy={busy}>
          Run
        </Button>
      </form>
    </div>
  );
}

function Server({ id }: { id: string }) {
  const info = useAsync(id, () => call<RedisInfo>("redis_info", { id }));
  const all = useAsync(id, () => call<string>("redis_server", { id }));
  const [search, setSearch] = useState("");
  return (
    <div className="flex h-full flex-col gap-3 overflow-y-auto p-3">
      <Result of={info}>
        {(i) => (
          <Facts
            rows={[
              ["Version", i.version],
              ["Mode", i.mode],
              ["Role", i.role],
              ["Encrypted connection", i.encrypted ? "yes" : "no"],
              ["Keys", i.keyspace.length ? i.keyspace.map(([db, n]) => `database ${db}: ${count(n)}`).join(", ") : "none"],
            ]}
          />
        )}
      </Result>
      <SearchInput label="Search server information" value={search} onChange={setSearch} className="max-w-sm" />
      <Result of={all}>
        {(t) => (
          <Code className="overflow-visible">
            {t
              .split(/\r?\n/)
              .filter((l) => l.toLowerCase().includes(search.toLowerCase()))
              .join("\n")}
          </Code>
        )}
      </Result>
    </div>
  );
}

export function RedisTab({ tab, focused }: { tab: Tab; focused: boolean }) {
  const id = tab.profileId!;
  const session = useApp((s) => s.sessions[id]);
  const info = session?.info.kind === "redis" ? session.info : null;
  const [tick, setTick] = useState(0);
  const fresh = useAsync(tick ? `${id}/${tick}` : null, () => call<RedisInfo>("redis_info", { id }));
  const now = fresh.data ?? info;
  const db = Number(tab.database) || 0;
  const [view, setView] = useState("keys");
  const databases = useMemo(() => {
    const n = Math.max(now?.databases ?? 1, db + 1, ...(now?.keyspace ?? []).map(([d]) => d + 1));
    return Array.from({ length: Math.min(n, 256) }, (_, d) => ({ value: String(d), label: `Database ${d}${now?.keyspace.find(([x]) => x === d) ? ` (${count(now.keyspace.find(([x]) => x === d)![1])})` : ""}` }));
  }, [now, db]);
  const cell = "min-h-0 flex-1 data-[state=inactive]:hidden";
  return (
    <Tabs value={view} onValueChange={setView} className="flex h-full min-h-0 flex-col">
      <div className="flex items-center border-b">
        <TabsList className="flex-1 border-0" items={[{ value: "keys", label: "Keys" }, { value: "console", label: "Console" }, { value: "server", label: "Server" }]} />
        {session?.profile.readOnly && <Badge className="mr-2">Read-only</Badge>}
        <Select label="Database" className="mr-2 h-6 text-xs" value={String(db)} onChange={(d) => patchTab(tab.id, { database: d, title: `${session?.profile.name}: ${d}` })} options={databases} />
      </div>
      {now?.mode === "cluster" && <Note tone="warn" className="m-2">This is one node of a cluster. Only the keys stored on it are listed here.</Note>}
      <TabsContent value="keys" forceMount className={cell}>
        <Keys key={db} id={id} db={db} readOnly={session?.profile.readOnly ?? false} focused={focused && view === "keys"} changed={() => setTick((t) => t + 1)} />
      </TabsContent>
      <TabsContent value="console" forceMount className={cell}>
        <Console id={id} db={db} />
      </TabsContent>
      <TabsContent value="server" className={cell}>
        <Server id={id} />
      </TabsContent>
    </Tabs>
  );
}

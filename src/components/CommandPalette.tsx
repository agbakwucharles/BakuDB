import { openConnection } from "@/dialogs/connect";
import { Bookmark, Command as CommandIcon, Search } from "lucide-react";
import { Dialog } from "radix-ui";
import { useEffect, useState, type ReactNode } from "react";
import { call } from "@/lib/api";
import { canRun, runCommand } from "@/lib/commands";
import { openObject } from "@/lib/objectMenu";
import { COMMANDS, shown } from "@/lib/shortcuts";
import { KINDS } from "@/lib/sql";
import type { ObjectInfo, SavedQuery } from "@/lib/types";
import { cn } from "@/lib/utils";
import { EngineMark } from "@/sidebar/Connections";
import { activate, currentTab, engineOf, newQuery, sqlInfo, startDatabase, useApp } from "@/store";

interface Item {
  id: string;
  label: string;
  hint: string;
  icon: ReactNode;
  run: () => void;
}
function Body({ close }: { close: () => void }) {
  const { profiles, tabs, sessions, settings } = useApp();
  const [query, setQuery] = useState("");
  const [index, setIndex] = useState(0);
  const [saved, setSaved] = useState<SavedQuery[]>([]);
  const [found, setFound] = useState<{ id: string; database: string; name: string; o: ObjectInfo }[]>([]);
  const q = query.trim().toLowerCase();
  useEffect(() => void call<SavedQuery[]>("saved_list").then((l) => setSaved(l ?? []), () => undefined), []);
  useEffect(() => {
    if (q.length < 2) return;
    let live = true;
    const t = window.setTimeout(() => {
      const s = useApp.getState();
      const cur = currentTab(s);
      const places = Object.values(s.sessions).filter((x) => sqlInfo(x));
      void Promise.all(
        places.map((x) => {
          const database = cur?.profileId === x.profile.id ? cur.database : startDatabase(sqlInfo(x));
          return call<ObjectInfo[]>("objects_search", { id: x.profile.id, database, text: q }).then(
            (l) => l.slice(0, 20).map((o) => ({ id: x.profile.id, database, name: x.profile.name, o })),
            () => [],
          );
        }),
      ).then((l) => live && setFound(l.flat()));
    }, 150);
    return () => {
      live = false;
      window.clearTimeout(t);
    };
  }, [q]);
  const fixed: Item[] = [
    ...COMMANDS.filter((c) => c.id !== "palette" && canRun(c.id)).map((c) => ({ id: c.id, label: c.label, hint: shown(settings?.shortcuts[c.id] ?? c.keys), icon: <CommandIcon className="size-3.5" />, run: () => runCommand(c.id) })),
    ...tabs.map((t) => ({ id: t.id, label: t.title, hint: "Open tab", icon: sessions[t.profileId ?? ""] ? <EngineMark engine={engineOf(sessions[t.profileId ?? ""])!} /> : null, run: () => activate(t.id) })),
    ...profiles.map((p) => ({ id: p.profile.id, label: p.profile.name, hint: sessions[p.profile.id] ? "Connected" : "Connect", icon: <EngineMark engine={p.profile.engine} on={Boolean(sessions[p.profile.id])} />, run: () => void openConnection(p.profile.id) })),
    ...saved.map((s) => ({ id: s.id, label: s.name, hint: "Saved query", icon: <Bookmark className="size-3.5" />, run: () => void newQuery({ title: s.name, sql: s.sql, savedId: s.id, ...(s.profileId && profiles.some((p) => p.profile.id === s.profileId) ? { profileId: s.profileId } : {}) }) })),
  ].filter((i) => `${i.label} ${i.hint}`.toLowerCase().includes(q));
  const items: Item[] = [
    ...(q.length > 1 ? found.filter((f) => f.o.name.toLowerCase().includes(q)) : []).map((f, n) => ({ id: `o${n}`, label: f.o.name, hint: `${KINDS[f.o.kind].one}, ${[f.name, f.o.schema].filter(Boolean).join(" / ")}`, icon: <Search className="size-3.5" />, run: () => void openObject(f.id, f.database, f.o) })),
    ...fixed,
  ].slice(0, 40);
  const run = (i: Item | undefined) => {
    if (!i) return;
    close();
    // The dialog gives the focus back first.
    window.setTimeout(i.run, 0);
  };
  return (
    <>
      <div className="flex items-center gap-2 border-b px-3">
        <Search className="size-4 text-faint" aria-hidden />
        <input
          autoFocus
          role="combobox"
          aria-expanded
          aria-controls="palette-list"
          aria-activedescendant={items[index] ? `palette-${items[index].id}` : undefined}
          aria-label="Search commands, tables and connections"
          placeholder="Search commands, tables and connections"
          value={query}
          spellCheck={false}
          autoComplete="off"
          onChange={(e) => {
            setQuery(e.target.value);
            setIndex(0);
          }}
          onKeyDown={(e) => {
            if (e.key === "ArrowDown") setIndex((i) => Math.min(items.length - 1, i + 1));
            else if (e.key === "ArrowUp") setIndex((i) => Math.max(0, i - 1));
            else if (e.key === "Enter") run(items[index]);
            else return;
            e.preventDefault();
            document.getElementById(`palette-${items[index]?.id}`)?.scrollIntoView({ block: "nearest" });
          }}
          className="h-10 flex-1 bg-transparent outline-none placeholder:text-faint"
        />
      </div>
      <ul id="palette-list" role="listbox" aria-label="Results" className="max-h-96 overflow-y-auto p-1">
        {items.map((i, n) => (
          <li key={i.id} id={`palette-${i.id}`} role="option" aria-selected={n === index} onMouseMove={() => setIndex(n)} onClick={() => run(i)} className={cn("flex h-7 items-center gap-2.5 rounded px-2", n === index && "bg-raised")}>
            <span className="flex w-6 shrink-0 justify-center text-faint">{i.icon}</span>
            <span className="truncate">{i.label}</span>
            <span className="ml-auto truncate pl-3 text-xs text-faint">{i.hint}</span>
          </li>
        ))}
        {items.length === 0 && <li className="p-4 text-center text-muted">Nothing matches “{query}”</li>}
      </ul>
    </>
  );
}
export function CommandPalette({ open, onClose }: { open: boolean; onClose: () => void }) {
  return (
    <Dialog.Root open={open} onOpenChange={(o) => !o && onClose()}>
      <Dialog.Portal>
        <Dialog.Overlay className="fixed inset-0 z-50 bg-black/40" />
        <Dialog.Content aria-describedby={undefined} className="fixed top-[12%] left-1/2 z-50 w-[36rem] max-w-[calc(100vw-3rem)] -translate-x-1/2 overflow-hidden rounded-md border border-border bg-surface shadow-2xl">
          <Dialog.Title className="sr-only">Command palette</Dialog.Title>
          <Body close={onClose} />
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

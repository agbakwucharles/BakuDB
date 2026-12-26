import { ChevronDown, ChevronRight, CirclePlus, Copy, Database, FolderPlus, Lock, Pencil, Plug, Search, Star, Trash2, Unplug, Zap } from "lucide-react";
import { useState } from "react";
import { confirm, Empty, prompt, SearchInput } from "@/components/common";
import { Badge, Button, ContextMenu, IconButton, type MenuItem } from "@/components/ui";
import { connect, disconnect, openConnection } from "@/dialogs/connect";
import { editProfile, quickConnect } from "@/dialogs/ProfileDialog";
import { call } from "@/lib/api";
import { ago, ENGINES } from "@/lib/format";
import { address } from "@/lib/profile";
import type { Engine, SavedProfile } from "@/lib/types";
import { cn } from "@/lib/utils";
import { attempt, loadProfiles, useApp } from "@/store";
import { copy } from "@/components/common";

export function EngineMark({ engine, on }: { engine: Engine; on?: boolean }) {
  return (
    <span title={ENGINES[engine].label} className={cn("inline-flex h-4.5 w-6 shrink-0 items-center justify-center rounded-[3px] border font-mono text-[9px] font-semibold", on ? "border-ok/60 bg-ok/12 text-ok" : "border-border bg-raised text-muted")}>
      {ENGINES[engine].short}
    </span>
  );
}

/** Opens a connection, and what one usually wants to see first. */
export function connectionMenu(p: SavedProfile, on: boolean): MenuItem[] {
  const { profile } = p;
  const groups = useApp.getState().groups;
  const saved = useApp.getState().profiles.some((x) => x.profile.id === profile.id);
  const put = (patch: Partial<typeof profile>) => attempt(call("profile_save", { profile: { ...profile, ...patch }, password: null, sshSecret: null })).then(loadProfiles);
  return [
    on ? { label: "Disconnect", icon: <Unplug />, onSelect: () => void disconnect(profile.id) } : { label: "Connect", icon: <Plug />, onSelect: () => void openConnection(profile.id) },
    { label: "Reconnect", disabled: !on, onSelect: () => void connect(saved ? profile.id : profile) },
    ...(saved
      ? [
          { label: "Edit…", icon: <Pencil />, separated: true, onSelect: () => void editProfile(p) },
          {
            label: "Duplicate",
            icon: <Copy />,
            onSelect: () => void attempt(call<SavedProfile>("profile_duplicate", { id: profile.id })).then(loadProfiles),
          },
          { label: profile.favorite ? "Remove from favorites" : "Add to favorites", icon: <Star />, onSelect: () => void put({ favorite: !profile.favorite }) },
          { label: "Move to group", items: [{ label: "No group", checked: !profile.groupId, onSelect: () => void put({ groupId: null }) }, ...groups.map((g) => ({ label: g.name, checked: profile.groupId === g.id, onSelect: () => void put({ groupId: g.id }) }))] },
        ]
      : []),
    {
      label: "Copy connection settings for…",
      separated: true,
      onSelect: () =>
        void attempt(call<[string, string][]>("connection_templates", { id: profile.id })).then((list) => {
          if (list) void copy(list.map(([k, v]) => `# ${k}\n${v}`).join("\n\n"), "Copied, with placeholders for the password");
        }),
    },
    ...(saved
      ? [
          {
            label: "Delete…",
            icon: <Trash2 />,
            danger: true,
            separated: true,
            onSelect: () =>
              void confirm({ title: `Delete ${profile.name}?`, body: "This removes the connection, its saved password and its diagrams from BakuDB. The database itself is not touched.", action: "Delete connection", danger: true }).then(async (ok) => {
                if (!ok) return;
                if (on) await disconnect(profile.id);
                await attempt(call("profile_delete", { id: profile.id }));
                await loadProfiles();
              }),
          },
        ]
      : []),
  ];
}

export function Connections() {
  const { profiles, groups, sessions, connecting } = useApp();
  const [search, setSearch] = useState("");
  const [closed, setClosed] = useState<Set<string>>(new Set());
  const q = search.trim().toLowerCase();
  const list = profiles.filter((p) => !q || `${p.profile.name} ${address(p.profile)} ${ENGINES[p.profile.engine].label} ${p.profile.notes}`.toLowerCase().includes(q));
  // Connections that are open but were never saved
  const quick = Object.values(sessions).filter((s) => !profiles.some((p) => p.profile.id === s.profile.id));
  const recent = profiles.filter((p) => p.lastUsedAt && !sessions[p.profile.id]).sort((a, b) => b.lastUsedAt! - a.lastUsedAt!).slice(0, 3);

  const row = (p: SavedProfile, note?: string) => {
    const on = Boolean(sessions[p.profile.id]);
    const lost = sessions[p.profile.id]?.lost;
    const busy = connecting[p.profile.id];
    return (
      <ContextMenu key={p.profile.id} items={() => connectionMenu(p, on)}>
        <button
          type="button"
          onDoubleClick={() => void openConnection(p.profile.id)}
          onKeyDown={(e) => e.key === "Enter" && void openConnection(p.profile.id)}
          title={`${ENGINES[p.profile.engine].label}, ${address(p.profile)}${lost ? `\n${lost}` : ""}\nDouble-click to connect`}
          className="group flex w-full items-center gap-2 px-2 py-1 text-left hover:bg-raised focus-visible:-outline-offset-2"
        >
          <EngineMark engine={p.profile.engine} on={on && !lost} />
          <span className="min-w-0 flex-1">
            <span className="flex items-center gap-1.5">
              <span className="truncate">{p.profile.name}</span>
              {p.profile.favorite && <Star className="size-3 shrink-0 fill-warn text-warn" aria-label="Favorite" />}
              {p.profile.readOnly && <Lock className="size-3 shrink-0 text-faint" aria-label="Read-only" />}
              {p.profile.environment === "production" && <Badge tone="bad">Production</Badge>}
            </span>
            <span className="block truncate text-xs text-faint">{busy ? "Connecting" : lost ? "Connection lost" : (note ?? address(p.profile))}</span>
          </span>
          <span
            role="button"
            tabIndex={-1}
            aria-label={on ? `Disconnect ${p.profile.name}` : `Connect ${p.profile.name}`}
            title={on ? "Disconnect" : "Connect"}
            onClick={(e) => {
              e.stopPropagation();
              void (on ? disconnect(p.profile.id) : openConnection(p.profile.id));
            }}
            className="hidden rounded p-1 text-muted group-hover:block group-focus-visible:block hover:bg-border hover:text-foreground"
          >
            {on ? <Unplug className="size-3.5" /> : <Plug className="size-3.5" />}
          </span>
        </button>
      </ContextMenu>
    );
  };
  const part = (key: string, title: string, items: SavedProfile[], group?: string, note?: (p: SavedProfile) => string) => {
    if (!items.length && (!group || q)) return null;
    const open = !closed.has(key);
    const head = (
      <button type="button" aria-expanded={open} onClick={() => setClosed((c) => new Set(open ? [...c, key] : [...c].filter((x) => x !== key)))} className="flex h-6 w-full items-center gap-1 px-1.5 text-xs font-medium text-muted hover:text-foreground">
        {open ? <ChevronDown className="size-3.5" /> : <ChevronRight className="size-3.5" />}
        <span className="truncate">{title}</span>
        <span className="ml-auto pr-1 text-faint tabular-nums">{items.length}</span>
      </button>
    );
    return (
      <section key={key} className="mb-1">
        {group ? (
          <ContextMenu
            items={() => [
              { label: "Rename…", onSelect: () => void prompt({ title: "Rename group", label: "Name", value: title, action: "Rename" }).then(async (name) => name && (await attempt(call("group_save", { id: group, name })), await loadProfiles())) },
              { label: "Delete group", danger: true, onSelect: () => void attempt(call("group_delete", { id: group })).then(loadProfiles) },
            ]}
          >
            {head}
          </ContextMenu>
        ) : (
          head
        )}
        {open && items.map((p) => row(p, note?.(p)))}
        {open && !items.length && <p className="px-3 py-1 text-xs text-faint">Empty. Move connections here with their context menu.</p>}
      </section>
    );
  };
  return (
    <>
      <div className="flex items-center gap-1 border-b p-1.5">
        <SearchInput label="Search connections" value={search} onChange={setSearch} className="flex-1" />
        <IconButton label="New connection" onClick={() => void editProfile()}>
          <CirclePlus />
        </IconButton>
        <IconButton label="Quick connect, without saving" onClick={() => void quickConnect().then((id) => id && void openConnection(id))}>
          <Zap />
        </IconButton>
        <IconButton label="New group" onClick={() => void prompt({ title: "New group", label: "Name", action: "Create" }).then(async (name) => name && (await attempt(call("group_save", { id: null, name })), await loadProfiles()))}>
          <FolderPlus />
        </IconButton>
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto py-1">
        {!profiles.length && !quick.length ? (
          <Empty
            icon={Database}
            title="No connections yet"
            action={
              <Button variant="primary" onClick={() => void editProfile()}>
                New connection
              </Button>
            }
          >
            Add a database server or an SQLite file. Passwords are kept in the credential store of your system.
          </Empty>
        ) : (
          <>
            {part("quick", "Not saved", quick.map((s) => ({ profile: s.profile, hasPassword: false, hasSshSecret: false, lastUsedAt: null })))}
            {!q && profiles.length > 6 && part("recent", "Recent", recent, undefined, (p) => ago(p.lastUsedAt!))}
            {part("favorites", "Favorites", list.filter((p) => p.profile.favorite))}
            {groups.map((g) => part(g.id, g.name, list.filter((p) => p.profile.groupId === g.id && !p.profile.favorite), g.id))}
            {part("other", groups.length ? "Not grouped" : "Connections", list.filter((p) => !p.profile.favorite && !groups.some((g) => g.id === p.profile.groupId)))}
            {q && !list.length && <Empty icon={Search} title={`Nothing matches “${search}”`} />}
          </>
        )}
      </div>
    </>
  );
}

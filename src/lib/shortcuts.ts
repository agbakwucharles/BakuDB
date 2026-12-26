export interface Command {
  id: string;
  label: string;
  keys: string;
}
/** `mod` is ⌘ on macOS and Ctrl elsewhere. */
export const COMMANDS = [
  { id: "palette", label: "Command palette", keys: "mod+k" },
  { id: "newQuery", label: "New SQL tab", keys: "mod+t" },
  { id: "closeTab", label: "Close tab", keys: "mod+w" },
  { id: "reopenTab", label: "Reopen closed tab", keys: "mod+shift+t" },
  { id: "nextTab", label: "Next tab", keys: "ctrl+tab" },
  { id: "previousTab", label: "Previous tab", keys: "ctrl+shift+tab" },
  { id: "splitTab", label: "Move tab to the other side", keys: "mod+\\" },
  { id: "run", label: "Run selection or current statement", keys: "mod+enter" },
  { id: "runAll", label: "Run whole script", keys: "mod+shift+enter" },
  { id: "cancel", label: "Cancel running statement", keys: "mod+." },
  { id: "explain", label: "Explain current statement", keys: "mod+e" },
  { id: "format", label: "Format SQL", keys: "alt+shift+f" },
  { id: "save", label: "Save query or changes", keys: "mod+s" },
  { id: "commit", label: "Commit transaction", keys: "mod+alt+enter" },
  { id: "rollback", label: "Roll back transaction", keys: "mod+alt+backspace" },
  { id: "refresh", label: "Refresh", keys: "f5" },
  { id: "toggleSidebar", label: "Show or hide the left sidebar", keys: "mod+b" },
  { id: "toggleDetails", label: "Show or hide the details sidebar", keys: "mod+alt+b" },
  { id: "searchObjects", label: "Search database objects", keys: "mod+shift+o" },
  { id: "settings", label: "Settings", keys: "mod+," },
] as const satisfies Command[];
export type CommandId = (typeof COMMANDS)[number]["id"];

export const isMac = typeof navigator !== "undefined" && /Mac/i.test(navigator.platform);

/** The keys of an event as text, or `null` while only modifiers are down */
export function eventKeys(e: KeyboardEvent, mac = isMac): string | null {
  if (["Control", "Shift", "Alt", "Meta", "Dead", "AltGraph"].includes(e.key)) return null;
  const parts: string[] = [];
  if (mac ? e.metaKey : e.ctrlKey) parts.push("mod");
  if (mac && e.ctrlKey) parts.push("ctrl");
  if (!mac && e.metaKey) parts.push("meta");
  if (e.altKey) parts.push("alt");
  if (e.shiftKey) parts.push("shift");
  // With Alt or Shift the key produces another character, so the position on the keyboard counts.
  const code = /^(?:Key|Digit)(.)$/.exec(e.code)?.[1];
  const named: Record<string, string> = { Backslash: "\\", Period: ".", Comma: ",", Slash: "/", Minus: "-", Equal: "=" };
  parts.push(((e.altKey || e.shiftKey) && (code ?? named[e.code])) || e.key);
  return normal(parts.join("+"), mac);
}
const ORDER = ["mod", "ctrl", "meta", "alt", "shift"];
export function normal(keys: string, mac = isMac) {
  const parts = keys.toLowerCase().replace(/\+\+$/, "+plus").split("+");
  const key = parts.pop()!;
  const mods = new Set(parts.map((p) => (!mac && p === "ctrl" ? "mod" : p)));
  return [...ORDER.filter((m) => mods.has(m)), key].join("+");
}
/** A shortcut must not take away a key that types text. */
export const isUsable = (keys: string) => /(^|\+)(mod|ctrl|meta|alt)\+/.test(`+${keys}`) || /^(shift\+)?f\d+$/.test(keys);

export function shortcutMap(custom: Record<string, string>): Map<string, CommandId> {
  const map = new Map<string, CommandId>();
  for (const c of COMMANDS) {
    const k = custom[c.id] ?? c.keys;
    if (k) map.set(normal(k), c.id);
  }
  return map;
}
export function shown(keys: string, mac = isMac) {
  const names: Record<string, string> = mac
    ? { mod: "⌘", ctrl: "⌃", meta: "⌘", alt: "⌥", shift: "⇧", enter: "↩", backspace: "⌫", tab: "⇥" }
    : { mod: "Ctrl", ctrl: "Ctrl", meta: "Win", alt: "Alt", shift: "Shift", enter: "Enter", backspace: "Backspace", tab: "Tab" };
  return keys
    .split("+")
    .map((k) => names[k] ?? (k.length === 1 ? k.toUpperCase() : k[0]!.toUpperCase() + k.slice(1)))
    .join(mac ? "" : "+");
}

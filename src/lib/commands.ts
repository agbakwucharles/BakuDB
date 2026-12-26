// Shortcuts belong to whatever is on screen: components register what a command does while they can do it.
import { useEffect, useRef } from "react";
import { eventKeys, shortcutMap, type CommandId } from "./shortcuts";

const handlers = new Map<CommandId, (() => void)[]>();

export function useCommand(id: CommandId, run: () => void, enabled = true) {
  const latest = useRef(run);
  useEffect(() => {
    latest.current = run;
  });
  useEffect(() => {
    if (!enabled) return;
    const h = () => latest.current();
    const list = handlers.get(id) ?? [];
    handlers.set(id, [...list, h]);
    return () => void handlers.set(id, (handlers.get(id) ?? []).filter((x) => x !== h));
  }, [id, enabled]);
}
/** The last one registered wins. Returns false if nothing can do it now. */
export function runCommand(id: CommandId) {
  const h = handlers.get(id)?.at(-1);
  h?.();
  return h !== undefined;
}
export const canRun = (id: CommandId) => (handlers.get(id)?.length ?? 0) > 0;

export function useShortcuts(custom: Record<string, string>) {
  useEffect(() => {
    const map = shortcutMap(custom);
    const down = (e: KeyboardEvent) => {
      // A field that records keys, and dialogs, keep theirs.
      if ((e.target as HTMLElement | null)?.closest?.("[data-keys],[role=dialog]")) return;
      const keys = eventKeys(e);
      const id = keys ? map.get(keys) : undefined;
      if (!id || !runCommand(id)) return;
      e.preventDefault();
      e.stopPropagation();
    };
    // Before the editor, which has its own ideas about some of these keys.
    window.addEventListener("keydown", down, true);
    return () => window.removeEventListener("keydown", down, true);
  }, [custom]);
}

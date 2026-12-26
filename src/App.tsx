import { Database } from "lucide-react";
import { useEffect } from "react";
import { answer, start, useApp } from "@/store";
import { confirm, Empty, Loading } from "@/components/common";
import { Shell } from "@/components/Shell";
import { Button, TipProvider } from "@/components/ui";
import { call } from "@/lib/api";
import { plural } from "@/lib/format";

/** Asks before the window closes over changes that would be lost. */
async function guardClose() {
  const { getCurrentWindow } = await import("@tauri-apps/api/window");
  const w = getCurrentWindow();
  let asking = false;
  return w.onCloseRequested(async (e) => {
    const s = useApp.getState();
    const dirty = Object.values(s.dirty).reduce((a, b) => a + b, 0);
    const open = await call<number>("open_transactions").catch(() => 0);
    if (!dirty && !open) return;
    e.preventDefault();
    if (asking) return;
    asking = true;
    const text = [dirty && `${plural(dirty, "change")} to rows ${dirty === 1 ? "is" : "are"} not committed`, open && `${plural(open, "transaction")} ${open === 1 ? "is" : "are"} open or still running`].filter(Boolean).join(", and ");
    const ok = await confirm({ title: "Quit BakuDB?", body: `${text}. What was not committed is lost.`, action: "Quit", danger: true });
    asking = false;
    if (ok) await w.destroy();
  });
}

export function App() {
  const { ready, failure, modals } = useApp();
  useEffect(() => {
    const off = guardClose().catch(() => () => undefined);
    return () => void off.then((f) => f());
  }, []);
  return (
    <TipProvider>
      {failure ? (
        <Empty icon={Database} title="BakuDB could not start" action={<Button onClick={() => void start()}>Try again</Button>}>
          {failure.message}
        </Empty>
      ) : ready ? (
        <Shell />
      ) : (
        <Loading label="Starting" />
      )}
      {modals.map((m) => (
        <div key={m.id}>{m.render((v) => answer(m, v))}</div>
      ))}
    </TipProvider>
  );
}

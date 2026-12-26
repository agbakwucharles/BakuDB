import { useCallback, useEffect, useState } from "react";
import { toAppError } from "./api";
import type { AppError } from "./types";

export interface Loaded<T> {
  data?: T;
  error?: AppError;
  loading: boolean;
  reload: () => void;
}
/** Loads when `key` changes. Earlier data stays visible while it is read again. `null` loads nothing. */
export function useAsync<T>(key: string | null, load: () => Promise<T>): Loaded<T> {
  const [state, setState] = useState<{ key: string | null; tick: number; data?: T; error?: AppError }>({ key: null, tick: -1 });
  const [tick, setTick] = useState(0);
  const reload = useCallback(() => setTick((t) => t + 1), []);
  useEffect(() => {
    if (key === null) return;
    let live = true;
    load().then(
      (data) => live && setState({ key, tick, data }),
      (e: unknown) => live && setState((s) => ({ key, tick, error: toAppError(e), data: s.key === key ? s.data : undefined })),
    );
    return () => {
      live = false;
    };
    // `key` stands for everything `load` depends on.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key, tick]);
  const current = state.key === key;
  return { data: current ? state.data : undefined, error: current ? state.error : undefined, loading: key !== null && !(current && state.tick === tick), reload };
}

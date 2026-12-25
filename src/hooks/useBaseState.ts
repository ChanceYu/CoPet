import { useEffect, useMemo, useState } from "react";

import type { BaseState } from "../lib/petAnimation";

const DAZE_TO_BLINK_MS = 30_000;
const BLINK_TO_SLEEP_MS = 120_000;

export type BaseStateInputs = {
  lastActivityAtMs: number;
};

function computeBaseKind(elapsedMs: number): BaseState["kind"] {
  if (elapsedMs >= BLINK_TO_SLEEP_MS) {
    return "sleep";
  }
  if (elapsedMs >= DAZE_TO_BLINK_MS) {
    return "blink";
  }
  return "daze";
}

export function useBaseState(inputs: BaseStateInputs): BaseState {
  const [kind, setKind] = useState<BaseState["kind"]>(() =>
    computeBaseKind(Math.max(0, Date.now() - inputs.lastActivityAtMs)),
  );

  useEffect(() => {
    let timerId: number | null = null;

    const syncAndSchedule = () => {
      if (timerId !== null) {
        window.clearTimeout(timerId);
        timerId = null;
      }

      const elapsed = Math.max(0, Date.now() - inputs.lastActivityAtMs);
      const nextKind = computeBaseKind(elapsed);
      setKind((prev) => (prev === nextKind ? prev : nextKind));

      if (document.visibilityState === "hidden" || nextKind === "sleep") {
        return;
      }

      const nextThresholdMs =
        nextKind === "daze" ? DAZE_TO_BLINK_MS : BLINK_TO_SLEEP_MS;
      const delayMs = Math.max(1, nextThresholdMs - elapsed);
      timerId = window.setTimeout(syncAndSchedule, delayMs);
    };

    syncAndSchedule();

    const handleVisibilityChange = () => {
      if (document.visibilityState === "hidden") {
        if (timerId !== null) {
          window.clearTimeout(timerId);
          timerId = null;
        }
        return;
      }
      syncAndSchedule();
    };

    document.addEventListener("visibilitychange", handleVisibilityChange);
    return () => {
      if (timerId !== null) {
        window.clearTimeout(timerId);
      }
      document.removeEventListener("visibilitychange", handleVisibilityChange);
    };
  }, [inputs.lastActivityAtMs]);

  return useMemo(() => ({ kind }), [kind]);
}

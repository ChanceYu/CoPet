import { PhysicalPosition } from "@tauri-apps/api/dpi";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import type { PointerEvent as ReactPointerEvent } from "react";
import { useCallback, useEffect, useRef, useState } from "react";

import type { MotionState } from "../lib/petAnimation";
import {
  nativeMoveJitterThreshold,
  pointerMoveJitterThreshold,
} from "../lib/petWindowUi";

const DRAG_LAND_THRESHOLD_PX = 200;

export type MotionHandlers = {
  onPointerDown: (event: ReactPointerEvent<HTMLElement>) => void;
};

export type UseMotionStateResult = {
  state: MotionState;
  handlers: MotionHandlers;
  notifyActivity: () => void;
  lastActivityAtMs: number;
};

function isWindowsPlatform(): boolean {
  return typeof navigator !== "undefined" && /windows/i.test(navigator.userAgent);
}

function pointerCoordinateX(event: { clientX: number; screenX: number }): number {
  return event.screenX !== 0 ? event.screenX : event.clientX;
}

export function useMotionState(opts?: { onDragLand?: () => void }): UseMotionStateResult {
  const isWindows = isWindowsPlatform();
  const [state, setState] = useState<MotionState>({ kind: "anchored" });
  const [lastActivityAtMs, setLastActivityAtMs] = useState(() => Date.now());
  const dragPointerRef = useRef<{ lastClientX: number } | null>(null);
  const nativeDragRef = useRef<{ lastX: number | null }>({ lastX: null });
  // Windows-only: programmatic drag state
  const winDragSessionSeqRef = useRef(0);
  const winDragRef = useRef<{
    session: number;
    baseX: number | null;
    baseY: number | null;
    accumX: number;
    accumY: number;
    lastPointerX: number;
    directionAnchorX: number;
  } | null>(null);
  const dragDistanceRef = useRef(0);
  const onDragLandRef = useRef(opts?.onDragLand);

  useEffect(() => {
    onDragLandRef.current = opts?.onDragLand;
  }, [opts?.onDragLand]);

  const notifyActivity = useCallback(() => {
    setLastActivityAtMs(Date.now());
  }, []);

  // ── macOS: native startDragging + tauri://move listener ──
  const onPointerDownMac = useCallback(
    (event: ReactPointerEvent<HTMLElement>) => {
      if (event.button !== 0) return;
      dragPointerRef.current = { lastClientX: event.clientX };
      nativeDragRef.current = { lastX: null };
      dragDistanceRef.current = 0;
      notifyActivity();
      void getCurrentWebviewWindow().startDragging();
    },
    [notifyActivity],
  );

  // ── Windows: programmatic setPosition via rAF ──
  const onPointerDownWin = useCallback(
    (event: ReactPointerEvent<HTMLElement>) => {
      if (event.button !== 0) return;
      if ((event.target as Element | null)?.closest?.("button")) return;
      try {
        (event.target as HTMLElement).setPointerCapture?.(event.pointerId);
      } catch {
        // Synthetic pointer events in tests may not have an active pointer id.
      }
      const session = ++winDragSessionSeqRef.current;
      const startX = pointerCoordinateX(event);
      winDragRef.current = {
        session,
        baseX: null,
        baseY: null,
        accumX: 0,
        accumY: 0,
        lastPointerX: startX,
        directionAnchorX: startX,
      };
      dragDistanceRef.current = 0;
      notifyActivity();
      void getCurrentWebviewWindow().outerPosition().then((pos) => {
        const current = winDragRef.current;
        if (!current || current.session !== session) return;
        current.baseX = pos.x;
        current.baseY = pos.y;
      });
    },
    [notifyActivity],
  );

  const onPointerDown = isWindows ? onPointerDownWin : onPointerDownMac;

  // ── macOS: pointermove for animation direction ──
  useEffect(() => {
    if (isWindows) return;

    const handlePointerMove = (event: PointerEvent) => {
      const pointer = dragPointerRef.current;
      if (!pointer) return;
      const delta = event.clientX - pointer.lastClientX;
      pointer.lastClientX = event.clientX;
      if (Math.abs(delta) < pointerMoveJitterThreshold) return;
      dragDistanceRef.current += Math.abs(delta);
      setState({ kind: "dragging", direction: delta > 0 ? "right" : "left" });
    };

    const endDrag = () => {
      const total = dragDistanceRef.current;
      dragDistanceRef.current = 0;
      dragPointerRef.current = null;
      nativeDragRef.current = { lastX: null };
      setState({ kind: "anchored" });
      if (total >= DRAG_LAND_THRESHOLD_PX) onDragLandRef.current?.();
    };

    window.addEventListener("pointermove", handlePointerMove);
    window.addEventListener("pointerup", endDrag);
    window.addEventListener("pointercancel", endDrag);
    window.addEventListener("blur", endDrag);
    return () => {
      window.removeEventListener("pointermove", handlePointerMove);
      window.removeEventListener("pointerup", endDrag);
      window.removeEventListener("pointercancel", endDrag);
      window.removeEventListener("blur", endDrag);
    };
  }, [isWindows]);

  // ── macOS: tauri://move fallback ──
  useEffect(() => {
    if (isWindows) return;
    let unlisten: (() => void) | undefined;
    let cancelled = false;
    void getCurrentWebviewWindow()
      .listen<{ x: number; y: number }>("tauri://move", (event) => {
        if (!dragPointerRef.current) {
          nativeDragRef.current = { lastX: null };
          return;
        }
        const currentX = event.payload.x;
        const previousX = nativeDragRef.current.lastX;
        nativeDragRef.current.lastX = currentX;
        if (previousX === null) return;
        const delta = currentX - previousX;
        if (Math.abs(delta) < nativeMoveJitterThreshold) return;
        dragDistanceRef.current += Math.abs(delta);
        setState({ kind: "dragging", direction: delta > 0 ? "right" : "left" });
      })
      .then((cleanup) => {
        if (cancelled) cleanup();
        else unlisten = cleanup;
      });
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, [isWindows]);

  // ── Windows: programmatic setPosition via rAF ──
  useEffect(() => {
    if (!isWindows) return;
    const win = getCurrentWebviewWindow();
    let raf = 0;

    const flush = () => {
      raf = 0;
      const drag = winDragRef.current;
      if (!drag) return;
      if (drag.baseX === null || drag.baseY === null) {
        if (drag.accumX !== 0 || drag.accumY !== 0) {
          raf = requestAnimationFrame(flush);
        }
        return;
      }
      const ax = drag.accumX;
      const ay = drag.accumY;
      if (ax === 0 && ay === 0) return;
      drag.accumX = 0;
      drag.accumY = 0;
      drag.baseX += ax;
      drag.baseY += ay;
      void win.setPosition(
        new PhysicalPosition(Math.round(drag.baseX), Math.round(drag.baseY)),
      );
    };

    const handlePointerMove = (event: PointerEvent) => {
      const drag = winDragRef.current;
      if (!drag) return;
      const scale = window.devicePixelRatio || 1;
      const pointerX = pointerCoordinateX(event);
      const stepDeltaX = pointerX - drag.lastPointerX;
      drag.lastPointerX = pointerX;
      const moveX =
        event.screenX === 0 && event.movementX === 0
          ? stepDeltaX
          : event.movementX;
      drag.accumX += moveX * scale;
      drag.accumY += event.movementY * scale;
      dragDistanceRef.current += Math.abs(stepDeltaX);
      const directionDelta = pointerX - drag.directionAnchorX;
      if (Math.abs(directionDelta) >= pointerMoveJitterThreshold) {
        drag.directionAnchorX = pointerX;
        setState({
          kind: "dragging",
          direction: directionDelta > 0 ? "right" : "left",
        });
      }
      if (!raf) raf = requestAnimationFrame(flush);
    };

    const endDrag = () => {
      const hadActiveDrag = winDragRef.current !== null;
      const total = dragDistanceRef.current;
      dragDistanceRef.current = 0;
      winDragRef.current = null;
      if (raf) {
        cancelAnimationFrame(raf);
        raf = 0;
      }
      if (!hadActiveDrag) return;
      setState({ kind: "anchored" });
      if (total >= DRAG_LAND_THRESHOLD_PX) onDragLandRef.current?.();
    };

    window.addEventListener("pointermove", handlePointerMove);
    window.addEventListener("pointerup", endDrag);
    window.addEventListener("pointercancel", endDrag);
    window.addEventListener("blur", endDrag);
    return () => {
      window.removeEventListener("pointermove", handlePointerMove);
      window.removeEventListener("pointerup", endDrag);
      window.removeEventListener("pointercancel", endDrag);
      window.removeEventListener("blur", endDrag);
    };
  }, [isWindows]);

  return {
    state,
    handlers: { onPointerDown },
    notifyActivity,
    lastActivityAtMs,
  };
}

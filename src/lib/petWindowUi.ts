import { LogicalSize, PhysicalPosition } from "@tauri-apps/api/dpi";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { currentMonitor, monitorFromPoint } from "@tauri-apps/api/window";
import type { PetWindowSize } from "./appTypes";

export const defaultPetWindowSize = 40;
export const minPetWindowSize = 1;
export const maxPetWindowSize = 100;
const minPetScale = 0.25;
const maxPetScale = 1;
const minPetWindowWidth = 180;
const maxPetWindowWidth = 270;
const maxPetWindowHeight = 310;
export const petWindowPadding = 36;
const petWindowResetMarginLogicalPx = 200;
export const petWindowSizeSliderDragEvent = "pet-window-size-slider-drag";
export const petWindowSizeSliderResizeDelayMs = 180;
export const petWindowSizeSliderDragStartDistancePx = 4;
export const refreshListMinimumLoadingMs = 450;
export const pointerMoveJitterThreshold = 8;
export const nativeMoveJitterThreshold = 8;

export type PetWindowSizeSliderDragPayload = {
  phase: "begin" | "start" | "end";
};

export type PetPackageSource = "installed" | "codex";

export function petWindowScaleFromSize(size: PetWindowSize | null | undefined) {
  const normalized = Math.min(
    maxPetWindowSize,
    Math.max(minPetWindowSize, size ?? defaultPetWindowSize),
  );
  const progress = (normalized - minPetWindowSize) / (maxPetWindowSize - minPetWindowSize);
  return minPetScale + (maxPetScale - minPetScale) * progress;
}

export function maxPetWindowLogicalDimensions() {
  return { width: maxPetWindowWidth, height: maxPetWindowHeight };
}

export function wait(ms: number) {
  return new Promise((resolve) => window.setTimeout(resolve, ms));
}

export function petWindowStackContentSize(stack: HTMLElement) {
  const rect = stack.getBoundingClientRect();
  // Use scrollWidth/Height so children that overflow the stack (e.g. a quip
  // bubble or context-menu row wider than the pet sprite) grow the window
  // instead of getting clipped. The stack itself has max-width: 100%, which
  // caps its bounding rect at the current window width.
  const contentWidth = Math.max(rect.width, stack.scrollWidth);
  const contentHeight = Math.max(rect.height, stack.scrollHeight);
  return {
    width: Math.max(minPetWindowWidth, Math.ceil(contentWidth + petWindowPadding)),
    height: Math.ceil(contentHeight + petWindowPadding),
  };
}

type PhysicalRect = {
  x: number;
  y: number;
  width: number;
  height: number;
};

type PetWindowResizeMode = "bottomCenter" | "center" | "resetPosition";

type BottomCenterAnchor = {
  centerX: number;
  bottomY: number;
  scaleFactor: number;
};

type CenterAnchor = {
  centerX: number;
  centerY: number;
  scaleFactor: number;
};

const MAX_RECENT_SELF_FRAMES = 8;

let cachedBottomCenterAnchor: BottomCenterAnchor | null = null;
let cachedCenterAnchor: CenterAnchor | null = null;
let recentSelfFrames: PhysicalRect[] = [];

let inFlightResize: {
  mode: PetWindowResizeMode;
  width: number;
  height: number;
  promise: Promise<void>;
} | null = null;

let pendingResize: {
  mode: PetWindowResizeMode;
  nextSize: { width: number; height: number };
  promise: Promise<void>;
  resolve: () => void;
  reject: (error: unknown) => void;
} | null = null;

export function clearPetWindowResizeAnchor() {
  cachedBottomCenterAnchor = null;
  cachedCenterAnchor = null;
  recentSelfFrames = [];
}

function matchesFrame(
  position: { x: number; y: number },
  size: { width: number; height: number },
  frame: PhysicalRect,
) {
  return (
    Math.abs(position.x - frame.x) <= 1 &&
    Math.abs(position.y - frame.y) <= 1 &&
    Math.abs(size.width - frame.width) <= 1 &&
    Math.abs(size.height - frame.height) <= 1
  );
}

function isSelfAppliedWindowState(
  position: { x: number; y: number },
  size: { width: number; height: number },
) {
  return recentSelfFrames.some((frame) => matchesFrame(position, size, frame));
}

function recordSelfTransitionFrames(
  oldPosition: { x: number; y: number },
  oldOuterSize: { width: number; height: number },
  nextPosition: { x: number; y: number },
  nextOuterSize: { width: number; height: number },
) {
  const candidates: PhysicalRect[] = [
    {
      x: oldPosition.x,
      y: oldPosition.y,
      width: oldOuterSize.width,
      height: oldOuterSize.height,
    },
    // macOS intermediate frame after setContentSize (which preserves bottom-left
    // origin) and before setFrameTopLeftPoint runs on the main queue.
    {
      x: oldPosition.x,
      y: oldPosition.y + oldOuterSize.height - nextOuterSize.height,
      width: nextOuterSize.width,
      height: nextOuterSize.height,
    },
    // Windows intermediate frame after SetWindowPos(SWP_NOMOVE) and before
    // SetWindowPos(SWP_NOSIZE).
    {
      x: oldPosition.x,
      y: oldPosition.y,
      width: nextOuterSize.width,
      height: nextOuterSize.height,
    },
    {
      x: nextPosition.x,
      y: nextPosition.y,
      width: nextOuterSize.width,
      height: nextOuterSize.height,
    },
  ];
  recentSelfFrames = [...recentSelfFrames, ...candidates].slice(-MAX_RECENT_SELF_FRAMES);
}

async function performPetWindowResize(
  mode: PetWindowResizeMode,
  nextSize: { width: number; height: number },
) {
  const currentWindow = getCurrentWebviewWindow();
  const [oldPosition, oldOuterSize, oldInnerSize] = await Promise.all([
    currentWindow.outerPosition(),
    currentWindow.outerSize(),
    currentWindow.innerSize(),
  ]);
  const probeCenterX = oldPosition.x + oldOuterSize.width / 2;
  const probeCenterY = oldPosition.y + oldOuterSize.height / 2;
  const monitor =
    (await monitorFromPoint(probeCenterX, probeCenterY)) ?? (await currentMonitor());
  const scaleFactor = monitor?.scaleFactor ?? (await currentWindow.scaleFactor());
  const logicalSize = new LogicalSize(nextSize.width, nextSize.height);
  const physicalInnerSize = logicalSize.toPhysical(scaleFactor);
  const physicalOuterSize = {
    height:
      Math.round(physicalInnerSize.height) +
      Math.max(0, oldOuterSize.height - oldInnerSize.height),
    width:
      Math.round(physicalInnerSize.width) +
      Math.max(0, oldOuterSize.width - oldInnerSize.width),
  };

  if (mode === "resetPosition") {
    cachedCenterAnchor = null;
    if (!monitor) {
      clearPetWindowResizeAnchor();
      await currentWindow.setSize(logicalSize);
      return;
    }

    const monitorPosition = monitor.position;
    const monitorSize = monitor.size;
    const margin = Math.round(petWindowResetMarginLogicalPx * scaleFactor);
    const appliedPosition = new PhysicalPosition(
      Math.max(
        monitorPosition.x,
        monitorPosition.x + monitorSize.width - physicalOuterSize.width - margin,
      ),
      Math.max(
        monitorPosition.y,
        monitorPosition.y + monitorSize.height - physicalOuterSize.height - margin,
      ),
    );

    cachedBottomCenterAnchor = {
      centerX: appliedPosition.x + physicalOuterSize.width / 2,
      bottomY: appliedPosition.y + physicalOuterSize.height,
      scaleFactor,
    };
    recordSelfTransitionFrames(oldPosition, oldOuterSize, appliedPosition, physicalOuterSize);
    await currentWindow.setSize(logicalSize);
    await currentWindow.setPosition(appliedPosition);
    return;
  }

  const monitorPosition = monitor?.position ?? new PhysicalPosition(0, 0);
  const selfApplied = isSelfAppliedWindowState(oldPosition, oldOuterSize);

  if (mode === "center") {
    const anchor =
      cachedCenterAnchor &&
      selfApplied &&
      cachedCenterAnchor.scaleFactor === scaleFactor
        ? cachedCenterAnchor
        : {
            centerX: probeCenterX,
            centerY: probeCenterY,
            scaleFactor,
          };
    cachedCenterAnchor = anchor;

    const unclampedX = Math.round(anchor.centerX - physicalOuterSize.width / 2);
    const appliedPosition = new PhysicalPosition(
      Math.max(monitorPosition.x - physicalOuterSize.width, unclampedX),
      Math.round(anchor.centerY - physicalOuterSize.height / 2),
    );

    cachedBottomCenterAnchor = {
      centerX: anchor.centerX,
      bottomY: appliedPosition.y + physicalOuterSize.height,
      scaleFactor,
    };
    recordSelfTransitionFrames(oldPosition, oldOuterSize, appliedPosition, physicalOuterSize);
    await currentWindow.setSize(logicalSize);
    await currentWindow.setPosition(appliedPosition);
    return;
  }

  // mode === "bottomCenter": keep the pet's bottom edge and horizontal center
  // stationary while agent messages above the pet appear, wrap, or clear.
  cachedCenterAnchor = null;
  const anchor =
    cachedBottomCenterAnchor &&
    selfApplied &&
    cachedBottomCenterAnchor.scaleFactor === scaleFactor
      ? cachedBottomCenterAnchor
      : {
          centerX: probeCenterX,
          bottomY: oldPosition.y + oldOuterSize.height,
          scaleFactor,
        };
  cachedBottomCenterAnchor = anchor;

  const unclampedX = Math.round(anchor.centerX - physicalOuterSize.width / 2);
  const appliedPosition = new PhysicalPosition(
    Math.max(monitorPosition.x - physicalOuterSize.width, unclampedX),
    Math.round(anchor.bottomY - physicalOuterSize.height),
  );

  recordSelfTransitionFrames(oldPosition, oldOuterSize, appliedPosition, physicalOuterSize);
  await currentWindow.setSize(logicalSize);
  await currentWindow.setPosition(appliedPosition);
}

function drainPendingPetWindowResize() {
  if (inFlightResize !== null || pendingResize === null) {
    return;
  }
  const next = pendingResize;
  pendingResize = null;

  const runPromise = performPetWindowResize(next.mode, next.nextSize);
  inFlightResize = {
    mode: next.mode,
    width: next.nextSize.width,
    height: next.nextSize.height,
    promise: runPromise,
  };

  void runPromise.then(
    () => {
      inFlightResize = null;
      next.resolve();
      drainPendingPetWindowResize();
    },
    (error) => {
      inFlightResize = null;
      next.reject(error);
      drainPendingPetWindowResize();
    },
  );
}

function enqueuePetWindowResize(
  mode: PetWindowResizeMode,
  nextSize: { width: number; height: number },
): Promise<void> {
  if (inFlightResize === null) {
    const runPromise = performPetWindowResize(mode, nextSize);
    const trackedPromise = runPromise.finally(() => {
      inFlightResize = null;
      drainPendingPetWindowResize();
    });
    inFlightResize = {
      mode,
      width: nextSize.width,
      height: nextSize.height,
      promise: trackedPromise,
    };
    return trackedPromise;
  }

  if (
    pendingResize === null &&
    mode !== "resetPosition" &&
    inFlightResize.mode === mode &&
    inFlightResize.width === nextSize.width &&
    inFlightResize.height === nextSize.height
  ) {
    return inFlightResize.promise;
  }

  if (pendingResize !== null) {
    pendingResize.mode = mode;
    pendingResize.nextSize = nextSize;
    return pendingResize.promise;
  }

  let resolvePending!: () => void;
  let rejectPending!: (error: unknown) => void;
  const promise = new Promise<void>((resolve, reject) => {
    resolvePending = resolve;
    rejectPending = reject;
  });
  pendingResize = {
    mode,
    nextSize,
    promise,
    resolve: resolvePending,
    reject: rejectPending,
  };
  return promise;
}

export function resizeCurrentPetWindowFromBottomCenter(nextSize: {
  width: number;
  height: number;
}) {
  return enqueuePetWindowResize("bottomCenter", nextSize);
}

export function resizeCurrentPetWindowFromCenter(nextSize: {
  width: number;
  height: number;
}) {
  return enqueuePetWindowResize("center", nextSize);
}

export function resizeCurrentPetWindowToResetPosition(nextSize: {
  width: number;
  height: number;
}) {
  return enqueuePetWindowResize("resetPosition", nextSize);
}

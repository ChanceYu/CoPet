import { useCallback, useEffect, useMemo } from "react";

import * as commands from "../lib/appCommands";
import { appStore } from "../lib/appStore";
import type { UpdaterStatus } from "../lib/appTypes";
import { scheduleAfterFirstPaint, useAppSlice } from "./useAppStore";

let updaterLoadPromise: Promise<void> | null = null;

function loadUpdaterStatusOnce(): Promise<void> {
  if (appStore.get().updaterLoaded) {
    return Promise.resolve();
  }
  if (updaterLoadPromise) {
    return updaterLoadPromise;
  }

  updaterLoadPromise = commands
    .loadUpdaterStatus()
    .then(() => undefined)
    .finally(() => {
      updaterLoadPromise = null;
    });

  return updaterLoadPromise;
}

export function useAppUpdater(enabled = true): {
  status: UpdaterStatus;
  hasAvailableUpdate: boolean;
  checkForUpdate: () => Promise<{ errorMessage: string | null }>;
  installUpdate: () => Promise<{ errorMessage: string | null }>;
} {
  const status = useAppSlice((s) => s.updaterStatus);
  const updaterLoaded = useAppSlice((s) => s.updaterLoaded);

  useEffect(() => {
    if (!enabled || updaterLoaded) {
      return;
    }
    void loadUpdaterStatusOnce();
  }, [enabled, updaterLoaded]);

  const checkForUpdate = useCallback(() => commands.checkForUpdate(), []);
  const installUpdate = useCallback(() => commands.installUpdate(), []);
  const hasAvailableUpdate = status.availableUpdate !== null;

  return useMemo(
    () => ({
      status,
      hasAvailableUpdate,
      checkForUpdate,
      installUpdate,
    }),
    [status, hasAvailableUpdate, checkForUpdate, installUpdate],
  );
}

export function useDeferredUpdaterWarmup(enabled = false): void {
  const updaterLoaded = useAppSlice((s) => s.updaterLoaded);

  useEffect(() => {
    if (!enabled || updaterLoaded) {
      return;
    }
    return scheduleAfterFirstPaint(() => {
      void loadUpdaterStatusOnce();
    });
  }, [enabled, updaterLoaded]);
}

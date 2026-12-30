import { COPET_RELEASES_URL } from "./appLinks";
import type {
  AdapterSummary,
  AgentMessage,
  AppState,
  PetStateId,
  PetSummary,
  UpdaterStatus,
} from "./appTypes";

export type DismissedMessageRecord = {
  updatedAtMs: number;
  text: string;
};

export type AppStoreSnapshot = {
  loadStatus: "loading" | "ready" | "error";
  loadError: string | null;

  appState: AppState | null;
  petState: PetStateId;
  agentMessages: AgentMessage[];
  petVisible: boolean;
  petVisibleLoaded: boolean;
  adapters: AdapterSummary[];
  adaptersLoaded: boolean;
  codexPets: PetSummary[];
  updaterStatus: UpdaterStatus;
  updaterLoaded: boolean;

  dismissedMessagesByAgent: Record<string, DismissedMessageRecord>;
  adapterBusyId: string | null;
  petBusyId: string | null;
  isSelecting: boolean;
};

function createInitialUpdaterStatus(): UpdaterStatus {
  const currentVersion =
    typeof __APP_VERSION__ === "string" && __APP_VERSION__.length > 0
      ? __APP_VERSION__
      : "0.0.0";
  return {
    phase: "idle",
    currentVersion,
    availableUpdate: null,
    progress: null,
    errorMessage: null,
    releaseUrl: COPET_RELEASES_URL,
  };
}

const INITIAL_SNAPSHOT: AppStoreSnapshot = {
  loadStatus: "loading",
  loadError: null,
  appState: null,
  petState: "idle",
  agentMessages: [],
  petVisible: true,
  petVisibleLoaded: false,
  adapters: [],
  adaptersLoaded: false,
  codexPets: [],
  updaterStatus: createInitialUpdaterStatus(),
  updaterLoaded: false,
  dismissedMessagesByAgent: {},
  adapterBusyId: null,
  petBusyId: null,
  isSelecting: false,
};

let snapshot: AppStoreSnapshot = INITIAL_SNAPSHOT;
const listeners = new Set<() => void>();

function notify() {
  listeners.forEach((fn) => fn());
}

export const appStore = {
  get(): AppStoreSnapshot {
    return snapshot;
  },
  subscribe(fn: () => void): () => void {
    listeners.add(fn);
    return () => {
      listeners.delete(fn);
    };
  },
  patch(partial: Partial<AppStoreSnapshot>): void {
    snapshot = { ...snapshot, ...partial };
    notify();
  },
  reset(): void {
    snapshot = INITIAL_SNAPSHOT;
    notify();
  },
};

export function isAgentMessageDismissed(
  message: AgentMessage,
  dismissedByAgent: Record<string, DismissedMessageRecord>,
): boolean {
  const dismissed = dismissedByAgent[message.agent];
  if (!dismissed) return false;
  return (
    message.updatedAtMs < dismissed.updatedAtMs ||
    (message.updatedAtMs === dismissed.updatedAtMs &&
      message.text === dismissed.text)
  );
}

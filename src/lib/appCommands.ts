import { invoke } from "@tauri-apps/api/core";

import { appStore } from "./appStore";
import {
  beginPetWindowSizeCommand,
  finishPetWindowSizeCommand,
  isLatestPetWindowSizeCommand,
} from "./appStateGuards";
import type {
  AdapterSummary,
  AgentMessageDisplay,
  AppState,
  LocalePreference,
  PetImportCommitResult,
  PetInteractionPrefs,
  PetImportPreviewBatch,
  PetImportSession,
  PetSummary,
  PetWindowSize,
  RuntimeStatus,
  UpdaterStatus,
} from "./appTypes";

export type CommandResult = { errorMessage: string | null };

function toMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function patchAppState(next: AppState): void {
  appStore.patch({ appState: next });
}

function visibleMessagesForAdapters(
  messages: RuntimeStatus["messages"],
  adapters: AdapterSummary[],
): RuntimeStatus["messages"] {
  const disabledAgentIds = new Set(
    adapters
      .filter((adapter) => !adapter.installed)
      .map((adapter) => adapter.id),
  );
  return messages.filter((message) => !disabledAgentIds.has(message.agent));
}

export async function reloadAppStore(): Promise<CommandResult> {
  appStore.patch({ loadStatus: "loading", loadError: null });
  try {
    const [app, runtime] = await Promise.all([
      invoke<AppState>("get_app_state"),
      invoke<RuntimeStatus>("get_runtime_status"),
    ]);
    appStore.patch({
      loadStatus: "ready",
      loadError: null,
      appState: app,
      petState: runtime.currentState.state,
      agentMessages: runtime.messages,
    });
    return { errorMessage: null };
  } catch (error) {
    const message = toMessage(error);
    appStore.patch({ loadStatus: "error", loadError: message });
    return { errorMessage: message };
  }
}

export async function selectPet(pet: PetSummary): Promise<CommandResult> {
  appStore.patch({ isSelecting: true });
  try {
    const next = await invoke<AppState>("select_pet", { petId: pet.id });
    patchAppState(next);
    return { errorMessage: null };
  } catch (error) {
    return { errorMessage: toMessage(error) };
  } finally {
    appStore.patch({ isSelecting: false });
  }
}

export async function selectSoundPack(soundPackId: string): Promise<CommandResult> {
  try {
    const next = await invoke<AppState>("select_sound_pack", { soundPackId });
    patchAppState(next);
    return { errorMessage: null };
  } catch (error) {
    return { errorMessage: toMessage(error) };
  }
}

export async function setPetWindowSize(
  size: PetWindowSize,
): Promise<CommandResult> {
  const sequence = beginPetWindowSizeCommand(size);
  try {
    const next = await invoke<AppState>("set_pet_window_size", { size });
    if (isLatestPetWindowSizeCommand(sequence)) {
      patchAppState(next);
    }
    return { errorMessage: null };
  } catch (error) {
    if (!isLatestPetWindowSizeCommand(sequence)) {
      return { errorMessage: null };
    }
    return { errorMessage: toMessage(error) };
  } finally {
    finishPetWindowSizeCommand(sequence);
  }
}

export async function openSettingsWindow(): Promise<CommandResult> {
  try {
    await invoke("open_settings_window");
    return { errorMessage: null };
  } catch (error) {
    return { errorMessage: toMessage(error) };
  }
}

export async function setLocalePreference(
  localePreference: LocalePreference,
): Promise<CommandResult> {
  try {
    const next = await invoke<AppState>("set_locale_preference", {
      localePreference,
    });
    patchAppState(next);
    return { errorMessage: null };
  } catch (error) {
    return { errorMessage: toMessage(error) };
  }
}

export async function setAgentMessageDisplay(
  agentMessageDisplay: AgentMessageDisplay,
): Promise<CommandResult> {
  try {
    const next = await invoke<AppState>("set_agent_message_display", {
      agentMessageDisplay,
    });
    patchAppState(next);
    return { errorMessage: null };
  } catch (error) {
    return { errorMessage: toMessage(error) };
  }
}

export async function setAgentMessageVisible(
  visible: boolean,
): Promise<CommandResult> {
  try {
    const next = await invoke<AppState>("set_agent_message_visible", { visible });
    patchAppState(next);
    return { errorMessage: null };
  } catch (error) {
    return { errorMessage: toMessage(error) };
  }
}

export async function setPetInteractions(
  prefs: PetInteractionPrefs,
): Promise<CommandResult> {
  try {
    const next = await invoke<AppState>("set_pet_interactions", { prefs });
    patchAppState(next);
    return { errorMessage: null };
  } catch (error) {
    return { errorMessage: toMessage(error) };
  }
}

export async function setAutoCheckUpdates(
  autoCheckUpdates: boolean,
): Promise<CommandResult> {
  try {
    const next = await invoke<AppState>("set_auto_check_updates", {
      autoCheckUpdates,
    });
    patchAppState(next);
    return { errorMessage: null };
  } catch (error) {
    return { errorMessage: toMessage(error) };
  }
}

export async function loadUpdaterStatus(): Promise<CommandResult> {
  try {
    const status = await invoke<UpdaterStatus>("get_updater_status");
    appStore.patch({ updaterStatus: status, updaterLoaded: true });
    return { errorMessage: null };
  } catch (error) {
    return { errorMessage: toMessage(error) };
  }
}

export async function checkForUpdate(): Promise<CommandResult> {
  const previous = appStore.get().updaterStatus;
  appStore.patch({
    updaterLoaded: true,
    updaterStatus: {
      ...previous,
      phase: "checking",
      progress: null,
      errorMessage: null,
    },
  });
  try {
    const status = await invoke<UpdaterStatus>("check_for_update");
    appStore.patch({ updaterStatus: status, updaterLoaded: true });
    return { errorMessage: null };
  } catch (error) {
    const message = toMessage(error);
    const current = appStore.get().updaterStatus;
    if (current.phase !== "error" || !current.errorMessage) {
      appStore.patch({
        updaterLoaded: true,
        updaterStatus: {
          ...current,
          phase: "error",
          progress: null,
          errorMessage: message,
        },
      });
    }
    return { errorMessage: message };
  }
}

export async function installUpdate(): Promise<CommandResult> {
  const previous = appStore.get().updaterStatus;
  appStore.patch({
    updaterLoaded: true,
    updaterStatus: {
      ...previous,
      phase: "downloading",
      progress: previous.progress ?? { downloadedBytes: 0, totalBytes: null },
      errorMessage: null,
    },
  });
  try {
    const status = await invoke<UpdaterStatus>("install_update");
    appStore.patch({ updaterStatus: status, updaterLoaded: true });
    return { errorMessage: null };
  } catch (error) {
    const message = toMessage(error);
    const current = appStore.get().updaterStatus;
    if (current.phase !== "error" || !current.errorMessage) {
      appStore.patch({
        updaterLoaded: true,
        updaterStatus: {
          ...current,
          phase: "error",
          progress: null,
          errorMessage: message,
        },
      });
    }
    return { errorMessage: message };
  }
}

export async function setPetVisible(visible: boolean): Promise<CommandResult> {
  const snapshot = appStore.get();
  if (snapshot.petVisibleLoaded && visible === snapshot.petVisible) {
    return { errorMessage: null };
  }
  try {
    const next = await invoke<boolean>("toggle_pet_window_visibility");
    appStore.patch({ petVisible: next, petVisibleLoaded: true });
    return { errorMessage: null };
  } catch (error) {
    return { errorMessage: toMessage(error) };
  }
}

export async function runAdapterAction(
  adapter: AdapterSummary,
  action:
    | "install_agent_adapter"
    | "repair_agent_adapter"
    | "uninstall_agent_adapter",
): Promise<CommandResult> {
  appStore.patch({ adapterBusyId: adapter.id });
  try {
    await invoke(action, { adapterId: adapter.id });
    const [agentAdapters, runtime] = await Promise.all([
      invoke<AdapterSummary[]>("list_agent_adapters"),
      invoke<RuntimeStatus>("get_runtime_status"),
    ]);
    appStore.patch({
      adapters: agentAdapters,
      adaptersLoaded: true,
      agentMessages: visibleMessagesForAdapters(runtime.messages, agentAdapters),
    });
    return { errorMessage: null };
  } catch (error) {
    try {
      const [agentAdapters, runtime] = await Promise.all([
        invoke<AdapterSummary[]>("list_agent_adapters"),
        invoke<RuntimeStatus>("get_runtime_status"),
      ]);
      appStore.patch({
        adapters: agentAdapters,
        adaptersLoaded: true,
        agentMessages: visibleMessagesForAdapters(runtime.messages, agentAdapters),
      });
    } catch {
      // best-effort refresh on failure path
    }
    return { errorMessage: toMessage(error) };
  } finally {
    appStore.patch({ adapterBusyId: null });
  }
}

async function refreshPetListsInternal(): Promise<CommandResult> {
  try {
    const next = await invoke<AppState>("get_app_state");
    appStore.patch({ appState: next });
    return { errorMessage: null };
  } catch (error) {
    return { errorMessage: toMessage(error) };
  }
}

export const refreshPetLists = refreshPetListsInternal;

export async function createPetImportSession(): Promise<
  CommandResult & { session: PetImportSession | null }
> {
  try {
    const session = await invoke<PetImportSession>("create_pet_import_session");
    return { errorMessage: null, session };
  } catch (error) {
    return { errorMessage: toMessage(error), session: null };
  }
}

async function previewPetImports(
  command:
    | "preview_codex_pet_imports"
    | "preview_pet_import_folders",
  args: Record<string, unknown>,
): Promise<CommandResult & { batch: PetImportPreviewBatch | null }> {
  appStore.patch({ petBusyId: "import-preview" });
  try {
    const batch = await invoke<PetImportPreviewBatch>(command, args);
    return { errorMessage: null, batch };
  } catch (error) {
    return { errorMessage: toMessage(error), batch: null };
  } finally {
    appStore.patch({ petBusyId: null });
  }
}

export async function previewCodexPetImports(
  sessionId: string,
): Promise<CommandResult & { batch: PetImportPreviewBatch | null }> {
  return previewPetImports("preview_codex_pet_imports", { sessionId });
}

export async function previewPetImportFolders(
  sessionId: string,
  folderPaths: string[],
): Promise<CommandResult & { batch: PetImportPreviewBatch | null }> {
  return previewPetImports("preview_pet_import_folders", {
    sessionId,
    folderPaths,
  });
}

export async function commitPetImportPreviews(
  sessionId: string,
  previewIds: string[],
): Promise<CommandResult & { result: PetImportCommitResult | null }> {
  appStore.patch({ petBusyId: "import-commit" });
  try {
    const result = await invoke<PetImportCommitResult>(
      "commit_pet_import_previews",
      { sessionId, previewIds },
    );
    appStore.patch({ appState: result.state });
    await refreshPetListsInternal();
    return { errorMessage: null, result };
  } catch (error) {
    return { errorMessage: toMessage(error), result: null };
  } finally {
    appStore.patch({ petBusyId: null });
  }
}

export async function discardPetImportPreviews(
  sessionId: string,
): Promise<CommandResult> {
  try {
    await invoke("discard_pet_import_previews", { sessionId });
    return { errorMessage: null };
  } catch (error) {
    return { errorMessage: toMessage(error) };
  }
}

export async function getDownloadsDir(): Promise<string | null> {
  try {
    return await invoke<string | null>("get_downloads_dir");
  } catch {
    return null;
  }
}

export async function resetPetWindowPosition(): Promise<CommandResult> {
  try {
    await invoke("reset_pet_window_position");
    return { errorMessage: null };
  } catch (error) {
    return { errorMessage: toMessage(error) };
  }
}

export async function runPetStartupWindowAnimation(
  durationMs: number,
): Promise<CommandResult & { completed: boolean }> {
  try {
    const completed = await invoke<boolean>("run_pet_startup_window_animation", {
      durationMs,
    });
    return { completed, errorMessage: null };
  } catch (error) {
    return { completed: false, errorMessage: toMessage(error) };
  }
}

export async function removePet(pet: PetSummary): Promise<CommandResult> {
  appStore.patch({ petBusyId: pet.id });
  try {
    await invoke<AppState>("remove_pet", { petId: pet.id });
    return await refreshPetListsInternal();
  } catch (error) {
    return { errorMessage: toMessage(error) };
  } finally {
    appStore.patch({ petBusyId: null });
  }
}

export function dismissAgentMessage(agentId: string): void {
  const { agentMessages, dismissedMessagesByAgent } = appStore.get();
  const message = agentMessages.find((m) => m.agent === agentId);
  if (!message) return;
  appStore.patch({
    dismissedMessagesByAgent: {
      ...dismissedMessagesByAgent,
      [agentId]: {
        updatedAtMs: message.updatedAtMs,
        text: message.text,
      },
    },
  });
}

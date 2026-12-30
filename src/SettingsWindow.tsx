import { listen } from "@tauri-apps/api/event";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { Info, PawPrint, Plug, Settings2 } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import type { PointerEvent as ReactPointerEvent } from "react";
import { toast } from "sonner";

import copetLogoUrl from "./assets/logo-ui.webp";
import { ErrorView, LoadingView } from "./components/AppShell";
import { SettingsAboutSection } from "./components/SettingsAboutSection";
import { SettingsAgentsSection } from "./components/SettingsAgentsSection";
import { SettingsNav } from "./components/SettingsNav";
import { SettingsTipBox } from "./components/SettingsTipBox";
import { SettingsPetsSection } from "./components/SettingsPetsSection";
import { SettingsPreferencesSection } from "./components/SettingsPreferencesSection";
import { SettingsSectionHost } from "./components/SettingsSectionHost";
import type {
  SettingsNavItem,
  SettingsSectionId,
} from "./lib/settingsTypes";
import { Toaster } from "./components/ui/sonner";
import {
  useAdapters,
  useAppState,
  useCodexPets,
  useDeferredAdaptersWarmup,
  useIsSelecting,
  useLoadState,
  usePetVisible,
} from "./hooks/useAppStore";
import {
  useAppUpdater,
  useDeferredUpdaterWarmup,
} from "./hooks/useAppUpdater";
import * as commands from "./lib/appCommands";
import { createTranslator } from "./lib/i18n";
import type {
  AdapterSummary,
  PetSummary,
} from "./lib/appTypes";
import { defaultPetInteractionPrefs } from "./lib/appTypes";
import { defaultPetWindowSize } from "./lib/petWindowUi";

const emptyPetSummaries: PetSummary[] = [];

const isWindows = /windows/i.test(navigator.userAgent);

const SETTINGS_PANEL_ID = "settings-section-panel";
const SETTINGS_HIDDEN_EVENT = "copet-settings-window-hidden";

const NAV_ITEMS: SettingsNavItem[] = [
  { id: "pets", icon: PawPrint, labelKey: "navPets" },
  { id: "agents", icon: Plug, labelKey: "navAgents" },
  { id: "preferences", icon: Settings2, labelKey: "navPreferences" },
  { id: "about", icon: Info, labelKey: "navAbout" },
];

declare global {
  interface Window {
    __COPET_INITIAL_SETTINGS_SECTION__?: unknown;
  }
}

function isSettingsSectionId(value: unknown): value is SettingsSectionId {
  return typeof value === "string" && NAV_ITEMS.some((item) => item.id === value);
}

function initialSettingsSection(): SettingsSectionId {
  const section = window.__COPET_INITIAL_SETTINGS_SECTION__;
  return isSettingsSectionId(section) ? section : "pets";
}

const reportErr = (errorMessage: string | null) => {
  if (errorMessage) toast.error(errorMessage);
};

const runAdapterAction = (
  adapter: AdapterSummary,
  action:
    | "install_agent_adapter"
    | "repair_agent_adapter"
    | "uninstall_agent_adapter",
) => commands.runAdapterAction(adapter, action);

const resetPetWindowPosition = async () => {
  const r = await commands.resetPetWindowPosition();
  return r.errorMessage ? { errorMessage: r.errorMessage } : {};
};

const selectPet = async (pet: PetSummary) => {
  const r = await commands.selectPet(pet);
  reportErr(r.errorMessage);
};
const setPetWindowSize = async (size: number) => {
  const r = await commands.setPetWindowSize(size);
  reportErr(r.errorMessage);
};
const setLocalePreference = async (
  pref: Parameters<typeof commands.setLocalePreference>[0],
) => {
  const r = await commands.setLocalePreference(pref);
  reportErr(r.errorMessage);
};
const setAgentMessageDisplay = async (
  display: Parameters<typeof commands.setAgentMessageDisplay>[0],
) => {
  const r = await commands.setAgentMessageDisplay(display);
  reportErr(r.errorMessage);
};
const setAgentMessageVisible = async (visible: boolean) => {
  const r = await commands.setAgentMessageVisible(visible);
  reportErr(r.errorMessage);
};
const setPetInteractions = async (
  prefs: Parameters<typeof commands.setPetInteractions>[0],
) => {
  const r = await commands.setPetInteractions(prefs);
  reportErr(r.errorMessage);
};
const setAutoCheckUpdates = async (enabled: boolean) => {
  const r = await commands.setAutoCheckUpdates(enabled);
  reportErr(r.errorMessage);
};
const selectSoundPack = async (soundPackId: string) => {
  const r = await commands.selectSoundPack(soundPackId);
  reportErr(r.errorMessage);
};
const setPetVisible = async (visible: boolean) => {
  const r = await commands.setPetVisible(visible);
  reportErr(r.errorMessage);
};
const refreshPetLists = async () => {
  const r = await commands.refreshPetLists();
  reportErr(r.errorMessage);
  return { errorMessage: r.errorMessage };
};
const removePet = async (pet: PetSummary) => {
  const r = await commands.removePet(pet);
  reportErr(r.errorMessage);
};

const startSettingsDrag = (event: ReactPointerEvent<HTMLElement>) => {
  if (event.button !== 0) {
    return;
  }
  const target = event.target;
  if (
    target instanceof Element &&
    target.closest(
      "button, input, select, textarea, a, [role='button'], [data-settings-no-drag]",
    )
  ) {
    return;
  }
  void getCurrentWebviewWindow().startDragging();
};

export function SettingsWindow() {
  const loadState = useLoadState();
  const appState = useAppState();
  const [activeSection, setActiveSection] =
    useState<SettingsSectionId>(initialSettingsSection);
  const [windowSessionKey, setWindowSessionKey] = useState(0);
  const isReady = loadState.status === "ready" && appState !== null;
  const { busyId: petBusyId } = useCodexPets();
  const isSelecting = useIsSelecting();
  const reportedLoadErrorRef = useRef<string | null>(null);

  const reportLoadError = (errorMessage: string) => {
    reportedLoadErrorRef.current = errorMessage;
    toast.error(errorMessage, { id: "settings-load-error" });
  };

  // Start loading adapters immediately when Agents is the active section —
  // do not block behind get_app_state (pet/sound-pack discovery).
  const {
    adapters,
    adaptersLoaded,
    busyId: adapterBusyId,
  } = useAdapters(activeSection === "agents");
  const petVisible = usePetVisible(
    isReady && activeSection === "preferences",
  );

  useEffect(() => {
    let dispose: (() => void) | undefined;
    let disposed = false;
    void listen<SettingsSectionId>("copet-navigate-to-section", (event) => {
      if (isSettingsSectionId(event.payload)) {
        setActiveSection(event.payload);
      }
    }).then((cleanup) => {
      if (disposed) {
        cleanup();
      } else {
        dispose = cleanup;
      }
    });
    return () => {
      disposed = true;
      dispose?.();
    };
  }, []);

  useEffect(() => {
    let dispose: (() => void) | undefined;
    let disposed = false;
    void listen(SETTINGS_HIDDEN_EVENT, () => {
      setActiveSection("pets");
      setWindowSessionKey((prev) => prev + 1);
    }).then((cleanup) => {
      if (disposed) {
        cleanup();
      } else {
        dispose = cleanup;
      }
    });
    return () => {
      disposed = true;
      dispose?.();
    };
  }, []);

  useEffect(() => {
    // Suppress the webview's built-in right-click menu (Reload, Back, etc.)
    // in production. Kept on in dev so we still get Inspect / Reload while
    // iterating.
    if (!import.meta.env.PROD) return;
    const suppress = (event: MouseEvent) => event.preventDefault();
    window.addEventListener("contextmenu", suppress);
    return () => window.removeEventListener("contextmenu", suppress);
  }, []);

  useDeferredAdaptersWarmup(isReady);
  useDeferredUpdaterWarmup(isReady);
  const { hasAvailableUpdate } = useAppUpdater(false);

  const navItems = useMemo(
    () =>
      NAV_ITEMS.map((item) =>
        item.id === "about" ? { ...item, hasBadge: hasAvailableUpdate } : item,
      ),
    [hasAvailableUpdate],
  );

  const t = useMemo(
    () => createTranslator(appState?.locale ?? navigator.language),
    [appState?.locale],
  );

  useEffect(() => {
    if (loadState.status !== "error") {
      reportedLoadErrorRef.current = null;
      return;
    }
    if (
      loadState.error &&
      reportedLoadErrorRef.current !== loadState.error
    ) {
      reportLoadError(loadState.error);
    }
  }, [loadState.error, loadState.status]);

  const retryLoad = async () => {
    const result = await commands.reloadAppStore();
    if (result.errorMessage) {
      reportLoadError(result.errorMessage);
    }
  };

  const renderActiveSection = () => {
    if (loadState.status === "error") {
      return (
        <ErrorView
          embedded
          onRetry={() => void retryLoad()}
          retryLabel={t("retry")}
        />
      );
    }

    if (activeSection === "agents") {
      return (
        <SettingsAgentsSection
          adapterBusyId={adapterBusyId}
          adapters={adapters}
          adaptersLoaded={adaptersLoaded}
          runAdapterAction={runAdapterAction}
          t={t}
        />
      );
    }

    if (activeSection === "about") {
      return <SettingsAboutSection t={t} />;
    }

    if (!appState) {
      return <LoadingView embedded />;
    }

    const installedPets = appState.pets ?? emptyPetSummaries;
    const currentPetId = appState.currentPetId ?? "";
    const petWindowSize = appState.petWindowSize ?? defaultPetWindowSize;

    switch (activeSection) {
      case "pets":
        return (
          <SettingsPetsSection
            currentPetId={currentPetId}
            installedPets={installedPets}
            isSelecting={isSelecting}
            key={windowSessionKey}
            petBusyId={petBusyId}
            refreshPetLists={refreshPetLists}
            removePet={removePet}
            selectPet={selectPet}
            t={t}
          />
        );
      case "preferences":
        return (
          <SettingsPreferencesSection
            agentMessageDisplay={appState.agentMessageDisplay}
            soundPacks={appState.soundPacks ?? []}
            currentSoundPackId={appState.currentSoundPackId ?? ""}
            locale={appState.locale === "zh-CN" ? "zh-CN" : "en-US"}
            agentMessageVisible={appState.agentMessageVisible}
            autoCheckUpdates={appState.autoCheckUpdates ?? true}
            petInteractions={
              appState.petInteractions ?? defaultPetInteractionPrefs
            }
            petVisible={petVisible}
            petWindowSize={petWindowSize}
            resetPetWindowPosition={resetPetWindowPosition}
            setAgentMessageDisplay={setAgentMessageDisplay}
            setAgentMessageVisible={setAgentMessageVisible}
            setAutoCheckUpdates={setAutoCheckUpdates}
            setLocalePreference={setLocalePreference}
            setPetInteractions={setPetInteractions}
            setPetVisible={setPetVisible}
            setPetWindowSize={setPetWindowSize}
            selectSoundPack={selectSoundPack}
            t={t}
          />
        );
    }
  };

  return (
    <main
      aria-busy={loadState.status === "loading"}
      className="settings-window"
    >
      <div className="settings-shell">
        <aside
          className="settings-sidebar"
          {...(isWindows
            ? { "data-tauri-drag-region": true, onPointerDown: startSettingsDrag }
            : {})}
        >
          <div className="settings-sidebar-brand">
            <img
              alt=""
              aria-hidden="true"
              className="settings-logo-image"
              decoding="async"
              draggable={false}
              src={copetLogoUrl}
            />
            <span className="settings-brand-name">CoPet</span>
          </div>
          <SettingsNav
            active={activeSection}
            items={navItems}
            onChange={setActiveSection}
            panelId={SETTINGS_PANEL_ID}
            t={t}
          />
          <SettingsTipBox t={t} />
        </aside>

        {!isWindows && (
          <header
            aria-hidden="true"
            className="settings-titlebar"
            data-tauri-drag-region
            onPointerDown={startSettingsDrag}
          >
            <span
              aria-hidden="true"
              className="settings-titlebar-traffic-lights"
              data-settings-no-drag
            />
          </header>
        )}

        <SettingsSectionHost
          activeSection={activeSection}
          id={SETTINGS_PANEL_ID}
        >
          {renderActiveSection()}
        </SettingsSectionHost>
      </div>
      <Toaster />
    </main>
  );
}

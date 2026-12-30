import type { KeyboardEvent, MouseEvent } from "react";
import { toast } from "sonner";

import type { AdapterSummary } from "../lib/appTypes";
import { agentIconUrl } from "../lib/agentIcons";
import { agentMeta } from "../lib/agentMeta";
import { Switch } from "./ui/switch";

import type { Translator } from "../lib/settingsTypes";

type AdapterAction =
  | "install_agent_adapter"
  | "repair_agent_adapter"
  | "uninstall_agent_adapter";

const ADAPTER_SKELETON_COUNT = 8;

interface SettingsAgentsSectionProps {
  adapters: AdapterSummary[];
  adaptersLoaded?: boolean;
  adapterBusyId: string | null;
  runAdapterAction: (
    adapter: AdapterSummary,
    action: AdapterAction,
  ) => Promise<{ errorMessage: string | null }>;
  t: Translator;
}

export function SettingsAgentsSection({
  adapters,
  adaptersLoaded = true,
  adapterBusyId,
  runAdapterAction,
  t,
}: SettingsAgentsSectionProps) {
  const handleAdapterChange = async (
    adapter: AdapterSummary,
    checked: boolean,
  ) => {
    const action: AdapterAction = checked
      ? "install_agent_adapter"
      : "uninstall_agent_adapter";
    const result = await runAdapterAction(adapter, action);
    if (result.errorMessage) {
      toast.error(result.errorMessage);
    }
  };

  const handleAdapterRepair = async (
    event: MouseEvent<HTMLButtonElement>,
    adapter: AdapterSummary,
  ) => {
    event.stopPropagation();
    if (adapterBusyId === adapter.id) return;
    const result = await runAdapterAction(adapter, "repair_agent_adapter");
    if (result.errorMessage) {
      toast.error(result.errorMessage);
    }
  };

  const toggleAdapter = (adapter: AdapterSummary) => {
    if (adapterBusyId === adapter.id) return;
    void handleAdapterChange(adapter, !adapter.installed);
  };

  const handleCardKeyDown = (
    event: KeyboardEvent<HTMLLIElement>,
    adapter: AdapterSummary,
  ) => {
    if (event.key !== " " && event.key !== "Enter") return;
    if (event.target !== event.currentTarget) return;
    event.preventDefault();
    toggleAdapter(adapter);
  };

  return (
    <div className="settings-agents">
      <h2 id="settings-section-panel-heading">{t("agentIntegrations")}</h2>
      <p className="settings-section-description">
        {t("agentIntegrationsLead")}
      </p>

      <ul
        aria-busy={!adaptersLoaded && adapters.length === 0}
        className="adapter-card-list"
      >
        {!adaptersLoaded && adapters.length === 0
          ? Array.from({ length: ADAPTER_SKELETON_COUNT }, (_, index) => (
              <li
                aria-hidden="true"
                className="adapter-card adapter-card-skeleton"
                data-testid="adapter-card-skeleton"
                key={`skeleton-${index}`}
              >
                <div className="adapter-card-media adapter-skeleton-block" />
                <div className="adapter-card-body">
                  <span className="adapter-skeleton-line adapter-skeleton-title" />
                  <span className="adapter-skeleton-line adapter-skeleton-desc" />
                </div>
                <div className="adapter-card-control">
                  <span className="adapter-skeleton-pill" />
                </div>
              </li>
            ))
          : null}
        {adapters.map((adapter) => {
          const iconUrl = agentIconUrl(adapter.id);
          const meta = agentMeta(adapter.id);
          const busy = adapterBusyId === adapter.id;
          const installed = adapter.installed;
          const description = meta ? t(meta.descriptionKey) : adapter.message;
          const showUnhealthy = installed && !adapter.healthy;
          return (
            <li
              className="adapter-card"
              data-busy={busy || undefined}
              data-installed={installed || undefined}
              key={adapter.id}
              onClick={() => toggleAdapter(adapter)}
              onKeyDown={(event) => handleCardKeyDown(event, adapter)}
              tabIndex={-1}
            >
              <div className="adapter-card-media" aria-hidden="true">
                {iconUrl ? (
                  <img
                    alt=""
                    className="adapter-card-logo"
                    draggable={false}
                    src={iconUrl}
                  />
                ) : (
                  <span className="adapter-card-logo-fallback">
                    {adapter.displayName.charAt(0)}
                  </span>
                )}
              </div>

              <div className="adapter-card-body">
                <div className="adapter-card-heading">
                  <span className="adapter-card-name">
                    {adapter.displayName}
                  </span>
                </div>

                {description ? (
                  <p className="adapter-card-description">{description}</p>
                ) : null}

                {(showUnhealthy || (installed && adapter.configPath)) && (
                  <div className="adapter-card-meta">
                    {showUnhealthy ? (
                      <button
                        className="adapter-status-pill"
                        data-tone="warn"
                        disabled={busy}
                        onClick={(event) =>
                          void handleAdapterRepair(event, adapter)
                        }
                        title={adapter.message}
                        type="button"
                      >
                        {t("agentStatusUnhealthy")}
                      </button>
                    ) : null}
                    {installed && adapter.configPath ? (
                      <span
                        className="adapter-config-path"
                        title={adapter.configPath}
                      >
                        <span className="adapter-config-path-label">
                          {t("agentConfigPathLabel")}
                        </span>
                        <code>{formatAdapterConfigPath(adapter.configPath)}</code>
                      </span>
                    ) : null}
                  </div>
                )}
              </div>

              <div className="adapter-card-control">
                <Switch
                  aria-label={adapter.displayName}
                  checked={installed}
                  disabled={busy}
                  onCheckedChange={(checked) =>
                    void handleAdapterChange(adapter, checked)
                  }
                />
              </div>
            </li>
          );
        })}
      </ul>
    </div>
  );
}

function formatAdapterConfigPath(configPath: string): string {
  const unixMatch = /^\/(?:Users|home)\/[^/.][^/]*(?:\/(.*))?$/.exec(configPath);
  if (unixMatch) {
    return unixMatch[1] ? `~/${unixMatch[1]}` : "~";
  }
  const windowsMatch = /^[A-Za-z]:\\Users\\[^\\.][^\\]*(?:\\(.*))?$/.exec(
    configPath,
  );
  if (windowsMatch) {
    return windowsMatch[1] ? `~\\${windowsMatch[1]}` : "~";
  }
  return configPath;
}

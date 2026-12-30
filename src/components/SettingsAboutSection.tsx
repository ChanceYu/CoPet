import {
  AlertCircle,
  CheckCircle2,
  Download,
  ExternalLink,
  RefreshCw,
} from "lucide-react";

import copetLogoUrl from "../assets/logo-ui.webp";
import { useAppUpdater } from "../hooks/useAppUpdater";
import { useOpenExternalUrl } from "../hooks/useOpenExternalUrl";
import { COPET_RELEASES_URL, COPET_REPO_URL } from "../lib/appLinks";
import type { Translator } from "../lib/settingsTypes";
import { Button } from "./ui/button";

interface SettingsAboutSectionProps {
  t: Translator;
}

function formatDownloadPercent(
  downloadedBytes: number,
  totalBytes?: number | null,
): number | null {
  if (!totalBytes || totalBytes <= 0) {
    return null;
  }
  return Math.max(
    0,
    Math.min(100, Math.round((downloadedBytes / totalBytes) * 100)),
  );
}

export function SettingsAboutSection({ t }: SettingsAboutSectionProps) {
  const openExternal = useOpenExternalUrl();
  const { status, checkForUpdate, installUpdate } = useAppUpdater(true);

  const available = status.availableUpdate;
  const releaseUrl = status.releaseUrl || COPET_RELEASES_URL;
  const percent = status.progress
    ? formatDownloadPercent(
        status.progress.downloadedBytes,
        status.progress.totalBytes,
      )
    : null;

  const openReleasePage = () => {
    void openExternal(releaseUrl);
  };

  const renderUpdatePanel = () => {
    switch (status.phase) {
      case "idle":
        return (
          <div className="settings-about-update">
            <Button
              onClick={() => void checkForUpdate()}
              size="sm"
              type="button"
              variant="outline"
            >
              <RefreshCw aria-hidden="true" />
              {t("checkForUpdates")}
            </Button>
          </div>
        );

      case "checking":
        return (
          <div className="settings-about-update">
            <Button disabled size="sm" type="button" variant="outline">
              <RefreshCw
                aria-hidden="true"
                className="settings-about-spin"
              />
              {t("checkingForUpdates")}
            </Button>
          </div>
        );

      case "upToDate":
        return (
          <div className="settings-about-update">
            <p className="settings-about-update-ok" role="status">
              <CheckCircle2 aria-hidden="true" />
              <span>{t("updateUpToDate")}</span>
            </p>
            <Button
              onClick={() => void checkForUpdate()}
              size="sm"
              type="button"
              variant="outline"
            >
              <RefreshCw aria-hidden="true" />
              {t("checkForUpdates")}
            </Button>
          </div>
        );

      case "available":
        return (
          <div className="settings-about-update settings-about-update-card">
            <p className="settings-about-update-title" role="status">
              {t("updateAvailableTitle").replace(
                "{version}",
                available?.version ?? "",
              )}
            </p>
            {available?.notes ? (
              <div
                aria-label={t("updateReleaseNotesLabel")}
                className="settings-about-update-notes"
              >
                {available.notes}
              </div>
            ) : null}
            <div className="settings-about-update-actions">
              <Button
                onClick={() => void installUpdate()}
                size="sm"
                type="button"
                variant="default"
              >
                <Download aria-hidden="true" />
                {t("updateAndRestart")}
              </Button>
              <a
                className="settings-about-link settings-about-release-link"
                href={releaseUrl}
                onClick={(event) => {
                  event.preventDefault();
                  openReleasePage();
                }}
                rel="noreferrer"
              >
                {t("updateDownloadOnGitHub")}
                <ExternalLink aria-hidden="true" />
              </a>
            </div>
          </div>
        );

      case "downloading":
      case "installing":
      case "readyToRestart": {
        const statusText =
          status.phase === "readyToRestart"
            ? t("updateReadyToRestart")
            : status.phase === "installing"
              ? t("updateInstalling")
              : percent !== null
                ? t("updateDownloadingPercent").replace(
                    "{percent}",
                    String(percent),
                  )
                : t("updateDownloading");
        const barWidth =
          status.phase === "installing" || status.phase === "readyToRestart"
            ? 100
            : percent ?? 35;
        const indeterminate =
          status.phase === "downloading" && percent === null;

        return (
          <div className="settings-about-update settings-about-update-card">
            {available ? (
              <p className="settings-about-update-title">
                {t("updateAvailableTitle").replace(
                  "{version}",
                  available.version,
                )}
              </p>
            ) : null}
            <div
              aria-label={statusText}
              aria-valuemax={100}
              aria-valuemin={0}
              aria-valuenow={indeterminate ? undefined : barWidth}
              className="settings-about-progress"
              data-indeterminate={indeterminate ? "true" : "false"}
              role="progressbar"
            >
              <div
                className="settings-about-progress-fill"
                style={{ width: `${barWidth}%` }}
              />
            </div>
            <p className="settings-about-update-progress-text" role="status">
              {statusText}
            </p>
          </div>
        );
      }

      case "error":
        return (
          <div className="settings-about-update settings-about-update-card">
            {available ? (
              <p className="settings-about-update-title">
                {t("updateAvailableTitle").replace(
                  "{version}",
                  available.version,
                )}
              </p>
            ) : null}
            {status.errorMessage ? (
              <p className="settings-about-update-error" role="alert">
                <AlertCircle aria-hidden="true" />
                <span>{status.errorMessage}</span>
              </p>
            ) : null}
            <div className="settings-about-update-actions">
              <Button
                onClick={() =>
                  void (available ? installUpdate() : checkForUpdate())
                }
                size="sm"
                type="button"
                variant="outline"
              >
                <RefreshCw aria-hidden="true" />
                {t("retry")}
              </Button>
              <a
                className="settings-about-link settings-about-release-link"
                href={releaseUrl}
                onClick={(event) => {
                  event.preventDefault();
                  openReleasePage();
                }}
                rel="noreferrer"
              >
                {t("updateDownloadOnGitHub")}
                <ExternalLink aria-hidden="true" />
              </a>
            </div>
          </div>
        );
    }
  };

  return (
    <div className="settings-about">
      <div className="settings-about-hero">
        <div className="settings-about-logo-frame">
          <img
            alt=""
            aria-hidden="true"
            className="settings-about-logo"
            decoding="async"
            draggable={false}
            src={copetLogoUrl}
          />
        </div>
        <h2 id="settings-section-panel-heading">{t("aboutTitle")}</h2>
        <span className="settings-about-version">
          {t("aboutVersion")} v{__APP_VERSION__}
        </span>
      </div>

      {renderUpdatePanel()}

      <div className="settings-about-meta">
        <p className="settings-about-line">{t("aboutBuiltWith")}</p>
        <p className="settings-about-line">
          <a
            className="settings-about-link"
            href={COPET_REPO_URL}
            onClick={(event) => {
              event.preventDefault();
              void openExternal(COPET_REPO_URL);
            }}
            rel="noreferrer"
          >
            {t("aboutRepoLink")}
          </a>
        </p>
        <p className="settings-about-line settings-about-license">
          {t("aboutLicenseNotice")}
        </p>
      </div>
    </div>
  );
}

import { expect, test } from "@playwright/test";

import type { UpdaterStatus } from "../lib/appTypes";
import { createAppHarness } from "./app-harness";

const availableUpdateStatus: UpdaterStatus = {
  phase: "available",
  currentVersion: "0.1.15",
  availableUpdate: {
    version: "0.2.0",
    currentVersion: "0.1.15",
    notes: "- Added in-app updater\n- Improved tray menu",
    pubDate: "2026-12-30T14:00:00Z",
  },
  progress: null,
  errorMessage: null,
  releaseUrl: "https://github.com/ChanceYu/CoPet/releases/tag/v0.2.0",
};

test("General exposes automatic update checks switch and persists preference", async ({
  browser,
}) => {
  const harness = await createAppHarness(browser);
  const page = await harness.openPage("settings", {
    initialSettingsSection: "preferences",
  });

  const toggle = page.getByRole("switch", { name: "Automatic update checks" });
  await expect(toggle).toBeVisible();
  await expect(toggle).toHaveAttribute("aria-checked", "true");

  await toggle.click();

  await expect(toggle).toHaveAttribute("aria-checked", "false");
  expect(harness.calls).toContainEqual({
    command: "set_auto_check_updates",
    args: { autoCheckUpdates: false },
  });
});

test("manual update check transitions through checking to up-to-date status", async ({
  browser,
}) => {
  const upToDateStatus: UpdaterStatus = {
    phase: "upToDate",
    currentVersion: "0.1.15",
    availableUpdate: null,
    progress: null,
    errorMessage: null,
    releaseUrl: "https://github.com/ChanceYu/CoPet/releases/latest",
  };
  const harness = await createAppHarness(browser, {
    commandDelayMs: {
      check_for_update: 250,
    },
    commandResults: {
      check_for_update: upToDateStatus,
    },
  });
  const page = await harness.openPage("settings", {
    initialSettingsSection: "about",
  });

  await page.getByRole("button", { name: "Check for updates" }).click();

  await expect(
    page.getByRole("button", { name: "Checking for updates…" }),
  ).toBeDisabled();
  await expect(page.getByRole("status")).toContainText(
    "You're on the latest version.",
  );
  expect(harness.invocations("check_for_update")).toHaveLength(1);
});

test("background update discovery marks About nav tab and streams download and install progress", async ({
  browser,
}) => {
  const readyStatus: UpdaterStatus = {
    ...availableUpdateStatus,
    phase: "readyToRestart",
    progress: {
      downloadedBytes: 20_000_000,
      totalBytes: 20_000_000,
    },
  };
  const harness = await createAppHarness(browser, {
    commandDelayMs: {
      install_update: 400,
    },
    commandResults: {
      install_update: readyStatus,
    },
  });
  const page = await harness.openPage("settings");

  await expect(page.getByTestId("nav-badge-about")).toHaveCount(0);

  await harness.emitUpdaterStatus(page, availableUpdateStatus);

  await expect(page.getByTestId("nav-badge-about")).toHaveCount(1);
  await page.getByRole("tab", { name: "About" }).click();

  await expect(page.getByRole("status")).toContainText(
    "CoPet v0.2.0 is available",
  );
  await expect(page.getByLabel("Release notes")).toContainText(
    "Added in-app updater",
  );

  await page.getByRole("button", { name: "Update and restart" }).click();

  await harness.emitUpdaterStatus(page, {
    ...availableUpdateStatus,
    phase: "downloading",
    progress: {
      downloadedBytes: 9_000_000,
      totalBytes: 20_000_000,
    },
  });

  await expect(page.getByRole("progressbar")).toHaveAttribute(
    "aria-valuenow",
    "45",
  );
  await expect(page.getByRole("status")).toContainText(
    "Downloading update… 45%",
  );

  await expect(page.getByRole("status")).toContainText(
    "Update installed. Restarting CoPet…",
  );
  expect(harness.invocations("install_update")).toHaveLength(1);
});

test("install failure preserves available version and offers retry plus manual GitHub download fallback", async ({
  browser,
}) => {
  const harness = await createAppHarness(browser, {
    updaterStatus: availableUpdateStatus,
    commandErrors: {
      install_update: "Couldn't install the update: permission denied",
    },
  });
  const page = await harness.openPage("settings", {
    initialSettingsSection: "about",
  });

  await page.getByRole("button", { name: "Update and restart" }).click();

  await expect(page.getByRole("alert")).toContainText(
    "Couldn't install the update: permission denied",
  );
  await expect(page.getByText("CoPet v0.2.0 is available")).toBeVisible();

  await page
    .getByRole("link", { name: "Download from GitHub Releases" })
    .click();

  expect(harness.calls).toContainEqual({
    command: "plugin:shell|open",
    args: {
      path: "https://github.com/ChanceYu/CoPet/releases/tag/v0.2.0",
    },
  });

  await page.getByRole("button", { name: "Retry" }).click();
  expect(harness.invocations("install_update")).toHaveLength(2);
});

test("check failure localizes Chinese UI and falls back to latest releases page", async ({
  browser,
}) => {
  const harness = await createAppHarness(browser, {
    state: {
      currentPetId: "copet",
      locale: "zh-CN",
      localePreference: "zh-CN",
      pets: [],
      onboardingComplete: true,
    },
    commandErrors: {
      check_for_update: "检查更新失败：连接超时",
    },
  });
  const page = await harness.openPage("settings", {
    initialSettingsSection: "about",
  });

  await page.getByRole("button", { name: "检查更新" }).click();

  await expect(page.getByRole("alert")).toContainText("检查更新失败：连接超时");
  await page
    .getByRole("link", { name: "前往 GitHub Releases 手动下载" })
    .click();

  expect(harness.calls).toContainEqual({
    command: "plugin:shell|open",
    args: {
      path: "https://github.com/ChanceYu/CoPet/releases/latest",
    },
  });
});

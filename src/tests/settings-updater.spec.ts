import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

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

test("release signing key helper strips trailing zsh percent and validates updater pubkey match", async () => {
  const repoRoot = fileURLToPath(new URL("../../", import.meta.url));
  const scriptPath = join(repoRoot, "scripts/prepare-tauri-signing-key.mjs");
  const tauriCliJs = join(repoRoot, "node_modules/@tauri-apps/cli/tauri.js");
  const workflow = readFileSync(
    join(repoRoot, ".github/workflows/release.yml"),
    "utf8",
  );
  expect(workflow).toContain(
    "node scripts/prepare-tauri-signing-key.mjs --write-github-env",
  );
  expect(workflow).toContain(
    "TAURI_SIGNING_PRIVATE_KEY: ${{ env.TAURI_SIGNING_PRIVATE_KEY }}",
  );

  const dir = mkdtempSync(join(tmpdir(), "copet-updater-key-"));
  try {
    const keyPath = join(dir, "copet.key");
    const pubPath = join(dir, "copet.key.pub");
    const otherKeyPath = join(dir, "other.key");

    execFileSync(
      process.execPath,
      [
        tauriCliJs,
        "signer",
        "generate",
        "-w",
        keyPath,
        "-p",
        "release-secret",
        "--force",
      ],
      { input: "" },
    );
    execFileSync(
      process.execPath,
      [
        tauriCliJs,
        "signer",
        "generate",
        "-w",
        otherKeyPath,
        "-p",
        "release-secret",
        "--force",
      ],
      { input: "" },
    );

    const cleanKey = readFileSync(keyPath, "utf8");
    expect(cleanKey).toHaveLength(348);
    const pubKey = readFileSync(pubPath, "utf8").trim();
    const otherKey = readFileSync(otherKeyPath, "utf8");

    const confPath = join(dir, "tauri.conf.json");
    writeFileSync(
      confPath,
      JSON.stringify({ plugins: { updater: { pubkey: pubKey } } }),
    );
    const githubEnvPath = join(dir, "github.env");
    writeFileSync(githubEnvPath, "");

    // Reproduces `Invalid symbol 37, offset 348` (`%` appended by zsh `cat ~/.tauri/copet.key`).
    const stdout = execFileSync(
      process.execPath,
      [scriptPath, "--write-github-env", "--tauri-conf", confPath],
      {
        env: {
          ...process.env,
          GITHUB_ACTIONS: "true",
          GITHUB_ENV: githubEnvPath,
          TAURI_SIGNING_PRIVATE_KEY: `  "${cleanKey}%\r\n"  `,
          TAURI_SIGNING_PRIVATE_KEY_PASSWORD: "release-secret",
        },
        encoding: "utf8",
      },
    );
    expect(stdout).toContain(`::add-mask::${cleanKey}`);

    const exportedKey = readFileSync(githubEnvPath, "utf8")
      .trim()
      .replace(/^TAURI_SIGNING_PRIVATE_KEY=/, "");
    expect(exportedKey).toBe(cleanKey);

    const payloadPath = join(dir, "CoPet-windows-x64.exe");
    writeFileSync(payloadPath, "dummy-nsis-installer");
    execFileSync(process.execPath, [tauriCliJs, "signer", "sign", payloadPath], {
      env: {
        ...process.env,
        TAURI_SIGNING_PRIVATE_KEY: exportedKey,
        TAURI_SIGNING_PRIVATE_KEY_PASSWORD: "release-secret",
      },
      input: "",
    });
    expect(readFileSync(`${payloadPath}.sig`, "utf8").trim().length).toBeGreaterThan(
      0,
    );

    expect(() =>
      execFileSync(process.execPath, [scriptPath, "--tauri-conf", confPath], {
        env: {
          ...process.env,
          TAURI_SIGNING_PRIVATE_KEY: otherKey,
          TAURI_SIGNING_PRIVATE_KEY_PASSWORD: "release-secret",
        },
        stdio: "pipe",
      }),
    ).toThrow(/does not match plugins\.updater\.pubkey/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

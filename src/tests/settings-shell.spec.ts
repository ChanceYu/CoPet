import { expect, test } from "@playwright/test";

import {
  codexAdapter,
  createAppHarness,
  copet,
} from "./app-harness";

test("default section is Pets on first open", async ({ browser }) => {
  const harness = await createAppHarness(browser, {
    adapters: [codexAdapter],
  });
  const page = await harness.openPage("settings");

  await expect(page.getByRole("tab", { name: "Pets" })).toHaveAttribute(
    "aria-selected",
    "true",
  );
  await expect(page.getByRole("button", { name: "Refresh" })).toBeVisible();
  await expect(page.getByRole("switch", { name: "Codex" })).toHaveCount(0);
  await expect
    .poll(() => harness.invocations("list_agent_adapters").length)
    .toBe(1);
  expect(harness.invocations("get_pet_window_visible")).toHaveLength(0);
});

test("default Settings render does not wait for agent adapter warmup", async ({
  browser,
}) => {
  const harness = await createAppHarness(browser, {
    adapters: [codexAdapter],
    commandDelayMs: {
      list_agent_adapters: 1_000,
    },
  });
  const page = await harness.openPage("settings");

  await expect(page.getByRole("button", { name: "Refresh" })).toBeVisible({
    timeout: 500,
  });
  await expect
    .poll(() => harness.invocations("list_agent_adapters").length)
    .toBe(1);
  expect(harness.invocations("get_pet_window_visible")).toHaveLength(0);
});

test("settings shell paints while app state is still loading", async ({
  browser,
}) => {
  const harness = await createAppHarness(browser, {
    commandDelayMs: {
      get_app_state: 1_000,
    },
  });
  const page = await harness.openPage("settings");
  const settingsWindow = page.locator("main.settings-window");

  await expect(settingsWindow).toBeVisible({ timeout: 500 });
  await expect(settingsWindow).toHaveAttribute("aria-busy", "true");
  await expect(page.getByRole("tab", { name: "Pets" })).toHaveAttribute(
    "aria-selected",
    "true",
  );
  await expect(page.locator(".loading-shell")).toBeVisible();

  await expect(page.getByRole("button", { name: "Refresh" })).toBeVisible();
  await expect(settingsWindow).toHaveAttribute("aria-busy", "false");
});

test("initial settings section can be injected for a recreated window", async ({
  browser,
}) => {
  const harness = await createAppHarness(browser, {
    adapters: [codexAdapter],
  });
  const page = await harness.openPage("settings", {
    initialSettingsSection: "agents",
  });

  await expect(page.getByRole("tab", { name: "Agents" })).toHaveAttribute(
    "aria-selected",
    "true",
  );
  await expect(page.getByRole("switch", { name: "Codex" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Refresh" })).toHaveCount(0);
  expect(harness.invocations("list_agent_adapters")).toHaveLength(1);
  expect(harness.invocations("get_pet_window_visible")).toHaveLength(0);
});

test("clicking Agents shows agent switches and hides pet list", async ({
  browser,
}) => {
  const harness = await createAppHarness(browser, {
    adapters: [codexAdapter],
  });
  const page = await harness.openPage("settings");

  await page.getByRole("tab", { name: "Agents" }).click();

  await expect(page.getByRole("tab", { name: "Agents" })).toHaveAttribute(
    "aria-selected",
    "true",
  );
  await expect(page.getByRole("button", { name: "Refresh" })).toHaveCount(0);
  await expect(page.getByRole("switch", { name: "Codex" })).toBeVisible();
  expect(harness.invocations("list_agent_adapters")).toHaveLength(1);
  expect(harness.invocations("get_pet_window_visible")).toHaveLength(0);
});

test("General exposes display count, language, size, and reset position controls", async ({
  browser,
}) => {
  const harness = await createAppHarness(browser);
  const page = await harness.openPage("settings");

  await page.getByRole("tab", { name: "General" }).click();

  await expect(page.getByRole("radiogroup", { name: "Display count" })).toBeVisible();
  await expect(page.getByRole("radiogroup", { name: "Language" })).toBeVisible();
  await expect(page.getByRole("slider", { name: "Size" })).toBeVisible();
  await expect(
    page.getByRole("button", { name: "Reset position" }),
  ).toBeVisible();
  expect(harness.invocations("get_pet_window_visible")).toHaveLength(1);
});

test("Reset position invokes reset_pet_window_position and shows success toast", async ({
  browser,
}) => {
  const harness = await createAppHarness(browser);
  const page = await harness.openPage("settings");

  await page.getByRole("tab", { name: "General" }).click();
  await page.getByRole("button", { name: "Reset position" }).click();

  const successToast = page.getByText("Pet returned to the bottom-right.");
  await expect(successToast).toBeVisible();
  await page.waitForTimeout(2500);
  await expect(successToast).toHaveCount(0, { timeout: 100 });
  expect(harness.calls).toContainEqual({
    command: "reset_pet_window_position",
    args: {},
  });
});

test("Reset position failure shows error toast and re-enables button", async ({
  browser,
}) => {
  const harness = await createAppHarness(browser, {
    commandErrors: {
      reset_pet_window_position: "monitor unavailable",
    },
  });
  const page = await harness.openPage("settings");

  await page.getByRole("tab", { name: "General" }).click();
  const button = page.getByRole("button", { name: "Reset position" });
  await button.click();

  await expect(page.getByText("monitor unavailable")).toBeVisible();
  await expect(button).toBeEnabled();
});

test("load failure shows error toast without rendering error details", async ({
  browser,
}) => {
  const harness = await createAppHarness(browser, {
    commandErrors: {
      get_app_state: "settings bootstrap failed",
    },
  });
  const page = await harness.openPage("settings");

  await expect(page.locator("[data-sonner-toast]")).toContainText(
    "settings bootstrap failed",
  );
  await expect(page.locator("main")).not.toContainText(
    "settings bootstrap failed",
  );
  await expect(page.getByRole("button", { name: "Retry" })).toBeVisible();
});

test("ArrowDown moves selection through nav items", async ({ browser }) => {
  const harness = await createAppHarness(browser);
  const page = await harness.openPage("settings");

  const petsTab = page.getByRole("tab", { name: "Pets" });
  await petsTab.focus();
  await page.keyboard.press("ArrowDown");

  await expect(page.getByRole("tab", { name: "Agents" })).toHaveAttribute(
    "aria-selected",
    "true",
  );
});

test("delayed settings event registration keeps one navigation listener", async ({
  browser,
}) => {
  const harness = await createAppHarness(browser, {
    eventListenDelayMs: 50,
  });
  const page = await harness.openPage("settings");

  await expect
    .poll(() => harness.listenerCount(page, "copet-navigate-to-section"))
    .toBe(1);
});

test("reopening settings returns to Pets section (non-persistent)", async ({
  browser,
}) => {
  const harness = await createAppHarness(browser, {
    state: {
      currentPetId: copet.id,
      locale: "en-US",
      pets: [copet],
      onboardingComplete: false,
    },
  });
  const page = await harness.openPage("settings");

  await page.getByRole("tab", { name: "About" }).click();
  await expect(page.getByRole("tab", { name: "About" })).toHaveAttribute(
    "aria-selected",
    "true",
  );

  await page.reload();

  await expect(page.getByRole("tab", { name: "Pets" })).toHaveAttribute(
    "aria-selected",
    "true",
  );
});

test("Agents section loads in parallel without waiting for slow get_app_state", async ({
  browser,
}) => {
  const harness = await createAppHarness(browser, {
    adapters: [codexAdapter],
    commandDelayMs: {
      get_app_state: 1_500,
    },
  });
  const page = await harness.openPage("settings", {
    initialSettingsSection: "agents",
  });

  await expect(page.getByRole("tab", { name: "Agents" })).toHaveAttribute(
    "aria-selected",
    "true",
  );
  await expect(page.getByRole("switch", { name: "Codex" })).toBeVisible({
    timeout: 500,
  });
  expect(harness.invocations("list_agent_adapters")).toHaveLength(1);
});

test("Agents section shows skeleton placeholders before adapters load and applies background updates", async ({
  browser,
}) => {
  const harness = await createAppHarness(browser, {
    adapters: [codexAdapter],
    commandDelayMs: {
      list_agent_adapters: 400,
    },
  });
  const page = await harness.openPage("settings", {
    initialSettingsSection: "agents",
  });

  await expect(page.getByTestId("adapter-card-skeleton")).toHaveCount(8);
  await expect(page.getByRole("switch", { name: "Codex" })).toBeVisible();
  await expect(page.getByTestId("adapter-card-skeleton")).toHaveCount(0);

  await page.evaluate(
    ({ event, payload }) => window.__copetTestEmit(event, payload),
    {
      event: "copet-adapters-changed",
      payload: [
        {
          ...codexAdapter,
          installed: true,
          healthy: true,
          message: "CoPet hook installed",
        },
      ],
    },
  );
  await expect(page.getByRole("switch", { name: "Codex" })).toHaveAttribute(
    "aria-checked",
    "true",
  );
});

test("hidden keep-alive event resets settings back to Pets section", async ({
  browser,
}) => {
  const harness = await createAppHarness(browser, {
    adapters: [codexAdapter],
  });
  const page = await harness.openPage("settings");

  await page.getByRole("tab", { name: "Agents" }).click();
  await expect(page.getByRole("tab", { name: "Agents" })).toHaveAttribute(
    "aria-selected",
    "true",
  );

  await page.evaluate(
    ({ event }) => window.__copetTestEmit(event, null),
    { event: "copet-settings-window-hidden" },
  );

  await expect(page.getByRole("tab", { name: "Pets" })).toHaveAttribute(
    "aria-selected",
    "true",
  );
});

import { expect, test } from "@playwright/test";

import { createAppHarness, copet } from "./app-harness";

test("clicking the pet sprite triggers jumping state", async ({ browser }) => {
  const harness = await createAppHarness(browser, {
    state: {
      currentPetId: copet.id,
      pets: [copet],
      onboardingComplete: false,
    },
  });
  const page = await harness.openPage("pet");
  const spriteFrame = page.locator(".pet-sprite-frame");
  const sprite = page.locator(".pet-sprite");

  await expect(sprite).toHaveAttribute("data-pet-state", "idle");

  await spriteFrame.dispatchEvent("click", { button: 0, detail: 1 });
  await expect(sprite).toHaveAttribute("data-pet-state", "jumping");
});

test("click auto-restores after duration", async ({ browser }) => {
  const harness = await createAppHarness(browser, {
    state: {
      currentPetId: copet.id,
      pets: [copet],
      onboardingComplete: false,
    },
  });
  const page = await harness.openPage("pet");
  const spriteFrame = page.locator(".pet-sprite-frame");
  const sprite = page.locator(".pet-sprite");

  await spriteFrame.dispatchEvent("click", { button: 0, detail: 1 });
  await expect(sprite).toHaveAttribute("data-pet-state", "jumping");

  await page.waitForTimeout(800);
  await expect(sprite).toHaveAttribute("data-pet-state", "idle");
});

test("hover triggers directional looking and frame data-dragging stays false", async ({
  browser,
}) => {
  const harness = await createAppHarness(browser, {
    state: {
      currentPetId: copet.id,
      pets: [copet],
      onboardingComplete: false,
    },
  });
  const page = await harness.openPage("pet");
  const spriteFrame = page.locator(".pet-sprite-frame");
  const sprite = page.locator(".pet-sprite");

  const box = await spriteFrame.boundingBox();
  if (!box) throw new Error("pet sprite frame not laid out");

  await spriteFrame.dispatchEvent("pointerover", {
    clientX: box.x + box.width * 0.8,
    clientY: box.y + box.height / 2,
    pointerType: "mouse",
    isPrimary: true,
    pointerId: 1,
    bubbles: true,
  });
  await expect(sprite).toHaveAttribute("data-pet-state", "running-right");
  await expect(spriteFrame).toHaveAttribute("data-dragging", "false");
});

test("hover looking collapses before the delayed tilt reaction", async ({
  browser,
}) => {
  const harness = await createAppHarness(browser, {
    state: {
      currentPetId: copet.id,
      pets: [copet],
      onboardingComplete: false,
    },
  });
  const page = await harness.openPage("pet");
  const spriteFrame = page.locator(".pet-sprite-frame");
  const sprite = page.locator(".pet-sprite");

  const box = await spriteFrame.boundingBox();
  if (!box) throw new Error("pet sprite frame not laid out");

  await spriteFrame.dispatchEvent("pointerover", {
    clientX: box.x + box.width * 0.8,
    clientY: box.y + box.height / 2,
    pointerType: "mouse",
    isPrimary: true,
    pointerId: 1,
    bubbles: true,
  });
  await expect(sprite).toHaveAttribute("data-pet-state", "running-right");

  await page.waitForTimeout(600);
  expect(await sprite.getAttribute("data-pet-state")).toBe("idle");
});

test("dragging the pet sprite triggers directional running and dragging flag", async ({
  browser,
}) => {
  const harness = await createAppHarness(browser, {
    state: {
      currentPetId: copet.id,
      pets: [copet],
      onboardingComplete: false,
    },
  });
  const page = await harness.openPage("pet");
  const spriteFrame = page.locator(".pet-sprite-frame");
  const sprite = page.locator(".pet-sprite");

  await expect(sprite).toHaveAttribute("data-pet-state", "idle");

  await spriteFrame.dispatchEvent("pointerdown", {
    button: 0,
    clientX: 50,
    clientY: 50,
    isPrimary: true,
    pointerId: 1,
    pointerType: "mouse",
    detail: 1,
  });
  // data-dragging stays false until actual movement (matches user-visible semantic)
  await expect(spriteFrame).toHaveAttribute("data-dragging", "false");

  await page.evaluate(() => {
    window.dispatchEvent(
      new PointerEvent("pointermove", { clientX: 90, clientY: 50, pointerId: 1 } as PointerEventInit),
    );
  });
  await expect(spriteFrame).toHaveAttribute("data-dragging", "true");
  await expect(sprite).toHaveAttribute("data-pet-state", "running-right");

  await page.evaluate(() => {
    window.dispatchEvent(
      new PointerEvent("pointermove", { clientX: 40, clientY: 50, pointerId: 1 } as PointerEventInit),
    );
  });
  await expect(sprite).toHaveAttribute("data-pet-state", "running-left");

  await page.evaluate(() => {
    window.dispatchEvent(new PointerEvent("pointerup", { pointerId: 1 } as PointerEventInit));
  });
  await expect(spriteFrame).toHaveAttribute("data-dragging", "false");
});

test("double-clicking the pet triggers surprised + questionMark overlay", async ({ browser }) => {
  const harness = await createAppHarness(browser, {
    state: {
      currentPetId: copet.id,
      pets: [copet],
      onboardingComplete: false,
    },
  });
  const page = await harness.openPage("pet");
  const spriteFrame = page.locator(".pet-sprite-frame");
  const sprite = page.locator(".pet-sprite");

  await spriteFrame.dispatchEvent("click", { button: 0, detail: 2 });
  await expect(sprite).toHaveAttribute("data-pet-state", "waving");
  await expect(spriteFrame).toHaveAttribute("data-emotion", "question-mark");
});

test("double-click while agent is thinking does not dismiss the loading bubble", async ({
  browser,
}) => {
  const harness = await createAppHarness(browser, {
    state: {
      currentPetId: copet.id,
      pets: [copet],
      onboardingComplete: false,
    },
  });
  const page = await harness.openPage("pet");
  const spriteFrame = page.locator(".pet-sprite-frame");
  const sprite = page.locator(".pet-sprite");

  // Wait for the initial render to settle.
  await expect(sprite).toHaveAttribute("data-pet-state", "idle");

  // Drive the agent into "thinking" state via the existing emitRuntimeUpdate helper.
  await harness.emitRuntimeUpdate(page, {
    currentState: { state: "jumping" },
    messages: [
      { agent: "claude", displayName: "Claude", text: "thinking", updatedAtMs: 1000 },
    ],
  });
  await page.waitForTimeout(100);
  await expect(spriteFrame).toHaveAttribute("data-emotion", "loading-bubble");

  // Simulate a double-click (detail=2). Even though the input transitions to
  // surprised, the emotion overlay must remain loadingBubble.
  await spriteFrame.dispatchEvent("click", { button: 0, detail: 2 });
  await page.waitForTimeout(1000);
  await expect(spriteFrame).toHaveAttribute("data-emotion", "loading-bubble");
});

test("double-click no longer opens settings window", async ({ browser }) => {
  const harness = await createAppHarness(browser, {
    state: {
      currentPetId: copet.id,
      pets: [copet],
      onboardingComplete: false,
    },
  });
  const page = await harness.openPage("pet");
  const spriteFrame = page.locator(".pet-sprite-frame");

  const before = harness.calls.filter((c) => c.command === "open_settings_window").length;
  await spriteFrame.dispatchEvent("click", { button: 0, detail: 2 });
  await page.waitForTimeout(200);
  const after = harness.calls.filter((c) => c.command === "open_settings_window").length;
  expect(after - before).toBe(0);
});

test("long-press (>800ms hold without movement) triggers pettedSlow + heart", async ({ browser }) => {
  const harness = await createAppHarness(browser, {
    state: {
      currentPetId: copet.id,
      pets: [copet],
      onboardingComplete: false,
    },
  });
  const page = await harness.openPage("pet");
  const spriteFrame = page.locator(".pet-sprite-frame");
  const sprite = page.locator(".pet-sprite");

  await spriteFrame.dispatchEvent("pointerdown", {
    button: 0,
    clientX: 50,
    clientY: 50,
    pointerId: 1,
    pointerType: "mouse",
    isPrimary: true,
    detail: 1,
  });

  await page.waitForTimeout(900);
  await expect(sprite).toHaveAttribute("data-pet-state", "waiting");
  await expect(spriteFrame).toHaveAttribute("data-emotion", "heart");

  await page.evaluate(() => {
    window.dispatchEvent(new PointerEvent("pointerup", { pointerId: 1 } as PointerEventInit));
  });
});

test("3 clicks within 1.5s escalate to petted + heart", async ({ browser }) => {
  const harness = await createAppHarness(browser, {
    state: {
      currentPetId: copet.id,
      pets: [copet],
      onboardingComplete: false,
    },
  });
  const page = await harness.openPage("pet");
  const spriteFrame = page.locator(".pet-sprite-frame");
  const sprite = page.locator(".pet-sprite");

  for (let i = 0; i < 3; i++) {
    await spriteFrame.dispatchEvent("click", { button: 0, detail: 1 });
    await page.waitForTimeout(150);
  }
  await expect(sprite).toHaveAttribute("data-pet-state", "jumping");
  await expect(spriteFrame).toHaveAttribute("data-emotion", "heart");
});

test("double-click does not contaminate rapid-click history", async ({ browser }) => {
  const harness = await createAppHarness(browser, {
    state: {
      currentPetId: copet.id,
      pets: [copet],
      onboardingComplete: false,
    },
  });
  const page = await harness.openPage("pet");
  const spriteFrame = page.locator(".pet-sprite-frame");
  const sprite = page.locator(".pet-sprite");

  // A double-click followed by exactly TWO single clicks should NOT escalate to petted.
  await spriteFrame.dispatchEvent("click", { button: 0, detail: 2 });
  await page.waitForTimeout(950); // let surprised reaction time out
  await spriteFrame.dispatchEvent("click", { button: 0, detail: 1 });
  await page.waitForTimeout(150);
  await spriteFrame.dispatchEvent("click", { button: 0, detail: 1 });
  await page.waitForTimeout(50);

  // After 2 deliberate single-clicks post-doubleclick, sprite should be happy
  // (jumping) — NOT petted (also jumping). They share the sprite row, so
  // discriminate via emotion overlay: petted shows heart, happy shows nothing.
  await expect(spriteFrame).not.toHaveAttribute("data-emotion", "heart");
});

test("drag-land after ≥200px movement triggers surprised + sparkle", async ({ browser }) => {
  const harness = await createAppHarness(browser, {
    state: {
      currentPetId: copet.id,
      pets: [copet],
      onboardingComplete: false,
    },
  });
  const page = await harness.openPage("pet");
  const spriteFrame = page.locator(".pet-sprite-frame");
  const sprite = page.locator(".pet-sprite");

  await spriteFrame.dispatchEvent("pointerdown", {
    button: 0, clientX: 50, clientY: 50, pointerId: 1, pointerType: "mouse", isPrimary: true, detail: 1,
  });
  await page.evaluate(() => {
    window.dispatchEvent(new PointerEvent("pointermove", { clientX: 300, clientY: 50, pointerId: 1 } as PointerEventInit));
  });
  await page.evaluate(() => {
    window.dispatchEvent(new PointerEvent("pointerup", { pointerId: 1 } as PointerEventInit));
  });

  await expect(sprite).toHaveAttribute("data-pet-state", "waving");
  await expect(spriteFrame).toHaveAttribute("data-emotion", "sparkle");
});

test("double-click surprised yields question-mark; drag-land surprised yields sparkle", async ({ browser }) => {
  const harness = await createAppHarness(browser, {
    state: {
      currentPetId: copet.id,
      pets: [copet],
      onboardingComplete: false,
    },
  });
  const page = await harness.openPage("pet");
  const spriteFrame = page.locator(".pet-sprite-frame");

  await spriteFrame.dispatchEvent("click", { button: 0, detail: 2 });
  await expect(spriteFrame).toHaveAttribute("data-emotion", "question-mark");

  // Wait for surprised to fully clear before testing drag-land
  await page.waitForTimeout(1100);

  await spriteFrame.dispatchEvent("pointerdown", {
    button: 0, clientX: 50, clientY: 50, pointerId: 2, pointerType: "mouse", isPrimary: true, detail: 1,
  });
  await page.evaluate(() => {
    window.dispatchEvent(new PointerEvent("pointermove", { clientX: 300, clientY: 50, pointerId: 2 } as PointerEventInit));
  });
  await page.evaluate(() => {
    window.dispatchEvent(new PointerEvent("pointerup", { pointerId: 2 } as PointerEventInit));
  });
  await expect(spriteFrame).toHaveAttribute("data-emotion", "sparkle");
});

test("a second double-click within cooldown is a no-op", async ({ browser }) => {
  const harness = await createAppHarness(browser, {
    state: {
      currentPetId: copet.id,
      pets: [copet],
      onboardingComplete: false,
    },
  });
  const page = await harness.openPage("pet");
  const spriteFrame = page.locator(".pet-sprite-frame");
  const sprite = page.locator(".pet-sprite");

  await spriteFrame.dispatchEvent("click", { button: 0, detail: 2 });
  await expect(sprite).toHaveAttribute("data-pet-state", "waving");
  await page.waitForTimeout(200);

  // Wait for surprised to auto-clear (800ms total, 200ms elapsed, need 600ms more)
  await page.waitForTimeout(700);
  await expect(sprite).toHaveAttribute("data-pet-state", "idle");

  // Now within doubleClick cooldown window (1500ms), a second double-click should not retrigger
  await spriteFrame.dispatchEvent("click", { button: 0, detail: 2 });
  await page.waitForTimeout(100);
  await expect(sprite).toHaveAttribute("data-pet-state", "idle");
});

test("interaction counters increment after successful gestures", async ({ browser }) => {
  const harness = await createAppHarness(browser, {
    state: {
      currentPetId: copet.id,
      pets: [copet],
      onboardingComplete: false,
    },
  });
  const page = await harness.openPage("pet");
  const spriteFrame = page.locator(".pet-sprite-frame");

  // Clean baseline
  await page.evaluate(() => window.localStorage.removeItem("petInteractionCounters"));

  await spriteFrame.dispatchEvent("click", { button: 0, detail: 1 });
  await spriteFrame.dispatchEvent("click", { button: 0, detail: 2 });
  await page.waitForTimeout(50);

  const counters = await page.evaluate(() =>
    JSON.parse(window.localStorage.getItem("petInteractionCounters") ?? "{}"),
  );
  expect(counters.click).toBe(1);
  expect(counters.doubleClick).toBe(1);
});

test("right-click opens the native pet context menu command", async ({ browser }) => {
  const harness = await createAppHarness(browser, {
    state: {
      currentPetId: copet.id,
      pets: [copet],
      onboardingComplete: false,
      locale: "en-US",
    },
  });
  const page = await harness.openPage("pet");
  const spriteFrame = page.locator(".pet-sprite-frame");
  await page.waitForTimeout(350);

  await spriteFrame.dispatchEvent("contextmenu", {
    bubbles: true,
    button: 2,
    clientX: 50,
    clientY: 50,
  });

  expect(harness.invocations("open_pet_context_menu")).toHaveLength(1);
  const box = await spriteFrame.evaluate((node) => {
    const rect = node.getBoundingClientRect();
    return {
      height: rect.height,
      width: rect.width,
      x: rect.left,
      y: rect.top,
    };
  });
  const args = harness.invocations("open_pet_context_menu")[0].args;
  expect(args?.labels).toEqual({
    messages: "Hide Messages",
    openSettings: "Open Settings",
    hidePet: "Hide Pet",
  });
  expect(args?.position).toEqual({
    x: expect.any(Number),
    y: expect.any(Number),
  });
  const position = args?.position as { x: number; y: number };
  expect(position.x).toBeGreaterThanOrEqual(box.x + box.width / 2 - 75);
  expect(position.x).toBeLessThanOrEqual(box.x + box.width / 2 - 73);
  expect(position.y).toBeGreaterThanOrEqual(box.y + box.height + 3);
  expect(position.y).toBeLessThanOrEqual(box.y + box.height + 5);
  expect(args).toMatchObject({
    labels: {
      messages: "Hide Messages",
      openSettings: "Open Settings",
      hidePet: "Hide Pet",
    },
  });
  await expect(page.getByTestId("pet-context-menu")).toHaveCount(0);
});

test("native pet context menu failure plays failed animation without fallback UI", async ({
  browser,
}) => {
  const harness = await createAppHarness(browser, {
    nativePetContextMenuError: "popup failed",
    state: {
      currentPetId: copet.id,
      pets: [copet],
      onboardingComplete: false,
    },
  });
  const page = await harness.openPage("pet");
  const spriteFrame = page.locator(".pet-sprite-frame");
  const sprite = page.locator(".pet-sprite");

  await spriteFrame.dispatchEvent("contextmenu", {
    bubbles: true,
    button: 2,
    clientX: 50,
    clientY: 50,
  });

  await expect(sprite).toHaveAttribute("data-pet-state", "failed");
  await expect(page.getByTestId("pet-context-menu")).toHaveCount(0);
});

test("native pet context menu action events run pet commands", async ({ browser }) => {
  const harness = await createAppHarness(browser, {
    state: {
      currentPetId: copet.id,
      pets: [copet],
      onboardingComplete: false,
      agentMessageVisible: true,
    },
  });
  await harness.openPage("pet");

  await harness.emitPetContextMenuAction("toggleMessages");
  await expect.poll(() => harness.state().agentMessageVisible).toBe(false);
  expect(harness.invocations("set_agent_message_visible").at(-1)?.args).toEqual({
    visible: false,
  });

  await harness.emitPetContextMenuAction("openSettings");
  await expect
    .poll(() => harness.invocations("open_settings_window").length)
    .toBe(1);

  await harness.emitPetContextMenuAction("hidePet");
  await expect
    .poll(() => harness.invocations("toggle_pet_window_visibility").length)
    .toBe(1);
});

const windowsHarnessUserAgent =
  "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/148.0.0.0 Safari/537.36";

test("Windows long-press triggers pettedSlow + heart without premature dragging state", async ({
  browser,
}) => {
  const harness = await createAppHarness(browser, {
    userAgent: windowsHarnessUserAgent,
    state: {
      currentPetId: copet.id,
      pets: [copet],
      onboardingComplete: false,
      petInteractions: {
        enableClickSounds: true,
        cooldownStyle: "normal",
        enableStartupAnimation: false,
      },
    },
  });
  const page = await harness.openPage("pet");
  const spriteFrame = page.locator(".pet-sprite-frame");
  const sprite = page.locator(".pet-sprite");

  await expect(sprite).toHaveAttribute("data-pet-state", "idle");

  await spriteFrame.dispatchEvent("pointerdown", {
    button: 0,
    clientX: 50,
    clientY: 50,
    pointerId: 1,
    pointerType: "mouse",
    isPrimary: true,
    detail: 1,
  });
  await expect(spriteFrame).toHaveAttribute("data-dragging", "false");

  await page.waitForTimeout(900);
  await expect(sprite).toHaveAttribute("data-pet-state", "waiting");
  await expect(spriteFrame).toHaveAttribute("data-emotion", "heart");

  await page.evaluate(() => {
    window.dispatchEvent(new PointerEvent("pointerup", { pointerId: 1 } as PointerEventInit));
  });
});

test("Windows smooth multi-step drag triggers directional running and ignores released clicks", async ({
  browser,
}) => {
  const harness = await createAppHarness(browser, {
    userAgent: windowsHarnessUserAgent,
    commandDelayMs: {
      "plugin:window|outer_position": 80,
    },
    state: {
      currentPetId: copet.id,
      pets: [copet],
      onboardingComplete: false,
      petInteractions: {
        enableClickSounds: true,
        cooldownStyle: "normal",
        enableStartupAnimation: false,
      },
    },
  });
  const page = await harness.openPage("pet");
  const spriteFrame = page.locator(".pet-sprite-frame");
  const sprite = page.locator(".pet-sprite");

  await expect(sprite).toHaveAttribute("data-pet-state", "idle");

  // Fast click that releases before async outerPosition() resolves must not
  // leave the window stuck in dragging mode on later unpressed pointer moves.
  await spriteFrame.dispatchEvent("pointerdown", {
    button: 0,
    clientX: 50,
    clientY: 50,
    pointerId: 1,
    pointerType: "mouse",
    isPrimary: true,
    detail: 1,
  });
  await page.evaluate(() => {
    window.dispatchEvent(new PointerEvent("pointerup", { pointerId: 1 } as PointerEventInit));
  });
  await page.waitForTimeout(120);
  const setPositionCallsAfterClick = harness.invocations("plugin:window|set_position").length;

  await page.evaluate(() => {
    window.dispatchEvent(
      new PointerEvent("pointermove", { clientX: 90, clientY: 50, pointerId: 1 } as PointerEventInit),
    );
  });
  await expect(spriteFrame).toHaveAttribute("data-dragging", "false");
  expect(harness.invocations("plugin:window|set_position")).toHaveLength(
    setPositionCallsAfterClick,
  );

  // Smooth drag in sub-8px increments (3px + 3px + 3px = 9px) must accumulate
  // past pointerMoveJitterThreshold and enter running-right.
  await spriteFrame.dispatchEvent("pointerdown", {
    button: 0,
    clientX: 50,
    clientY: 50,
    pointerId: 2,
    pointerType: "mouse",
    isPrimary: true,
    detail: 1,
  });
  for (const nextX of [53, 56, 59]) {
    await page.evaluate((clientX) => {
      window.dispatchEvent(
        new PointerEvent("pointermove", { clientX, clientY: 50, pointerId: 2 } as PointerEventInit),
      );
    }, nextX);
  }
  await expect(spriteFrame).toHaveAttribute("data-dragging", "true");
  await expect(sprite).toHaveAttribute("data-pet-state", "running-right");

  // Sub-8px opposite jitter (-4px) stays running-right; reversal (-12px) enters running-left.
  await page.evaluate(() => {
    window.dispatchEvent(
      new PointerEvent("pointermove", { clientX: 55, clientY: 50, pointerId: 2 } as PointerEventInit),
    );
  });
  await expect(sprite).toHaveAttribute("data-pet-state", "running-right");

  await page.evaluate(() => {
    window.dispatchEvent(
      new PointerEvent("pointermove", { clientX: 47, clientY: 50, pointerId: 2 } as PointerEventInit),
    );
  });
  await expect(sprite).toHaveAttribute("data-pet-state", "running-left");

  await expect
    .poll(() => harness.invocations("plugin:window|set_position").length)
    .toBeGreaterThan(setPositionCallsAfterClick);

  await page.evaluate(() => {
    window.dispatchEvent(new PointerEvent("pointerup", { pointerId: 2 } as PointerEventInit));
  });
  await expect(spriteFrame).toHaveAttribute("data-dragging", "false");
});

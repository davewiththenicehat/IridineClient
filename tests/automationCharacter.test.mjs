import { strict as assert } from "node:assert";
import { after, test } from "node:test";
import path from "node:path";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { createServer } from "vite";

const server = await createServer({ server: { middlewareMode: true }, appType: "custom" });
const { AutomationPreview, AutomationRuntime, isAutomationSettingsData, normalizeAutomationSettings } =
  await server.ssrLoadModule(path.resolve("src", "App.tsx"));
after(() => server.close());

globalThis.window = { setTimeout, clearTimeout };
globalThis.localStorage = { setItem() {} };

function script(id, character = null) {
  return {
    id, name: `Script ${id}`, character,
    steps: [{ id: 1, action: "look", waitKind: "busy", waitValue: "" }],
    enabledTriggerIds: [], disableTriggerOnStopIds: [],
  };
}

function trigger(id, character = null, kind = "screen-text") {
  return {
    id, name: `Trigger ${id}`, character, priority: id, enabled: true,
    runWaitKind: "busy", runWaitValue: "",
    conditions: [{ id: 1, kind, value: "signal", stateName: "Fatigue", stateOperator: "at-or-below", stateValue: "15" }],
    steps: [], afterTrigger: "resume", switchScriptId: null,
  };
}

function runtime(settings) {
  let status;
  const errors = [];
  const instance = new AutomationRuntime(settings, async () => true, (next) => { status = next; }, () => {}, (error) => errors.push(error));
  instance.activate();
  return { instance, errors, status: () => status };
}

test("legacy assignments default to Any and invalid assignments are rejected", () => {
  const oldScript = script(1);
  const oldTrigger = trigger(1);
  delete oldScript.character;
  delete oldTrigger.character;
  const legacy = { scripts: [oldScript], triggers: [oldTrigger] };
  assert.equal(isAutomationSettingsData(legacy), true);
  const normalized = normalizeAutomationSettings(legacy);
  assert.equal(normalized.scripts[0].character, null);
  assert.equal(normalized.triggers[0].character, null);
  assert.equal(isAutomationSettingsData({ ...legacy, scripts: [{ ...oldScript, character: 123 }] }), false);
  assert.equal(isAutomationSettingsData({ ...legacy, triggers: [{ ...oldTrigger, character: "" }] }), false);
});

test("sidebar shows Any and the selected character, with no Any selector option", () => {
  const html = renderToStaticMarkup(React.createElement(AutomationPreview, {
    settings: { scripts: [script(1), script(2, "A"), script(3, "B")], triggers: [trigger(1), trigger(2, "A"), trigger(3, "B")] },
    status: { scriptId: null, scriptStep: null, triggerSteps: {} },
    characters: ["A", "B"], activeCharacter: "A",
    onEdit() {}, onStartScript() {}, onStopScript() {}, onToggleTrigger() {},
  }));
  assert.match(html, /Script 1/);
  assert.match(html, /Script 2/);
  assert.doesNotMatch(html, /Script 3/);
  assert.match(html, /Trigger 1/);
  assert.match(html, /Trigger 2/);
  assert.doesNotMatch(html, /Trigger 3/);
  assert.doesNotMatch(html, />Any<\/option>/);
});

test("character changes stop mismatched scripts and gate screen triggers", () => {
  const { instance, errors, status } = runtime({
    scripts: [script(1, "A"), script(2, "B")],
    triggers: [trigger(1, "A"), trigger(2, "B")],
  });
  try {
    instance.observeCharacter(undefined, "A");
    instance.startScript(2);
    assert.equal(status().scriptId, null);
    assert.match(errors[0], /another character/);
    instance.startScript(1);
    assert.equal(status().scriptId, 1);
    instance.observeScreenText("signal");
    assert.ok(1 in status().triggerSteps);
    assert.ok(!(2 in status().triggerSteps));
    instance.observeCharacter(undefined, "B");
    assert.equal(status().scriptId, null);
    assert.ok(!(1 in status().triggerSteps));
    instance.observeScreenText("signal");
    assert.ok(2 in status().triggerSteps);
  } finally {
    instance.dispose();
  }
});

test("Any triggers work for each character and state matches reset on character change", () => {
  const { instance, status } = runtime({ scripts: [], triggers: [trigger(1, null, "character-state")] });
  try {
    instance.observeCharacter({ name: "A", fatigue_percent: 10 }, "A");
    assert.ok(1 in status().triggerSteps);
    instance.observeScreenText("you are no longer busy");
    assert.ok(!(1 in status().triggerSteps));
    instance.observeCharacter({ name: "B", fatigue_percent: 10 }, "B");
    assert.ok(1 in status().triggerSteps);
  } finally {
    instance.dispose();
  }
});

test("a trigger cannot switch the current script to another character's script", async () => {
  const switchTrigger = { ...trigger(1), runWaitKind: "immediate", afterTrigger: "switch", switchScriptId: 2 };
  const { instance, errors, status } = runtime({
    scripts: [script(1, "A"), script(2, "B")],
    triggers: [switchTrigger],
  });
  try {
    instance.observeCharacter(undefined, "A");
    instance.startScript(1);
    await new Promise((resolve) => setImmediate(resolve));
    instance.observeScreenText("signal");
    assert.equal(status().scriptId, 1);
    assert.match(errors[0], /another character/);
  } finally {
    instance.dispose();
  }
});

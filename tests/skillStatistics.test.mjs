import { strict as assert } from "node:assert";
import { test } from "node:test";
import { calculateSkillStatistics } from "../src/skillStatistics.ts";

function action(actionName, actionType, success, overrides = {}) {
  return {
    actionName,
    actionType,
    outcome: {
      success, hit: false, crit: false, causedStun: false,
      triggeredCo: false, causedKnockdown: false, brokeBone: false,
      ...overrides,
    },
  };
}

test("groups classified action types and counts matching outcomes per attempt", () => {
  const rows = calculateSkillStatistics([
    action("Dual Axes Harrowing", "dual_axes.harrowing", 80, {
      hit: true, crit: true, causedStun: true, triggeredCo: true, causedKnockdown: true, brokeBone: true,
    }),
    action("Dual Axes Harrowing", "dual_axes.harrowing", 40),
    action("Other attack", "combat.unclassified", 80, { hit: true }),
  ], "Dual Axes", [], "", "");
  assert.deepEqual(rows, [{
    name: "Harrowing",
    attempts: 2,
    hitAttempts: 2,
    counts: { hits: 1, crits: 1, stuns: 1, co: 1, trips: 1, breaks: 1 },
  }]);
});

test("unknown hit outcomes are excluded from the hit rate denominator", () => {
  const rows = calculateSkillStatistics([
    action("Dual Axes Harrowing", "dual_axes.harrowing", 80, { hit: true }),
    action("Dual Axes Harrowing", "dual_axes.harrowing", 80, { hit: null }),
  ], "Dual Axes", [], "", "");
  assert.equal(rows[0].attempts, 2);
  assert.equal(rows[0].hitAttempts, 1);
  assert.equal(rows[0].counts.hits, 1);
});

test("success comparison includes boundaries and keeps zero-match rows", () => {
  const records = [
    action("Dual Axes Harrowing", "dual_axes.harrowing", 50, { hit: true }),
    action("Dual Axes Harrowing", "dual_axes.harrowing", 51),
    action("Dual Axes Harrowing", "dual_axes.harrowing", null),
    action("Dual Axes Rotating Chop", "dual_axes.rotating_chop", 10),
  ];
  const greater = calculateSkillStatistics(records, "Dual Axes", [], "greaterThanOrEqual", "50");
  assert.equal(greater[0].attempts, 2);
  assert.equal(greater[1].attempts, 0);
  assert.equal(calculateSkillStatistics(records, "Dual Axes", [], "lessThanOrEqual", "50")[0].attempts, 1);
  assert.equal(calculateSkillStatistics(records, "Dual Axes", [], "", "")[0].attempts, 3);
});

test("attempt counts include misses but exclude other skill sets and out-of-range success", () => {
  const records = [
    action("Dual Axes Harrowing", "dual_axes.harrowing", 80, { hit: true }),
    action("Dual Axes Harrowing", "dual_axes.harrowing", 60),
    action("Dual Axes Harrowing", "dual_axes.harrowing", 20),
    action("Archery Basic Shot", "archery.basic_shot", 90, { hit: true }),
  ];
  assert.equal(calculateSkillStatistics(records, "Dual Axes", [], "greaterThanOrEqual", "60")[0].attempts, 2);
  assert.equal(calculateSkillStatistics(records, "Archery", [], "greaterThanOrEqual", "60")[0].attempts, 1);
  assert.equal(calculateSkillStatistics(records, "Dual Axes", [], "lessThanOrEqual", "20")[0].attempts, 1);
});

test("includes learned prefixed skills without duplicating truncated recorded names", () => {
  const rows = calculateSkillStatistics([
    action("Dual Axes Offhand Pivoting Jab", "dual_axes.offhand_pivoting_jab", 80),
  ], "Dual Axes", [
    "Dual Axes Combat", "Dual Axes Offhand Pivotin", "Dual Axes Harrowing", "Basic Shot",
  ], "", "");
  assert.deepEqual(rows.map((row) => row.name), ["Harrowing", "Offhand Pivoting Jab"]);
});

test("other sets use their action type prefixes without guessing unclassified actions", () => {
  const rows = calculateSkillStatistics([
    action("Archery Basic Shot", "archery.basic_shot", 90, { hit: true }),
    action("Combat Action", "combat.unclassified", 90, { hit: true }),
  ], "Archery", [], "", "");
  assert.equal(rows.length, 1);
  assert.equal(rows[0].name, "Basic Shot");
  assert.equal(rows[0].counts.hits, 1);
});

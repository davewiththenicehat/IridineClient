import { strict as assert } from "node:assert";
import { after, test } from "node:test";
import path from "node:path";
import { createServer } from "vite";

const server = await createServer({ server: { middlewareMode: true, hmr: false }, appType: "custom" });
const { parseQuickDescription, RoomTerrainTracker } =
  await server.ssrLoadModule(path.resolve("src", "minimapTerrain.tsx"));
after(() => server.close());

const rooms = [
  { x: 0, y: 0, size: 10, color: "#ff0000" },
  { x: 10, y: 0, size: 10, color: "#ffffff" },
];

function description(current, neighbor) {
  const parsed = parseQuickDescription(`You arrive at ${current}. You are facing east. You see ${neighbor} to the east.`);
  assert.ok(parsed.description);
  return parsed.description;
}

test("descriptions are applied to the next room message, not its continuations", () => {
  const tracker = new RoomTerrainTracker();
  tracker.remember(description("a grassy field", "a forest"), 100);
  const original = tracker.apply(rooms, true, 200);
  assert.deepEqual(original.map((terrain) => terrain?.kind), ["grass", "forest"]);

  tracker.remember(description("a stone road", "a river"), 300);
  assert.deepEqual(original.map((terrain) => terrain?.kind), ["grass", "forest"]);
  assert.deepEqual(tracker.apply(rooms, false, 400), original);
  assert.deepEqual(tracker.apply(rooms, true, 500).map((terrain) => terrain?.kind), ["cobble", "water"]);
});

test("a description is consumed once and stale descriptions do not color a new map", () => {
  const tracker = new RoomTerrainTracker();
  tracker.remember(description("a grassy field", "a forest"), 100);
  tracker.apply(rooms, true, 200);
  assert.deepEqual(tracker.apply(rooms, true, 300), [null, null]);

  tracker.remember(description("a stone road", "a river"), 400);
  assert.deepEqual(tracker.apply(rooms, true, 1901), [null, null]);
  assert.deepEqual(tracker.apply(rooms, false, 1902), [null, null]);
});

test("split room messages use the original description for newly received rooms", () => {
  const tracker = new RoomTerrainTracker();
  tracker.remember(description("a grassy field", "a forest"), 100);
  assert.deepEqual(tracker.apply(rooms.slice(0, 1), true, 200).map((terrain) => terrain?.kind), ["grass"]);
  assert.deepEqual(tracker.apply(rooms, false, 2000).map((terrain) => terrain?.kind), ["grass", "forest"]);
});

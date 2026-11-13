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
  tracker.remember(description("a grassy field", "a forest"));
  const original = tracker.apply(rooms, true);
  assert.deepEqual(original.map((terrain) => terrain?.kind), ["grass", "forest"]);

  tracker.remember(description("a stone road", "a river"));
  assert.deepEqual(original.map((terrain) => terrain?.kind), ["grass", "forest"]);
  assert.deepEqual(tracker.apply(rooms, false), original);
  assert.deepEqual(tracker.apply(rooms, true).map((terrain) => terrain?.kind), ["cobble", "water"]);
});

test("container map refreshes retain the latest arrival description", () => {
  const tracker = new RoomTerrainTracker();
  assert.deepEqual(tracker.apply(rooms, true), [null, null]);
  tracker.remember(description("a grassy field", "a forest"));
  const original = tracker.apply(rooms, true);
  assert.deepEqual(tracker.apply(rooms, true), original);
  assert.deepEqual(tracker.apply(rooms, true), original);
});

test("split room messages use the original description for newly received rooms", () => {
  const tracker = new RoomTerrainTracker();
  tracker.remember(description("a grassy field", "a forest"));
  assert.deepEqual(tracker.apply(rooms.slice(0, 1), true).map((terrain) => terrain?.kind), ["grass"]);
  assert.deepEqual(tracker.apply(rooms, false).map((terrain) => terrain?.kind), ["grass", "forest"]);
});

test("arrival descriptions allow occupants and ignore ordinary looks", () => {
  const arrival = parseQuickDescription(
    'You arrive at the public baths. A constable is here. You are facing east. You see a <font color="blue">forest</font> to the east.',
  );
  assert.deepEqual(arrival.description, { current: "public baths", neighbors: { east: "forest" } });
  assert.deepEqual(parseQuickDescription("You are at a stone road. You are facing east. You see a river to the east."),
    { description: null, pending: "" });
});

test("split and consecutive arrivals use the latest complete arrival", () => {
  const first = parseQuickDescription("You arrive at a grassy field. A constable is here. You are facing east. You see a forest to");
  assert.equal(first.description, null);
  const completed = parseQuickDescription(first.pending + " the east.");
  assert.deepEqual(completed.description, { current: "grassy field", neighbors: { east: "forest" } });

  const next = parseQuickDescription(first.pending + " You arrive at a stone road. You are facing east. You see a river to the east.");
  assert.deepEqual(next.description, { current: "stone road", neighbors: { east: "river" } });
});

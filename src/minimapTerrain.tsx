export type MapDirection =
  | "north" | "northeast" | "east" | "southeast"
  | "south" | "southwest" | "west" | "northwest";

export type QuickDescription = {
  current: string;
  neighbors: Partial<Record<MapDirection, string>>;
};

export type TerrainKind =
  | "grass" | "forest" | "water" | "bank" | "cobble" | "roof" | "dirt" | "hill" | "bridge"
  | "door" | "grave" | "pit" | "rubble" | "sand" | "snow" | "swamp" | "bath" | "tunnel"
  | "interior" | "stone" | "wood" | "generic";

export type Terrain = { kind: TerrainKind; fill: string };

const mapDirections: MapDirection[] = [
  "north", "northeast", "east", "southeast", "south", "southwest", "west", "northwest",
];

function decodeEntity(entity: string) {
  const body = entity.slice(1, -1).toLowerCase();
  if (body.startsWith("#x")) return String.fromCharCode(parseInt(body.slice(2), 16));
  if (body.startsWith("#")) return String.fromCharCode(parseInt(body.slice(1), 10));
  return ({ amp: "&", lt: "<", gt: ">", quot: "\"", apos: "'", nbsp: " " } as Record<string, string>)[body] ?? entity;
}

function toPlainText(text: string) {
  return text
    .replace(/<[^>]*>/g, "")
    .replace(/&(?:[a-z]+|#\d+|#x[\da-f]+);/gi, decodeEntity)
    .replace(/\s+/g, " ");
}

function cleanRoomName(raw: string) {
  return raw
    .replace(/^[\s,;]*(?:and\s+)?/i, "")
    .replace(/^(?:an?|the|some)\s+/i, "")
    .replace(/\.\s.*$/, "")
    .replace(/[\s,;.]+$/, "")
    .trim();
}

const directionMarkerPattern = /\bto the (northeast|northwest|southeast|southwest|north|south|east|west)\b/g;
const arrivalPattern = /\b(?:You arrive at|You are at)\s+(.{1,200}?)\.\s+You are facing\s+\w+\./gi;

// Parses "You arrive at X. You are facing east. You see a Y to the north, ..." from game text.
// `pending` is the unparsed tail to prepend to the next chunk when the description may be split.
export function parseQuickDescription(text: string): { description: QuickDescription | null; pending: string } {
  const plain = toPlainText(text);
  let last: RegExpExecArray | null = null;
  for (const match of plain.matchAll(arrivalPattern)) last = match;
  if (!last) {
    const start = plain.search(/\b(?:You arrive at|You are at)\s/);
    return { description: null, pending: start >= 0 ? plain.slice(start, start + 2000) : "" };
  }

  const rest = plain.slice(last.index + last[0].length);
  if (/^\s*You see\s/.test(rest) && !/^\s*You see\s.+?\.(?:\s|$)/.test(rest)) {
    return { description: null, pending: plain.slice(last.index, last.index + 2000) };
  }

  const neighbors: Partial<Record<MapDirection, string>> = {};
  const seeMatch = /^\s*You see\s+(.+?)\.(?=\s|$)/.exec(rest);
  if (seeMatch) {
    const clause = seeMatch[1];
    let previousEnd = 0;
    let currentName = "";
    for (const marker of clause.matchAll(directionMarkerPattern)) {
      const gap = clause.slice(previousEnd, marker.index).replace(/^[\s,;]*(?:and\s+)?/i, "");
      if (gap.trim()) currentName = cleanRoomName(gap);
      if (currentName) neighbors[marker[1] as MapDirection] = currentName;
      previousEnd = marker.index + marker[0].length;
    }
  }
  return { description: { current: cleanRoomName(last[1]), neighbors }, pending: "" };
}

type RoomBox = { x: number; y: number; size: number; color: string };

const edgeTolerance = 0.5;
const same = (a: number, b: number) => Math.abs(a - b) <= edgeTolerance;
const overlaps = (aStart: number, aSize: number, bStart: number, bSize: number) =>
  Math.min(aStart + aSize, bStart + bSize) - Math.max(aStart, bStart) > edgeTolerance;

// Rooms are squares on a shared grid: cardinal neighbours share part of a side, diagonal neighbours share a corner.
export function findNeighborRooms(rooms: RoomBox[]): Record<MapDirection, number[]> {
  const result = Object.fromEntries(mapDirections.map((direction) => [direction, [] as number[]])) as Record<MapDirection, number[]>;
  const currentIndex = rooms.findIndex((room) => room.color.toLowerCase() === "#ff0000");
  if (currentIndex < 0) return result;
  const c = rooms[currentIndex];
  rooms.forEach((o, index) => {
    if (index === currentIndex) return;
    const touchesEast = same(o.x, c.x + c.size);
    const touchesWest = same(o.x + o.size, c.x);
    const touchesSouth = same(o.y, c.y + c.size);
    const touchesNorth = same(o.y + o.size, c.y);
    if (touchesEast && overlaps(c.y, c.size, o.y, o.size)) result.east.push(index);
    else if (touchesWest && overlaps(c.y, c.size, o.y, o.size)) result.west.push(index);
    else if (touchesSouth && overlaps(c.x, c.size, o.x, o.size)) result.south.push(index);
    else if (touchesNorth && overlaps(c.x, c.size, o.x, o.size)) result.north.push(index);
    else if (touchesEast && touchesNorth) result.northeast.push(index);
    else if (touchesEast && touchesSouth) result.southeast.push(index);
    else if (touchesWest && touchesSouth) result.southwest.push(index);
    else if (touchesWest && touchesNorth) result.northwest.push(index);
  });
  return result;
}

const baseFills: Record<TerrainKind, string> = {
  grass: "#5b9a45",
  forest: "#2d6a3a",
  water: "#3d76b4",
  bank: "#7f9b63",
  cobble: "#8a8d90",
  roof: "#a4553a",
  dirt: "#9a7650",
  hill: "#8b7d5a",
  bridge: "#8a6a43",
  door: "#8b5a2b",
  grave: "#5d6761",
  pit: "#3b3633",
  rubble: "#77706a",
  sand: "#cdb77c",
  snow: "#dfe9ef",
  swamp: "#566b3f",
  bath: "#4fa3b0",
  tunnel: "#6d7073",
  interior: "#a58b66",
  stone: "#85888b",
  wood: "#8a6a43",
  generic: "#8f9694",
};

// Kinds whose colour may be refined by colour words such as "red cobblestone" or "dark brown stone".
const tintableKinds = new Set<TerrainKind>(["cobble", "roof", "door", "tunnel", "interior", "stone", "wood", "generic"]);

const colorWords: Record<string, string> = {
  red: "#b5453a", crimson: "#a8283a", scarlet: "#c2392e", ruby: "#a3203a", orange: "#cc7a32",
  yellow: "#cfc04a", gold: "#c9a43a", golden: "#c9a43a", green: "#4f9a4c", blue: "#3f6fb5",
  teal: "#3f9a9a", purple: "#7d4fa0", violet: "#7d4fa0", pink: "#cf8fa3", brown: "#805a38",
  tan: "#b79c72", beige: "#cdbf9b", cream: "#e3d9b8", ivory: "#e8e2cc", white: "#e8e8e2",
  grey: "#8d9092", gray: "#8d9092", black: "#2e2e30", silver: "#b8bcc0", bronze: "#a8733a",
  ochre: "#c08a2e",
};

const colorWordPattern = new RegExp(`\\b(?:(dark|light|pale|deep)\\s+)?(${Object.keys(colorWords).join("|")})\\b`);

function shade(hex: string, modifier: string | undefined) {
  if (!modifier) return hex;
  const channels = [1, 3, 5].map((offset) => parseInt(hex.slice(offset, offset + 2), 16));
  const adjusted = channels.map((value) => {
    if (modifier === "dark" || modifier === "deep") return value * 0.65;
    return value + (255 - value) * (modifier === "pale" ? 0.5 : 0.35);
  });
  return `#${adjusted.map((value) => Math.round(value).toString(16).padStart(2, "0")).join("")}`;
}

// Only the head noun phrase decides the terrain: "oak door to a stone building" is a door.
const headSplitPattern = /(?<!paved)\s+with\s|\s(?:to an?|to the|through which|bearing|bound|decorated|worked|studded|set into|made of|made from|in which|ending in|covered in|adjoining|housing|faced|circling|atop|up|down)\s/;

const terrainRules: [RegExp, TerrainKind][] = [
  [/\b(?:bank|banks|riverbank|shore|shoreline)\b/, "bank"],
  [/\briver ?walk\b/, "cobble"],
  [/\btow path\b/, "dirt"],
  [/\b(?:clearing|field|fields|meadow|grassland|grassy|grass|lawn|pasture)\b/, "grass"],
  [/\b(?:door|doors|double-doors|doorway|gate|archway|arch|portal|curtain)\b/, "door"],
  [/\b(?:bath|baths|bathhouse|tepidarium|frigidarium|caldarium)\b/, "bath"],
  [/\b(?:river|stream|creek|lake|pond|sea|ocean|brook|canal|moat|water|waterfall|fountain)\b/, "water"],
  [/\b(?:bridge|pier|jetty|dock|boardwalk|wharf|platform|planks?|stairs?|steps)\b/, "bridge"],
  [/\b(?:forest|forested|wooded|woods|woodland|grove|thicket|jungle|trees?|orchard)\b/, "forest"],
  [/\b(?:slope|foothills?|mountainside|mountain|hills?|hilly|incline|decline|ramp|cliff|crag|ridge|bluff)\b/, "hill"],
  [/\b(?:grave|graves|graveyard|burial|mausoleum|cemetery|tomb|crypt|ustrinium)\b/, "grave"],
  [/\broof\b/, "roof"],
  [/\b(?:cobble|cobbled|cobblestone|flagstones?|paved|brick|pavement|tiled?)\b/, "cobble"],
  [/\b(?:dirt|mud|muddy|soggy|dusty|trail|trodden|lane|rutted|wagon|paths?|pathway|track|yard)\b/, "dirt"],
  [/\b(?:road|street|avenue|alley|plaza|forum|square|courtyard|walkway|crossroads|intersection|promenade|boulevard|sidewalk|corner)\b/, "cobble"],
  [/\b(?:pit|hole|depression|shaft|chasm|abyss)\b/, "pit"],
  [/\b(?:ruins?|rubble|debris|refuse|foundation|ash|burnt|burned|wreckage|remains|pile|ditch|beams)\b/, "rubble"],
  [/\b(?:sand|sandy|desert|dunes?|beach)\b/, "sand"],
  [/\b(?:snow|snowy|ice|icy|frozen|glacier)\b/, "snow"],
  [/\b(?:swamp|marsh|bog|mire|fen)\b/, "swamp"],
  [/\b(?:hallway|hall|passage|passageway|passageways|corridor|tunnel|cave|cavern|burrow)\b(?=.*\b(?:stone|rock|striated)\b)/, "tunnel"],
  [/\b(?:room|rooms|hall|hallway|passage|passageway|passageways|corridor|office|kitchen|bar|alcove|entryway|entrance|common|gathering|building|warehouse|structure|shop|emporium|insula|tower|shrine|stall|bleachers|bench|area|space|quarters|chamber|lobby|shack|shed|stable|booth|house|lean-to)\b/, "interior"],
  [/\b(?:rock|rocks|rocky|stone|boulder|marble|granite|slate)\b/, "stone"],
  [/\b(?:wood|wooden|timber|oak|pine|walnut)\b/, "wood"],
];

export function classifyTerrain(name: string): Terrain {
  const lower = name.toLowerCase();
  const head = lower.split(headSplitPattern)[0];
  let kind: TerrainKind = terrainRules.find(([pattern]) => pattern.test(head))?.[1] ?? "generic";
  if (kind === "grass" && /\b(?:dusty|rocky|barren|burnt|burned|bare|dirt)\b/.test(head)) kind = "dirt";
  if (kind === "bridge" && /\b(?:stone|marble|brick|masoned)\b/.test(head)) {
    return { kind, fill: "#8f8e88" };
  }

  const word = tintableKinds.has(kind) ? colorWordPattern.exec(head) : null;
  const fill = word ? shade(colorWords[word[2]], word[1]) : baseFills[kind];
  return { kind, fill };
}

export function assignRoomTerrain(rooms: RoomBox[], description: QuickDescription | null): (Terrain | null)[] {
  const terrains: (Terrain | null)[] = rooms.map(() => null);
  if (!description) return terrains;
  const currentIndex = rooms.findIndex((room) => room.color.toLowerCase() === "#ff0000");
  if (currentIndex < 0) return terrains;

  if (description.current) terrains[currentIndex] = classifyTerrain(description.current);
  const neighborRooms = findNeighborRooms(rooms);
  for (const direction of mapDirections) {
    const name = description.neighbors[direction];
    if (!name) continue;
    const terrain = classifyTerrain(name);
    neighborRooms[direction].forEach((index) => { terrains[index] = terrain; });
  }
  return terrains;
}

const patternByKind: Partial<Record<TerrainKind, string>> = {
  grass: "grass", forest: "forest", water: "water", bank: "bank", cobble: "cobble", roof: "cobble",
  dirt: "dirt", hill: "hill", bridge: "plank", door: "door", grave: "grave", pit: "pit",
  rubble: "rubble", sand: "dots", snow: "dots", swamp: "swamp", bath: "tiles", tunnel: "stone",
  interior: "plank", stone: "stone", wood: "plank",
};

export function terrainPatternId(kind: TerrainKind) {
  const pattern = patternByKind[kind];
  return pattern ? `minimap-terrain-${pattern}` : null;
}

// Neutral translucent markings so the room's own fill colour shows through.
export function MiniMapTerrainDefs() {
  const light = "#ffffff";
  const dark = "#000000";
  return <defs>
    <pattern id="minimap-terrain-grass" width="6" height="6" patternUnits="userSpaceOnUse">
      <path d="M1.5 5L1.5 3M1.5 5L.7 3.4M1.5 5L2.3 3.4M4.5 2.5L4.5 .8M4.5 2.5L3.9 1.2M4.5 2.5L5.1 1.2" stroke="#e3f6c0" strokeOpacity=".7" strokeWidth=".5" strokeLinecap="round" fill="none" />
    </pattern>
    <pattern id="minimap-terrain-forest" width="8" height="8" patternUnits="userSpaceOnUse">
      <circle cx="2.6" cy="2.8" r="2.3" fill="#0d3a1c" fillOpacity=".45" />
      <circle cx="2.2" cy="2.3" r="1" fill="#b6e5a0" fillOpacity=".3" />
      <circle cx="6.4" cy="6.6" r="1.9" fill="#0d3a1c" fillOpacity=".4" />
      <circle cx="6.1" cy="6.2" r=".8" fill="#b6e5a0" fillOpacity=".3" />
    </pattern>
    <pattern id="minimap-terrain-water" width="8" height="5" patternUnits="userSpaceOnUse">
      <path d="M0 2.5Q2 .8 4 2.5T8 2.5" stroke="#dcefff" strokeOpacity=".55" strokeWidth=".6" fill="none" />
    </pattern>
    <pattern id="minimap-terrain-bank" width="9" height="7" patternUnits="userSpaceOnUse">
      <path d="M0 1.8Q2.2 .4 4.5 1.8T9 1.8" stroke="#dcefff" strokeOpacity=".5" strokeWidth=".5" fill="none" />
      <circle cx="2" cy="5" r=".55" fill={dark} fillOpacity=".3" />
      <circle cx="6.4" cy="4.4" r=".5" fill={dark} fillOpacity=".25" />
    </pattern>
    <pattern id="minimap-terrain-cobble" width="8" height="8" patternUnits="userSpaceOnUse">
      <g fill="none" stroke={dark} strokeOpacity=".3" strokeWidth=".45">
        <rect x=".4" y=".4" width="3.2" height="3.2" rx=".8" />
        <rect x="4.4" y=".4" width="3.2" height="3.2" rx=".8" />
        <rect x="2.4" y="4.4" width="3.2" height="3.2" rx=".8" />
        <rect x="-1.6" y="4.4" width="3.2" height="3.2" rx=".8" />
        <rect x="6.4" y="4.4" width="3.2" height="3.2" rx=".8" />
      </g>
    </pattern>
    <pattern id="minimap-terrain-dirt" width="7" height="7" patternUnits="userSpaceOnUse">
      <circle cx="1.5" cy="1.8" r=".55" fill={dark} fillOpacity=".3" />
      <circle cx="5" cy="3.4" r=".45" fill={light} fillOpacity=".25" />
      <circle cx="3" cy="5.6" r=".5" fill={dark} fillOpacity=".25" />
    </pattern>
    <pattern id="minimap-terrain-hill" width="10" height="7" patternUnits="userSpaceOnUse">
      <path d="M1 6Q4 1 7 6M7 6Q8.6 3.4 10 6" stroke={dark} strokeOpacity=".3" strokeWidth=".6" fill="none" />
    </pattern>
    <pattern id="minimap-terrain-plank" width="8" height="4" patternUnits="userSpaceOnUse">
      <path d="M0 0H8M0 2H8M3 0V2M6 2V4" stroke={dark} strokeOpacity=".3" strokeWidth=".45" fill="none" />
    </pattern>
    <pattern id="minimap-terrain-door" width="6" height="8" patternUnits="userSpaceOnUse">
      <path d="M2 0V8M4 0V8" stroke={dark} strokeOpacity=".3" strokeWidth=".5" fill="none" />
    </pattern>
    <pattern id="minimap-terrain-stone" width="8" height="8" patternUnits="userSpaceOnUse">
      <path d="M0 3L3 2L5 4L8 3M3 2L2.5 0M5 4L6 8" stroke={dark} strokeOpacity=".3" strokeWidth=".45" fill="none" />
    </pattern>
    <pattern id="minimap-terrain-rubble" width="8" height="8" patternUnits="userSpaceOnUse">
      <path d="M1 3L3 2L4 4L2 5ZM5 6L7 5L7.5 7L5.5 7.5Z" fill={dark} fillOpacity=".25" />
    </pattern>
    <pattern id="minimap-terrain-pit" width="8" height="8" patternUnits="userSpaceOnUse">
      <circle cx="4" cy="4" r="3" fill="none" stroke={dark} strokeOpacity=".4" strokeWidth=".5" />
      <circle cx="4" cy="4" r="1.4" fill={dark} fillOpacity=".35" />
    </pattern>
    <pattern id="minimap-terrain-grave" width="8" height="8" patternUnits="userSpaceOnUse">
      <path d="M4 1.5V6.5M2.5 3H5.5" stroke={light} strokeOpacity=".4" strokeWidth=".6" fill="none" />
    </pattern>
    <pattern id="minimap-terrain-dots" width="5" height="5" patternUnits="userSpaceOnUse">
      <circle cx="1.2" cy="1.4" r=".45" fill={dark} fillOpacity=".2" />
      <circle cx="3.8" cy="3.6" r=".4" fill={light} fillOpacity=".35" />
    </pattern>
    <pattern id="minimap-terrain-swamp" width="8" height="6" patternUnits="userSpaceOnUse">
      <path d="M2 5V2M1.2 5L1 3M2.8 5L3 3" stroke="#cfe3a6" strokeOpacity=".5" strokeWidth=".4" fill="none" />
      <ellipse cx="6" cy="4" rx="1.6" ry=".7" fill="#2f5d73" fillOpacity=".5" />
    </pattern>
    <pattern id="minimap-terrain-tiles" width="6" height="6" patternUnits="userSpaceOnUse">
      <rect x=".3" y=".3" width="5.4" height="5.4" fill="none" stroke={light} strokeOpacity=".35" strokeWidth=".4" />
    </pattern>
  </defs>;
}

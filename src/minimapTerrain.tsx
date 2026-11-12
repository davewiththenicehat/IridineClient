export type MapDirection =
  | "north" | "northeast" | "east" | "southeast"
  | "south" | "southwest" | "west" | "northwest";

export type QuickDescription = {
  current: string;
  neighbors: Partial<Record<MapDirection, string>>;
};

export type TerrainKind =
  | "grass" | "forest" | "water" | "bank" | "cobble" | "roof" | "dirt" | "hill" | "bridge"
  | "door" | "gate" | "arch" | "grave" | "pit" | "rubble" | "sand" | "snow" | "swamp" | "bath" | "tunnel"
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
  gate: "#8b5a2b",
  arch: "#85888b",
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
const tintableKinds = new Set<TerrainKind>(["cobble", "roof", "door", "gate", "arch", "tunnel", "interior", "stone", "wood", "generic"]);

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
  [/\b(?:door|doors|double-doors|doorway|gates?|archways?|arches|arch|portal|curtain)\b/, "door"],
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
  if (kind === "door") {
    const opening = /\b(?:door|doors|double-doors|doorway|gates?|archways?|arches|arch|portal|curtain)\b/.exec(head)?.[0];
    if (opening?.startsWith("gate")) kind = "gate";
    else if (opening?.startsWith("arch")) kind = "arch";
  }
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

export class RoomTerrainTracker {
  private pending: { description: QuickDescription; receivedAt: number } | null = null;
  private active: QuickDescription | null = null;

  remember(description: QuickDescription, now: number) {
    this.pending = { description, receivedAt: now };
  }

  apply(rooms: RoomBox[], newMessage: boolean, now: number): (Terrain | null)[] {
    if (newMessage) {
      this.active = this.pending && now - this.pending.receivedAt <= 1500 ? this.pending.description : null;
      this.pending = null;
    }
    return assignRoomTerrain(rooms, this.active);
  }
}

const patternByKind: Partial<Record<TerrainKind, string>> = {
  dirt: "dirt", bridge: "plank",
  interior: "plank", wood: "plank",
};

export function terrainPatternId(kind: TerrainKind) {
  const pattern = patternByKind[kind];
  return pattern ? `minimap-terrain-${pattern}` : null;
}

export function MiniMapTerrainOverlay({ kind, x, y, size }: { kind: TerrainKind; x: number; y: number; size: number }) {
  if (kind === "door") {
    return <g transform={`translate(${x + size / 2}, ${y + size / 2}) scale(${size / 10})`} pointerEvents="none">
      <path d="M-2.5 3.5V-2Q0-4.5 2.5-2V3.5ZM0-3.25V3.5" stroke="#000000" strokeOpacity=".7" strokeWidth=".5" fill="none" />
      <circle cx="1.4" cy=".5" r=".4" fill="#ffffff" fillOpacity=".8" />
    </g>;
  }
  if (kind === "arch") {
    return <g transform={`translate(${x + size / 2}, ${y + size / 2}) scale(${size / 10})`} pointerEvents="none">
      <path d="M-3.5 3.5V-.5A3.5 3.5 0 0 1 3.5-.5V3.5H2V-.5A2 2 0 0 0-2-.5V3.5Z"
        fill="#c5c6bf" stroke="#1b1b1b" strokeOpacity=".7" strokeWidth=".35" />
      <path d="M-3.5 1H-2M-3.5 2.3H-2M2 1H3.5M2 2.3H3.5M-3-.5L-1.8 0M-2.6-2.4L-1.4-1.5M0-4V-2.5M2.6-2.4L1.4-1.5M3-.5L1.8 0"
        fill="none" stroke="#333333" strokeOpacity=".65" strokeWidth=".3" />
    </g>;
  }
  if (kind === "gate") {
    return <g transform={`translate(${x + size / 2}, ${y + size / 2}) scale(${size / 10})`} pointerEvents="none">
      <path d="M-3 3.5V-3.5H3V3.5ZM-2-3.5V3.5M0-3.5V3.5M2-3.5V3.5M-3-1.5H3M-3 1.5H3"
        fill="none" stroke="#111111" strokeOpacity=".8" strokeWidth=".45" strokeLinejoin="round" />
      <path d="M-3-3.5V-4M3-3.5V-4" stroke="#111111" strokeOpacity=".8" strokeWidth=".55" />
    </g>;
  }
  if (kind === "pit") {
    return <g transform={`translate(${x + size / 2}, ${y + size / 2}) scale(${size / 10})`} pointerEvents="none">
      <ellipse rx="4" ry="3.3" fill="#000000" fillOpacity=".25" stroke="#ffffff" strokeOpacity=".3" strokeWidth=".35" />
      <ellipse cy=".2" rx="3.1" ry="2.4" fill="#000000" fillOpacity=".45" />
      <ellipse cy=".5" rx="2" ry="1.35" fill="#000000" fillOpacity=".65" />
    </g>;
  }
  if (kind === "roof") {
    const courses = [0, 5, 12, 22, 35, 50, 65, 78, 88, 95, 100];
    return <svg x={x} y={y} width={size} height={size} viewBox="0 0 100 100" pointerEvents="none">
      <g fill="none" stroke="#000000" strokeOpacity=".4" strokeWidth="1.5">
        {courses.slice(1, -1).map((row) => <path key={row} d={`M0 ${row}H100`} />)}
        {courses.slice(0, -1).map((top, row) => {
          const bottom = courses[row + 1];
          const middle = (top + bottom) / 2;
          return <path key={top} d={[-10, 10, 30, 50, 70, 90, 110]
            .map((column) => {
              const start = column + (row % 2 === 0 ? 0 : 10);
              return `M${start} ${top}Q${start - 4} ${middle} ${start} ${bottom}`;
            }).join("")} />;
        })}
      </g>
    </svg>;
  }
  if (kind === "water" || kind === "bank" || kind === "sand") {
    const rows = Math.max(1, Math.min(12, Math.floor(size / (kind === "bank" ? 14 : 10))));
    const waves = Math.max(1, Math.min(8, Math.floor(size / 16)));
    const width = waves * 8;
    const rowHeight = 8;
    return <svg x={x} y={y} width={size} height={size} viewBox={`0 0 ${width} ${rows * rowHeight}`}
      preserveAspectRatio="none" pointerEvents="none">
      {Array.from({ length: rows }, (_, row) => {
        const waveY = row * rowHeight + (kind === "bank" ? 2.8 : kind === "sand" ? 3.1 : 4);
        const wave = Array.from({ length: waves }, (_, column) =>
          `M${column * 8} ${waveY}Q${column * 8 + 2} ${waveY - 1.7} ${column * 8 + 4} ${waveY}T${column * 8 + 8} ${waveY}`,
        ).join("");
        return <g key={row}>
          <path d={wave} stroke={kind === "sand" ? "#000000" : "#dcefff"}
            strokeOpacity={kind === "water" ? ".55" : kind === "bank" ? ".5" : ".35"}
            strokeWidth={kind === "water" ? ".6" : ".5"} fill="none" />
          {kind !== "water" && Array.from({ length: waves }, (_, column) => <g key={column}>
            <circle cx={column * 8 + 2} cy={row * rowHeight + (kind === "sand" ? 5.4 : 6.3)} r={kind === "bank" ? ".55" : ".4"} fill="#000000" fillOpacity=".3" />
            <circle cx={column * 8 + 6.4} cy={row * rowHeight + (kind === "sand" ? 5.2 : 6.1)} r={kind === "bank" ? ".5" : ".4"} fill="#000000" fillOpacity=".25" />
          </g>)}
        </g>;
      })}
    </svg>;
  }
  if (kind === "cobble") {
    const rows = Math.max(1, Math.min(16, Math.floor(size / 8)));
    const columns = Math.max(1, Math.min(16, Math.floor(size / 8)));
    return <svg x={x} y={y} width={size} height={size} viewBox={`0 0 ${columns * 4} ${rows * 4}`} pointerEvents="none">
      {Array.from({ length: rows }, (_, row) => {
        const rowColumns = Math.max(1, columns - row % 2);
        const offset = (columns - rowColumns) * 2;
        return Array.from({ length: rowColumns }, (_, column) =>
          <rect key={`${row}-${column}`} x={offset + column * 4 + .4} y={row * 4 + .4} width="3.2" height="3.2" rx=".8"
            fill="none" stroke="#000000" strokeOpacity=".3" strokeWidth=".45" />,
        );
      })}
    </svg>;
  }
  if (kind === "grass" || kind === "forest" || kind === "swamp" || kind === "grave"
    || kind === "hill" || kind === "stone" || kind === "tunnel"
    || kind === "snow" || kind === "bath" || kind === "rubble") {
    const count = Math.max(1, Math.min(8, Math.floor(size / 16)));
    return <svg x={x} y={y} width={size} height={size} viewBox={`0 0 ${count * 8} ${count * 8}`} pointerEvents="none">
      {Array.from({ length: count * count }, (_, index) => (
        <g key={index} transform={`translate(${index % count * 8}, ${Math.floor(index / count) * 8})`}>
          {kind === "grass" && <path d="M2.5 6V2.5M2.5 6L1 3.5M2.5 6L4 3.5M6 4V1.5M6 4L5 2.5M6 4L7 2.5"
            stroke="#e3f6c0" strokeOpacity=".8" strokeWidth=".55" strokeLinecap="round" fill="none" />}
          {kind === "forest" && <>
            <path d="M4 5V7.3M3.3 7.3H4.7" fill="none" stroke="#e1c89d" strokeOpacity=".9" strokeWidth=".7" strokeLinecap="round" />
            <path d="M1.3 4.2Q.7 2.6 2.3 2Q2.7 .6 4 .8Q5.4 .6 5.8 2Q7.4 2.6 6.7 4.2Q6.3 5.4 4.9 5.2Q4 5.9 3.1 5.2Q1.7 5.4 1.3 4.2Z"
              fill="#0d3a1c" fillOpacity=".8" stroke="#b6e5a0" strokeOpacity=".7" strokeWidth=".4" />
          </>}
          {kind === "swamp" && <>
            <path d="M2 6V3M1.2 6L1 4M2.8 6L3 4" stroke="#cfe3a6" strokeOpacity=".5" strokeWidth=".4" fill="none" />
            <ellipse cx="6" cy="5" rx="1.6" ry=".7" fill="#2f5d73" fillOpacity=".5" />
          </>}
          {kind === "grave" && <>
            <path d="M2 7V3a2 2 0 0 1 4 0v4Z" fill="#c4c9c1" fillOpacity=".85" stroke="#000000" strokeOpacity=".6" strokeWidth=".35" />
            <path d="M4 2.8V5.8M3 3.8H5" stroke="#000000" strokeOpacity=".75" strokeWidth=".45" fill="none" />
          </>}
          {kind === "hill" && <path d="M.6 6Q3.1 1 5.5 6M5 6Q6.3 3.6 7.4 6"
            stroke="#000000" strokeOpacity=".3" strokeWidth=".6" strokeLinecap="round" fill="none" />}
          {(kind === "stone" || kind === "tunnel") && <path d="M.8 2L1.7 .8L3.7 1L4.5 2.4L3.7 3.6L1.6 3.8L.6 3ZM4.5 5.3L5.5 4.2L7 4.5L7.5 6L6.7 7.2L4.9 7L4 6.2Z"
            fill="#ffffff" fillOpacity=".15" stroke="#000000" strokeOpacity=".5" strokeWidth=".45" strokeLinejoin="round" />}
          {kind === "rubble" && <path d="M1 3L3 2L4 4L2 5ZM5 6L7 5L7.5 7L5.5 7.5Z" fill="#000000" fillOpacity=".25" />}
          {kind === "snow" && <path d="M4 1V7M1.4 2.5L6.6 5.5M1.4 5.5L6.6 2.5"
            stroke="#63859c" strokeOpacity=".75" strokeWidth=".6" strokeLinecap="round" fill="none" />}
          {kind === "bath" && <rect x=".4" y=".4" width="7.2" height="7.2" fill="none" stroke="#ffffff" strokeOpacity=".35" strokeWidth=".4" />}
        </g>
      ))}
    </svg>;
  }
  const pattern = terrainPatternId(kind);
  return pattern ? <rect x={x} y={y} width={size} height={size} fill={`url(#${pattern})`} pointerEvents="none" /> : null;
}

// Neutral translucent markings so the room's own fill colour shows through.
export function MiniMapTerrainDefs() {
  const light = "#ffffff";
  const dark = "#000000";
  const patternScale = "scale(2)";
  return <defs>
    <pattern id="minimap-terrain-dirt" width="7" height="7" patternUnits="userSpaceOnUse" patternTransform={patternScale}>
      <circle cx="1.5" cy="1.8" r=".55" fill={dark} fillOpacity=".3" />
      <circle cx="5" cy="3.4" r=".45" fill={light} fillOpacity=".25" />
      <circle cx="3" cy="5.6" r=".5" fill={dark} fillOpacity=".25" />
    </pattern>
    <pattern id="minimap-terrain-plank" width="8" height="4" patternUnits="userSpaceOnUse" patternTransform={patternScale}>
      <path d="M0 0H8M0 2H8M3 0V2M6 2V4" stroke={dark} strokeOpacity=".5" strokeWidth=".45" fill="none" />
      <path d="M.5 1H2.5M4 1H7M1 3H5" stroke={light} strokeOpacity=".3" strokeWidth=".25" fill="none" />
    </pattern>
  </defs>;
}

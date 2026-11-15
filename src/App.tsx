import { memo, useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type PointerEvent, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { WebviewWindow } from "@tauri-apps/api/webviewWindow";
import { open as openFileDialog, save as saveFileDialog } from "@tauri-apps/plugin-dialog";
import { MiniMapTerrainDefs, MiniMapTerrainOverlay, RoomTerrainTracker, parseQuickDescription, type Terrain } from "./minimapTerrain";
import { matchesAutomationCharacter } from "./automationCharacter";
import { calculateSkillStatistics, skillSets, type SkillStatistic, type SuccessComparison } from "./skillStatistics";
import { SyncWindow } from "./SyncUI";
import "./App.css";
import "./SyncUI.css";

type ReplayProgress = {
  fileIndex: number;
  filesTotal: number;
  fileName: string;
  lines: number;
  recordsWritten: number;
};

type ReplaySummary = {
  files: number;
  lines: number;
  actions: number;
  combatOffensive: number;
  combatDefensive: number;
  noncombat: number;
  other: number;
  errors: string[];
  durationMs: number;
};

type LineKind = "system" | "command" | "game" | "error";

type InputMode = "command" | "username" | "password";

type OutputLine = {
  id: number;
  timestamp_ms: number;
  kind: LineKind;
  text: string;
};

type ConnectionStatus = {
  connected: boolean;
  host: string;
  port: number;
  message: string;
  input_mode: InputMode;
};

type CommandResult = {
  text: string;
  input_mode: InputMode;
  echo_command: boolean;
  command_id: string | null;
};

type ServerOutput = {
  text: string;
  input_mode: InputMode | null;
};

type ClientCommandRequest = {
  command: string;
  source: string;
  reason: string;
};

type RawStreamEvent = {
  id: number;
  direction: "Receive" | "Send";
  text: string;
  timestamp_ms: number;
  command_id: string | null;
};

type AuditEvent = {
  id: string;
  timestamp_ms: number;
  event_type: string;
  source: string;
  reason: string;
  command_id: string | null;
  details: Record<string, unknown>;
};

type ActionRecord = {
  id: string;
  commandId: string;
  character: string | null;
  actionName: string;
  actionType: string;
  command: string;
  sentAtMs: number;
  busyStartedAtMs: number | null;
  busyEndedAtMs: number | null;
  busyDurationMs: number | null;
  postAttackMomentum?: number | null;
  skillRanks?: number | null;
  encumbrance: string | null;
  fatigue: number | null;
  health: number | null;
  healthMax: number | null;
  healthPoints: number | null;
  hydrationCondition: string | null;
  lighting: string | null;
  position: string | null;
  satiation: string | null;
  stance: string | null;
  stunned: boolean | null;
  target?: string | null;
  wieldedItems: Record<string, string>;
  fatigueAfter?: number | null;
  outcome: {
    success: number | null;
    roll: number | null;
    hit: boolean | null;
    action: string | null;
    damage: { damage: string; location: string | null }[];
    crit: boolean;
    causedBleeding?: boolean | null;
    causedStun: boolean;
    causedKnockdown: boolean;
    triggeredCo?: boolean | null;
    brokeBone: boolean;
  };
  events: string[];
  status: string;
};

type CharacterState = {
  name: string;
  offensive_color: string | null;
  health_current: number | null;
  health_max: number | null;
  health_percent: number | null;
  fatigue_percent: number | null;
  satiation_status: string | null;
  encumbrance_status: string | null;
  lighting: string | null;
  load_lbs: number | null;
  attributes: Record<string, string>;
  held_items: Record<string, string>;
  wielded_items: Record<string, string>;
  handed: string | null;
  fatigue_condition: string | null;
  satiation_condition: string | null;
  hydration_condition: string | null;
  encumbrance_condition: string | null;
  wound_condition: string | null;
  combat_condition: string | null;
  stance: string | null;
  busy: boolean | null;
  position: string | null;
  stunned: boolean | null;
  combat: boolean | null;
  target: string | null;
  room: string | null;
  skills: Record<string, string>;
  skills_response: string[];
  stats_response: string[];
  condition_response: string[];
  inhand_response: string[];
  weight_response: string[];
  state_confidence: Record<string, string>;
  last_updated_ms: number | null;
};

type ParserEvent = {
  id: string;
  timestamp_ms: number;
  event_type: string;
  character: string | null;
  confidence: string;
  correction: boolean;
  message: string;
  data: Record<string, unknown>;
};

type ParserSnapshot = {
  active_character: string | null;
  characters: CharacterState[];
  events: ParserEvent[];
  pending_capture: string | null;
};

type LoggingSettings = {
  raw_enabled: boolean;
  screen_enabled: boolean;
  raw_timestamps: boolean;
  screen_timestamps: boolean;
  raw_folder: string;
  screen_folder: string;
};

type CompassDirection = "north" | "northeast" | "east" | "southeast" | "south" | "southwest" | "west" | "northwest" | "up" | "down";

const compassDirections: { id: CompassDirection; label: string; short: string }[] = [
  { id: "north", label: "North", short: "N" },
  { id: "northeast", label: "Northeast", short: "NE" },
  { id: "east", label: "East", short: "E" },
  { id: "southeast", label: "Southeast", short: "SE" },
  { id: "south", label: "South", short: "S" },
  { id: "southwest", label: "Southwest", short: "SW" },
  { id: "west", label: "West", short: "W" },
  { id: "northwest", label: "Northwest", short: "NW" },
  { id: "up", label: "Up", short: "U" },
  { id: "down", label: "Down", short: "D" },
];

type CompassExits = Record<CompassDirection, boolean>;
type MapRoom = { x: number; y: number; size: number; color: string };
type MapExit = { x: number; y: number; direction: string; open: boolean };

const MAX_OUTPUT_LINES = 1000;
const MAX_RAW_STREAM_EVENTS = 1000;
const MOMENTUM_STATUS_TIMEOUT_MS = 2 * 60 * 1000;
const momentumBuildingCommands = new Set([
  "offchop", "ofch", "ofcht",
  "offpivot", "ofpit",
  "rotchop", "roch", "rocht",
  "offcrush", "ofcrt",
  "onslaught", "onsl",
  "pollsmash", "posm",
]);

const roomRecordPattern = /(-?\d+),(-?\d+),(\d+),(#[\da-f]+),(\d+(?:\.\d+)?)/gi;
const exitRecordPattern = /(-?\d+),(-?\d+),(\w+),(\d+),?/gi;

function isMomentumBuildingCommand(command: string) {
  const alias = command.trim().split(/\s+/, 1)[0]?.toLowerCase();
  return alias !== undefined && momentumBuildingCommands.has(alias);
}

function getMomentumUpdates(text: string): (number | "spend")[] {
  const plainText = new DOMParser().parseFromString(text, "text/html").body.textContent ?? text;
  const patterns: { pattern: RegExp; value: number | "spend" }[] = [
    { pattern: /you feel the weight of your axes settle into an alternating rhythm/i, value: 1 },
    { pattern: /the heavy axe heads swing smoothly into a continuous rotation/i, value: 2 },
    { pattern: /the rotational cadence quickens, your shoulders driving each recovery/i, value: 3 },
    { pattern: /centrifugal force pulls your strikes forward in rapid, heavy succession/i, value: 4 },
    { pattern: /your axes flow in a seamless, relentless cycle of momentum/i, value: 5 },
    { pattern: /you exhaust the rotational momentum of your axes, settling back into balance/i, value: 0 },
    { pattern: /you channel the momentum of your axes into the strike, releasing the rotational build/i, value: "spend" },
  ];
  return patterns
    .flatMap(({ pattern, value }) => {
      const match = pattern.exec(plainText);
      return match ? [{ index: match.index, value }] : [];
    })
    .sort((left, right) => left.index - right.index)
    .map(({ value }) => value);
}

const emptyCompassExits = (): CompassExits => ({
  north: false, northeast: false, east: false, southeast: false,
  south: false, southwest: false, west: false, northwest: false,
  up: false, down: false,
});

function parseSkoot7(text: string): CompassExits | null {
  if (!/^\s*SKOOT\s+7\b/i.test(text)) return null;

  const exits = emptyCompassExits();
  const directionNames: Record<string, CompassDirection> = {
    n: "north", ne: "northeast", e: "east", se: "southeast", s: "south",
    sw: "southwest", w: "west", nw: "northwest", u: "up", d: "down",
    north: "north", northeast: "northeast", east: "east", southeast: "southeast",
    south: "south", southwest: "southwest", west: "west", northwest: "northwest",
    up: "up", down: "down",
  };

  // SKOOT 7 is a comma-separated stream of direction,show|hide pairs.
  for (const match of text.matchAll(/,?([a-z]+)\s*,\s*(show|hide)\b/gi)) {
    const direction = directionNames[match[1].toLowerCase()];
    if (direction) exits[direction] = match[2].toLowerCase() === "show";
  }

  return exits;
}

type MapSkootKind = "room" | "exit";
type MapSkootEvent = { kind: MapSkootKind; append: boolean; text: string };

// A continuation of a split SKOOT 6/10 message: one unbroken token of record characters.
const skootFragmentPattern = /^[-\w#.]*(?:,[-\w#.]*)+$/;

function filterServerText(text: string, previousKind: MapSkootKind | null = null) {
  const visibleLines: string[] = [];
  let compassExits: CompassExits | null = null;
  const mapEvents: MapSkootEvent[] = [];
  let lastKind = previousKind;
  for (const line of text.split(/\r\n|\r|\n/)) {
    if (/^\s*SKOOT\s+[89]\b/i.test(line)) continue;

    const skoot7 = parseSkoot7(line);
    if (skoot7) compassExits = skoot7;
    else if (/^\s*SKOOT\s+6\b/i.test(line)) {
      lastKind = "room";
      mapEvents.push({ kind: "room", append: false, text: line });
    } else if (/^\s*SKOOT\s+10\b/i.test(line)) {
      lastKind = "exit";
      mapEvents.push({ kind: "exit", append: false, text: line });
    } else {
      const trimmed = line.trim();
      roomRecordPattern.lastIndex = 0;
      const hasRoomRecord = roomRecordPattern.test(line);
      roomRecordPattern.lastIndex = 0;
      exitRecordPattern.lastIndex = 0;
      const hasExitRecord = exitRecordPattern.test(line);
      exitRecordPattern.lastIndex = 0;
      const isFragment = skootFragmentPattern.test(trimmed);
      if (lastKind && isFragment) {
        mapEvents.push({ kind: lastKind, append: true, text: trimmed });
      } else if (hasRoomRecord || hasExitRecord) {
        lastKind = hasRoomRecord ? "room" : "exit";
        mapEvents.push({ kind: lastKind, append: true, text: line });
      } else {
        if (trimmed) lastKind = null;
        visibleLines.push(line);
      }
    }
  }
  return { visibleText: visibleLines.join("\n"), compassExits, mapEvents, lastKind };
}

const CYCLE_SKIP_MAX_LINES = 40;

// Hides the "Previous Week Info:" block of @cycle output. The block can span stream chunks,
// so skipping state is carried between calls.
function filterCycleText(text: string, skipState: { skipping: boolean; skipped: number }) {
  const kept: string[] = [];
  for (const line of text.split("\n")) {
    const plain = line.replace(/<[^>]*>/g, "").trim();
    if (!skipState.skipping && /^Previous Week Info:/i.test(plain)) {
      skipState.skipping = true;
      skipState.skipped = 0;
    }
    if (skipState.skipping) {
      skipState.skipped += 1;
      if (/^Previous Total Actions Used:/i.test(plain) || skipState.skipped > CYCLE_SKIP_MAX_LINES) {
        skipState.skipping = false;
      }
      continue;
    }
    kept.push(line);
  }
  return kept.join("\n");
}

function parseMapRooms(payload: string): MapRoom[] {
  const rooms: MapRoom[] = [];
  for (const match of payload.matchAll(roomRecordPattern)) {
    rooms.push({ x: Number(match[1]), y: Number(match[2]), size: Number(match[3]), color: match[4] });
  }
  return rooms;
}

function parseMapExits(payload: string): MapExit[] {
  const exits: MapExit[] = [];
  for (const match of payload.matchAll(exitRecordPattern)) {
    exits.push({ x: Number(match[1]), y: Number(match[2]), direction: match[3].toLowerCase(), open: match[4] === "1" });
  }
  return exits;
}

function isCommunicationText(text: string) {
  const normalizedText = text
    .replace(/&(?:amp;)?quot;|&#0*34;|&#x0*22;/gi, "\"")
    .replace(/&lt;/gi, "<")
    .replace(/&gt;/gi, ">")
    .trim()
    .replace(/^<\s*(you\s+think\s+aloud:[\s\S]*)\s*>$/i, "$1");
  return /^(?:<[^>\r\n]*\bOOC\s*>\s*[^:\r\n]+,\s*["“]|<[^>\r\n]*\bthinks aloud:|you\s+think\s+aloud:|you\s+(?:say|ask|tell|whisper|shout|yell)(?:\s+(?:to\s+)?[^,\r\n]+)?\s*,\s*["“]|[^:\r\n]{1,160}\s+(?:says|asks|exclaims|whispers|shouts|yells|yell|tells)(?:\s+(?:to\s+)?[^,\r\n"“]{1,80})?,\s*["“]|you send the thought\b|you feel .+\bthink\b|a rumor is circulating around:)/i.test(normalizedText);
}

function mergeRawStreamEvents(...collections: RawStreamEvent[][]) {
  const events = new Map<number, RawStreamEvent>();
  collections.flat().forEach((event) => events.set(event.id, event));
  return [...events.values()]
    .sort((a, b) => a.id - b.id)
    .slice(-MAX_RAW_STREAM_EVENTS);
}

function splitCommunicationText(text: string) {
  const transcriptLines: string[] = [];
  const communications: string[] = [];

  for (const line of text.split(/(\r\n|\r|\n)/)) {
    if (/^(?:\r\n|\r|\n)$/.test(line)) {
      transcriptLines.push(line);
      continue;
    }

    const communicationCount = communications.length;
    const normalizedLine = line
      .replace(/<\/font>(\s*)<\/font>/gi, "</font>$1")
      .replace(/<\/pre>/gi, "<br />");
    const document = new DOMParser().parseFromString(normalizedLine, "text/html");
    const transcript = document.createElement("div");

    const serialize = (node: Node) => {
      const wrapper = document.createElement("div");
      wrapper.append(node.cloneNode(true));
      return wrapper.innerHTML;
    };

    const retainNonCommunication = (node: Node): Node | null => {
      if (isCommunicationText(node.textContent ?? "")) {
        communications.push(serialize(node));
        return null;
      }
      if (node.nodeType === Node.TEXT_NODE) return node.cloneNode();

      const clone = node.cloneNode(false);
      for (const child of Array.from(node.childNodes)) {
        const retainedChild = retainNonCommunication(child);
        if (retainedChild) clone.appendChild(retainedChild);
      }
      return clone;
    };

    for (const node of Array.from(document.body.childNodes)) {
      const retained = retainNonCommunication(node);
      if (retained) transcript.appendChild(retained);
    }
    transcriptLines.push(communications.length === communicationCount ? line : transcript.innerHTML);
  }

  return { transcriptText: transcriptLines.join(""), communications };
}

const gameColors: Record<string, string> = {
  aqua: "aqua",
  averagepurple: "#9370a8",
  averagevioletred: "#c45a7a",
  black: "black",
  blue: "#6fa8d4",
  brown: "#a52a2a",
  burlywood: "burlywood",
  cadetblue: "cadetblue",
  chocolate: "chocolate",
  coral: "coral",
  cyan: "cyan",
  darkblue: "darkblue",
  darkfuscia: "#8b008b",
  darkgoldenrod: "darkgoldenrod",
  darkgray: "darkgray",
  darkgreen: "darkgreen",
  darkorange: "darkorange",
  darkorchid: "darkorchid",
  darkseagreen: "darkseagreen",
  darkturquoise: "darkturquoise",
  deepred: "#8b0000",
  firebrick: "firebrick",
  forestgreen: "forestgreen",
  gold: "gold",
  green: "green",
  hotpink: "hotpink",
  indigo: "indigo",
  khaki: "khaki",
  lawngreen: "lawngreen",
  lightsteelblue: "lightsteelblue",
  loveapple: "#ff355e",
  olivedrab: "olivedrab",
  orange: "orange",
  orangered: "orangered",
  peachpuff: "peachpuff",
  peru: "peru",
  powderblue: "powderblue",
  purple: "purple",
  red: "red",
  rosybrown: "rosybrown",
  seagreen: "seagreen",
  sienna: "sienna",
  slateblue: "slateblue",
  tan: "tan",
  thistle: "thistle",
  white: "white",
  yellowgreen: "yellowgreen",
  "#000000": "#000000",
  "#0020ff": "#6fa8d4",
  "#00cd20": "#6fa8d4",
  "#7cfc00": "#7cfc00",
  "#e12000": "#e12000",
  "#ff9b00": "#ff9b00",
  "#ffd700": "#ffd700",
  "#ff69b4": "#ff69b4",
};

function colorFromElement(element: Element, inheritedColor: string | undefined) {
  const color = element.getAttribute("color")?.trim().toLowerCase();
  if (!color) return inheritedColor;

  // The client currently uses a dark background, so game-black needs a
  // readable light rendering. Keep this decision here for future themes.
  if (color === "black" || color === "#000000") return "#f2f2f2";

  const mappedColor = gameColors[color];
  if (mappedColor) return mappedColor;

  // TEC normally sends a CSS color value (often a hex code). Accept any
  // browser-valid color so new game colors work without a client update.
  if (CSS.supports("color", color)) return color;

  return inheritedColor;
}

function renderTextNode(node: Node, inheritedColor?: string): ReactNode {
  if (node.nodeType === Node.TEXT_NODE) {
    return node.textContent;
  }

  if (node.nodeType !== Node.ELEMENT_NODE) return null;

  const element = node as Element;
  const tag = element.tagName.toLowerCase();
  const color = colorFromElement(element, inheritedColor);
  const children = Array.from(element.childNodes).map((child, index) => (
    <span key={index}>{renderTextNode(child, color)}</span>
  ));

  if (tag === "br") return <br />;
  if (tag === "hr") return <hr />;
  if (tag === "pre") return <div className="formatted-pre">{children}</div>;
  if (tag === "center") return <div className="formatted-center">{children}</div>;

  return color ? (
    <span style={{ color }}>{children}</span>
  ) : (
    <>{children}</>
  );
}

function renderGameText(text: string): ReactNode {
  // TEC occasionally emits adjacent closing font tags. They carry no
  // additional meaning, so normalize them before the browser parses the
  // fragment.
  const normalizedText = text
    .replace(/<\/font>(\s*)<\/font>/gi, "</font>$1")
    // Stream chunks can contain the closing half of a <pre> block only.
    // Preserve that boundary instead of letting the HTML parser discard it.
    .replace(/<\/pre>/gi, "<br />");
  // The HTML parser drops whitespace at the very start of a document, which removed the
  // indentation of any chunk beginning with spaces. A leading element keeps it.
  const document = new DOMParser().parseFromString(`<span></span>${normalizedText}`, "text/html");
  return Array.from(document.body.childNodes).slice(1).map((node, index) => (
    <span key={index}>{renderTextNode(node)}</span>
  ));
}

const OutputLineView = memo(function OutputLineView({
  line,
  displayTimestamps,
}: {
  line: OutputLine;
  displayTimestamps: boolean;
}) {
  return (
    <div className={`line line-${line.kind}`} data-output-line-id={line.id}>
      {displayTimestamps && <span className="line-timestamp">[{formatTimestamp(line.timestamp_ms)}] </span>}
      {line.kind === "game" ? renderGameText(line.text) : line.text}
    </div>
  );
});

const CommunicationLineView = memo(function CommunicationLineView({ text }: { text: string }) {
  return <div className="line line-game">{renderGameText(text)}</div>;
});

const RawStreamLineView = memo(function RawStreamLineView({
  entry,
  timestamps,
  rawWindow = false,
}: {
  entry: RawStreamEvent;
  timestamps: boolean;
  rawWindow?: boolean;
}) {
  return (
    <span className={entry.direction === "Receive" ? "raw-receive" : "raw-send"} data-raw-id={entry.id}>
      {timestamps ? `[${rawWindow ? formatRawTimestamp(entry.timestamp_ms) : formatTimestamp(entry.timestamp_ms)}] ` : ""}
      {entry.direction}: {entry.text}
    </span>
  );
});

function CompassModule({ exits, onMove }: { exits: CompassExits; onMove: (direction: CompassDirection) => void }) {
  const [collapsed, setCollapsed] = useState(false);
  // Placeholder exits for the visual prototype. These will eventually come
  // from parsed room data instead of being hard-coded.
  function activate(direction: CompassDirection) {
    // Deliberately visual-only for now; command dispatch can be added later.
    void direction;
  }

  return (
    <section className="module compass-module" aria-label="Compass">
      <div className="module-header compass-header">
        <span>Compass</span>
        <button
          type="button"
          className="module-collapse"
          onClick={() => setCollapsed((value) => !value)}
          aria-label={collapsed ? "Expand compass" : "Collapse compass"}
        >
          {collapsed ? "v" : "^"}
        </button>
      </div>
      {collapsed ? null : (
      <>
      <div className="compass-body">
        <div className="compass-rose" role="group" aria-label="Movement directions">
          <svg className="compass-svg" viewBox="0 0 240 240" aria-hidden="true">
            <circle cx="120" cy="120" r="105" className="compass-ring compass-ring-outer" />
          </svg>
          {compassDirections.filter((direction) => !["up", "down"].includes(direction.id)).map((direction) => (
            <button
              key={direction.id}
              type="button"
              className={`compass-direction compass-${direction.id} ${exits[direction.id] ? "has-exit" : ""}`}
              onClick={() => { activate(direction.id); onMove(direction.id); }}
              aria-label={`${direction.label}${exits[direction.id] ? ", exit available" : ", no exit detected"}`}
            >
              <span>{direction.short}</span>
              {exits[direction.id] && <i aria-hidden="true" />}
            </button>
          ))}
        </div>
        <div className="vertical-directions">
          {compassDirections.slice(-2).map((direction) => (
            <button
              key={direction.id}
              type="button"
              className={`vertical-direction ${exits[direction.id] ? "has-exit" : ""}`}
              onClick={() => { activate(direction.id); onMove(direction.id); }}
              aria-label={`${direction.label}${exits[direction.id] ? ", exit available" : ", no exit detected"}`}
            >
              <span className="vertical-arrow">{direction.id === "up" ? "↑" : "↓"}</span>
              <span>{direction.label}</span>
              {exits[direction.id] && <i aria-hidden="true" />}
            </button>
          ))}
        </div>
      </div>
      <div className="compass-legend"><span className="legend-exit" /> exit available</div>
      </>
      )}
    </section>
  );
}

function MiniMap({ rooms, exits, terrains }: { rooms: MapRoom[]; exits: MapExit[]; terrains: (Terrain | null)[] }) {
  return <section className="module minimap-module" aria-label="Mini map">
    <div className="module-header"><span>Mini map</span></div>
    <svg className="minimap-svg" viewBox="0 0 240 240" aria-label="Nearby rooms and exits">
      <MiniMapTerrainDefs />
      <rect width="240" height="240" className="minimap-background" />
      {rooms.map((room, index) => {
        const current = room.color.toLowerCase() === "#ff0000";
        const roomX = room.x + 122;
        const roomY = room.y + 122;
        const roomSize = Math.max(2, room.size - 4);
        const terrain = terrains[index];
        return <g key={index}>
          <rect x={roomX} y={roomY} width={roomSize} height={roomSize} className={terrain ? "minimap-room minimap-room-terrain" : "minimap-room"} style={terrain ? { fill: terrain.fill } : undefined} />
          {terrain && <MiniMapTerrainOverlay kind={terrain.kind} x={roomX} y={roomY} size={roomSize} />}
          {current && <g transform={`translate(${roomX + roomSize / 2}, ${roomY + roomSize / 2}) scale(${Math.max(.5, Math.min(.8, roomSize / 12))})`}>
            {terrain && <circle r="6.2" className="minimap-player-halo" />}
            <g className="minimap-helmet">
              <circle cx="0" cy="-3" r="2" />
              <path d="M-4 5C-4 1-3-1 0-1C3-1 4 1 4 5L2 4L0 5L-2 4Z" />
            </g>
          </g>}
        </g>;
      })}
      {exits.map((exit, index) => {
        const cx = exit.x + 120;
        const cy = exit.y + 120;
        const diagonal = exit.direction === "ne" || exit.direction === "nw";
        const horizontal = exit.direction === "hor";
        const dx = horizontal || diagonal ? 2 : 0;
        const dy = !horizontal && diagonal ? ((exit.direction === "ne" || exit.direction === "sw") ? -2 : 2) : (!horizontal ? 2 : 0);
        return <g key={index}>
          <line x1={cx - dx} y1={cy - dy} x2={cx + dx} y2={cy + dy} className={`minimap-exit-line ${exit.open ? "minimap-exit-open" : "minimap-exit-closed"}`} />
        </g>;
      })}
      {rooms.length === 0 && <text x="120" y="124" textAnchor="middle" className="minimap-empty">Awaiting map data</text>}
    </svg>
  </section>;
}

function AiModule({ lines, rawStream }: { lines: OutputLine[]; rawStream: RawStreamEvent[] }) {
  const [question, setQuestion] = useState("");
  const [answer, setAnswer] = useState("Ask about the current screen or recent traffic.");
  const [busy, setBusy] = useState(false);
  const [showAiInfo, setShowAiInfo] = useState(false);
  const [provider, setProvider] = useState<"local" | "chatgpt">("local");

  useEffect(() => {
    invoke("ensure_local_ai").catch((error) => setAnswer(`Local AI unavailable: ${String(error)}`));
  }, []);

  async function ask() {
    const prompt = question.trim();
    if (!prompt || busy) return;
    setBusy(true);
    try {
      const context = [
        "RECENT SCREEN OUTPUT:",
        lines.slice(-80).map((line) => `[${line.kind}] ${screenLogText(line)}`).join("\n"),
        "\nRECENT RAW SERVER TRAFFIC:",
        rawStream.slice(-120).map((entry) => `${entry.direction}: ${entry.text}`).join("\n"),
      ].join("\n").slice(-24000);
      const result = await invoke<string>("ask_local_ai", { request: { prompt, context } });
      setAnswer(result);
      setQuestion("");
    } catch (error) {
      setAnswer(String(error));
    } finally {
      setBusy(false);
    }
  }

  return <section className="module ai-module" aria-label="Local Running AI">
    <div className="module-header"><span>Local Running AI</span><button type="button" className="module-status module-status-button" onClick={() => setShowAiInfo((value) => !value)}>LOCAL ▾</button></div>
    {showAiInfo && <div className="ai-provider-detail">Ollama · qwen2.5:3b · runs on this computer</div>}
    <div className="ai-answer">{answer}</div>
    <form className="ai-form" onSubmit={(event) => { event.preventDefault(); void ask(); }}>
      <input value={question} onChange={(event) => setQuestion(event.target.value)} placeholder="Ask about the game..." disabled={busy} />
      <button type="submit" disabled={busy || !question.trim()}>{busy ? "..." : "Ask"}</button>
    </form>
  </section>;
  /* Retained below temporarily for easy restoration; the active UI is local-only. */
  return <section className="module ai-module" aria-label="AI assistant">
    <div className="module-header"><span>AI assistant</span><button type="button" className="module-status module-status-button" onClick={() => setShowAiInfo((value) => !value)}>{provider === "local" ? "LOCAL" : "CHATGPT"} ▾</button></div>
    {showAiInfo && <div className="ai-provider-info">
      <button type="button" className={`ai-provider-option ${provider === "local" ? "ai-provider-active" : ""}`} onClick={() => { setProvider("local"); setShowAiInfo(false); }}>● Local — Ollama</button>
      <button type="button" className="ai-provider-option" onClick={async () => { setBusy(true); setAnswer("Opening ChatGPT sign-in..."); try { await invoke("chatgpt_sign_in"); setProvider("chatgpt"); setShowAiInfo(false); setAnswer("Connected to ChatGPT."); } catch (error) { setAnswer(String(error)); } finally { setBusy(false); } }}>○ ChatGPT — Sign in</button>
      {provider === "chatgpt" && <button type="button" className="ai-provider-option" onClick={async () => { setBusy(true); try { await invoke("chatgpt_disconnect"); setProvider("local"); setAnswer("ChatGPT disconnected."); setShowAiInfo(false); } catch (error) { setAnswer(String(error)); } finally { setBusy(false); } }}>○ Disconnect ChatGPT</button>}
      <div className="ai-provider-detail">{provider === "local" ? "qwen2.5:3b · runs on this computer" : "ChatGPT plan provider"}</div>
    </div>}
    <div className="ai-answer">{answer}</div>
    <form className="ai-form" onSubmit={(event) => { event.preventDefault(); void ask(); }}>
      <input value={question} onChange={(event) => setQuestion(event.target.value)} placeholder="Ask about the game..." disabled={busy} />
      <button type="submit" disabled={busy || !question.trim()}>{busy ? "..." : "Ask"}</button>
    </form>
  </section>;
}

export function AutomationPreview({
  onEdit,
  settings,
  status,
  characters,
  activeCharacter,
  onStartScript,
  onStopScript,
  onToggleTrigger,
}: {
  onEdit: (section: "scripts" | "triggers") => void;
  settings: AutomationSettingsData;
  status: AutomationRuntimeStatus;
  characters: string[];
  activeCharacter: string | null;
  onStartScript: (scriptId: number) => void;
  onStopScript: (scriptId: number) => void;
  onToggleTrigger: (triggerId: number) => void;
}) {
  const [scriptCharacter, setScriptCharacter] = useState(activeCharacter ?? "");
  const [triggerCharacter, setTriggerCharacter] = useState(activeCharacter ?? "");
  useEffect(() => {
    setScriptCharacter(activeCharacter ?? "");
    setTriggerCharacter(activeCharacter ?? "");
  }, [activeCharacter]);
  const scripts = settings.scripts.filter((script) => matchesAutomationCharacter(script.character, scriptCharacter || null));
  const triggers = settings.triggers.filter((trigger) => matchesAutomationCharacter(trigger.character, triggerCharacter || null));

  function characterSelect(value: string, onChange: (value: string) => void, label: string) {
    return <select className="automation-character-select" aria-label={label} value={value}
      onChange={(event) => onChange(event.target.value)} disabled={characters.length === 0}>
      {!value && <option value="" disabled>No character</option>}
      {characters.map((name) => <option key={name} value={name}>{name}</option>)}
    </select>;
  }

  return (
    <section className="automation-preview" aria-label="Automation design preview">
      <section className="automation-group" aria-labelledby="automation-scripts-heading">
        <div className="automation-section-heading">
          <h3 id="automation-scripts-heading">Scripts</h3>
          {characterSelect(scriptCharacter, setScriptCharacter, "Scripts character")}
          <button type="button" className="automation-edit-button" onClick={() => onEdit("scripts")}>Edit</button>
        </div>
        {scripts.map((script) => {
          const isRunning = status.scriptId === script.id;
          const runningStep = isRunning ? status.scriptStep : null;
          return (
            <article className="automation-card" key={script.id}>
              <div className="automation-card-heading">
                <strong>{script.name || "Untitled script"}</strong>
                <span className={`automation-badge ${isRunning ? "automation-badge-running" : "automation-badge-stopped"}`}>
                  {isRunning ? "RUNNING" : "STOPPED"}
                </span>
              </div>
              <div className="automation-script-controls">
                <button
                  type="button"
                  className="automation-state-button"
                  disabled={!isRunning && !matchesAutomationCharacter(script.character, activeCharacter)}
                  title={!matchesAutomationCharacter(script.character, activeCharacter) ? "This script is assigned to another character." : undefined}
                  onClick={() => isRunning ? onStopScript(script.id) : onStartScript(script.id)}
                  aria-label={`${isRunning ? "Stop" : "Start"} ${script.name || "Untitled script"}`}
                >{isRunning ? "Stop" : "Start"}</button>
                <span className="automation-running-step">Running step: {runningStep ?? "—"}</span>
              </div>
            </article>
          );
        })}
        {scripts.length === 0 && <p className="automation-settings-help">No scripts for this character. Select Edit to add one.</p>}
      </section>

      <section className="automation-group" aria-labelledby="automation-triggers-heading">
        <div className="automation-section-heading">
          <h3 id="automation-triggers-heading">Triggers</h3>
          {characterSelect(triggerCharacter, setTriggerCharacter, "Triggers character")}
          <button type="button" className="automation-edit-button" onClick={() => onEdit("triggers")}>Edit</button>
        </div>
        {[...triggers].sort((a, b) => a.priority - b.priority || a.id - b.id).map((trigger) => (
          <article className="automation-card automation-trigger" key={trigger.id}>
            <div className="automation-card-heading">
              <strong>{trigger.name || "Untitled trigger"}</strong>
              <button
                type="button"
                className={`automation-trigger-toggle ${trigger.enabled ? "automation-trigger-toggle-enabled" : ""}`}
                onClick={() => onToggleTrigger(trigger.id)}
                aria-pressed={trigger.enabled}
              >{trigger.enabled ? "ENABLED" : "DISABLED"}</button>
            </div>
            {trigger.enabled && <div className="automation-running-step">Running step: {status.triggerSteps[trigger.id] ?? "—"}</div>}
          </article>
        ))}
        {triggers.length === 0 && <p className="automation-settings-help">No triggers for this character. Select Edit to add one.</p>}
      </section>
    </section>
  );
}

function Sidebar({ side, exits, onMove, rooms, mapExits, terrains = [], lines, rawStream, onCollapse, automation }: {
  side: "left" | "right";
  exits: CompassExits;
  onMove: (direction: CompassDirection) => void;
  rooms: MapRoom[];
  mapExits: MapExit[];
  terrains?: (Terrain | null)[];
  lines: OutputLine[];
  rawStream: RawStreamEvent[];
  onCollapse?: () => void;
  automation?: {
    settings: AutomationSettingsData;
    status: AutomationRuntimeStatus;
    characters: string[];
    activeCharacter: string | null;
    onStartScript: (scriptId: number) => void;
    onStopScript: (scriptId: number) => void;
    onToggleTrigger: (triggerId: number) => void;
  };
}) {
  const [rightTab, setRightTab] = useState<"assistant" | "automation">("automation");

  return (
    <aside className={`sidebar sidebar-${side}`}>
      {side === "left" ? (
        <>
          <div className="sidebar-heading">
            <button
              type="button"
              className="sidebar-collapse-button sidebar-collapse-left"
              onClick={onCollapse}
              aria-label="Collapse left sidebar"
              title="Collapse sidebar"
            >
              «
            </button>
            <div className="sidebar-label">NAVIGATION</div>
          </div>
          <CompassModule exits={exits} onMove={onMove} />
          <MiniMap rooms={rooms} exits={mapExits} terrains={terrains} />
        </>
      ) : (
        <>
          <div className="sidebar-tabs" role="tablist" aria-label="Sidebar panels">
            <button
              type="button"
              role="tab"
              aria-selected={rightTab === "assistant"}
              className={rightTab === "assistant" ? "sidebar-tab sidebar-tab-active" : "sidebar-tab"}
              onClick={() => setRightTab("assistant")}
            >
              AI Assistant
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={rightTab === "automation"}
              className={rightTab === "automation" ? "sidebar-tab sidebar-tab-active" : "sidebar-tab"}
              onClick={() => setRightTab("automation")}
            >
              Automation
            </button>
            <button
              type="button"
              className="sidebar-collapse-button"
              onClick={onCollapse}
              aria-label="Collapse right sidebar"
              title="Collapse sidebar"
            >
              »
            </button>
          </div>
          <div className="sidebar-tab-content">
            {rightTab === "assistant"
              ? <AiModule lines={lines} rawStream={rawStream} />
              : automation
                ? <AutomationPreview
                    onEdit={openAutomationSettingsWindow}
                    settings={automation.settings}
                    status={automation.status}
                    characters={automation.characters}
                    activeCharacter={automation.activeCharacter}
                    onStartScript={automation.onStartScript}
                    onStopScript={automation.onStopScript}
                    onToggleTrigger={automation.onToggleTrigger}
                  />
                : <p className="automation-settings-help">Automation is unavailable.</p>}
          </div>
        </>
      )}
    </aside>
  );
}

function screenLogText(line: OutputLine): string {
  if (line.kind !== "game") return line.text;
  const normalized = line.text.replace(/<\/font>(\s*)<\/font>/gi, "</font>$1");
  const document = new DOMParser().parseFromString(normalized, "text/html");
  return document.body.textContent ?? line.text;
}

function StatusStrip({ character, momentum }: { character?: CharacterState; momentum: number | null }) {
  const hpRatio = character?.health_current !== null && character?.health_current !== undefined
    && character.health_max !== null && character.health_max !== undefined && character.health_max > 0
    ? Math.round((character.health_current / character.health_max) * 100)
    : null;
  const health = character?.health_percent ?? hpRatio;
  const statuses: { id: string; label: string; value: number | null; max: number; icon: string }[] = [
    { id: "health", label: "Health", value: health, max: 100, icon: "♥" },
    { id: "fatigue", label: "Fatigue", value: character?.fatigue_percent ?? null, max: 100, icon: "ϟ" },
    { id: "satiation", label: "Satiation", value: parseStatusValue(character?.satiation_status), max: 100, icon: "●" },
    { id: "encumbrance", label: "Encumbrance", value: parseStatusValue(character?.encumbrance_status), max: 100, icon: "◆" },
    { id: "lighting", label: "Lighting", value: parseStatusValue(character?.lighting), max: 150, icon: "☼" },
  ];
  if (momentum !== null) {
    statuses.push({ id: "momentum", label: "Momentum", value: momentum, max: 5, icon: "↻" });
  }

  return (
    <section
      className={`character-status-strip${momentum !== null ? " character-status-strip-momentum" : ""}`}
      aria-label={`${character?.name ?? "Character"} status`}
    >
      {statuses.map(({ id, label, value, max, icon }) => {
        const displayValue = value === null
          ? "—"
          : id === "lighting" || id === "momentum" ? `${value}/${max}` : `${value}%`;
        const fill = value === null ? 0 : Math.max(0, Math.min(100, (value / max) * 100));
        return (
          <div className={`character-status-card status-${id}`} key={id}>
            <div className="character-status-heading">
              <span className="character-status-icon" aria-hidden="true">{icon}</span>
              <span>{label}</span>
            </div>
            <strong>{displayValue}</strong>
            <div
              className="character-status-meter"
              role="progressbar"
              aria-label={label}
              aria-valuemin={0}
              aria-valuemax={max}
              aria-valuenow={value ?? undefined}
              aria-valuetext={value === null ? "Unknown" : `${value} of ${max}`}
            >
              <span style={{ width: `${fill}%` }} />
            </div>
          </div>
        );
      })}
    </section>
  );
}

function parseStatusValue(value?: string | null): number | null {
  if (value == null) return null;
  const parsed = Number(value);
  return Number.isFinite(parsed) ? parsed : null;
}

function parseInsertedCommand(value: string): { command: string; waitKind: "busy" | "seconds"; waitValue: string } | null {
  const match = value.match(/^\/(?:i|insert)\s+(.+)$/i);
  if (!match) return null;
  const secondsMatch = match[1].match(/^(.+?)\s+#(\d+(?:\.\d+)?)\s*$/);
  if (secondsMatch) {
    return { command: secondsMatch[1].trim(), waitKind: "seconds", waitValue: secondsMatch[2] };
  }
  return { command: match[1].trim(), waitKind: "busy", waitValue: "" };
}

function readFontSizePreference(key: string, defaultSize: number) {
  const storedSize = Number(localStorage.getItem(key));
  return Number.isFinite(storedSize) && storedSize >= 8 && storedSize <= 32 ? storedSize : defaultSize;
}

const fontFamilyOptions = [
  { label: "Consolas", value: 'Consolas, "Courier New", monospace' },
  { label: "Cascadia Mono", value: '"Cascadia Mono", Consolas, monospace' },
  { label: "Courier New", value: '"Courier New", monospace' },
  { label: "Lucida Console", value: '"Lucida Console", monospace' },
  { label: "Arial", value: "Arial, sans-serif" },
  { label: "Segoe UI", value: '"Segoe UI", sans-serif' },
  { label: "Verdana", value: "Verdana, sans-serif" },
  { label: "Georgia", value: "Georgia, serif" },
  { label: "Times New Roman", value: '"Times New Roman", serif' },
];

function ClientApp() {
  const defaultRawFolder = "C:\\Users\\David\\Documents\\Iridine Client\\Logs\\Raw";
  const defaultScreenFolder = "C:\\Users\\David\\Documents\\Iridine Client\\Logs\\Screen";
  const [momentum, setMomentum] = useState(0);
  const menuBarRef = useRef<HTMLDivElement | null>(null);
  const [momentumStatusVisible, setMomentumStatusVisible] = useState(false);
  const [lines, setLines] = useState<OutputLine[]>([
    { id: 1, timestamp_ms: Date.now(), kind: "system", text: "Iridine client started." },
    { id: 2, timestamp_ms: Date.now(), kind: "system", text: "Auto-connecting..." },
  ]);
  const [transcriptAtBottom, setTranscriptAtBottom] = useState(true);
  const [communicationLines, setCommunicationLines] = useState<string[]>([]);
  const [communicationHeight, setCommunicationHeight] = useState(() => {
    const stored = Number(localStorage.getItem("iridine.communicationHeight"));
    return Number.isFinite(stored) && stored >= 64 ? Math.min(stored, 360) : 128;
  });
  const [communicationsCollapsed, setCommunicationsCollapsed] = useState(
    () => localStorage.getItem("iridine.communicationsCollapsed") === "true",
  );

  const [command, setCommand] = useState("");
  const commandInputRef = useRef<HTMLInputElement | null>(null);
  const [history, setHistory] = useState<string[]>([]);
  const [historyIndex, setHistoryIndex] = useState<number | null>(null);
  const [connectionStatus, setConnectionStatus] =
    useState<ConnectionStatus | null>(null);
  const [parserSnapshot, setParserSnapshot] = useState<ParserSnapshot | null>(null);
  const [openMenu, setOpenMenu] = useState<string | null>(null);
  const [replayRunning, setReplayRunning] = useState(false);
  const [replayStatus, setReplayStatus] = useState<string | null>(null);
  const [rawStream, setRawStream] = useState<RawStreamEvent[]>([]);
  const [showRawStream, setShowRawStream] = useState(false);
  const [showErrorHistory, setShowErrorHistory] = useState(false);
  const [auditEvents, setAuditEvents] = useState<AuditEvent[]>([]);
  const [auditError, setAuditError] = useState<string | null>(null);
  const [logSettings, setLogSettings] = useState<"screen" | "raw" | null>(null);
  const [rawTimestamps, setRawTimestamps] = useState(() => localStorage.getItem("iridine.rawTimestamps") === "true");
  const [displayTimestamps, setDisplayTimestamps] = useState(() => localStorage.getItem("iridine.displayTimestamps") === "true");
  const [communicationsOnly, setCommunicationsOnly] = useState(() => localStorage.getItem("iridine.communicationsOnly") === "true");
  const [showFullCycle, setShowFullCycle] = useState(() => localStorage.getItem("iridine.showFullCycle") === "true");
  const [transcriptFontFamily, setTranscriptFontFamily] = useState(() => localStorage.getItem("iridine.transcriptFontFamily") || 'Consolas, "Courier New", monospace');
  const [transcriptFontSize, setTranscriptFontSize] = useState(() => readFontSizePreference("iridine.transcriptFontSize", 16));
  const [menuFontFamily, setMenuFontFamily] = useState(() => localStorage.getItem("iridine.menuFontFamily") || 'Consolas, "Courier New", monospace');
  const [menuFontSize, setMenuFontSize] = useState(() => readFontSizePreference("iridine.menuFontSize", 14));
  const [screenLogTimestamps, setScreenLogTimestamps] = useState(() => localStorage.getItem("iridine.screenLogTimestamps") === "true");
  const [rawFolder] = useState(() => localStorage.getItem("iridine.rawFolder") || defaultRawFolder);
  const [screenFolder] = useState(() => localStorage.getItem("iridine.screenFolder") || defaultScreenFolder);
  const [screenLoggingEnabled, setScreenLoggingEnabled] = useState(() => localStorage.getItem("iridine.screenEnabled") === "true");
  const [rawLoggingEnabled, setRawLoggingEnabled] = useState(() => localStorage.getItem("iridine.rawEnabled") === "true");
  const [inputMode, setInputMode] = useState<InputMode>("command");
  const [automationSettings, setAutomationSettings] = useState(() => loadAutomationSettings().data);
  const [automationStatus, setAutomationStatus] = useState<AutomationRuntimeStatus>({
    scriptId: null,
    scriptStep: null,
    triggerSteps: {},
  });
  const inputModeRef = useRef(inputMode);
  const connectionStatusRef = useRef(connectionStatus);
  const [listenerReady, setListenerReady] = useState(false);
  const [compassExits, setCompassExits] = useState<CompassExits>(() => emptyCompassExits());
  const [mapRoomData, setMapRoomData] = useState<{ rooms: MapRoom[]; terrains: (Terrain | null)[] }>({ rooms: [], terrains: [] });
  const [mapExits, setMapExits] = useState<MapExit[]>([]);
  const latestRoomSkootRef = useRef("");
  const quickDescriptionBufferRef = useRef("");
  const roomTerrainTrackerRef = useRef(new RoomTerrainTracker());
  const latestExitSkootRef = useRef("");
  const suppressMapExitsRef = useRef(false);
  const lastMapSkootKindRef = useRef<MapSkootKind | null>(null);
  const [rightSidebarWidth, setRightSidebarWidth] = useState(260);
  const [leftSidebarWidth, setLeftSidebarWidth] = useState(260);
  const [rightSidebarCollapsed, setRightSidebarCollapsed] = useState(false);
  const [leftSidebarCollapsed, setLeftSidebarCollapsed] = useState(false);
  const resizingRightSidebar = useRef(false);
  const resizingLeftSidebar = useRef(false);
  const resizingCommunications = useRef<{ startY: number; startHeight: number } | null>(null);
  const momentumHideTimeoutRef = useRef<number | null>(null);
  const communicationsOnlyRef = useRef(communicationsOnly);
  const showFullCycleRef = useRef(showFullCycle);
  const cycleSkipStateRef = useRef({ skipping: false, skipped: 0 });

  const textWindowRef = useRef<HTMLElement | null>(null);
  const transcriptAtBottomRef = useRef(true);
  const transcriptScrollTopRef = useRef(0);
  const transcriptAnchorRef = useRef<{ id: number; top: number }[]>([]);
  const currentEventsRef = useRef<HTMLDivElement | null>(null);
  const communicationBottomRef = useRef<HTMLDivElement | null>(null);
  const autoConnectStartedRef = useRef(false);
  const nextOutputLineIdRef = useRef(3);
  const errorHistoryRefreshRef = useRef(0);
  const automationRuntimeRef = useRef<AutomationRuntime | null>(null);
  inputModeRef.current = inputMode;
  connectionStatusRef.current = connectionStatus;
  communicationsOnlyRef.current = communicationsOnly;
  showFullCycleRef.current = showFullCycle;

  useEffect(() => {
    if (openMenu === null) return;
    function closeMenuOnOutsidePointerDown(event: globalThis.PointerEvent) {
      if (event.target instanceof Node && !menuBarRef.current?.contains(event.target)) {
        setOpenMenu(null);
      }
    }
    document.addEventListener("pointerdown", closeMenuOnOutsidePointerDown);
    return () => document.removeEventListener("pointerdown", closeMenuOnOutsidePointerDown);
  }, [openMenu]);

  function appendOutputLines(newLines: { kind: LineKind; text: string }[]) {
    if (newLines.length === 0) return;
    const container = textWindowRef.current;
    if (container && !transcriptAtBottomRef.current) {
      const containerTop = container.getBoundingClientRect().top;
      const containerBottom = container.getBoundingClientRect().bottom;
      transcriptAnchorRef.current = Array.from(
        container.querySelectorAll<HTMLElement>("[data-output-line-id]"),
      ).flatMap((element) => {
        const rect = element.getBoundingClientRect();
        if (rect.bottom < containerTop || rect.top > containerBottom) return [];
        const id = Number(element.dataset.outputLineId);
        return Number.isFinite(id) ? [{ id, top: rect.top - containerTop }] : [];
      });
    }
    const timestamp_ms = Date.now();
    const entries = newLines.map((line) => ({
      ...line,
      id: nextOutputLineIdRef.current++,
      timestamp_ms,
    }));
    setLines((currentLines) => [...currentLines, ...entries].slice(-MAX_OUTPUT_LINES));
    entries.forEach((line) => {
      void invoke("append_screen_log", { text: screenLogText(line) });
    });
  }

  function showMomentumStatus() {
    setMomentumStatusVisible(true);
    if (momentumHideTimeoutRef.current !== null) {
      window.clearTimeout(momentumHideTimeoutRef.current);
    }
    momentumHideTimeoutRef.current = window.setTimeout(() => {
      setMomentumStatusVisible(false);
      momentumHideTimeoutRef.current = null;
    }, MOMENTUM_STATUS_TIMEOUT_MS);
  }

  function updateMapData(filtered: ReturnType<typeof filterServerText>) {
    if (filtered.compassExits) {
      suppressMapExitsRef.current = !Object.values(filtered.compassExits).some(Boolean);
      if (suppressMapExitsRef.current) {
        latestExitSkootRef.current = "";
        setMapExits([]);
      }
    }

    const quick = parseQuickDescription(quickDescriptionBufferRef.current + filtered.visibleText);
    quickDescriptionBufferRef.current = quick.pending;
    if (quick.description) {
      roomTerrainTrackerRef.current.remember(quick.description);
    }

    lastMapSkootKindRef.current = filtered.lastKind;
    const hasNewExits = filtered.mapEvents.some((event) => event.kind === "exit" && !event.append);
    let roomsChanged = false;
    let exitsChanged = false;
    for (const event of filtered.mapEvents) {
      if (event.kind === "room") {
        if (event.append) {
          latestRoomSkootRef.current += event.text;
        } else {
          latestRoomSkootRef.current = event.text;
          // A new room without its own exit message must not keep the previous room's exits.
          if (!hasNewExits && latestExitSkootRef.current) {
            latestExitSkootRef.current = "";
            exitsChanged = true;
          }
        }
        roomsChanged = true;
      } else if (!suppressMapExitsRef.current) {
        latestExitSkootRef.current = event.append ? latestExitSkootRef.current + event.text : event.text;
        exitsChanged = true;
      }
    }
    if (roomsChanged) {
      const rooms = parseMapRooms(latestRoomSkootRef.current);
      const newMessage = filtered.mapEvents.some((event) => event.kind === "room" && !event.append);
      const terrains = roomTerrainTrackerRef.current.apply(rooms, newMessage);
      setMapRoomData({ rooms, terrains });
    }
    if (exitsChanged || suppressMapExitsRef.current) setMapExits(parseMapExits(latestExitSkootRef.current));
  }

  const activeCharacter = parserSnapshot?.characters.find(
    (character) => character.name === parserSnapshot.active_character,
  ) ?? parserSnapshot?.characters[0];

  async function sendQueuedGameCommand(commandToSend: string, source: string, reason: string): Promise<boolean> {
    if (source === "automation" && (!connectionStatusRef.current?.connected || inputModeRef.current !== "command")) {
      appendOutputLines([{ kind: "error", text: "Automation stopped because the game is not ready for commands." }]);
      return false;
    }
    if (source === "automation") {
      appendOutputLines([{ kind: "command", text: `> ${commandToSend}` }]);
    }
    try {
      const result = await invoke<CommandResult>("send_command", {
        command: commandToSend,
        source,
        reason,
      });
      if (isMomentumBuildingCommand(commandToSend)) showMomentumStatus();
      setInputMode(result.input_mode);
      if (result.text) {
        const filtered = filterServerText(result.text, lastMapSkootKindRef.current);
        if (filtered.compassExits) setCompassExits(filtered.compassExits);
        updateMapData(filtered);
        if (filtered.visibleText) {
          automationRuntimeRef.current?.observeScreenText(filtered.visibleText);
          appendGameOutput(filtered.visibleText);
        }
      }
      void refreshConnectionStatus();
      return true;
    } catch (error) {
      if (source === "user") setInputMode("username");
      appendOutputLines([{ kind: "error", text: `Command error: ${String(error)}` }]);
      void refreshConnectionStatus();
      return false;
    }
  }

  async function sendGameCommand(commandToSend: string, source: string, reason: string): Promise<boolean> {
    const runtime = automationRuntimeRef.current;
    if (!runtime) {
      appendOutputLines([{ kind: "error", text: "Could not queue the game command because the command queue is unavailable." }]);
      return false;
    }
    return (await runtime.submitQueuedCommand(commandToSend, source, reason)) === "sent";
  }

  function appendGameOutput(rawText: string) {
    const text = showFullCycleRef.current ? rawText : filterCycleText(rawText, cycleSkipStateRef.current);
    if (!text) return;
    const momentumUpdates = getMomentumUpdates(text);
    if (momentumUpdates.length > 0) {
      setMomentum((current) => momentumUpdates.reduce<number>(
        (value, update) => update === "spend" ? Math.max(0, value - 2) : update,
        current,
      ));
    }
    const splitOutput = splitCommunicationText(text);
    const transcriptText = communicationsOnlyRef.current ? splitOutput.transcriptText : text;
    if (transcriptText) {
      appendOutputLines([{ kind: "game", text: transcriptText }]);
    }
    if (splitOutput.communications.length) {
      setCommunicationLines((currentLines) => [...currentLines, ...splitOutput.communications].slice(-500));
    }
  }

  if (!automationRuntimeRef.current) {
    automationRuntimeRef.current = new AutomationRuntime(
      automationSettings,
      sendQueuedGameCommand,
      setAutomationStatus,
      setAutomationSettings,
      (message) => appendOutputLines([{ kind: "error", text: message }]),
    );
  }

  useEffect(() => {
    automationRuntimeRef.current?.updateSettings(automationSettings);
  }, [automationSettings]);

  useEffect(() => {
    function reloadAutomationSettings(event: StorageEvent) {
      if (event.key === automationSettingsStorageKey) {
        const loaded = loadAutomationSettings();
        setAutomationSettings(loaded.data);
        if (loaded.error) {
          const error = loaded.error;
          appendOutputLines([{ kind: "error", text: error }]);
        }
      }
    }
    window.addEventListener("storage", reloadAutomationSettings);
    return () => window.removeEventListener("storage", reloadAutomationSettings);
  }, []);

  useEffect(() => {
    const runtime = automationRuntimeRef.current;
    runtime?.activate();
    return () => runtime?.dispose();
  }, []);

  function resizeRightSidebar(event: PointerEvent<HTMLDivElement>) {
    event.currentTarget.setPointerCapture(event.pointerId);
    resizingRightSidebar.current = true;
  }

  function moveRightSidebar(event: PointerEvent<HTMLDivElement>) {
    if (!resizingRightSidebar.current) return;
    const width = window.innerWidth - event.clientX;
    setRightSidebarWidth(Math.max(180, Math.min(520, width)));
  }

  function stopResizingRightSidebar(event: PointerEvent<HTMLDivElement>) {
    resizingRightSidebar.current = false;
    event.currentTarget.releasePointerCapture(event.pointerId);
  }

  function resizeLeftSidebar(event: PointerEvent<HTMLDivElement>) {
    event.currentTarget.setPointerCapture(event.pointerId);
    resizingLeftSidebar.current = true;
  }

  function moveLeftSidebar(event: PointerEvent<HTMLDivElement>) {
    if (!resizingLeftSidebar.current) return;
    setLeftSidebarWidth(Math.max(180, Math.min(520, event.clientX)));
  }

  function stopResizingLeftSidebar(event: PointerEvent<HTMLDivElement>) {
    resizingLeftSidebar.current = false;
    event.currentTarget.releasePointerCapture(event.pointerId);
  }

  function startResizingCommunications(event: PointerEvent<HTMLDivElement>) {
    event.currentTarget.setPointerCapture(event.pointerId);
    resizingCommunications.current = { startY: event.clientY, startHeight: communicationHeight };
  }

  function moveResizingCommunications(event: PointerEvent<HTMLDivElement>) {
    const start = resizingCommunications.current;
    if (!start) return;
    const height = Math.max(64, Math.min(360, start.startHeight + event.clientY - start.startY));
    setCommunicationHeight(height);
    localStorage.setItem("iridine.communicationHeight", String(height));
  }

  function stopResizingCommunications(event: PointerEvent<HTMLDivElement>) {
    resizingCommunications.current = null;
    if (event.currentTarget.hasPointerCapture(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId);
    }
  }

  function toggleCommunicationsCollapsed() {
    setCommunicationsCollapsed((collapsed) => {
      localStorage.setItem("iridine.communicationsCollapsed", String(!collapsed));
      return !collapsed;
    });
  }

  useLayoutEffect(() => {
    const container = textWindowRef.current;
    if (!container) return;

    if (transcriptAtBottomRef.current) {
      container.scrollTop = container.scrollHeight;
    } else {
      const anchor = transcriptAnchorRef.current.find(({ id }) => (
        container.querySelector<HTMLElement>(`[data-output-line-id="${id}"]`)
      ));
      if (anchor) {
        const element = container.querySelector<HTMLElement>(`[data-output-line-id="${anchor.id}"]`);
        if (element) {
          const top = element.getBoundingClientRect().top - container.getBoundingClientRect().top;
          container.scrollTop += top - anchor.top;
        }
      } else {
        container.scrollTop = transcriptScrollTopRef.current;
      }
    }
    transcriptAnchorRef.current = [];
    transcriptScrollTopRef.current = container.scrollTop;
  }, [lines]);

  useEffect(() => () => {
    if (momentumHideTimeoutRef.current !== null) {
      window.clearTimeout(momentumHideTimeoutRef.current);
    }
  }, []);

  useLayoutEffect(() => {
    if (!transcriptAtBottom && currentEventsRef.current) {
      currentEventsRef.current.scrollTop = currentEventsRef.current.scrollHeight;
    }
  }, [lines, transcriptAtBottom]);

  useEffect(() => {
    communicationBottomRef.current?.scrollIntoView({ behavior: "smooth" });
  }, [communicationLines]);

  useEffect(() => {
    function focusCommandInput() {
      if (document.activeElement !== commandInputRef.current) {
        commandInputRef.current?.focus({ preventScroll: true });
      }
    }

    window.addEventListener("focus", focusCommandInput);
    return () => window.removeEventListener("focus", focusCommandInput);
  }, []);

  useEffect(() => {
    let unlisten: (() => void) | null = null;
    let active = true;
    let gameOutputListenerReady = false;
    let clientCommandListenerReady = false;
    const markListenersReady = () => {
      if (gameOutputListenerReady && clientCommandListenerReady) setListenerReady(true);
    };

    listen<ServerOutput>("game-output", (event) => {
      const payload = event.payload;
      const filtered = filterServerText(payload.text, lastMapSkootKindRef.current);

      if (filtered.compassExits) {
        setCompassExits(filtered.compassExits);
      }
      updateMapData(filtered);

      if (filtered.visibleText) {
        automationRuntimeRef.current?.observeScreenText(filtered.visibleText);
        appendGameOutput(filtered.visibleText);
      }

      if (payload.input_mode) {
        setInputMode(payload.input_mode);
      }
    }).then((cleanup) => {
      if (!active) {
        cleanup();
        return;
      }

      unlisten = cleanup;
      gameOutputListenerReady = true;
      markListenersReady();
    });
    const unlistenRaw = listen<RawStreamEvent>("raw-stream", (event) => {
      setRawStream((current) => mergeRawStreamEvents(current, [event.payload]));
      if (event.payload.direction === "Receive") {
        automationRuntimeRef.current?.observeRawText(event.payload.text);
      }
    });
    const unlistenClientCommand = listen<ClientCommandRequest>("client-command-request", (event) => {
      const request = event.payload;
      const runtime = automationRuntimeRef.current;
      if (!runtime) {
        appendOutputLines([{ kind: "error", text: `Could not queue automatic command: ${request.command}` }]);
        return;
      }
      void runtime.submitQueuedCommand(
        request.command,
        request.source,
        request.reason,
      );
    }).then((cleanup) => {
      if (!active) {
        cleanup();
        return () => {};
      }
      clientCommandListenerReady = true;
      markListenersReady();
      return cleanup;
    }).catch((error) => {
      console.error("Could not subscribe to automatic game commands:", error);
      appendOutputLines([{ kind: "error", text: `Could not receive automatic game commands: ${String(error)}` }]);
      return () => {};
    });
    const unlistenAudit = listen<AuditEvent>("audit-event", (event) => {
      setAuditEvents((current) => {
        if (current.some((entry) => entry.id === event.payload.id)) return current;
        return [...current, event.payload].slice(-2000);
      });
    });
    const unlistenActionError = listen<string>("action-history-error", (event) => {
      appendOutputLines([{ kind: "error", text: `Action history error: ${event.payload}` }]);
    });
    const unlistenAuditError = listen<string>("audit-error", (event) => {
      setAuditError(event.payload);
      appendOutputLines([{ kind: "error", text: `Audit history error: ${event.payload}` }]);
    });

    return () => {
      active = false;
      unlisten?.();
      unlistenRaw.then((cleanup) => cleanup());
      unlistenClientCommand.then((cleanup) => cleanup());
      unlistenAudit.then((cleanup) => cleanup());
      unlistenActionError.then((cleanup) => cleanup());
      unlistenAuditError.then((cleanup) => cleanup());
      setListenerReady(false);
    };
  }, []);

  useEffect(() => {
    let active = true;
    let refreshTimer: number | undefined;
    let unlistenSnapshot: (() => void) | undefined;
    let hasReportedError = false;
    let snapshotVersion = 0;
    const refreshSnapshot = async () => {
      const version = snapshotVersion;
      try {
        const snapshot = await invoke<ParserSnapshot>("get_parser_snapshot");
        if (active && version === snapshotVersion) {
          setParserSnapshot(snapshot);
          const character = snapshot.characters.find((item) => item.name === snapshot.active_character);
          automationRuntimeRef.current?.observeCharacter(character, snapshot.active_character);
          hasReportedError = false;
        }
      } catch (error) {
        if (!hasReportedError) console.error("Could not refresh character status:", error);
        hasReportedError = true;
      } finally {
        if (active) refreshTimer = window.setTimeout(refreshSnapshot, 1000);
      }
    };
    void listen<ParserSnapshot>("parser-snapshot", (event) => {
      snapshotVersion += 1;
      setParserSnapshot(event.payload);
      const character = event.payload.characters.find((item) => item.name === event.payload.active_character);
      automationRuntimeRef.current?.observeCharacter(character, event.payload.active_character);
    }).then((cleanup) => {
      if (active) unlistenSnapshot = cleanup;
      else cleanup();
    }).catch((error) => console.error("Could not subscribe to character status updates:", error));
    void refreshSnapshot();
    return () => {
      active = false;
      if (refreshTimer !== undefined) window.clearTimeout(refreshTimer);
      unlistenSnapshot?.();
    };
  }, []);

  useEffect(() => {
    invoke("save_logging_settings", {
      settings: {
        raw_enabled: rawLoggingEnabled,
        screen_enabled: screenLoggingEnabled,
        raw_timestamps: rawTimestamps,
        screen_timestamps: screenLogTimestamps,
        raw_folder: rawFolder,
        screen_folder: screenFolder,
      } satisfies LoggingSettings,
    }).catch(() => undefined);
  }, [rawLoggingEnabled, screenLoggingEnabled, rawTimestamps, screenLogTimestamps, rawFolder, screenFolder]);

  useEffect(() => {
    lines.forEach((line) => {
      void invoke("append_screen_log", { text: screenLogText(line) });
    });
  }, []);

  useEffect(() => {
    if (!listenerReady) return;
    if (autoConnectStartedRef.current) return;

    autoConnectStartedRef.current = true;
    connectToGame();
  }, [listenerReady]);

  async function connectToGame() {
    try {
      const status = await invoke<ConnectionStatus>("connect_to_game");
      setConnectionStatus(status);
      setInputMode(status.input_mode);

      appendOutputLines([{
        kind: status.connected ? "system" : "error",
        text: status.message,
      }]);
    } catch (error) {
      appendOutputLines([{ kind: "error", text: `Connection error: ${String(error)}` }]);
    }
  }

  async function refreshConnectionStatus() {
    try {
      const status = await invoke<ConnectionStatus>("get_connection_status");
      setConnectionStatus(status);
      setInputMode(status.input_mode);
    } catch (error) {
      appendOutputLines([{ kind: "error", text: `Status error: ${String(error)}` }]);
    }
  }

  async function reconnectToGame() {
    try {
      const status = await invoke<ConnectionStatus>("reconnect_to_game");
      setConnectionStatus(status);
      setInputMode(status.input_mode);
      appendOutputLines([{
        kind: status.connected ? "system" : "error",
        text: status.message,
      }]);
    } catch (error) {
      appendOutputLines([{ kind: "error", text: `Reconnect error: ${String(error)}` }]);
    }
  }

  async function disconnectFromGame() {
    try {
      const status = await invoke<ConnectionStatus>("disconnect_from_game");
      setConnectionStatus(status);
      setInputMode(status.input_mode);
      appendOutputLines([{ kind: "system", text: status.message }]);
    } catch (error) {
      appendOutputLines([{ kind: "error", text: `Disconnect error: ${String(error)}` }]);
    }
  }

  async function sendCommand() {
    const trimmed = command.trim();

    if (!trimmed) return;

    if (inputMode === "command" && trimmed.toLowerCase() === "clear") {
      setLines([]);
      setHistory((currentHistory) => [...currentHistory, trimmed]);
      setHistoryIndex(history.length);
      setCommand("");
      return;
    }

    if (inputMode !== "password") {
      appendOutputLines([{ kind: "command", text: `> ${trimmed}` }]);
    } else {
      appendOutputLines([{ kind: "command", text: "> ********" }]);
    }

    if (inputMode === "command") {
      setHistory((currentHistory) => [...currentHistory, trimmed]);
      setHistoryIndex(history.length);
    } else {
      setHistoryIndex(null);
    }

    const retainCommand = inputMode !== "password";
    setCommand(retainCommand ? trimmed : "");
    window.requestAnimationFrame(() => {
      const input = commandInputRef.current;
      input?.focus({ preventScroll: true });
      if (retainCommand) input?.select();
    });

    const runtime = automationRuntimeRef.current;
    const insertion = inputMode === "command" ? parseInsertedCommand(trimmed) : null;
    if (insertion) {
      if (runtime?.hasActiveAutomation()) {
        await runtime.insertCommand(insertion.command, insertion.waitKind, insertion.waitValue);
      } else {
        await sendGameCommand(insertion.command, "user", "Inserted command outside automation");
      }
    } else if (inputMode === "command" && runtime?.hasActiveAutomation()) {
      await runtime.submitPlayerCommand(trimmed);
    } else {
      await (inputMode === "command"
        ? sendGameCommand(trimmed, "user", "Command bar submission")
        : sendQueuedGameCommand(trimmed, "user", "Command bar submission"));
    }
  }

  async function sendMovement(direction: CompassDirection) {
    const commandByDirection: Record<CompassDirection, string> = {
      north: "n", northeast: "ne", east: "e", southeast: "se", south: "s",
      southwest: "sw", west: "w", northwest: "nw", up: "u", down: "d",
    };
    const command = commandByDirection[direction];
    if (automationRuntimeRef.current?.hasActiveAutomation()) {
      await automationRuntimeRef.current.submitMovementCommand(command, `Compass movement: ${direction}`);
    } else {
      await sendGameCommand(command, "app", `Compass movement: ${direction}`);
    }
  }

  function moveHistory(direction: "up" | "down") {
    if (inputMode !== "command") return;
    if (history.length === 0) return;

    if (direction === "up") {
      const nextIndex =
        historyIndex === null
          ? history.length - 1
          : Math.max(0, historyIndex - 1);

      setHistoryIndex(nextIndex);
      setCommand(history[nextIndex]);
      return;
    }

    if (historyIndex === null) return;

    const nextIndex = historyIndex + 1;

    if (nextIndex >= history.length) {
      setHistoryIndex(null);
      setCommand("");
      return;
    }

    setHistoryIndex(nextIndex);
    setCommand(history[nextIndex]);
  }

  function getPlaceholder() {
    if (inputMode === "username") return "Enter username...";
    if (inputMode === "password") return "Enter password...";
    return "Enter command...";
  }

  function saveRawTimestamps(enabled: boolean) {
    setRawTimestamps(enabled);
    localStorage.setItem("iridine.rawTimestamps", String(enabled));
  }

  function saveDisplayTimestamps(enabled: boolean) {
    setDisplayTimestamps(enabled);
    localStorage.setItem("iridine.displayTimestamps", String(enabled));
  }

  function saveCommunicationsOnly(enabled: boolean) {
    communicationsOnlyRef.current = enabled;
    setCommunicationsOnly(enabled);
    localStorage.setItem("iridine.communicationsOnly", String(enabled));
    if (enabled) {
      setLines((currentLines) => currentLines.flatMap((line) => {
        if (line.kind !== "game") return [line];
        const splitOutput = splitCommunicationText(line.text);
        if (splitOutput.communications.length === 0) return [line];
        return splitOutput.transcriptText.trim()
          ? [{ ...line, text: splitOutput.transcriptText }]
          : [];
      }));
    }
  }

  function saveShowFullCycle(enabled: boolean) {
    showFullCycleRef.current = enabled;
    setShowFullCycle(enabled);
    localStorage.setItem("iridine.showFullCycle", String(enabled));
  }

  function saveScreenLogTimestamps(enabled: boolean) {
    setScreenLogTimestamps(enabled);
    localStorage.setItem("iridine.screenLogTimestamps", String(enabled));
  }

  async function parseLogsToActionHistory() {
    if (replayRunning) return;
    const confirmed = window.confirm("This will CLEAR all action history and rebuild it by replaying every raw log file through the parser. Continue?");
    if (!confirmed) return;
    setReplayRunning(true);
    setReplayStatus("Starting…");
    let unlisten: (() => void) | undefined;
    try {
      unlisten = await listen<ReplayProgress>("action-replay-progress", (event) => {
        const progress = event.payload;
        setReplayStatus(`File ${progress.fileIndex}/${progress.filesTotal}: ${progress.lines.toLocaleString()} lines, ${progress.recordsWritten.toLocaleString()} records written`);
      });
      const summary = await invoke<ReplaySummary>("parse_logs_to_action_history");
      const errorNote = summary.errors.length > 0 ? ` ${summary.errors.length} error(s): ${summary.errors[0]}` : "";
      setReplayStatus(`Done: ${summary.files} files, ${summary.lines.toLocaleString()} lines, ${summary.actions.toLocaleString()} actions (${summary.combatOffensive} offensive, ${summary.combatDefensive} defensive, ${summary.noncombat} non-combat, ${summary.other} other) in ${(summary.durationMs / 1000).toFixed(1)}s.${errorNote}`);
    } catch (error) {
      setReplayStatus(`Failed: ${String(error)}`);
    } finally {
      unlisten?.();
      setReplayRunning(false);
    }
  }

  async function openErrorHistory() {
    setShowErrorHistory(true);
    setAuditError(null);
    const refreshId = ++errorHistoryRefreshRef.current;
    try {
      const events = await invoke<AuditEvent[]>("get_audit_history");
      if (refreshId !== errorHistoryRefreshRef.current) return;
      setAuditEvents((current) => {
        const merged = new Map(events.map((event) => [event.id, event]));
        for (const event of current) merged.set(event.id, event);
        return [...merged.values()].slice(-2000);
      });
      setAuditError(null);
    } catch (error) {
      if (refreshId === errorHistoryRefreshRef.current) {
        setAuditError(`Could not refresh errors: ${String(error)}`);
      }
    }
  }

  return (
    <main
      className="client"
      style={{
        "--transcript-font-family": transcriptFontFamily,
        "--transcript-font-size": `${transcriptFontSize}px`,
        "--menu-font-family": menuFontFamily,
        "--menu-font-size": `${menuFontSize}px`,
      } as CSSProperties}
      onPointerDownCapture={(event) => {
        if (event.target instanceof Element && event.target.closest("button, [role='button']")) {
          event.preventDefault();
        }
      }}
      onClick={(event) => {
        if (event.detail === 0 || !document.hasFocus() || !(event.target instanceof Element)) return;
        const label = event.target.closest("label");
        const target = label?.control ?? event.target;
        if (target.closest("select, textarea, [contenteditable]:not([contenteditable='false'])")) return;
        if (target instanceof HTMLInputElement && !["checkbox", "radio", "button", "submit", "reset"].includes(target.type)) return;
        commandInputRef.current?.focus({ preventScroll: true });
      }}
    >
      <header className="top-bar">
        <div className="menu-bar" ref={menuBarRef}>
          {[
            { label: "Connection", key: "connection" },
            { label: "View", key: "view" },
            { label: "Tools", key: "tools" },
          ].map((menu) => (
            <div className="menu-item" key={menu.key}>
              <button
                type="button"
                className={`menu-button ${openMenu === menu.key ? "menu-button-active" : ""}`}
                onClick={() => setOpenMenu((current) => (current === menu.key ? null : menu.key))}
              >
                {menu.key === "connection" && (
                  <span
                    className={
                      connectionStatus?.connected
                        ? "menu-status-dot status-connected"
                        : "menu-status-dot status-disconnected"
                    }
                  />
                )}
                {menu.label}
              </button>

              {openMenu === menu.key && menu.key === "connection" && (
                <div className="dropdown-menu">
                  <div className="menu-info">Host: {connectionStatus?.host ?? "Unknown"}</div>
                  <div className="menu-info">Port: {connectionStatus?.port ?? "Unknown"}</div>
                  <div className="menu-info">Status: {connectionStatus?.message ?? "Unknown"}</div>
                  <div className="menu-info">Input: {inputMode}</div>
                  <button type="button" className="dropdown-action" onClick={() => { void refreshConnectionStatus(); setOpenMenu(null); }}>
                    Verify Connection Status
                  </button>
                  <button type="button" className="dropdown-action" onClick={() => { void reconnectToGame(); setOpenMenu(null); }}>
                    Reconnect
                  </button>
                  <button type="button" className="dropdown-action" disabled={!connectionStatus?.connected} onClick={() => { void disconnectFromGame(); setOpenMenu(null); }}>
                    Disconnect
                  </button>
                </div>
              )}

              {openMenu === menu.key && menu.key === "view" && (
                <div className="dropdown-menu">
                  <button type="button" className="dropdown-action" onClick={() => { setLines([]); setCommunicationLines([]); setOpenMenu(null); }}>
                    Clear output
                  </button>
                  <label className="dropdown-check"><input type="checkbox" checked={displayTimestamps} onChange={(event) => saveDisplayTimestamps(event.target.checked)} /> Display timestamps</label>
                  <label className="dropdown-check"><input type="checkbox" checked={communicationsOnly} onChange={(event) => saveCommunicationsOnly(event.target.checked)} /> Show communications in COMMUNICATIONS display only.</label>
                  <label className="dropdown-check"><input type="checkbox" checked={showFullCycle} onChange={(event) => saveShowFullCycle(event.target.checked)} /> Show full @cycle message</label>
                  <fieldset className="font-settings">
                    <legend>Font</legend>
                    <label>
                      <span>Main Transcript Font:</span>
                      <select
                        value={transcriptFontFamily}
                        aria-label="Main transcript font family"
                        onChange={(event) => {
                          setTranscriptFontFamily(event.target.value);
                          localStorage.setItem("iridine.transcriptFontFamily", event.target.value);
                        }}
                      >
                        {fontFamilyOptions.map((font) => <option key={font.value} value={font.value}>{font.label}</option>)}
                      </select>
                    </label>
                    <label>
                      <span>Transcript Font Size:</span>
                      <input
                        type="number"
                        min="8"
                        max="32"
                        value={transcriptFontSize}
                        onChange={(event) => {
                          const size = Number(event.target.value);
                          if (!Number.isFinite(size) || size < 8 || size > 32) return;
                          setTranscriptFontSize(size);
                          localStorage.setItem("iridine.transcriptFontSize", String(size));
                        }}
                      />
                    </label>
                    <label>
                      <span>Menu Fonts:</span>
                      <select
                        value={menuFontFamily}
                        aria-label="Menu font family"
                        onChange={(event) => {
                          setMenuFontFamily(event.target.value);
                          localStorage.setItem("iridine.menuFontFamily", event.target.value);
                        }}
                      >
                        {fontFamilyOptions.map((font) => <option key={font.value} value={font.value}>{font.label}</option>)}
                      </select>
                    </label>
                    <label>
                      <span>Menu Font Size:</span>
                      <input
                        type="number"
                        min="8"
                        max="32"
                        value={menuFontSize}
                        onChange={(event) => {
                          const size = Number(event.target.value);
                          if (!Number.isFinite(size) || size < 8 || size > 32) return;
                          setMenuFontSize(size);
                          localStorage.setItem("iridine.menuFontSize", String(size));
                        }}
                      />
                    </label>
                  </fieldset>
                </div>
              )}

              {openMenu === menu.key && menu.key === "tools" && (
                <div className="dropdown-menu">
                  <button type="button" className="dropdown-action" onClick={() => { openRawStreamWindow(); setOpenMenu(null); }}>
                    Raw stream window
                  </button>
                  <button type="button" className="dropdown-action" onClick={() => { openParserStateWindow(); setOpenMenu(null); }}>
                    Character State
                  </button>
                  <button type="button" className="dropdown-action" onClick={() => { openActionHistoryWindow(); setOpenMenu(null); }}>
                    Action History
                  </button>
                  <button type="button" className="dropdown-action" onClick={() => { openSkillStatisticsWindow(); setOpenMenu(null); }}>
                    Skill Statistics
                  </button>
                  <button type="button" className="dropdown-action" onClick={() => { void openErrorHistory(); setOpenMenu(null); }}>
                    Errors
                  </button>
                  <button type="button" className="dropdown-action" onClick={() => { setLogSettings("screen"); setOpenMenu(null); }}>
                    Play Text Logging
                  </button>
                  <button type="button" className="dropdown-action" onClick={() => { setLogSettings("raw"); setOpenMenu(null); }}>
                    Raw Text Logging
                  </button>
                  <button type="button" className="dropdown-action" onClick={() => { openSyncWindow(); setOpenMenu(null); }}>
                    Cross-Device Sync
                  </button>
                  <div className="dropdown-section">
                    <div className="menu-info">Developer</div>
                    <button type="button" className="dropdown-action" disabled={replayRunning} onClick={() => void parseLogsToActionHistory()}>
                      {replayRunning ? "Parsing logs…" : "Parse logs to action history"}
                    </button>
                    {replayStatus && <div className="menu-info menu-info-wrap">{replayStatus}</div>}
                  </div>
                </div>
              )}
            </div>
          ))}
        </div>

      </header>

      <StatusStrip character={activeCharacter} momentum={momentumStatusVisible ? momentum : null} />

      <div className="workspace" style={{ gridTemplateColumns: `${leftSidebarCollapsed ? "36px" : `${leftSidebarWidth}px`} minmax(0, 1fr) ${rightSidebarCollapsed ? "36px" : `${rightSidebarWidth}px`}` }}>
        <div className={`left-sidebar-shell ${leftSidebarCollapsed ? "left-sidebar-shell-collapsed" : ""}`}>
          {leftSidebarCollapsed ? (
            <button
              type="button"
              className="sidebar-expand-button"
              onClick={() => setLeftSidebarCollapsed(false)}
              aria-label="Expand left sidebar"
              title="Expand sidebar"
            >
              »
            </button>
          ) : (
            <>
              <Sidebar side="left" exits={compassExits} onMove={sendMovement} rooms={mapRoomData.rooms} mapExits={mapExits} terrains={mapRoomData.terrains} lines={lines} rawStream={rawStream} onCollapse={() => setLeftSidebarCollapsed(true)} />
              <div
                className="sidebar-resize-handle sidebar-resize-handle-right"
                role="separator"
                aria-label="Resize left sidebar"
                onPointerDown={resizeLeftSidebar}
                onPointerMove={moveLeftSidebar}
                onPointerUp={stopResizingLeftSidebar}
                onPointerCancel={stopResizingLeftSidebar}
              />
            </>
          )}
        </div>
        <section className="main-text-column" aria-label="Game output">
          <section
            className={`communication-panel ${communicationsCollapsed ? "communication-panel-collapsed" : ""}`}
            aria-label="Communications"
            style={communicationsCollapsed ? undefined : { height: communicationHeight }}
          >
            <div className="communication-panel-header">
              <strong>Communications</strong>
              <button
                type="button"
                className="communication-collapse-button"
                onClick={toggleCommunicationsCollapsed}
                aria-label={`${communicationsCollapsed ? "Expand" : "Collapse"} communications`}
                title={`${communicationsCollapsed ? "Expand" : "Collapse"} communications`}
              >{communicationsCollapsed ? "⌄" : "⌃"}</button>
            </div>
            {!communicationsCollapsed && (
              <>
                <div className="communication-panel-content">
                  {communicationLines.map((line, index) => (
                    <CommunicationLineView key={index} text={line} />
                  ))}
                  <div ref={communicationBottomRef} />
                </div>
                <div
                  className="communication-resize-handle"
                  role="separator"
                  aria-label="Resize communications panel"
                  aria-orientation="horizontal"
                  onPointerDown={startResizingCommunications}
                  onPointerMove={moveResizingCommunications}
                  onPointerUp={stopResizingCommunications}
                  onPointerCancel={stopResizingCommunications}
                />
              </>
            )}
          </section>
          <section
            className="text-window"
            ref={textWindowRef}
            onScroll={(event) => {
              const container = event.currentTarget;
              const atBottom = container.scrollHeight - container.scrollTop - container.clientHeight <= 4;
              transcriptScrollTopRef.current = container.scrollTop;
              if (transcriptAtBottomRef.current !== atBottom) {
                transcriptAtBottomRef.current = atBottom;
                setTranscriptAtBottom(atBottom);
              }
            }}
          >
            {lines.map((line) => (
              <OutputLineView key={line.id} line={line} displayTimestamps={displayTimestamps} />
            ))}
          </section>
          {!transcriptAtBottom && (
            <section className="current-events-panel" aria-label="Current Events">
              <button
                type="button"
                className="current-events-header"
                onClick={() => {
                  const container = textWindowRef.current;
                  if (!container) return;
                  container.scrollTop = container.scrollHeight;
                  transcriptScrollTopRef.current = container.scrollTop;
                  transcriptAtBottomRef.current = true;
                  setTranscriptAtBottom(true);
                }}
                aria-label="Dismiss Current Events preview and scroll to bottom"
                title="Dismiss and scroll to bottom"
              >
                <span className="current-events-dismiss-icon" aria-hidden="true">⌄</span>
                <span className="current-events-title">Current Events</span>
                <span className="current-events-dismiss-icon" aria-hidden="true">⌄</span>
                <span aria-hidden="true" />
                <span className="current-events-dismiss-icon" aria-hidden="true">⌄</span>
              </button>
              <div className="current-events-content" ref={currentEventsRef}>
                {lines.slice(-10).map((line) => (
                  <OutputLineView key={line.id} line={line} displayTimestamps={displayTimestamps} />
                ))}
              </div>
            </section>
          )}
        </section>
        <div className={`right-sidebar-shell ${rightSidebarCollapsed ? "right-sidebar-shell-collapsed" : ""}`}>
          {rightSidebarCollapsed ? (
            <button
              type="button"
              className="sidebar-expand-button"
              onClick={() => setRightSidebarCollapsed(false)}
              aria-label="Expand right sidebar"
              title="Expand sidebar"
            >
              «
            </button>
          ) : (
            <>
              <div
                className="sidebar-resize-handle"
                role="separator"
                aria-label="Resize right sidebar"
                onPointerDown={resizeRightSidebar}
                onPointerMove={moveRightSidebar}
                onPointerUp={stopResizingRightSidebar}
                onPointerCancel={stopResizingRightSidebar}
              />
              <Sidebar
                side="right"
                exits={compassExits}
                onMove={sendMovement}
                rooms={mapRoomData.rooms}
                mapExits={mapExits}
                lines={lines}
                rawStream={rawStream}
                onCollapse={() => setRightSidebarCollapsed(true)}
                automation={{
                  settings: automationSettings,
                  status: automationStatus,
                  characters: [...new Set([...(parserSnapshot?.characters.map((character) => character.name) ?? []), ...(parserSnapshot?.active_character ? [parserSnapshot.active_character] : [])])],
                  activeCharacter: parserSnapshot?.active_character ?? null,
                  onStartScript: (scriptId) => automationRuntimeRef.current?.startScript(scriptId),
                  onStopScript: (scriptId) => automationRuntimeRef.current?.stopScript(scriptId),
                  onToggleTrigger: (triggerId) => {
                    const trigger = automationSettings.triggers.find((item) => item.id === triggerId);
                    if (trigger) automationRuntimeRef.current?.setTriggerEnabled(triggerId, !trigger.enabled);
                  },
                }}
              />
            </>
          )}
        </div>
      </div>

      <form
        className="command-bar"
        onSubmit={(event) => {
          event.preventDefault();
          sendCommand();
        }}
      >
        <span className="prompt">&gt;</span>
        <input
          ref={commandInputRef}
          value={command}
          type={inputMode === "password" ? "password" : "text"}
          onChange={(event) => {
            setCommand(event.target.value);
            setHistoryIndex(null);
          }}
          onKeyDown={(event) => {
            if (event.key === "ArrowUp") {
              event.preventDefault();
              moveHistory("up");
            }

            if (event.key === "ArrowDown") {
              event.preventDefault();
              moveHistory("down");
            }
          }}
          placeholder={getPlaceholder()}
          autoFocus
        />
      </form>

      {showRawStream && (
        <section className="raw-window" aria-label="Raw Stream">
          <div className="raw-window-header">
            <span>Raw Stream</span>
            <div className="raw-window-actions">
              <button type="button" onClick={() => navigator.clipboard.writeText(rawStream.map((entry) => `${entry.direction}: ${entry.text}`).join(""))}>Copy recent</button>
              <button type="button" onClick={() => setRawStream([])}>Clear</button>
              <button type="button" onClick={() => setShowRawStream(false)}>Close</button>
            </div>
          </div>
          <pre className="raw-content">{rawStream.map((entry, index) => (
            <RawStreamLineView key={`${entry.timestamp_ms}-${entry.direction}-${index}`} entry={entry} timestamps={rawTimestamps} />
          ))}</pre>
        </section>
      )}

      {showErrorHistory && (
        <section className="raw-window audit-window" aria-label="Errors">
          <div className="raw-window-header">
            <span>Errors</span>
            <div className="raw-window-actions">
              <button type="button" onClick={() => void openErrorHistory()}>Refresh</button>
              <button type="button" onClick={() => setShowErrorHistory(false)}>Close</button>
            </div>
          </div>
          {auditError && <div className="audit-error">{auditError}</div>}
          <div className="audit-content">
            {auditEvents.length === 0 && <div className="audit-empty">No errors recorded yet.</div>}
            {auditEvents.map((event) => (
              <article className="audit-event" key={event.id}>
                <div className="audit-event-heading">
                  <span className="audit-event-type">{event.event_type}</span>
                  <span>{formatTimestamp(event.timestamp_ms)}</span>
                </div>
                <div className="audit-event-meta">
                  {event.source} · {event.reason}
                  {event.command_id && <> · {event.command_id}</>}
                </div>
                <pre>{JSON.stringify(event.details, null, 2)}</pre>
              </article>
            ))}
          </div>
        </section>
      )}

      {logSettings && (
        <section
          className="raw-window log-settings-window"
          aria-label={logSettings === "raw" ? "Raw Text Logging settings" : "Play Text Logging settings"}
        >
          <div className="raw-window-header">
            <span>{logSettings === "raw" ? "Raw Text Logging" : "Play Text Logging"}</span>
            <button type="button" onClick={() => setLogSettings(null)}>Close</button>
          </div>
          <div className="log-settings-body">
            <label className="settings-enabled"><input type="checkbox" checked={logSettings === "raw" ? rawLoggingEnabled : screenLoggingEnabled} onChange={(event) => {
              const enabled = event.target.checked;
              if (logSettings === "raw") { setRawLoggingEnabled(enabled); localStorage.setItem("iridine.rawEnabled", String(enabled)); }
              else { setScreenLoggingEnabled(enabled); localStorage.setItem("iridine.screenEnabled", String(enabled)); }
            }} /> Enabled</label>
            <label>Log folder</label>
            <input className="log-path" value={logSettings === "raw" ? rawFolder : screenFolder} readOnly />
            <label className="dropdown-check"><input type="checkbox" checked={logSettings === "raw" ? rawTimestamps : screenLogTimestamps} onChange={(event) => logSettings === "raw" ? saveRawTimestamps(event.target.checked) : saveScreenLogTimestamps(event.target.checked)} /> Provide timestamps</label>
            <p>{logSettings === "raw" ? "This log records text exactly as it is received from the server." : "This log mirrors the processed text shown to players on main screen."}</p>
          </div>
        </section>
      )}
    </main>
  );
}

function openRawStreamWindow() {
  if (!("__TAURI_INTERNALS__" in window)) {
    window.open("?window=raw-stream", "iridine-raw-stream", "width=900,height=650,resizable=yes");
    return;
  }

  const existing = WebviewWindow.getByLabel("raw-stream");
  existing.then((window) => {
    if (window) {
      void window.show();
      void window.setFocus();
      return;
    }

    const rawWindow = new WebviewWindow("raw-stream", {
      title: "Iridine Raw Stream",
      url: "/index.html?window=raw-stream",
      width: 900,
      height: 650,
      minWidth: 500,
      minHeight: 300,
      resizable: true,
    });
    rawWindow.once("tauri://error", (event) => console.error("Raw stream window error", event));
  }).catch((error) => console.error("Could not open raw stream window", error));
}

function RawStreamWindow() {
  const [entries, setEntries] = useState<RawStreamEvent[]>([]);
  const [timestamps, setTimestamps] = useState(false);
  const [autoScroll, setAutoScroll] = useState(true);
  const rawContentRef = useRef<HTMLPreElement | null>(null);
  const scrollTopRef = useRef(0);
  const anchorRef = useRef<{ id: string; top: number } | null>(null);

  function captureAnchor(content: HTMLElement) {
    const containerTop = content.getBoundingClientRect().top;
    for (const element of content.querySelectorAll<HTMLElement>("[data-raw-id]")) {
      const rect = element.getBoundingClientRect();
      if (rect.bottom > containerTop) {
        anchorRef.current = { id: element.dataset.rawId ?? "", top: rect.top - containerTop };
        return;
      }
    }
    anchorRef.current = null;
  }

  useEffect(() => {
    let active = true;
    let cleanup: (() => void) | undefined;
    listen<RawStreamEvent>("raw-stream", (event) => {
      setEntries((current) => mergeRawStreamEvents(current, [event.payload]));
    }).then((unlisten) => {
      if (!active) {
        unlisten();
        return;
      }
      cleanup = unlisten;
    });
    invoke<RawStreamEvent[]>("get_raw_history")
      .then((history) => {
        if (active) setEntries((current) => mergeRawStreamEvents(current, history));
      })
      .catch((error) => console.error("Could not load raw stream history:", error));
    return () => {
      active = false;
      cleanup?.();
    };
  }, []);

  useLayoutEffect(() => {
    const content = rawContentRef.current;
    if (!content) return;

    if (autoScroll) {
      content.scrollTop = content.scrollHeight;
      scrollTopRef.current = content.scrollTop;
    } else {
      const anchor = anchorRef.current;
      const element = anchor
        ? content.querySelector<HTMLElement>(`[data-raw-id="${anchor.id}"]`)
        : null;
      if (anchor && element) {
        const top = element.getBoundingClientRect().top - content.getBoundingClientRect().top;
        content.scrollTop += top - anchor.top;
      } else {
        content.scrollTop = scrollTopRef.current;
      }
      scrollTopRef.current = content.scrollTop;
      captureAnchor(content);
    }
  }, [entries, autoScroll]);

  return (
    <main className="raw-window-page">
      <header className="raw-window-header">
        <span>Raw Stream</span>
        <div className="raw-window-actions">
          <label className="raw-window-toggle"><input type="checkbox" checked={timestamps} onChange={(event) => setTimestamps(event.target.checked)} /> Timestamps</label>
          <label className="raw-window-toggle"><input type="checkbox" checked={autoScroll} onChange={(event) => setAutoScroll(event.target.checked)} /> Autoscrolling</label>
          <button type="button" onClick={() => navigator.clipboard.writeText(entries.map((entry) => `${entry.direction}: ${entry.text}`).join(""))}>Copy recent</button>
          <button type="button" onClick={() => setEntries([])}>Clear</button>
        </div>
      </header>
      <pre
        ref={rawContentRef}
        className="raw-content"
        onScroll={(event) => {
          scrollTopRef.current = event.currentTarget.scrollTop;
          captureAnchor(event.currentTarget);
        }}
      >{entries.map((entry, index) => (
        <RawStreamLineView key={`${entry.timestamp_ms}-${entry.direction}-${index}`} entry={entry} timestamps={timestamps} rawWindow />
      ))}</pre>
    </main>
  );
}

function openActionHistoryWindow() {
  if (!("__TAURI_INTERNALS__" in window)) {
    window.open("?window=action-history", "iridine-action-history", "width=1050,height=750,resizable=yes");
    return;
  }

  void WebviewWindow.getByLabel("action-history").then((existing) => {
    if (existing) {
      void existing.show();
      void existing.setFocus();
      return;
    }

    const actionWindow = new WebviewWindow("action-history", {
      title: "Iridine Action History",
      url: "/index.html?window=action-history",
      width: 1050,
      height: 750,
      minWidth: 640,
      minHeight: 420,
      resizable: true,
    });
    actionWindow.once("tauri://error", (event) => console.error("Action history window error", event));
  }).catch((error) => console.error("Could not open action history window", error));
}

function openSkillStatisticsWindow() {
  if (!("__TAURI_INTERNALS__" in window)) {
    window.open("?window=skill-statistics", "iridine-skill-statistics", "width=1050,height=750,resizable=yes");
    return;
  }
  void WebviewWindow.getByLabel("skill-statistics").then((existing) => {
    if (existing) {
      void existing.show();
      void existing.setFocus();
      return;
    }
    const skillWindow = new WebviewWindow("skill-statistics", {
      title: "Iridine Skill Statistics",
      url: "/index.html?window=skill-statistics",
      width: 1050,
      height: 750,
      minWidth: 640,
      minHeight: 420,
      resizable: true,
    });
    skillWindow.once("tauri://error", (event) => console.error("Skill statistics window error", event));
  }).catch((error) => console.error("Could not open skill statistics window", error));
}

// Memory cap for the Actions window; the list renders in pages so the cap can be large.
const MAX_ACTION_HISTORY_RECORDS = 100000;
const ACTION_HISTORY_PAGE_SIZE = 300;
const ACTION_HISTORY_LOAD_BATCH_SIZE = 500;

function mergeActionRecords(existing: ActionRecord[], incoming: ActionRecord[]) {
  const records = new Map(existing.map((record) => [record.id, record]));
  for (const record of incoming) records.set(record.id, record);
  return [...records.values()].sort((a, b) => a.sentAtMs - b.sentAtMs).slice(-MAX_ACTION_HISTORY_RECORDS);
}

function useActionHistory() {
  const [records, setRecords] = useState<ActionRecord[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const pendingHistoryUpdatesRef = useRef<Map<string, ActionRecord> | null>(null);
  const historyLoadRef = useRef<Promise<void> | null>(null);
  const mountedRef = useRef(false);

  async function refreshHistory() {
    while (historyLoadRef.current) {
      await historyLoadRef.current;
      if (!mountedRef.current) return;
    }
    const load = loadHistory();
    historyLoadRef.current = load;
    try {
      await load;
    } finally {
      if (historyLoadRef.current === load) historyLoadRef.current = null;
    }
  }

  async function loadHistory() {
    setLoading(true);
    const pending = new Map<string, ActionRecord>();
    pendingHistoryUpdatesRef.current = pending;
    let snapshotId: number | null = null;
    try {
      const snapshot = await invoke<{ id: number; count: number }>("begin_action_history_load");
      snapshotId = snapshot.id;
      const history: ActionRecord[] = [];
      for (let offset = 0; offset < snapshot.count; offset += ACTION_HISTORY_LOAD_BATCH_SIZE) {
        if (!mountedRef.current) return;
        const batch = await invoke<ActionRecord[]>("get_action_history_batch", { id: snapshot.id, offset });
        if (batch.length !== Math.min(ACTION_HISTORY_LOAD_BATCH_SIZE, snapshot.count - offset)) {
          throw new Error("Action history returned an incomplete batch.");
        }
        history.push(...batch);
        await new Promise<void>((resolve) => setTimeout(resolve, 0));
      }
      if (mountedRef.current) {
        setRecords(pending.size ? mergeActionRecords(history, [...pending.values()]) : history);
        setError(null);
      }
    } catch (reason) {
      if (mountedRef.current) {
        setRecords((current) => mergeActionRecords(current, [...pending.values()]));
        setError(`Could not refresh action history: ${String(reason)}`);
      }
    } finally {
      pendingHistoryUpdatesRef.current = null;
      if (snapshotId !== null) {
        try {
          await invoke("release_action_history_snapshot", { id: snapshotId });
        } catch (reason) {
          if (mountedRef.current) setError(`Could not release action history snapshot: ${String(reason)}`);
          else console.error("Could not release action history snapshot:", reason);
        }
      }
      if (mountedRef.current) setLoading(false);
    }
  }

  useEffect(() => {
    let active = true;
    mountedRef.current = true;
    let unlistenRecord: (() => void) | undefined;
    let unlistenError: (() => void) | undefined;
    let unlistenRebuilt: (() => void) | undefined;
    void listen<ActionRecord>("action-record", (event) => {
      if (pendingHistoryUpdatesRef.current) pendingHistoryUpdatesRef.current.set(event.payload.id, event.payload);
      else setRecords((current) => mergeActionRecords(current, [event.payload]));
    }).then((cleanup) => {
      if (active) {
        unlistenRecord = cleanup;
        void refreshHistory();
      } else cleanup();
    }).catch((reason) => {
      if (active) {
        setError(`Could not subscribe to action history updates: ${String(reason)}`);
        setLoading(false);
      }
    });
    void listen<string>("action-history-error", (event) => {
      setError(`Action history error: ${event.payload}`);
    }).then((cleanup) => {
      if (active) unlistenError = cleanup;
      else cleanup();
    }).catch((reason) => {
      if (active) setError(`Could not subscribe to action history errors: ${String(reason)}`);
    });
    void listen("action-history-rebuilt", () => {
      void refreshHistory();
    }).then((cleanup) => {
      if (active) unlistenRebuilt = cleanup;
      else cleanup();
    }).catch((reason) => {
      if (active) setError(`Could not subscribe to action history rebuilds: ${String(reason)}`);
    });
    return () => {
      active = false;
      mountedRef.current = false;
      unlistenRecord?.();
      unlistenError?.();
      unlistenRebuilt?.();
    };
  }, []);

  return { records, error, loading, refreshHistory };
}

type ActionHistoryTab = "combat-offensive" | "combat-defense" | "noncombat";
type ActionHistorySort = "date" | "character" | "actionType";
type ActionHistoryBooleanFilter = "any" | "true" | "false";
type ActionHistorySuccessComparison = "" | "greaterThanOrEqual" | "lessThanOrEqual";
type ActionHistoryCharacterSelection =
  | { kind: "default" }
  | { kind: "any" }
  | { kind: "character"; name: string };

type ActionHistoryFilter = {
  id: number;
  startDate: string;
  endDate: string;
  actionTypeByTab: Record<ActionHistoryTab, string>;
  hit: ActionHistoryBooleanFilter;
  successComparison: ActionHistorySuccessComparison;
  successValue: string;
  action: string;
  damage: ActionHistoryBooleanFilter;
  crit: ActionHistoryBooleanFilter;
  bleeding: ActionHistoryBooleanFilter;
  stun: ActionHistoryBooleanFilter;
  triggeredCo: ActionHistoryBooleanFilter;
  brokeBone: ActionHistoryBooleanFilter;
  playerStunned: ActionHistoryBooleanFilter;
};

function createActionHistoryFilter(id: number): ActionHistoryFilter {
  return {
    id, startDate: "", endDate: "",
    actionTypeByTab: { "combat-offensive": "", "combat-defense": "", noncombat: "" },
    hit: "any", successComparison: "", successValue: "", action: "", damage: "any",
    crit: "any", bleeding: "any", stun: "any", triggeredCo: "any", brokeBone: "any", playerStunned: "any",
  };
}

function getActionHistoryTab(record: ActionRecord): ActionHistoryTab {
  if (record.actionType === "combat.defense") {
    return "combat-defense";
  }
  if (record.actionType.startsWith("combat.") || record.actionType.startsWith("dual_axes.")) {
    return "combat-offensive";
  }
  if (record.actionType.startsWith("noncombat.") || record.actionType === "action.unclassified") {
    return "noncombat";
  }
  return "noncombat";
}

function matchesBooleanFilter(value: boolean | null, filter: ActionHistoryBooleanFilter) {
  if (filter === "any") return true;
  if (value === null) return false;
  return value === (filter === "true");
}

function ActionHistoryWindow() {
  const { records, error, loading, refreshHistory } = useActionHistory();
  const [activeTab, setActiveTab] = useState<ActionHistoryTab>("combat-offensive");
  const [sortBarExpanded, setSortBarExpanded] = useState(false);
  const [filterBarExpanded, setFilterBarExpanded] = useState(false);
  const [sortBy, setSortBy] = useState<ActionHistorySort>("date");
  const [sortDirection, setSortDirection] = useState<"newest" | "oldest">("newest");
  const [filters, setFilters] = useState<ActionHistoryFilter[]>(() => [createActionHistoryFilter(1)]);
  const [characterSelection, setCharacterSelection] = useState<ActionHistoryCharacterSelection>({ kind: "default" });
  const [activeCharacter, setActiveCharacter] = useState<string | null>(null);
  const [characterError, setCharacterError] = useState<string | null>(null);
  const nextFilterId = useRef(2);
  const [shownCount, setShownCount] = useState(ACTION_HISTORY_PAGE_SIZE);
  const tabs: { id: ActionHistoryTab; label: string }[] = [
    { id: "combat-offensive", label: "Combat Offensive" },
    { id: "combat-defense", label: "Combat Defense" },
    { id: "noncombat", label: "Non-combat" },
  ];
  const characters = useMemo(() => [...new Set(records.map((record) => record.character || ""))]
    .sort((a, b) => a === "" ? 1 : b === "" ? -1 : a.localeCompare(b)), [records]);
  const character = characterSelection.kind === "character" && characters.includes(characterSelection.name)
    ? characterSelection.name
    : activeCharacter !== null && characters.includes(activeCharacter)
      ? activeCharacter : characters[0] ?? null;
  useEffect(() => {
    let active = true;
    void invoke<ParserSnapshot>("get_parser_snapshot").then((snapshot) => {
      if (active) setActiveCharacter(snapshot.active_character);
    }).catch((reason) => {
      if (active) setCharacterError(`Could not determine the current character: ${String(reason)}`);
    });
    return () => { active = false; };
  }, []);
  useEffect(() => {
    setShownCount(ACTION_HISTORY_PAGE_SIZE);
  }, [activeTab, sortBy, sortDirection, filters, character, characterSelection.kind]);
  const characterRecords = useMemo(() => characterSelection.kind === "any"
    ? records
    : character === null ? [] : records.filter((record) => (record.character || "") === character),
  [records, character, characterSelection.kind]);
  const actionTypes = useMemo(() => [...new Set(
    records
      .filter((record) => getActionHistoryTab(record) === activeTab)
      .map((record) => record.actionType),
  )].sort((a, b) => a.localeCompare(b)), [records, activeTab]);
  const tabCounts = useMemo(() => {
    const counts: Record<ActionHistoryTab, number> = { "combat-offensive": 0, "combat-defense": 0, noncombat: 0 };
    for (const record of characterRecords) counts[getActionHistoryTab(record)]++;
    return counts;
  }, [characterRecords]);
  const filterResults = useMemo(() => {
    let remaining = characterRecords.filter((record) => getActionHistoryTab(record) === activeTab);
    const stages = filters.map((filter) => {
      const inputCount = remaining.length;
      const start = filter.startDate ? new Date(`${filter.startDate}T00:00:00`).getTime() : null;
      const end = filter.endDate ? new Date(`${filter.endDate}T23:59:59.999`).getTime() : null;
      const actionText = filter.action.trim().toLowerCase();
      const threshold = Number(filter.successValue);
      remaining = remaining.filter((record) => {
        if (start !== null && record.sentAtMs < start) return false;
        if (end !== null && record.sentAtMs > end) return false;
        if (filter.actionTypeByTab[activeTab] && record.actionType !== filter.actionTypeByTab[activeTab]) return false;
        if (!matchesBooleanFilter(record.outcome.hit, filter.hit)) return false;
        if (filter.successComparison && filter.successValue !== "") {
          const success = record.outcome.success;
          if (success === null || !Number.isFinite(threshold)) return false;
          if (filter.successComparison === "greaterThanOrEqual" && success < threshold) return false;
          if (filter.successComparison === "lessThanOrEqual" && success > threshold) return false;
        }
        if (filter.action && !record.outcome.action?.toLowerCase().includes(actionText)) return false;
        if (!matchesBooleanFilter(record.outcome.damage.length > 0, filter.damage)) return false;
        if (!matchesBooleanFilter(record.outcome.crit, filter.crit)
          || !matchesBooleanFilter(record.outcome.causedStun, filter.stun)
          || !matchesBooleanFilter(record.outcome.brokeBone, filter.brokeBone)) return false;
        if (activeTab === "combat-defense") {
          if (!matchesBooleanFilter(record.stunned, filter.playerStunned)) return false;
        } else if (!matchesBooleanFilter(record.outcome.causedBleeding ?? null, filter.bleeding)
          || !matchesBooleanFilter(record.outcome.triggeredCo ?? null, filter.triggeredCo)) {
          return false;
        }
        return true;
      });
      return { inputCount, matchedCount: remaining.length };
    });
    return { stages, records: remaining };
  }, [characterRecords, activeTab, filters]);
  const visibleRecords = useMemo(() => [...filterResults.records].sort((a, b) => {
    const direction = sortDirection === "newest" ? -1 : 1;
    if (sortBy === "character") {
      const characterOrder = (a.character ?? "").localeCompare(b.character ?? "");
      if (characterOrder !== 0) return characterOrder;
    } else if (sortBy === "actionType") {
      const typeOrder = a.actionType.localeCompare(b.actionType);
      if (typeOrder !== 0) return typeOrder;
    }
    return (a.sentAtMs - b.sentAtMs) * direction;
  }), [
    filterResults, sortBy, sortDirection,
  ]);
  function updateFilter(id: number, update: Partial<ActionHistoryFilter>) {
    setFilters((current) => current.map((filter) => filter.id === id ? { ...filter, ...update } : filter));
  }
  const booleanFilterOptions: { value: ActionHistoryBooleanFilter; label: string }[] = [
    { value: "any", label: "Any" },
    { value: "true", label: "Yes" },
    { value: "false", label: "No" },
  ];
  const booleanFilterSelect = (
    label: string,
    value: ActionHistoryBooleanFilter,
    setValue: (value: ActionHistoryBooleanFilter) => void,
  ) => (
    <label className="action-history-control">
      <span>{label}</span>
      <select value={value} onChange={(event) => setValue(event.target.value as ActionHistoryBooleanFilter)}>
        {booleanFilterOptions.map((option) => <option key={option.value} value={option.value}>{option.label}</option>)}
      </select>
    </label>
  );

  return (
    <main className="raw-window-page">
      <header className="raw-window-header">
        <span>Action History ({characterRecords.length}){loading ? " – Loading action history, please wait…" : ""}</span>
        <div className="raw-window-actions">
          <button type="button" disabled={loading} onClick={() => void refreshHistory()}>Refresh</button>
        </div>
      </header>
      <div className="action-history-tabs" role="tablist" aria-label="Action history categories">
        {tabs.map((tab) => (
          <button
            key={tab.id}
            type="button"
            role="tab"
            aria-selected={activeTab === tab.id}
            className={activeTab === tab.id ? "action-history-tab action-history-tab-active" : "action-history-tab"}
            onClick={() => setActiveTab(tab.id)}
          >
            {tab.label} ({tabCounts[tab.id]})
          </button>
        ))}
      </div>
      <section className="action-history-toolbar" aria-label="Action history sorting">
        <div className="action-history-toolbar-heading">
          <strong>Sort</strong>
          <button type="button" onClick={() => setSortBarExpanded((expanded) => !expanded)}>
            {sortBarExpanded ? "Collapse" : "Expand"}
          </button>
        </div>
        {sortBarExpanded && (
          <div className="action-history-controls">
            <label className="action-history-control">
              <span>Sort by</span>
              <select value={sortBy} onChange={(event) => setSortBy(event.target.value as ActionHistorySort)}>
                <option value="date">Date</option>
                <option value="character">Character</option>
                <option value="actionType">Action type</option>
              </select>
            </label>
            <label className="action-history-control">
              <span>Date order</span>
              <select value={sortDirection} onChange={(event) => setSortDirection(event.target.value as "newest" | "oldest")}>
                <option value="newest">Newest first</option>
                <option value="oldest">Oldest first</option>
              </select>
            </label>
          </div>
        )}
      </section>
      <section className="action-history-toolbar" aria-label="Action history filters">
        <div className="action-history-toolbar-heading">
          <div className="action-history-filter-heading">
            <strong>Filters</strong>
            <label className="action-history-control action-history-character-select">
              <span>Character</span>
              <select
                value={characterSelection.kind === "any" ? "any" : `character:${character ?? ""}`}
                onChange={(event) => {
                  const value = event.target.value;
                  setCharacterSelection(value === "any"
                    ? { kind: "any" }
                    : { kind: "character", name: value.slice("character:".length) });
                }}
                disabled={characters.length === 0}
              >
                {characters.length === 0 && <option value="character:">No characters</option>}
                <option value="any">Any</option>
                {characters.map((name) => <option key={name} value={`character:${name}`}>{name || "Unknown character"}</option>)}
              </select>
            </label>
          </div>
          <span>{visibleRecords.length} actions shown</span>
          <button type="button" onClick={() => setFilterBarExpanded((expanded) => !expanded)}>
            {filterBarExpanded ? "Collapse" : "Expand"}
          </button>
        </div>
        {filterBarExpanded && (
          <div className="action-history-filter-list">
            {filters.map((filter, index) => {
              const result = filterResults.stages[index];
              const percent = result.inputCount === 0 ? 0 : (result.matchedCount / result.inputCount) * 100;
              return <section className="action-history-filter-stage" key={filter.id} aria-label={`Filter ${index + 1}`}>
                <div className="action-history-toolbar-heading">
                  <strong>Filter {index + 1}</strong>
                  {filters.length > 1 && <button type="button" onClick={() => setFilters((current) => current.filter((item) => item.id !== filter.id))}
                    aria-label={`Remove filter ${index + 1}`}>Remove</button>}
                </div>
                <div className="action-history-controls">
                  <label className="action-history-control">
                    <span>From</span>
                    <input type="date" value={filter.startDate} onChange={(event) => updateFilter(filter.id, { startDate: event.target.value })} />
                  </label>
                  <label className="action-history-control">
                    <span>To</span>
                    <input type="date" value={filter.endDate} onChange={(event) => updateFilter(filter.id, { endDate: event.target.value })} />
                  </label>
                  <label className="action-history-control">
                    <span>Action type</span>
                    <select
                      value={filter.actionTypeByTab[activeTab]}
                      onChange={(event) => updateFilter(filter.id, { actionTypeByTab: { ...filter.actionTypeByTab, [activeTab]: event.target.value } })}
                    >
                      <option value="">Any</option>
                      {actionTypes.map((actionType) => <option key={actionType} value={actionType}>{actionType}</option>)}
                    </select>
                  </label>
                  {booleanFilterSelect("Hit", filter.hit, (hit) => updateFilter(filter.id, { hit }))}
                  <label className="action-history-control">
                    <span>Success</span>
                    <select
                      value={filter.successComparison}
                      onChange={(event) => updateFilter(filter.id, { successComparison: event.target.value as ActionHistorySuccessComparison })}
                    >
                      <option value="">Any</option>
                      <option value="greaterThanOrEqual">Greater than or equal to</option>
                      <option value="lessThanOrEqual">Less than or equal to</option>
                    </select>
                  </label>
                  {filter.successComparison && (
                    <label className="action-history-control">
                      <span>Success value</span>
                      <input
                        type="number"
                        min="1"
                        max="100"
                        value={filter.successValue}
                        onChange={(event) => updateFilter(filter.id, { successValue: event.target.value })}
                        aria-label="Success value"
                      />
                    </label>
                  )}
                  <label className="action-history-control action-history-action-filter">
                    <span>Action text</span>
                    <input type="search" value={filter.action} onChange={(event) => updateFilter(filter.id, { action: event.target.value })} placeholder="Contains..." />
                  </label>
                  {booleanFilterSelect("Damage", filter.damage, (damage) => updateFilter(filter.id, { damage }))}
                  {booleanFilterSelect("Crit", filter.crit, (crit) => updateFilter(filter.id, { crit }))}
                  {activeTab === "combat-defense"
                    ? booleanFilterSelect("Player stunned", filter.playerStunned, (playerStunned) => updateFilter(filter.id, { playerStunned }))
                    : booleanFilterSelect("Caused bleeding", filter.bleeding, (bleeding) => updateFilter(filter.id, { bleeding }))}
                  {booleanFilterSelect("Caused stun", filter.stun, (stun) => updateFilter(filter.id, { stun }))}
                  {activeTab !== "combat-defense" && booleanFilterSelect("Triggered CO", filter.triggeredCo, (triggeredCo) => updateFilter(filter.id, { triggeredCo }))}
                  {booleanFilterSelect("Broke bone", filter.brokeBone, (brokeBone) => updateFilter(filter.id, { brokeBone }))}
                  <div className="action-history-control">
                    <span>Matching actions</span>
                    <strong>{result.matchedCount} of {result.inputCount} {Number(percent.toFixed(2))}%</strong>
                  </div>
                </div>
              </section>;
            })}
            <button type="button" className="action-history-add-filter" onClick={() => {
              const id = nextFilterId.current++;
              setFilters((current) => [...current, createActionHistoryFilter(id)]);
            }}>Add filter</button>
          </div>
        )}
      </section>
      {characterError && <div className="audit-error">{characterError}</div>}
      {error && <div className="audit-error">{error}</div>}
      <div className="audit-content">
        {visibleRecords.length === 0 && <div className="audit-empty">No matching {tabs.find((tab) => tab.id === activeTab)?.label ?? activeTab} action records.</div>}
        {visibleRecords.slice(0, shownCount).map((record) => (
          <article className="audit-event action-record" key={record.id}>
            <div className="audit-event-heading">
              <span className="audit-event-type">{record.actionName}</span>
              <span>{formatLocalTimestamp(record.sentAtMs)}</span>
            </div>
            <div className="audit-event-meta">
              {record.character && <>{record.character} · </>}{record.actionType} · {record.command}
              {" · "}{record.status}
              {record.busyDurationMs !== null && <> · Busy {record.busyDurationMs} ms</>}
            </div>
            <div className="action-outcome">
              <span>{record.outcome.hit === null ? "Outcome pending" : record.outcome.hit ? "Hit" : "Miss"}</span>
              {record.outcome.success !== null && <span>Success {record.outcome.success}</span>}
              {record.outcome.roll !== null && <span>Roll {record.outcome.roll}</span>}
              {record.postAttackMomentum != null && <span>Momentum {record.postAttackMomentum}/5</span>}
              {typeof record.skillRanks === "number" && <span>Skill Ranks {record.skillRanks}</span>}
              {record.outcome.crit && <span>Critical</span>}
              {record.outcome.causedBleeding && <span>Bleeding</span>}
              {record.outcome.causedStun && <span>Stun</span>}
              {record.actionType === "combat.defense" && record.stunned && <span>Player stunned</span>}
              {record.outcome.causedKnockdown && <span>Knockdown</span>}
              {record.outcome.triggeredCo && <span>Cunning Opportunist</span>}
              {record.outcome.brokeBone && <span>Bone break</span>}
            </div>
            {record.outcome.action && <p className="action-text">{record.outcome.action}</p>}
            {record.outcome.damage.map((damage, index) => (
              <div className="action-damage" key={`${record.id}-damage-${index}`}>
                {damage.damage}{damage.location && <> · {damage.location}</>}
              </div>
            ))}
            <details>
              <summary>Action details</summary>
              <pre>{JSON.stringify({
                outcome: record.outcome,
                postAttackMomentum: record.postAttackMomentum,
                skillRanks: record.skillRanks,
                encumbrance: record.encumbrance,
                fatigue: record.fatigue,
                fatigueAfter: record.fatigueAfter,
                health: record.health,
                healthMax: record.healthMax,
                healthPoints: record.healthPoints,
                hydrationCondition: record.hydrationCondition,
                lighting: record.lighting,
                position: record.position,
                satiation: record.satiation,
                stance: record.stance,
                stunned: record.stunned,
                target: record.target,
                wieldedItems: record.wieldedItems,
                events: record.events,
                commandId: record.commandId,
                busyStartedAtMs: record.busyStartedAtMs,
                busyEndedAtMs: record.busyEndedAtMs,
              }, null, 2)}</pre>
            </details>
          </article>
        ))}
        {visibleRecords.length > shownCount && (
          <button type="button" onClick={() => setShownCount((count) => count + ACTION_HISTORY_PAGE_SIZE)}>
            Show more ({shownCount} of {visibleRecords.length} shown)
          </button>
        )}
      </div>
    </main>
  );
}

const skillStatisticColumns: { id: SkillStatistic; label: string }[] = [
  { id: "hits", label: "Hits" },
  { id: "crits", label: "Crits" },
  { id: "stuns", label: "Stuns" },
  { id: "co", label: "CO" },
  { id: "trips", label: "Trips" },
  { id: "breaks", label: "Breaks" },
];

function SkillStatisticsWindow() {
  const { records, error, loading, refreshHistory } = useActionHistory();
  const [snapshot, setSnapshot] = useState<ParserSnapshot | null>(null);
  const [parserError, setParserError] = useState<string | null>(null);
  const [selection, setSelection] = useState<ActionHistoryCharacterSelection>({ kind: "default" });
  const [skillSet, setSkillSet] = useState("Dual Axes");
  const [comparison, setComparison] = useState<SuccessComparison>("");
  const [successValue, setSuccessValue] = useState("");
  const [columns, setColumns] = useState<SkillStatistic[]>(() => skillStatisticColumns.map((column) => column.id));
  const [hiddenSkills, setHiddenSkills] = useState<Set<string>>(() => new Set());

  useEffect(() => {
    let active = true;
    let receivedUpdate = false;
    let unlisten: (() => void) | undefined;
    void listen<ParserSnapshot>("parser-snapshot", (event) => {
      receivedUpdate = true;
      if (active) {
        setSnapshot(event.payload);
        setParserError(null);
      }
    }).then((cleanup) => {
      if (!active) {
        cleanup();
        return;
      }
      unlisten = cleanup;
      void invoke<ParserSnapshot>("get_parser_snapshot").then((current) => {
        if (active && !receivedUpdate) setSnapshot(current);
      }).catch((reason) => {
        if (active) setParserError(`Could not load character state: ${String(reason)}`);
      });
    }).catch((reason) => {
      if (active) setParserError(`Could not subscribe to character state: ${String(reason)}`);
    });
    return () => {
      active = false;
      unlisten?.();
    };
  }, []);

  const characters = useMemo(() => [...new Set([
    ...records.map((record) => record.character || ""),
    ...(snapshot?.characters.map((character) => character.name) ?? []),
    ...(snapshot?.active_character ? [snapshot.active_character] : []),
  ])].sort((a, b) => a === "" ? 1 : b === "" ? -1 : a.localeCompare(b)), [records, snapshot]);
  const character = selection.kind === "character" && characters.includes(selection.name)
    ? selection.name
    : snapshot?.active_character ?? characters[0] ?? null;
  const rows = useMemo(() => {
    const selectedRecords = selection.kind === "any"
      ? records
      : records.filter((record) => character !== null && (record.character || "") === character);
    const selectedCharacters = selection.kind === "any"
      ? snapshot?.characters ?? []
      : snapshot?.characters.filter((item) => item.name === character) ?? [];
    const learnedSkills = selectedCharacters.flatMap((item) => Object.keys(item.skills));
    return calculateSkillStatistics(selectedRecords, skillSet, learnedSkills, comparison, successValue)
      .sort((a, b) => Number(hiddenSkills.has(`${skillSet}:${a.name}`)) - Number(hiddenSkills.has(`${skillSet}:${b.name}`))
        || a.name.localeCompare(b.name));
  }, [records, snapshot, selection.kind, character, skillSet, comparison, successValue, hiddenSkills]);

  return (
    <main className="raw-window-page">
      <header className="raw-window-header">
        <span>Skill Statistics{loading ? " – Loading action history, please wait…" : ""}</span>
        <div className="raw-window-actions">
          <button type="button" disabled={loading} onClick={() => void refreshHistory()}>Refresh</button>
        </div>
      </header>
      <section className="action-history-toolbar" aria-label="Skill statistics filters">
        <div className="action-history-controls">
          <label className="action-history-control">
            <span>Character</span>
            <select
              value={selection.kind === "any" ? "any" : `character:${character ?? ""}`}
              onChange={(event) => setSelection(event.target.value === "any"
                ? { kind: "any" }
                : { kind: "character", name: event.target.value.slice("character:".length) })}
            >
              {character === null && <option value="character:">No character</option>}
              <option value="any">Any</option>
              {characters.map((name) => <option key={name} value={`character:${name}`}>{name || "Unknown character"}</option>)}
            </select>
          </label>
          <label className="action-history-control">
            <span>Skill set</span>
            <select value={skillSet} onChange={(event) => setSkillSet(event.target.value)}>
              {skillSets.map((name) => <option key={name} value={name}>{name}</option>)}
            </select>
          </label>
          <label className="action-history-control">
            <span>Success</span>
            <select value={comparison} onChange={(event) => setComparison(event.target.value as SuccessComparison)}>
              <option value="">Any</option>
              <option value="greaterThanOrEqual">Greater than or equal to</option>
              <option value="lessThanOrEqual">Less than or equal to</option>
            </select>
          </label>
          {comparison && <label className="action-history-control">
            <span>Success value</span>
            <input type="number" min="1" max="100" value={successValue} onChange={(event) => setSuccessValue(event.target.value)} />
          </label>}
        </div>
        <div className="skill-statistics-columns" aria-label="Visible statistics">
          {skillStatisticColumns.map((column) => <label key={column.id}>
            <input type="checkbox" checked={columns.includes(column.id)} onChange={(event) => {
              const checked = event.target.checked;
              setColumns((current) => checked ? [...current, column.id] : current.filter((id) => id !== column.id));
            }} />
            {column.label}
          </label>)}
        </div>
      </section>
      {parserError && <div className="audit-error">{parserError}</div>}
      {error && <div className="audit-error">{error}</div>}
      <div className="skill-statistics-content">
        <p>Percentages are based on matching attempts; Hits excludes attempts with an unknown hit. Trips include recorded knockdowns.</p>
        {rows.length === 0
          ? <p>No classified actions or matching character skills for this skill set.</p>
          : <table>
            <thead><tr><th scope="col">Skill</th><th scope="col">Count</th>{skillStatisticColumns.filter((column) => columns.includes(column.id))
              .map((column) => <th scope="col" key={column.id}>{column.label}</th>)}</tr></thead>
            <tbody>{rows.map((row) => {
              const key = `${skillSet}:${row.name}`;
              const enabled = !hiddenSkills.has(key);
              return <tr key={key}>
                <th scope="row"><label><input type="checkbox" checked={enabled} onChange={(event) => {
                  const checked = event.target.checked;
                  setHiddenSkills((current) => {
                    const next = new Set(current);
                    if (checked) next.delete(key);
                    else next.add(key);
                    return next;
                  });
                }} /> {row.name}</label></th>
                <td>{enabled ? row.attempts : "—"}</td>
                {skillStatisticColumns.filter((column) => columns.includes(column.id)).map((column) => {
                  const denominator = column.id === "hits" ? row.hitAttempts : row.attempts;
                  return <td key={column.id}>{enabled && denominator > 0
                    ? `${Number(((row.counts[column.id] / denominator) * 100).toFixed(2))}%`
                    : "—"}</td>;
                })}
              </tr>;
            })}</tbody>
          </table>}
      </div>
    </main>
  );
}

function formatRawTimestamp(timestamp: number) {
  return new Date(timestamp).toISOString().replace("T", " ").replace("Z", "");
}

function formatLocalTimestamp(timestamp: number) {
  const date = new Date(timestamp);
  const pad = (value: number, length = 2) => String(value).padStart(length, "0");
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} `
    + `${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}.${pad(date.getMilliseconds(), 3)}`;
}

function formatTimestamp(timestamp: number) {
  return new Date(timestamp).toISOString().replace("T", " ").replace("Z", "");
}

function openAutomationSettingsWindow(section: "scripts" | "triggers") {
  const url = `/index.html?window=automation-settings&section=${section}`;
  if (!("__TAURI_INTERNALS__" in window)) {
    window.open(url, "iridine-automation-settings", "width=820,height=680,resizable=yes");
    return;
  }

  void WebviewWindow.getByLabel("automation-settings").then((existing) => {
    if (existing) {
      void existing.show();
      void existing.setFocus();
      return;
    }

    const settingsWindow = new WebviewWindow("automation-settings", {
      title: "Scripts and Triggers",
      url,
      width: 820,
      height: 680,
      minWidth: 620,
      minHeight: 480,
      resizable: true,
    });
    settingsWindow.once("tauri://error", (event) => console.error("Automation settings window error", event));
  }).catch((error) => console.error("Could not open automation settings window", error));
}

type AutomationWaitKind = "busy" | "seconds" | "screen-text" | "raw-text" | "loop";
type AutomationTriggerRunWaitKind = "immediate" | Exclude<AutomationWaitKind, "loop">;
type AutomationStepPreview = {
  id: number;
  action: string;
  waitKind: AutomationWaitKind;
  waitValue: string;
  repeatOnFail?: boolean;
  loopStart?: number;
  loopEnd?: number;
  loopCount?: string;
};
type AutomationTriggerConditionKind = "busy" | "character-state" | "screen-text" | "raw-text";
type AutomationTriggerCondition = {
  id: number;
  kind: AutomationTriggerConditionKind;
  stateName: string;
  stateOperator: "at-or-below" | "at-or-above";
  stateValue: string;
  value: string;
};
type AutomationAfterTrigger = "resume" | "switch" | "stop";
type AutomationTriggerPreview = {
  id: number;
  name: string;
  character: string | null;
  priority: number;
  enabled: boolean;
  runWaitKind: AutomationTriggerRunWaitKind;
  runWaitValue: string;
  conditions: AutomationTriggerCondition[];
  steps: AutomationStepPreview[];
  afterTrigger: AutomationAfterTrigger;
  switchScriptId: number | null;
};
type AutomationTriggerInput = Omit<AutomationTriggerPreview, "character" | "enabled" | "priority" | "runWaitKind" | "runWaitValue"> & {
  character?: string | null;
  enabled?: boolean;
  priority?: number;
  runWaitKind?: AutomationTriggerRunWaitKind;
  runWaitValue?: string;
};
type AutomationScriptPreview = {
  id: number;
  name: string;
  character: string | null;
  steps: AutomationStepPreview[];
  enabledTriggerIds: number[];
  disableTriggerOnStopIds: number[];
};
type AutomationSettingsData = {
  scripts: AutomationScriptPreview[];
  triggers: AutomationTriggerPreview[];
};
type AutomationScriptInput = Omit<AutomationScriptPreview, "character" | "disableTriggerOnStopIds"> & {
  character?: string | null;
  disableTriggerOnStopIds?: number[];
};
type AutomationSettingsInput = {
  scripts: AutomationScriptInput[];
  triggers: (Pick<AutomationTriggerInput, "id" | "name"> & Partial<Omit<AutomationTriggerInput, "id" | "name">>)[];
};

const waitKindLabels: Record<AutomationWaitKind, string> = {
  busy: "You are no longer busy. Appears on screen.",
  seconds: "Seconds",
  "screen-text": "Custom text appears on player screen.",
  "raw-text": "Custom text appears in raw stream.",
  loop: "Loop actions",
};

function parseAutomationWaitKind(value: string): AutomationWaitKind {
  switch (value) {
    case "seconds":
    case "screen-text":
    case "raw-text":
    case "loop":
      return value;
    default:
      return "busy";
  }
}

const automationSettingsStorageKey = "iridine.automationSettings";
const automationJsonFilter = [{ name: "JSON", extensions: ["json"] }];

function isAutomationStep(value: unknown): value is AutomationStepPreview {
  if (typeof value !== "object" || value === null) return false;
  const step = value as Record<string, unknown>;
  return typeof step.id === "number"
    && typeof step.action === "string"
    && ["busy", "seconds", "screen-text", "raw-text", "loop"].includes(String(step.waitKind))
    && typeof step.waitValue === "string"
    && (step.repeatOnFail === undefined || typeof step.repeatOnFail === "boolean")
    && (step.loopStart === undefined || typeof step.loopStart === "number")
    && (step.loopEnd === undefined || typeof step.loopEnd === "number")
    && (step.loopCount === undefined || typeof step.loopCount === "string");
}

function isAutomationTriggerCondition(value: unknown): value is AutomationTriggerCondition {
  if (typeof value !== "object" || value === null) return false;
  const condition = value as Record<string, unknown>;
  return typeof condition.id === "number"
    && ["busy", "character-state", "screen-text", "raw-text"].includes(String(condition.kind))
    && typeof condition.stateName === "string"
    && ["at-or-below", "at-or-above"].includes(String(condition.stateOperator))
    && typeof condition.stateValue === "string"
    && typeof condition.value === "string";
}

function isAutomationScript(value: unknown): value is AutomationScriptInput {
  if (typeof value !== "object" || value === null) return false;
  const script = value as Record<string, unknown>;
  return typeof script.id === "number"
    && typeof script.name === "string"
    && (script.character === undefined || script.character === null || (typeof script.character === "string" && script.character.length > 0))
    && Array.isArray(script.steps)
    && script.steps.every(isAutomationStep)
    && Array.isArray(script.enabledTriggerIds)
    && script.enabledTriggerIds.every((id) => typeof id === "number")
    && (script.disableTriggerOnStopIds === undefined
      || (Array.isArray(script.disableTriggerOnStopIds)
        && script.disableTriggerOnStopIds.every((id) => typeof id === "number")));
}

function isAutomationTrigger(value: unknown): value is AutomationTriggerInput {
  if (typeof value !== "object" || value === null) return false;
  const trigger = value as Record<string, unknown>;
  return typeof trigger.id === "number"
    && typeof trigger.name === "string"
    && (trigger.character === undefined || trigger.character === null || (typeof trigger.character === "string" && trigger.character.length > 0))
    && (trigger.priority === undefined || (typeof trigger.priority === "number" && Number.isInteger(trigger.priority) && trigger.priority > 0))
    && (trigger.enabled === undefined || typeof trigger.enabled === "boolean")
    && (trigger.runWaitKind === undefined
      || ["immediate", "busy", "seconds", "screen-text", "raw-text"].includes(String(trigger.runWaitKind)))
    && (trigger.runWaitValue === undefined || typeof trigger.runWaitValue === "string")
    && Array.isArray(trigger.conditions)
    && trigger.conditions.every(isAutomationTriggerCondition)
    && Array.isArray(trigger.steps)
    && trigger.steps.every(isAutomationStep)
    && ["resume", "switch", "stop"].includes(String(trigger.afterTrigger))
    && (typeof trigger.switchScriptId === "number" || trigger.switchScriptId === null);
}

function automationFileName(name: string, fallback: string) {
  const cleaned = name.trim().replace(/[<>:"/\\|?*\x00-\x1f]/g, "_").replace(/[. ]+$/g, "");
  return `${cleaned || fallback}.json`;
}

function downloadAutomationJson(fileName: string, value: unknown) {
  const url = URL.createObjectURL(new Blob([JSON.stringify(value, null, 2)], { type: "application/json" }));
  const anchor = document.createElement("a");
  anchor.href = url;
  anchor.download = fileName;
  anchor.click();
  window.setTimeout(() => URL.revokeObjectURL(url), 1000);
}

function chooseAutomationJsonFile(): Promise<File | null> {
  return new Promise((resolve) => {
    const input = document.createElement("input");
    input.type = "file";
    input.accept = ".json,application/json";
    input.addEventListener("change", () => resolve(input.files?.[0] ?? null), { once: true });
    input.addEventListener("cancel", () => resolve(null), { once: true });
    input.click();
  });
}

function createDefaultAutomationSettings(): AutomationSettingsData {
  const defaultConditions: AutomationTriggerCondition[] = [{
    id: 1,
    kind: "character-state",
    stateName: "Fatigue",
    stateOperator: "at-or-below",
    stateValue: "15",
    value: "",
  }];
  const defaultTriggerSteps: AutomationStepPreview[] = [
    { id: 1, action: "rest", waitKind: "busy", waitValue: "" },
    { id: 2, action: "", waitKind: "busy", waitValue: "" },
  ];
  return {
    scripts: [
      {
        id: 1,
        name: "Dual Axe Training",
        character: null,
        steps: [
          { id: 1, action: "lb", waitKind: "busy", waitValue: "" },
          { id: 2, action: "st", waitKind: "busy", waitValue: "" },
          { id: 3, action: "", waitKind: "busy", waitValue: "" },
        ],
        enabledTriggerIds: [1],
        disableTriggerOnStopIds: [1],
      },
      {
        id: 2,
        name: "Rest and Recover",
        character: null,
        steps: [{ id: 1, action: "", waitKind: "busy", waitValue: "" }],
        enabledTriggerIds: [],
        disableTriggerOnStopIds: [],
      },
    ],
    triggers: [
      {
        id: 1,
        name: "Recover when fatigued",
        character: null,
        priority: 1,
        enabled: false,
        runWaitKind: "immediate",
        runWaitValue: "",
        conditions: defaultConditions,
        steps: defaultTriggerSteps,
        afterTrigger: "resume",
        switchScriptId: 2,
      },
      {
        id: 2,
        name: "Stop on health threshold",
        character: null,
        priority: 2,
        enabled: false,
        runWaitKind: "immediate",
        runWaitValue: "",
        conditions: [{ ...defaultConditions[0], id: 1, stateName: "Health" }],
        steps: [{ id: 1, action: "", waitKind: "busy", waitValue: "" }],
        afterTrigger: "resume",
        switchScriptId: 2,
      },
    ],
  };
}

export function isAutomationSettingsData(value: unknown): value is AutomationSettingsInput {
  if (typeof value !== "object" || value === null) return false;
  const data = value as Record<string, unknown>;
  if (!Array.isArray(data.scripts) || !Array.isArray(data.triggers)) return false;
  const validTriggers = data.triggers.every((trigger) => {
    if (typeof trigger !== "object" || trigger === null) return false;
    const candidate = trigger as Record<string, unknown>;
    if (typeof candidate.id !== "number" || typeof candidate.name !== "string") return false;
    if (candidate.character !== undefined && candidate.character !== null
      && (typeof candidate.character !== "string" || !candidate.character.length)) return false;
    if (candidate.priority !== undefined
      && (typeof candidate.priority !== "number" || !Number.isInteger(candidate.priority) || candidate.priority < 1)) return false;
    if (candidate.enabled !== undefined && typeof candidate.enabled !== "boolean") return false;
    if (candidate.runWaitKind !== undefined
      && !["immediate", "busy", "seconds", "screen-text", "raw-text"].includes(String(candidate.runWaitKind))) return false;
    if (candidate.runWaitValue !== undefined && typeof candidate.runWaitValue !== "string") return false;
    if (candidate.conditions !== undefined
      && (!Array.isArray(candidate.conditions) || !candidate.conditions.every(isAutomationTriggerCondition))) return false;
    if (candidate.steps !== undefined
      && (!Array.isArray(candidate.steps) || !candidate.steps.every(isAutomationStep))) return false;
    if (candidate.afterTrigger !== undefined
      && !["resume", "switch", "stop"].includes(String(candidate.afterTrigger))) return false;
    if (candidate.switchScriptId !== undefined && candidate.switchScriptId !== null
      && typeof candidate.switchScriptId !== "number") return false;
    return true;
  });
  const validScripts = data.scripts.every((script) => {
    if (typeof script !== "object" || script === null) return false;
    const candidate = script as Record<string, unknown>;
    if (typeof candidate.id !== "number" || typeof candidate.name !== "string"
      || !Array.isArray(candidate.steps) || !Array.isArray(candidate.enabledTriggerIds)
      || !candidate.enabledTriggerIds.every((id) => typeof id === "number")) return false;
    if (candidate.character !== undefined && candidate.character !== null
      && (typeof candidate.character !== "string" || !candidate.character.length)) return false;
    if (candidate.disableTriggerOnStopIds !== undefined
      && (!Array.isArray(candidate.disableTriggerOnStopIds)
        || !candidate.disableTriggerOnStopIds.every((id) => typeof id === "number"))) return false;
    return candidate.steps.every(isAutomationStep);
  });
  return validTriggers && validScripts;
}

export function normalizeAutomationSettings(data: AutomationSettingsInput): AutomationSettingsData {
  return {
    ...data,
    scripts: data.scripts.map((script) => ({
      ...script,
      character: script.character ?? null,
      steps: script.steps.map((step) => ({ ...step, repeatOnFail: step.repeatOnFail ?? false })),
      disableTriggerOnStopIds: script.disableTriggerOnStopIds
        ?? [...script.enabledTriggerIds],
    })),
    triggers: data.triggers
      .map((trigger, index) => ({
        ...trigger,
        character: trigger.character ?? null,
        priority: trigger.priority ?? index + 1,
        enabled: trigger.enabled ?? false,
        runWaitKind: trigger.runWaitKind ?? "immediate",
        runWaitValue: trigger.runWaitValue ?? "",
        conditions: trigger.conditions ?? [{
          id: 1,
          kind: "character-state",
          stateName: "Fatigue",
          stateOperator: "at-or-below",
          stateValue: "15",
          value: "",
        }],
        steps: (trigger.steps ?? [
          { id: 1, action: "rest", waitKind: "busy", waitValue: "" },
          { id: 2, action: "", waitKind: "busy", waitValue: "" },
        ]).map((step) => ({ ...step, repeatOnFail: step.repeatOnFail ?? false })),
        afterTrigger: trigger.afterTrigger ?? "resume",
        switchScriptId: trigger.switchScriptId ?? data.scripts[1]?.id ?? data.scripts[0]?.id ?? null,
      }))
      .sort((a, b) => a.priority - b.priority || a.id - b.id)
      .map((trigger, index) => ({ ...trigger, priority: index + 1 })),
  };
}

function removeAutomationStep(steps: AutomationStepPreview[], removeIndex: number): AutomationStepPreview[] {
  const remaining = steps.filter((_, index) => index !== removeIndex);
  const oldIdsToNewIds = new Map(remaining.map((step, index) => [step.id, index + 1]));
  const compacted = remaining.map((step, index) => ({ ...step, id: index + 1 }));
  const lastStep = compacted[compacted.length - 1];
  if (!lastStep || lastStep.action.trim() || lastStep.waitKind === "loop") {
    compacted.push({
      id: compacted.length + 1,
      action: "",
      waitKind: "busy",
      waitValue: "",
    });
  }

  return compacted.map((step, index) => {
    if (step.waitKind !== "loop") return step;
    const actionNumbers = compacted
      .slice(0, index + 1)
      .filter((candidate) => candidate.waitKind !== "loop" && candidate.action.trim())
      .map((candidate) => candidate.id);
    const oldStep = remaining[index];
    const mappedStart = oldStep?.loopStart === undefined ? undefined : oldIdsToNewIds.get(oldStep.loopStart);
    const loopStart = mappedStart !== undefined && actionNumbers.includes(mappedStart)
      ? mappedStart
      : actionNumbers[0];
    const endOptions = loopStart === undefined ? [] : actionNumbers.filter((number) => number >= loopStart);
    const mappedEnd = oldStep?.loopEnd === undefined ? undefined : oldIdsToNewIds.get(oldStep.loopEnd);
    const loopEnd = mappedEnd !== undefined && endOptions.includes(mappedEnd)
      ? mappedEnd
      : endOptions[endOptions.length - 1];
    return { ...step, loopStart, loopEnd };
  });
}

function loadAutomationSettings(): { data: AutomationSettingsData; error: string | null } {
  try {
    const saved = localStorage.getItem(automationSettingsStorageKey);
    if (!saved) return { data: createDefaultAutomationSettings(), error: null };
    const parsed: unknown = JSON.parse(saved);
    if (isAutomationSettingsData(parsed)) return { data: normalizeAutomationSettings(parsed), error: null };
    return { data: createDefaultAutomationSettings(), error: "Saved settings were invalid; default settings were loaded." };
  } catch (error) {
    console.error("Could not load automation settings", error);
    return { data: createDefaultAutomationSettings(), error: "Saved settings could not be loaded; default settings were loaded." };
  }
}

type AutomationRuntimeStatus = {
  scriptId: number | null;
  scriptStep: number | null;
  triggerSteps: Record<number, number>;
};
type AutomationRuntimeFrame = {
  kind: "script" | "trigger";
  id: number;
  stepIndex: number;
  loopCounts: Record<number, number>;
  waiting: AutomationRuntimeWait | null;
  sending: boolean;
};
type AutomationRuntimeWait = {
  kind: "pending" | "invalid" | "busy" | "seconds" | "screen-text" | "raw-text";
  value: string;
  startSequence: number;
  deadline: number | null;
  resolved: boolean;
  advanceStep: boolean;
  repeatOnFail: boolean;
  actionFailed: boolean | null;
  pattern: RegExp | null;
};
type AutomationRuntimeOutput = {
  sequence: number;
  direction: "screen" | "raw";
  text: string;
};
type AutomationCommandStatus = "sent" | "stale" | "failed" | "dropped";
type AutomationCommandQueueItem = {
  command: string;
  source: string;
  reason: string;
  isValid?: () => boolean;
  onSent?: () => void;
  resolve: (status: AutomationCommandStatus) => void;
};

export class AutomationRuntime {
  private settings: AutomationSettingsData;
  private readonly frames: AutomationRuntimeFrame[] = [];
  private readonly pendingTriggerIds = new Set<number>();
  private readonly priorStateMatches = new Map<string, boolean>();
  private readonly regexCache = new Map<string, RegExp | null>();
  private readonly outputs: AutomationRuntimeOutput[] = [];
  private readonly outputBuffers: Record<"screen" | "raw", string> = { screen: "", raw: "" };
  private readonly commandQueue: AutomationCommandQueueItem[] = [];
  private offensiveColor: string | null = null;
  private activeCharacter: string | null = null;
  private lastCommandAt = 0;
  private sequence = 0;
  private pumping = false;
  private pumpingQueue = false;
  private wakeTimer: number | undefined;
  private disposed = false;

  constructor(
    settings: AutomationSettingsData,
    private readonly sendCommand: (command: string, source: string, reason: string) => Promise<boolean>,
    private readonly onStatus: (status: AutomationRuntimeStatus) => void,
    private readonly onSettingsChange: (settings: AutomationSettingsData) => void,
    private readonly onError: (message: string) => void,
  ) {
    this.settings = settings;
  }

  hasActiveAutomation() {
    return this.frames.length > 0;
  }

  activate() {
    this.disposed = false;
    this.wake();
  }

  updateSettings(settings: AutomationSettingsData) {
    for (const trigger of settings.triggers) {
      const previous = this.settings.triggers.find((item) => item.id === trigger.id);
      if (previous && previous.character !== trigger.character) {
        trigger.conditions.forEach((condition) => this.priorStateMatches.delete(`${trigger.id}:${condition.id}`));
      }
    }
    this.settings = settings;
    const runningScript = this.frames.find((frame) => frame.kind === "script");
    const script = settings.scripts.find((item) => item.id === runningScript?.id);
    if (script && !matchesAutomationCharacter(script.character, this.activeCharacter)) {
      this.disableScriptTriggers(script.id);
    }
    this.removeInvalidFrames();
    this.publishStatus();
    this.wake();
  }

  startScript(scriptId: number) {
    const script = this.settings.scripts.find((item) => item.id === scriptId);
    if (!script) return;
    if (!matchesAutomationCharacter(script.character, this.activeCharacter)) {
      this.onError(`Script "${script.name}" is assigned to another character.`);
      return;
    }
    const runningScript = this.frames.find((frame) => frame.kind === "script");
    if (runningScript) this.disableScriptTriggers(runningScript.id);
    this.frames.length = 0;
    this.pendingTriggerIds.clear();
    this.frames.push(this.createFrame("script", scriptId));
    this.enableScriptTriggers(scriptId);
    this.publishStatus();
    this.wake();
  }

  stopScript(scriptId: number) {
    this.disableScriptTriggers(scriptId);
    const index = this.frames.findIndex((frame) => frame.kind === "script" && frame.id === scriptId);
    if (index !== -1) this.frames.splice(index, 1);
    this.publishStatus();
    this.wake();
  }

  setTriggerEnabled(triggerId: number, enabled: boolean) {
    const trigger = this.settings.triggers.find((item) => item.id === triggerId);
    if (!trigger || trigger.enabled === enabled) return;
    this.commitSettings({
      ...this.settings,
      triggers: this.settings.triggers.map((item) => item.id === triggerId ? { ...item, enabled } : item),
    });
    if (enabled) {
      trigger.conditions.forEach((condition) => this.priorStateMatches.set(`${triggerId}:${condition.id}`, false));
    }
    this.updateSettings(this.settings);
    this.wake();
  }

  submitPlayerCommand(command: string) {
    return this.enqueueCommand(command, "user", "Command bar submission");
  }

  submitMovementCommand(command: string, reason: string) {
    return this.enqueueCommand(command, "app", reason);
  }

  submitQueuedCommand(command: string, source: string, reason: string) {
    return this.enqueueCommand(command, source, reason);
  }

  insertCommand(command: string, waitKind: "busy" | "seconds", waitValue: string) {
    const frame = this.frames[this.frames.length - 1];
    if (!frame) return this.submitPlayerCommand(command);
    if (frame.waiting?.advanceStep) frame.stepIndex += 1;
    const insertWait: AutomationRuntimeWait = {
      kind: "pending",
      value: "",
      startSequence: this.sequence,
      deadline: null,
      resolved: false,
      advanceStep: false,
      repeatOnFail: false,
      actionFailed: null,
      pattern: null,
    };
    frame.waiting = insertWait;
    this.publishStatus();
    const sent = this.enqueueCommand(command, "user", "Inserted command in automation", undefined, () => {
      if (!this.frames.includes(frame)) return;
      frame.waiting = this.createWait(waitKind, waitValue, false);
      this.publishStatus();
      this.wake();
    });
    void sent.then((status) => {
      if (status !== "sent" && frame.waiting === insertWait) {
        frame.waiting = null;
        this.wake();
      }
    });
    return sent;
  }

  observeScreenText(text: string) {
    this.observeOutput("screen", text);
  }

  observeRawText(text: string) {
    this.observeOutput("raw", text);
  }

  observeCharacter(character: CharacterState | undefined, activeCharacter: string | null) {
    if (this.activeCharacter !== activeCharacter) {
      this.activeCharacter = activeCharacter;
      this.priorStateMatches.clear();
      this.offensiveColor = null;
      const runningScript = this.frames.find((frame) => frame.kind === "script");
      const script = this.settings.scripts.find((item) => item.id === runningScript?.id);
      if (script && !matchesAutomationCharacter(script.character, activeCharacter)) {
        this.disableScriptTriggers(script.id);
      }
      this.removeInvalidFrames();
      this.publishStatus();
    }
    if (!character) {
      this.wake();
      return;
    }
    this.offensiveColor = character.offensive_color?.toLowerCase() ?? null;
    for (const trigger of this.settings.triggers) {
      if (!trigger.enabled || !matchesAutomationCharacter(trigger.character, this.activeCharacter)) continue;
      for (const condition of trigger.conditions) {
        if (condition.kind !== "character-state") continue;
        const key = `${trigger.id}:${condition.id}`;
        const matched = this.characterConditionMatches(condition, character);
        const previous = this.priorStateMatches.get(key) ?? false;
        this.priorStateMatches.set(key, matched);
        if (matched && !previous) this.queueTrigger(trigger.id);
      }
    }
    this.wake();
  }

  dispose() {
    this.disposed = true;
    if (this.wakeTimer !== undefined) window.clearTimeout(this.wakeTimer);
    this.commandQueue.splice(0).forEach((item) => item.resolve("stale"));
  }

  private createFrame(kind: "script" | "trigger", id: number): AutomationRuntimeFrame {
    return { kind, id, stepIndex: 0, loopCounts: {}, waiting: null, sending: false };
  }

  private commitSettings(settings: AutomationSettingsData) {
    this.settings = settings;
    this.onSettingsChange(settings);
    try {
      localStorage.setItem(automationSettingsStorageKey, JSON.stringify(settings));
    } catch (error) {
      console.error("Could not save automation runtime settings", error);
      this.onError(`Automation settings could not be saved: ${String(error)}`);
    }
  }

  private enableScriptTriggers(scriptId: number) {
    const script = this.settings.scripts.find((item) => item.id === scriptId);
    if (!script) return;
    const triggerIds = new Set(script.enabledTriggerIds);
    if (!triggerIds.size) return;
    this.commitSettings({
      ...this.settings,
      triggers: this.settings.triggers.map((trigger) => triggerIds.has(trigger.id)
        ? { ...trigger, enabled: true }
        : trigger),
    });
  }

  private disableScriptTriggers(scriptId: number) {
    const script = this.settings.scripts.find((item) => item.id === scriptId);
    if (!script || !script.disableTriggerOnStopIds.length) return;
    const triggerIds = new Set(script.disableTriggerOnStopIds);
    this.commitSettings({
      ...this.settings,
      triggers: this.settings.triggers.map((trigger) => triggerIds.has(trigger.id)
        ? { ...trigger, enabled: false }
        : trigger),
    });
  }

  private enqueueCommand(
    command: string,
    source: string,
    reason: string,
    isValid?: () => boolean,
    onSent?: () => void,
  ): Promise<AutomationCommandStatus> {
    return new Promise((resolve) => {
      this.commandQueue.splice(0).forEach((queued) => queued.resolve("dropped"));
      this.commandQueue.push({ command, source, reason, isValid, onSent, resolve });
      void this.processCommandQueue();
    });
  }

  private async processCommandQueue() {
    if (this.pumpingQueue || this.disposed) return;
    this.pumpingQueue = true;
    try {
      while (this.commandQueue.length && !this.disposed) {
        const delay = Math.max(0, 1000 - (Date.now() - this.lastCommandAt));
        if (delay > 0) await new Promise<void>((resolve) => window.setTimeout(resolve, delay));
        const item = this.commandQueue.shift();
        if (!item) continue;
        if (item.isValid && !item.isValid()) {
          item.resolve("stale");
          continue;
        }
        const now = Date.now();
        this.lastCommandAt = now;
        item.onSent?.();
        const success = await this.sendCommand(item.command, item.source, item.reason);
        item.resolve(success ? "sent" : "failed");
      }
    } finally {
      this.pumpingQueue = false;
      if (this.commandQueue.length && !this.disposed) void this.processCommandQueue();
    }
  }

  private observeOutput(direction: "screen" | "raw", text: string) {
    const priorText = this.outputBuffers[direction];
    const combinedText = `${priorText}${text}`;
    const trimLength = Math.max(0, combinedText.length - 4096);
    const recentText = combinedText.slice(trimLength);
    const eventBoundary = Math.max(0, priorText.length - trimLength);
    this.outputBuffers[direction] = recentText;
    this.sequence += 1;
    this.outputs.push({ sequence: this.sequence, direction, text });
    if (this.outputs.length > 200) this.outputs.splice(0, this.outputs.length - 200);
    if (direction === "raw") this.captureActionResult(recentText, eventBoundary);
    this.frames.forEach((frame) => {
      if (frame.waiting && this.isWaitComplete(frame.waiting)) frame.waiting.resolved = true;
    });
    for (const trigger of this.settings.triggers) {
      if (!trigger.enabled || !matchesAutomationCharacter(trigger.character, this.activeCharacter)) continue;
      for (const condition of trigger.conditions) {
        const relevantDirection = condition.kind === "screen-text" ? "screen"
          : condition.kind === "raw-text" ? "raw" : null;
        const matchesBusy = condition.kind === "busy"
          && direction === "screen"
          && this.patternMatchesCurrent("you are no longer busy", recentText, eventBoundary, `Trigger "${trigger.name}" condition`);
        if (matchesBusy || (relevantDirection === direction
          && this.patternMatchesCurrent(condition.value, recentText, eventBoundary, `Trigger "${trigger.name}" condition`))) {
          this.queueTrigger(trigger.id);
          break;
        }
      }
    }
    this.wake();
  }

  private captureActionResult(text: string, eventBoundary: number) {
    const frame = this.frames[this.frames.length - 1];
    const wait = frame?.waiting;
    if (!wait?.advanceStep || !wait.repeatOnFail || wait.actionFailed !== null) return;

    const resultPattern = /\[Success:\s*(\d+)\s*,\s*Roll:\s*(\d+)\s*\]/gi;
    let match: RegExpExecArray | null;
    while ((match = resultPattern.exec(text)) !== null) {
      if ((match.index ?? 0) + match[0].length <= eventBoundary) continue;
      const lineStart = Math.max(text.lastIndexOf("\n", match.index), text.lastIndexOf("\r", match.index)) + 1;
      const linePrefix = text.slice(lineStart, match.index);
      if (linePrefix.length === 0) {
        wait.actionFailed = Number(match[2]) <= Number(match[1]);
        return;
      }
      const fontTagPattern = /<\/?font\b[^>]*>/gi;
      const fontColors: (string | null)[] = [];
      let fontTag: RegExpExecArray | null;
      while ((fontTag = fontTagPattern.exec(linePrefix)) !== null) {
        if (/^<\/font\b/i.test(fontTag[0])) {
          fontColors.pop();
          continue;
        }
        const colorAttribute = /\bcolor\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))/i.exec(fontTag[0]);
        const inheritedColor = fontColors[fontColors.length - 1] ?? null;
        fontColors.push((colorAttribute?.[1] ?? colorAttribute?.[2] ?? colorAttribute?.[3] ?? inheritedColor)?.toLowerCase() ?? null);
      }
      const resultColor = fontColors[fontColors.length - 1] ?? null;
      if (!this.offensiveColor || resultColor !== this.offensiveColor) continue;
      wait.actionFailed = Number(match[2]) <= Number(match[1]);
      return;
    }
  }

  private patternMatchesCurrent(value: string, text: string, eventBoundary: number, context: string) {
    if (!value.trim()) return false;
    const cacheKey = `${value}\0gi`;
    if (!this.regexCache.has(cacheKey)) {
      try {
        this.regexCache.set(cacheKey, new RegExp(value, "gi"));
      } catch (error) {
        this.regexCache.set(cacheKey, null);
        this.onError(`${context} has an invalid regular expression: ${String(error)}`);
      }
    }
    const pattern = this.regexCache.get(cacheKey);
    if (!pattern) return false;
    pattern.lastIndex = 0;
    let match: RegExpExecArray | null;
    while ((match = pattern.exec(text)) !== null) {
      if (match.index + match[0].length > eventBoundary) return true;
      if (match[0].length === 0) pattern.lastIndex += 1;
    }
    return false;
  }

  private characterConditionMatches(condition: AutomationTriggerCondition, character: CharacterState) {
    const stateValue = condition.stateName === "Health"
      ? character.health_percent ?? (character.health_current !== null && character.health_max
        ? (character.health_current / character.health_max) * 100
        : null)
      : condition.stateName === "Fatigue"
        ? character.fatigue_percent
        : condition.stateName === "Load"
          ? character.load_lbs
          : parseStatusValue(character.satiation_status);
    const threshold = Number(condition.stateValue);
    if (stateValue === null || !Number.isFinite(stateValue) || !Number.isFinite(threshold)) return false;
    return condition.stateOperator === "at-or-below" ? stateValue <= threshold : stateValue >= threshold;
  }

  private queueTrigger(triggerId: number) {
    if (this.frames.some((frame) => frame.kind === "trigger" && frame.id === triggerId)) return;
    this.pendingTriggerIds.add(triggerId);
    this.activatePendingTriggers();
  }

  private activatePendingTriggers() {
    const current = this.frames[this.frames.length - 1];
    const candidates = [...this.pendingTriggerIds]
      .map((id) => this.settings.triggers.find((trigger) => trigger.id === id && trigger.enabled
        && matchesAutomationCharacter(trigger.character, this.activeCharacter)))
      .filter((trigger): trigger is AutomationTriggerPreview => trigger !== undefined)
      .sort((a, b) => a.priority - b.priority || a.id - b.id);
    const next = candidates.find((trigger) => !current
      || current.kind === "script"
      || (current.kind === "trigger"
        && trigger.priority < (this.settings.triggers.find((item) => item.id === current.id)?.priority ?? Number.MAX_SAFE_INTEGER)));
    if (!next) return;
    this.pendingTriggerIds.delete(next.id);
    const frame = this.createFrame("trigger", next.id);
    this.frames.push(frame);
    if (next.runWaitKind !== "immediate") {
      frame.waiting = this.createWait(next.runWaitKind, next.runWaitValue, false);
    }
    this.publishStatus();
  }

  private createWait(
    kind: "busy" | "seconds" | "screen-text" | "raw-text",
    value: string,
    advanceStep: boolean,
    repeatOnFail = false,
  ): AutomationRuntimeWait {
    let pattern: RegExp | null = null;
    if (kind === "screen-text" || kind === "raw-text") {
      try {
        pattern = value.trim() ? new RegExp(value, "i") : null;
        if (!pattern) {
          this.onError("Automation text wait requires a pattern.");
          return this.invalidWait(advanceStep, repeatOnFail);
        }
      } catch (error) {
        this.onError(`Automation text wait has an invalid regular expression: ${String(error)}`);
        return this.invalidWait(advanceStep, repeatOnFail);
      }
    }
    const seconds = Number(value);
    if (kind === "seconds" && (!value.trim() || !Number.isFinite(seconds) || seconds < 0)) {
      this.onError("Automation seconds wait requires a nonnegative number.");
      return this.invalidWait(advanceStep, repeatOnFail);
    }
    return {
      kind,
      value,
      startSequence: this.sequence,
      deadline: kind === "seconds" && Number.isFinite(seconds)
        && value.trim() !== ""
        ? Date.now() + Math.max(0, seconds * 1000)
        : null,
      resolved: false,
      advanceStep,
      repeatOnFail,
      actionFailed: null,
      pattern,
    };
  }

  private invalidWait(advanceStep: boolean, repeatOnFail = false): AutomationRuntimeWait {
    return {
      kind: "invalid",
      value: "",
      startSequence: this.sequence,
      deadline: null,
      resolved: false,
      advanceStep,
      repeatOnFail,
      actionFailed: null,
      pattern: null,
    };
  }

  private isWaitComplete(wait: AutomationRuntimeWait) {
    if (wait.resolved) return true;
    if (wait.kind === "pending" || wait.kind === "invalid") return false;
    if (wait.kind === "seconds") return wait.deadline !== null && Date.now() >= wait.deadline;
    const direction = wait.kind === "raw-text" ? "raw" : "screen";
    const output = this.outputs
      .filter((item) => item.sequence > wait.startSequence && item.direction === direction)
      .map((item) => item.text)
      .join("");
    if (wait.kind === "busy") return /you are no longer busy/i.test(output);
    return wait.pattern?.test(output) === true;
  }

  private wake() {
    if (this.disposed) return;
    this.activatePendingTriggers();
    this.publishStatus();
    void this.pump();
  }

  private async pump() {
    if (this.pumping || this.disposed) return;
    this.pumping = true;
    try {
      for (let guard = 0; guard < 500 && !this.disposed; guard += 1) {
        this.removeInvalidFrames();
        this.activatePendingTriggers();
        const frame = this.frames[this.frames.length - 1];
        if (!frame) break;
        if (frame.waiting) {
              if (frame.waiting.kind === "invalid") {
                this.stopInvalidAutomation();
                break;
              }
              if (!this.isWaitComplete(frame.waiting)) break;
          const wait = frame.waiting;
          frame.waiting = null;
          if (wait.advanceStep) {
            if (wait.repeatOnFail && wait.actionFailed === true) {
              frame.waiting = this.createWait("seconds", "1", false);
            } else {
              frame.stepIndex += 1;
            }
          }
          this.publishStatus();
          continue;
        }
        if (frame.sending) break;
        const steps = this.stepsForFrame(frame);
        if (!steps) {
          this.frames.pop();
          continue;
        }
        if (frame.stepIndex >= steps.length) {
          if (frame.kind === "script") {
            frame.stepIndex = 0;
            frame.loopCounts = {};
            if (!steps.some((step) => step.action.trim())) {
              frame.waiting = this.createWait("seconds", "1", false);
              continue;
            }
            this.publishStatus();
            continue;
          }
          this.finishTrigger(frame);
          continue;
        }
        const step = steps[frame.stepIndex];
        const nextLoop = steps
          .map((candidate, index) => ({ candidate, index }))
          .find(({ candidate, index }) => candidate.waitKind === "loop"
            && candidate.loopStart !== undefined
            && candidate.loopEnd !== undefined
            && steps.some((item) => item.id === candidate.loopEnd)
            && frame.stepIndex > steps.findIndex((item) => item.id === candidate.loopEnd)
            && frame.stepIndex < index);
        if (nextLoop) {
          frame.stepIndex = nextLoop.index;
          continue;
        }
        if (step.waitKind === "loop") {
          const repeats = Math.max(0, Math.floor(Number(step.loopCount) || 0));
          const completed = frame.loopCounts[step.id] ?? 0;
          const loopStartIndex = step.loopStart === undefined ? -1 : steps.findIndex((item) => item.id === step.loopStart);
          if (completed < repeats && loopStartIndex !== -1 && step.loopEnd !== undefined) {
            frame.loopCounts[step.id] = completed + 1;
            frame.stepIndex = loopStartIndex;
          } else {
            delete frame.loopCounts[step.id];
            frame.stepIndex += 1;
          }
          this.publishStatus();
          continue;
        }
        if (!step.action.trim()) {
          frame.stepIndex += 1;
          continue;
        }
        const waitKind: Exclude<AutomationWaitKind, "loop"> = step.waitKind;
        frame.sending = true;
        this.publishStatus();
        const status = await this.enqueueCommand(
          step.action.trim(),
          "automation",
          `${frame.kind} "${this.nameForFrame(frame)}" step ${step.id}`,
          () => this.frames[this.frames.length - 1] === frame && frame.waiting === null,
          () => {
            frame.sending = false;
            if (frame.waiting?.kind === "pending") {
              frame.stepIndex += 1;
            } else {
              frame.waiting = this.createWait(waitKind, step.waitValue, true, step.repeatOnFail === true);
            }
            this.publishStatus();
          },
        );
        frame.sending = false;
        if (status === "failed") {
          this.onError(`Automation command failed: ${step.action.trim()}`);
          this.stopScriptFromRuntime();
          continue;
        }
        if (status === "dropped" && !frame.waiting) {
          if (step.repeatOnFail) {
            frame.waiting = this.createWait("seconds", "1", false);
          } else {
            frame.stepIndex += 1;
          }
        }
        this.publishStatus();
      }
    } finally {
      this.pumping = false;
      this.publishStatus();
      this.scheduleWaitWake();
      if (this.frames.length && !this.frames[this.frames.length - 1].waiting) {
        window.setTimeout(() => this.wake(), 0);
      }
    }
  }

  private stepsForFrame(frame: AutomationRuntimeFrame) {
    if (frame.kind === "script") return this.settings.scripts.find((script) => script.id === frame.id)?.steps;
    return this.settings.triggers.find((trigger) => trigger.id === frame.id)?.steps;
  }

  private nameForFrame(frame: AutomationRuntimeFrame) {
    return frame.kind === "script"
      ? this.settings.scripts.find((script) => script.id === frame.id)?.name ?? "script"
      : this.settings.triggers.find((trigger) => trigger.id === frame.id)?.name ?? "trigger";
  }

  private finishTrigger(frame: AutomationRuntimeFrame) {
    const trigger = this.settings.triggers.find((item) => item.id === frame.id);
    if (!trigger) {
      this.frames.pop();
      return;
    }
    const parent = this.frames[this.frames.length - 2];
    if (parent?.kind === "trigger") {
      this.frames.pop();
      return;
    }
    if (parent?.kind === "script" && trigger.afterTrigger === "switch" && trigger.switchScriptId !== null) {
      const nextScript = this.settings.scripts.find((script) => script.id === trigger.switchScriptId);
      if (nextScript && !matchesAutomationCharacter(nextScript.character, this.activeCharacter)) {
        this.onError(`Script "${nextScript.name}" is assigned to another character; the current script will resume.`);
        this.frames.pop();
        return;
      }
      this.disableScriptTriggers(parent.id);
      this.frames.pop();
      if (nextScript) {
        this.frames[this.frames.length - 1] = this.createFrame("script", nextScript.id);
        this.enableScriptTriggers(nextScript.id);
      }
      return;
    }
    if (parent?.kind === "script" && trigger.afterTrigger === "stop") {
      this.disableScriptTriggers(parent.id);
      this.frames.splice(this.frames.length - 2, 2);
      return;
    }
    this.frames.pop();
  }

  private removeInvalidFrames() {
    for (let index = this.frames.length - 1; index >= 0; index -= 1) {
      const frame = this.frames[index];
      const valid = frame.kind === "script"
        ? this.settings.scripts.some((script) => script.id === frame.id && matchesAutomationCharacter(script.character, this.activeCharacter))
        : this.settings.triggers.some((trigger) => trigger.id === frame.id && trigger.enabled
          && matchesAutomationCharacter(trigger.character, this.activeCharacter));
      if (!valid) this.frames.splice(index, 1);
    }
    this.pendingTriggerIds.forEach((id) => {
      if (!this.settings.triggers.some((trigger) => trigger.id === id && trigger.enabled
        && matchesAutomationCharacter(trigger.character, this.activeCharacter))) this.pendingTriggerIds.delete(id);
    });
  }

  private stopScriptFromRuntime() {
    const scriptFrame = this.frames.find((frame) => frame.kind === "script");
    if (!scriptFrame) {
      this.frames.length = 0;
      return;
    }
    this.disableScriptTriggers(scriptFrame.id);
    this.frames.splice(this.frames.indexOf(scriptFrame), 1);
  }

  private stopInvalidAutomation() {
    const scriptFrame = this.frames.find((frame) => frame.kind === "script");
    if (scriptFrame) this.disableScriptTriggers(scriptFrame.id);
    this.frames.length = 0;
    this.pendingTriggerIds.clear();
    this.publishStatus();
  }

  private scheduleWaitWake() {
    if (this.wakeTimer !== undefined) window.clearTimeout(this.wakeTimer);
    const now = Date.now();
    const deadlines = this.frames
      .map((frame) => frame.waiting?.deadline)
      .filter((deadline): deadline is number => deadline !== null && deadline !== undefined && deadline > now);
    if (!deadlines.length || this.disposed) return;
    this.wakeTimer = window.setTimeout(() => {
      this.wakeTimer = undefined;
      this.wake();
    }, Math.max(0, Math.min(...deadlines) - Date.now()));
  }

  private publishStatus() {
    const script = [...this.frames].reverse().find((frame) => frame.kind === "script");
    const triggerSteps: Record<number, number> = {};
    this.frames.forEach((frame) => {
      if (frame.kind === "trigger") triggerSteps[frame.id] = frame.stepIndex + 1;
    });
    this.onStatus({
      scriptId: script?.id ?? null,
      scriptStep: script ? script.stepIndex + 1 : null,
      triggerSteps,
    });
  }
}

function AutomationWaitEditor({
  step,
  actionNumbers,
  onChange,
}: {
  step: AutomationStepPreview;
  actionNumbers: number[];
  onChange: (updated: AutomationStepPreview) => void;
}) {
  const loopStart = step.loopStart !== undefined && actionNumbers.includes(step.loopStart)
    ? step.loopStart
    : actionNumbers[0];
  const loopEndOptions = loopStart === undefined ? [] : actionNumbers.filter((number) => number >= loopStart);
  const loopEnd = step.loopEnd !== undefined && loopEndOptions.includes(step.loopEnd)
    ? step.loopEnd
    : loopEndOptions[loopEndOptions.length - 1];

  return (
    <div className="automation-wait-editor">
      <select
        aria-label={`Go to next action after action ${step.id}`}
        value={step.waitKind}
        onChange={(event) => {
          const waitKind = parseAutomationWaitKind(event.target.value);
          onChange({
            ...step,
            waitKind,
            ...(waitKind === "loop" ? { action: "" } : {}),
            ...(waitKind === "loop" ? {
              loopStart: actionNumbers[0],
              loopEnd: actionNumbers.filter((number) => number >= (actionNumbers[0] ?? 0)).pop(),
              loopCount: step.loopCount ?? "1",
            } : {}),
          });
        }}
      >
        {(Object.keys(waitKindLabels) as AutomationWaitKind[]).map((kind) => (
          <option key={kind} value={kind}>{waitKindLabels[kind]}</option>
        ))}
      </select>
      {step.waitKind === "seconds" && (
        <div className="automation-wait-detail">
          <div className="automation-seconds-control">
            <input
              type="number"
              min="0"
              step="1"
              value={step.waitValue}
              onChange={(event) => onChange({ ...step, waitValue: event.target.value })}
              aria-label="Number of seconds"
            />
            <span>seconds</span>
          </div>
        </div>
      )}
      {step.waitKind === "screen-text" && (
        <div className="automation-wait-detail">
          <input
            value={step.waitValue}
            onChange={(event) => onChange({ ...step, waitValue: event.target.value })}
            placeholder="Enter text or regex pattern"
            aria-label="Screen text or regex pattern"
          />
          <small>appears on player screen.</small>
        </div>
      )}
      {step.waitKind === "raw-text" && (
        <div className="automation-wait-detail automation-raw-wait">
          <input
            value={step.waitValue}
            onChange={(event) => onChange({ ...step, waitValue: event.target.value })}
            placeholder="Enter text or regex pattern"
            aria-label="Raw stream text or regex pattern"
          />
          <button type="button" onClick={openRawStreamWindow}>Raw Stream Window</button>
          <small>appears in raw stream.</small>
        </div>
      )}
      {step.waitKind === "loop" && (
        <div className="automation-loop-editor">
          <strong>Loop actions:</strong>
          <select
            aria-label={`Loop start action for action ${step.id}`}
            value={loopStart ?? ""}
            disabled={actionNumbers.length === 0}
            onChange={(event) => {
              const start = Number(event.target.value);
              onChange({
                ...step,
                loopStart: start,
                loopEnd: actionNumbers.filter((number) => number >= start).pop(),
              });
            }}
          >
            {actionNumbers.map((number) => <option key={number} value={number}>{number}</option>)}
          </select>
          <span>through</span>
          <select
            aria-label={`Loop end action for action ${step.id}`}
            value={loopEnd ?? ""}
            disabled={loopEndOptions.length === 0}
            onChange={(event) => onChange({ ...step, loopEnd: Number(event.target.value) })}
          >
            {loopEndOptions.map((number) => <option key={number} value={number}>{number}</option>)}
          </select>
          <span>,</span>
          <input
            type="number"
            min="1"
            step="1"
            aria-label={`Additional loop count for action ${step.id}`}
            value={step.loopCount ?? "1"}
            onChange={(event) => onChange({ ...step, loopCount: event.target.value })}
          />
          <span>more times.</span>
          {actionNumbers.length === 0 && <small>Enter an action before this loop to select a loop range.</small>}
        </div>
      )}
    </div>
  );
}

function AutomationSettingsWindow() {
  const section = new URLSearchParams(window.location.search).get("section") === "triggers" ? "triggers" : "scripts";
  const [tab, setTab] = useState<"scripts" | "triggers">(section);
  const [initialSettings] = useState(loadAutomationSettings);
  const [settings, setSettings] = useState(initialSettings.data);
  const [saveError, setSaveError] = useState(initialSettings.error);
  const [characterSnapshot, setCharacterSnapshot] = useState<ParserSnapshot | null>(null);
  const [characterError, setCharacterError] = useState<string | null>(null);
  const [selectedScriptId, setSelectedScriptId] = useState(settings.scripts[0]?.id ?? 0);
  const [selectedTriggerId, setSelectedTriggerId] = useState(1);
  const [triggerToAddId, setTriggerToAddId] = useState("");
  const [showTriggerPriority, setShowTriggerPriority] = useState(false);
  const [draggedTriggerId, setDraggedTriggerId] = useState<number | null>(null);
  const selectedScript = settings.scripts.find((script) => script.id === selectedScriptId) ?? settings.scripts[0];
  const selectedTrigger = settings.triggers.find((trigger) => trigger.id === selectedTriggerId) ?? settings.triggers[0];
  const priorityOrderedTriggers = [...settings.triggers].sort((a, b) => a.priority - b.priority || a.id - b.id);
  const characters = [...new Set([
    ...(characterSnapshot?.characters.map((character) => character.name) ?? []),
    ...(characterSnapshot?.active_character ? [characterSnapshot.active_character] : []),
  ])].sort((a, b) => a.localeCompare(b));

  useEffect(() => {
    if (!("__TAURI_INTERNALS__" in window)) return;
    let active = true;
    let receivedUpdate = false;
    let unlisten: (() => void) | undefined;
    void listen<ParserSnapshot>("parser-snapshot", (event) => {
      receivedUpdate = true;
      if (active) {
        setCharacterSnapshot(event.payload);
        setCharacterError(null);
      }
    }).then((cleanup) => {
      if (!active) {
        cleanup();
        return;
      }
      unlisten = cleanup;
      void invoke<ParserSnapshot>("get_parser_snapshot").then((snapshot) => {
        if (active && !receivedUpdate) setCharacterSnapshot(snapshot);
      }).catch((error) => {
        if (active) setCharacterError(`Could not load characters: ${String(error)}`);
      });
    }).catch((error) => {
      if (active) setCharacterError(`Could not subscribe to character updates: ${String(error)}`);
    });
    return () => {
      active = false;
      unlisten?.();
    };
  }, []);

  function characterField(value: string | null, onChange: (character: string | null) => void, disabled = false) {
    return <label className="automation-settings-field">
      Character
      <select value={value ?? ""} disabled={disabled} onChange={(event) => onChange(event.target.value || null)}>
        <option value="">Any</option>
        {value && !characters.includes(value) && <option value={value}>{value}</option>}
        {characters.map((name) => <option key={name} value={name}>{name}</option>)}
      </select>
    </label>;
  }

  useEffect(() => {
    try {
      localStorage.setItem(automationSettingsStorageKey, JSON.stringify(settings));
      setSaveError(null);
    } catch (error) {
      console.error("Could not autosave automation settings", error);
      setSaveError("Changes could not be autosaved in this browser.");
    }
  }, [settings]);

  useEffect(() => {
    function reloadSettings(event: StorageEvent) {
      if (event.key !== automationSettingsStorageKey) return;
      const loaded = loadAutomationSettings();
      setSettings(loaded.data);
      setSaveError(loaded.error);
    }
    window.addEventListener("storage", reloadSettings);
    return () => window.removeEventListener("storage", reloadSettings);
  }, []);

  function updateSelectedScript(update: (script: AutomationScriptPreview) => AutomationScriptPreview) {
    if (!selectedScript) return;
    setSettings((current) => ({
      ...current,
      scripts: current.scripts.map((script) => script.id === selectedScript.id ? update(script) : script),
    }));
  }

  function updateStep(index: number, updated: AutomationStepPreview) {
    updateSelectedScript((script) => {
      const steps = script.steps.map((step, stepIndex) => stepIndex === index ? updated : step);
      if (updated.waitKind === "loop" && index === script.steps.length - 1) {
        steps.push({ id: Math.max(0, ...script.steps.map((step) => step.id)) + 1, action: "", waitKind: "busy", waitValue: "" });
      }
      return { ...script, steps };
    });
  }

  function removeScriptStep(index: number) {
    updateSelectedScript((script) => ({
      ...script,
      steps: removeAutomationStep(script.steps, index),
    }));
  }

  function updateStepAction(index: number, action: string) {
    updateSelectedScript((script) => {
      const updated = script.steps.map((step, stepIndex) => stepIndex === index ? { ...step, action } : step);
      if (index === script.steps.length - 1 && action.trim()) {
        updated.push({ id: Math.max(0, ...script.steps.map((step) => step.id)) + 1, action: "", waitKind: "busy", waitValue: "" });
      }
      return { ...script, steps: updated };
    });
  }

  function addTrigger() {
    const id = Math.max(0, ...settings.triggers.map((trigger) => trigger.id)) + 1;
    const trigger: AutomationTriggerPreview = {
      id,
      name: `New trigger ${id}`,
      character: null,
      priority: Math.max(0, ...settings.triggers.map((trigger) => trigger.priority)) + 1,
      enabled: false,
      runWaitKind: "immediate",
      runWaitValue: "",
      conditions: [{ id: 1, kind: "character-state", stateName: "Fatigue", stateOperator: "at-or-below", stateValue: "15", value: "" }],
      steps: [{ id: 1, action: "", waitKind: "busy", waitValue: "" }],
      afterTrigger: "resume",
      switchScriptId: settings.scripts[0]?.id ?? null,
    };
    setSettings((current) => ({ ...current, triggers: [...current.triggers, trigger] }));
    setSelectedTriggerId(id);
    setTab("triggers");
  }

  function removeTrigger() {
    if (!selectedTrigger) return;
    const confirmed = window.confirm(`Remove the trigger "${selectedTrigger.name || "Untitled trigger"}"? It will also be removed from scripts that enable it.`);
    if (!confirmed) return;
    const remainingTriggers = priorityOrderedTriggers.filter((trigger) => trigger.id !== selectedTrigger.id);
    const selectedIndex = priorityOrderedTriggers.findIndex((trigger) => trigger.id === selectedTrigger.id);
    const nextTrigger = remainingTriggers[Math.min(selectedIndex, remainingTriggers.length - 1)];
    setSettings((current) => ({
      ...current,
      triggers: remainingTriggers.map((trigger, index) => ({ ...trigger, priority: index + 1 })),
      scripts: current.scripts.map((script) => ({
        ...script,
        enabledTriggerIds: script.enabledTriggerIds.filter((id) => id !== selectedTrigger.id),
        disableTriggerOnStopIds: script.disableTriggerOnStopIds.filter((id) => id !== selectedTrigger.id),
      })),
    }));
    setSelectedTriggerId(nextTrigger?.id ?? 0);
  }

  function updateSelectedTrigger(update: (trigger: AutomationTriggerPreview) => AutomationTriggerPreview) {
    if (!selectedTrigger) return;
    setSettings((current) => ({
      ...current,
      triggers: current.triggers.map((trigger) => trigger.id === selectedTrigger.id ? update(trigger) : trigger),
    }));
  }

  function reorderTriggers(draggedId: number, targetId: number) {
    if (draggedId === targetId) return;
    setSettings((current) => {
      const ordered = [...current.triggers].sort((a, b) => a.priority - b.priority || a.id - b.id);
      const fromIndex = ordered.findIndex((trigger) => trigger.id === draggedId);
      const toIndex = ordered.findIndex((trigger) => trigger.id === targetId);
      if (fromIndex === -1 || toIndex === -1) return current;
      const [moved] = ordered.splice(fromIndex, 1);
      ordered.splice(toIndex, 0, moved);
      return {
        ...current,
        triggers: ordered.map((trigger, index) => ({ ...trigger, priority: index + 1 })),
      };
    });
  }

  async function exportAutomationItem(kind: "scripts" | "triggers") {
    const item = kind === "scripts" ? selectedScript : selectedTrigger;
    if (!item) return;
    const fileName = automationFileName(item.name, kind === "scripts" ? "script" : "trigger");
    try {
      if (!("__TAURI_INTERNALS__" in window)) {
        downloadAutomationJson(fileName, item);
        setSaveError(null);
        return;
      }
      const directory = await invoke<string>("get_automation_directory", { kind });
      const separator = directory.includes("\\") ? "\\" : "/";
      const path = await saveFileDialog({
        defaultPath: `${directory}${separator}${fileName}`,
        filters: automationJsonFilter,
      });
      if (!path) return;
      await invoke("write_automation_json", { kind, path, contents: JSON.stringify(item, null, 2) });
      setSaveError(null);
    } catch (error) {
      console.error(`Could not export automation ${kind.slice(0, -1)}`, error);
      setSaveError(`Could not export ${kind.slice(0, -1)}: ${String(error)}`);
    }
  }

  async function importAutomationItem(kind: "scripts" | "triggers") {
    try {
      let jsonText: string | null = null;
      if (!("__TAURI_INTERNALS__" in window)) {
        const file = await chooseAutomationJsonFile();
        if (!file) return;
        jsonText = await file.text();
      } else {
        const directory = await invoke<string>("get_automation_directory", { kind });
        const path = await openFileDialog({
          defaultPath: directory,
          multiple: false,
          directory: false,
          filters: automationJsonFilter,
        });
        if (typeof path !== "string") return;
        jsonText = await invoke<string>("read_automation_json", { kind, path });
      }
      const imported: unknown = JSON.parse(jsonText);
      if (kind === "scripts") {
        if (!isAutomationScript(imported)) throw new Error("The selected JSON is not a valid script.");
        const id = Math.max(0, ...settings.scripts.map((script) => script.id)) + 1;
        const validTriggerIds = new Set(settings.triggers.map((trigger) => trigger.id));
        const script = {
          ...imported,
          id,
          character: imported.character ?? null,
          enabledTriggerIds: imported.enabledTriggerIds.filter((triggerId) => validTriggerIds.has(triggerId)),
          disableTriggerOnStopIds: (imported.disableTriggerOnStopIds ?? imported.enabledTriggerIds)
            .filter((triggerId) => validTriggerIds.has(triggerId)),
        };
        setSettings((current) => ({ ...current, scripts: [...current.scripts, script] }));
        setSelectedScriptId(id);
      } else {
        if (!isAutomationTrigger(imported)) throw new Error("The selected JSON is not a valid trigger.");
        const id = Math.max(0, ...settings.triggers.map((trigger) => trigger.id)) + 1;
        const validScriptIds = new Set(settings.scripts.map((script) => script.id));
        const trigger: AutomationTriggerPreview = {
          ...imported,
          id,
          character: imported.character ?? null,
          priority: Math.max(0, ...settings.triggers.map((trigger) => trigger.priority)) + 1,
          enabled: imported.enabled ?? false,
          runWaitKind: imported.runWaitKind ?? "immediate",
          runWaitValue: imported.runWaitValue ?? "",
          switchScriptId: imported.switchScriptId !== null && validScriptIds.has(imported.switchScriptId)
            ? imported.switchScriptId
            : settings.scripts[1]?.id ?? settings.scripts[0]?.id ?? null,
        };
        setSettings((current) => ({ ...current, triggers: [...current.triggers, trigger] }));
        setSelectedTriggerId(id);
      }
      setSaveError(null);
    } catch (error) {
      console.error(`Could not import automation ${kind.slice(0, -1)}`, error);
      setSaveError(`Could not import ${kind.slice(0, -1)}: ${String(error)}`);
    }
  }

  function addTriggerCondition() {
    updateSelectedTrigger((trigger) => ({
      ...trigger,
      conditions: [...trigger.conditions, {
        id: Math.max(0, ...trigger.conditions.map((condition) => condition.id)) + 1,
        kind: "character-state",
        stateName: "Fatigue",
        stateOperator: "at-or-below",
        stateValue: "15",
        value: "",
      }],
    }));
  }

  function removeTriggerCondition(conditionId: number) {
    updateSelectedTrigger((trigger) => ({
      ...trigger,
      conditions: trigger.conditions.filter((condition) => condition.id !== conditionId),
    }));
  }

  function updateTriggerStep(index: number, updated: AutomationStepPreview) {
    updateSelectedTrigger((trigger) => ({
      ...trigger,
      steps: (() => {
        const steps = trigger.steps.map((step, stepIndex) => stepIndex === index ? updated : step);
        if (updated.waitKind === "loop" && index === trigger.steps.length - 1) {
          steps.push({ id: Math.max(0, ...trigger.steps.map((step) => step.id)) + 1, action: "", waitKind: "busy", waitValue: "" });
        }
        return steps;
      })(),
    }));
  }

  function removeTriggerStep(index: number) {
    updateSelectedTrigger((trigger) => ({
      ...trigger,
      steps: removeAutomationStep(trigger.steps, index),
    }));
  }

  function updateTriggerStepAction(index: number, action: string) {
    updateSelectedTrigger((trigger) => {
      const steps = trigger.steps.map((step, stepIndex) => stepIndex === index ? { ...step, action } : step);
      if (index === trigger.steps.length - 1 && action.trim()) {
        steps.push({ id: Math.max(0, ...trigger.steps.map((step) => step.id)) + 1, action: "", waitKind: "busy", waitValue: "" });
      }
      return { ...trigger, steps };
    });
  }

  function addTriggerToScript(triggerId: number) {
    updateSelectedScript((script) => script.enabledTriggerIds.includes(triggerId)
      ? script
      : {
        ...script,
        enabledTriggerIds: [...script.enabledTriggerIds, triggerId],
        disableTriggerOnStopIds: [...script.disableTriggerOnStopIds, triggerId],
      });
    setTriggerToAddId("");
  }

  function addScript() {
    const id = Math.max(0, ...settings.scripts.map((script) => script.id)) + 1;
    const script: AutomationScriptPreview = {
      id,
      name: "",
      character: null,
      steps: [{ id: 1, action: "", waitKind: "busy", waitValue: "" }],
      enabledTriggerIds: [],
      disableTriggerOnStopIds: [],
    };
    setSettings((current) => ({ ...current, scripts: [...current.scripts, script] }));
    setSelectedScriptId(id);
  }

  function removeSelectedScript() {
    if (!selectedScript) return;
    const confirmed = window.confirm(`Remove the script "${selectedScript.name || "Untitled script"}"? This cannot be undone.`);
    if (!confirmed) return;

    const selectedIndex = settings.scripts.findIndex((script) => script.id === selectedScript.id);
    const remainingScripts = settings.scripts.filter((script) => script.id !== selectedScript.id);
    const nextScript = remainingScripts[Math.min(selectedIndex, remainingScripts.length - 1)];
    setSettings((current) => ({
      ...current,
      scripts: current.scripts.filter((script) => script.id !== selectedScript.id),
      triggers: current.triggers.map((trigger) => trigger.switchScriptId === selectedScript.id
        ? { ...trigger, switchScriptId: nextScript?.id ?? null }
        : trigger),
    }));
    setSelectedScriptId(nextScript?.id ?? 0);
  }

  return (
    <main className="raw-window-page automation-settings-window">
      <header className="raw-window-header">
        <div>
          <div>Scripts and Triggers</div>
          <small className="automation-settings-subtitle">Configure automation actions and triggers · Changes autosave in this browser</small>
        </div>
      </header>
      <nav className="parser-tabs">
        <button type="button" className={tab === "scripts" ? "parser-tab-active" : ""} onClick={() => setTab("scripts")}>Scripts</button>
        <button type="button" className={tab === "triggers" ? "parser-tab-active" : ""} onClick={() => setTab("triggers")}>Triggers</button>
      </nav>
      <div className="automation-settings-content">
        {characterError && <p role="alert" className="automation-settings-help">{characterError}</p>}
        {tab === "scripts" ? (
          <>
            <div className="automation-settings-title">
              <h2>Script settings</h2>
              <div className="automation-script-buttons">
                <button type="button" className="automation-add-script-button" onClick={addScript}>Add Script</button>
                <button
                  type="button"
                  className="automation-remove-script-button"
                  onClick={removeSelectedScript}
                  disabled={!selectedScript}
                >Remove Script</button>
                <span className="automation-script-button-separator" aria-hidden="true" />
                <button type="button" className="automation-add-script-button" onClick={() => void importAutomationItem("scripts")}>Import Script</button>
                <button type="button" className="automation-add-script-button" disabled={!selectedScript} onClick={() => void exportAutomationItem("scripts")}>Export Script</button>
              </div>
            </div>
            <label className="automation-settings-field">
              Script
              <select
                value={selectedScript?.id ?? ""}
                disabled={!selectedScript}
                onChange={(event) => setSelectedScriptId(Number(event.target.value))}
              >
                {settings.scripts.map((script) => <option key={script.id} value={script.id}>{script.name || "Untitled script"}</option>)}
                {!selectedScript && <option value="">No scripts</option>}
              </select>
            </label>
            <label className="automation-settings-field">
              Name
              <input
                value={selectedScript?.name ?? ""}
                disabled={!selectedScript}
                onChange={(event) => updateSelectedScript((script) => ({ ...script, name: event.target.value }))}
              />
            </label>
            {characterField(selectedScript?.character ?? null,
              (character) => updateSelectedScript((script) => ({ ...script, character })), !selectedScript)}
            <h3>Script Actions</h3>
            {selectedScript ? (
              <>
                <div className="automation-settings-step-header">
                  <span>Step</span>
                  <span>action</span>
                  <span>Repeat on<br />Fail</span>
                  <span>Go to next action after</span>
                </div>
                <div className="automation-settings-steps">
                  {selectedScript.steps.map((step, index) => (
                    <div className="automation-settings-step" key={step.id}>
                      <div className="automation-step-order-cell">
                        <span className="automation-step-order">{step.id}</span>
                        {(step.action.trim() || step.waitKind === "loop") && (
                          <button
                            type="button"
                            className="automation-step-remove"
                            aria-label={`Remove action ${step.id}`}
                            title={`Remove action ${step.id}`}
                            onClick={() => removeScriptStep(index)}
                          >×</button>
                        )}
                      </div>
                      {step.waitKind === "loop" ? (
                        <input className="automation-action-input automation-action-loop-placeholder" value="-" readOnly aria-label={`Action ${step.id}: loop`} />
                      ) : (
                        <input
                          className="automation-action-input"
                          value={step.action}
                          onChange={(event) => updateStepAction(index, event.target.value)}
                          aria-label={`Action ${step.id}`}
                          placeholder={step.action.trim() ? "" : "Next action"}
                        />
                      )}
                      <label className="automation-repeat-on-fail">
                        <input
                          type="checkbox"
                          checked={step.repeatOnFail === true}
                          disabled={step.waitKind === "loop"}
                          aria-label={`Repeat action ${step.id} on fail`}
                          title={`Repeat action ${step.id} on fail`}
                          onChange={(event) => updateStep(index, { ...step, repeatOnFail: event.target.checked })}
                        />
                      </label>
                      <AutomationWaitEditor
                        step={step}
                        actionNumbers={selectedScript.steps
                          .filter((candidate) => candidate.id <= step.id && candidate.action.trim())
                          .map((candidate) => candidate.id)}
                        onChange={(updated) => updateStep(index, updated)}
                      />
                    </div>
                  ))}
                </div>
              </>
            ) : <p className="automation-settings-help">No scripts yet. Select Add Script to create one.</p>}
            <h3>Triggers enabled when this script starts</h3>
            <p className="automation-settings-help">Selected triggers are enabled when this script starts and disabled when it stops.</p>
            <div className="automation-assigned-triggers">
              {(selectedScript?.enabledTriggerIds ?? []).map((triggerId) => {
                const trigger = settings.triggers.find((item) => item.id === triggerId);
                if (!trigger) return null;
                return (
                  <div className="automation-assigned-trigger" key={trigger.id}>
                    <span>{trigger.name}</span>
                    <div>
                      <label className="automation-disable-trigger-on-stop">
                        <input
                          type="checkbox"
                          checked={selectedScript?.disableTriggerOnStopIds.includes(trigger.id) ?? false}
                          onChange={(event) => updateSelectedScript((script) => ({
                            ...script,
                            disableTriggerOnStopIds: event.target.checked
                              ? [...script.disableTriggerOnStopIds, trigger.id]
                              : script.disableTriggerOnStopIds.filter((id) => id !== trigger.id),
                          }))}
                        />
                        Disable trigger when script is stopped.
                      </label>
                      <button type="button" onClick={() => {
                        setSelectedTriggerId(trigger.id);
                        setTab("triggers");
                      }}>Edit</button>
                      <button type="button" onClick={() => updateSelectedScript((script) => ({
                        ...script,
                        enabledTriggerIds: script.enabledTriggerIds.filter((id) => id !== trigger.id),
                        disableTriggerOnStopIds: script.disableTriggerOnStopIds.filter((id) => id !== trigger.id),
                      }))}>Remove</button>
                    </div>
                  </div>
                );
              })}
            </div>
            <label className="automation-add-trigger">
              <span>Add trigger</span>
              <select
                aria-label="Select a trigger to add"
                value={triggerToAddId}
                disabled={!selectedScript}
                onChange={(event) => {
                  const triggerId = Number(event.target.value);
                  if (triggerId) addTriggerToScript(triggerId);
                }}
              >
                <option value="">Select a trigger...</option>
                {settings.triggers
                  .filter((trigger) => !selectedScript?.enabledTriggerIds.includes(trigger.id))
                  .map((trigger) => <option key={trigger.id} value={trigger.id}>{trigger.name}</option>)}
              </select>
            </label>
          </>
        ) : (
          <>
            <div className="automation-settings-title">
              <h2>Trigger settings</h2>
              <div className="automation-script-buttons">
                <button type="button" className="automation-add-script-button" onClick={addTrigger}>Add Trigger</button>
                <button
                  type="button"
                  className="automation-remove-script-button"
                  onClick={removeTrigger}
                  disabled={!selectedTrigger}
                >Remove Trigger</button>
                <span className="automation-script-button-separator" aria-hidden="true" />
                <button type="button" className="automation-add-script-button" onClick={() => void importAutomationItem("triggers")}>Import Trigger</button>
                <button type="button" className="automation-add-script-button" disabled={!selectedTrigger} onClick={() => void exportAutomationItem("triggers")}>Export Trigger</button>
              </div>
            </div>
            <label className="automation-settings-field">
              Trigger
              <select
                value={selectedTrigger?.id ?? ""}
                disabled={!selectedTrigger}
                onChange={(event) => setSelectedTriggerId(Number(event.target.value))}
              >
                {priorityOrderedTriggers.map((trigger) => (
                  <option key={trigger.id} value={trigger.id}>Priority {trigger.priority}: {trigger.name || "Untitled trigger"}</option>
                ))}
                {!selectedTrigger && <option value="">No triggers</option>}
              </select>
            </label>
            {selectedTrigger && (
              <>
                <label className="automation-settings-field">
                  Name
                  <input
                    value={selectedTrigger.name}
                    onChange={(event) => updateSelectedTrigger((trigger) => ({ ...trigger, name: event.target.value }))}
                  />
                </label>
                {characterField(selectedTrigger.character,
                  (character) => updateSelectedTrigger((trigger) => ({ ...trigger, character })))}
                <div className="automation-settings-field automation-trigger-status-field">
                  <span>Status</span>
                  <button
                    type="button"
                    className="automation-trigger-setting-toggle"
                    onClick={() => updateSelectedTrigger((trigger) => ({ ...trigger, enabled: !trigger.enabled }))}
                    aria-pressed={selectedTrigger.enabled}
                  >{selectedTrigger.enabled ? "Enabled" : "Disabled"}</button>
                </div>
                <div className="automation-settings-field automation-trigger-priority-field">
                  <span>Priority</span>
                  <button
                    type="button"
                    className="automation-trigger-priority-button"
                    onClick={() => setShowTriggerPriority(true)}
                    aria-haspopup="dialog"
                    aria-label={`Priority ${selectedTrigger.priority}; click to reorder triggers`}
                  >{selectedTrigger.priority}</button>
                </div>
                <h3>Trigger is called when</h3>
                <div className="automation-trigger-conditions">
                  {selectedTrigger.conditions.map((condition, conditionIndex) => (
                    <div className="automation-trigger-condition" key={condition.id}>
                      <select
                        aria-label={`Trigger condition ${condition.id}`}
                        value={condition.kind}
                        onChange={(event) => updateSelectedTrigger((trigger) => ({
                          ...trigger,
                          conditions: trigger.conditions.map((item) => item.id === condition.id
                            ? { ...item, kind: event.target.value as AutomationTriggerConditionKind }
                            : item),
                        }))}
                      >
                        <option value="character-state">Character state</option>
                        <option value="screen-text">Custom text appears on player screen</option>
                        <option value="raw-text">Custom text appears in raw stream.</option>
                      </select>
                      {condition.kind === "character-state" && (
                        <div className="automation-settings-condition">
                          <span>Character state</span>
                          <select
                            aria-label="Character state"
                            value={condition.stateName}
                            onChange={(event) => updateSelectedTrigger((trigger) => ({
                              ...trigger,
                              conditions: trigger.conditions.map((item) => item.id === condition.id ? { ...item, stateName: event.target.value } : item),
                            }))}
                          >
                            <option>Fatigue</option>
                            <option>Health</option>
                            <option>Load</option>
                            <option>Satiation</option>
                          </select>
                          <select
                            aria-label="Character state comparison"
                            value={condition.stateOperator}
                            onChange={(event) => updateSelectedTrigger((trigger) => ({
                              ...trigger,
                              conditions: trigger.conditions.map((item) => item.id === condition.id
                                ? { ...item, stateOperator: event.target.value as AutomationTriggerCondition["stateOperator"] }
                                : item),
                            }))}
                          >
                            <option value="at-or-below">is at or below</option>
                            <option value="at-or-above">is at or above</option>
                          </select>
                          <input
                            type="number"
                            value={condition.stateValue}
                            aria-label="Character state threshold"
                            onChange={(event) => updateSelectedTrigger((trigger) => ({
                              ...trigger,
                              conditions: trigger.conditions.map((item) => item.id === condition.id ? { ...item, stateValue: event.target.value } : item),
                            }))}
                          />
                          <span>{condition.stateName === "Fatigue" || condition.stateName === "Health" ? "%" : ""}</span>
                        </div>
                      )}
                      {condition.kind === "screen-text" && (
                        <div className="automation-trigger-pattern">
                          <input
                            value={condition.value}
                            onChange={(event) => updateSelectedTrigger((trigger) => ({
                              ...trigger,
                              conditions: trigger.conditions.map((item) => item.id === condition.id ? { ...item, value: event.target.value } : item),
                            }))}
                            placeholder="Enter text or regex pattern"
                            aria-label="Screen text or regex pattern"
                          />
                          <small>appears on player screen.</small>
                        </div>
                      )}
                      {condition.kind === "raw-text" && (
                        <div className="automation-trigger-pattern automation-raw-wait">
                          <input
                            value={condition.value}
                            onChange={(event) => updateSelectedTrigger((trigger) => ({
                              ...trigger,
                              conditions: trigger.conditions.map((item) => item.id === condition.id ? { ...item, value: event.target.value } : item),
                            }))}
                            placeholder="Enter text or regex pattern"
                            aria-label="Raw stream text or regex pattern"
                          />
                          <button type="button" onClick={openRawStreamWindow}>Raw Stream Window</button>
                          <small>appears in raw stream.</small>
                        </div>
                      )}
                      {conditionIndex > 0 && (
                        <button
                          type="button"
                          className="automation-condition-remove"
                          onClick={() => removeTriggerCondition(condition.id)}
                        >Remove Trigger Condition</button>
                      )}
                    </div>
                  ))}
                </div>
                <button type="button" className="automation-add-condition-button" onClick={addTriggerCondition}>Add Trigger Condition</button>
                <p className="automation-settings-help">The trigger occurs when any listed scenario matches.</p>
                <h3>When the condition is met</h3>
                <div className="automation-trigger-pause">
                  <strong>Pause running script or trigger then:</strong>
                </div>
                <div className="automation-trigger-start-wait">
                  <select
                    aria-label="When to run trigger actions"
                    value={selectedTrigger.runWaitKind}
                    onChange={(event) => updateSelectedTrigger((trigger) => ({
                      ...trigger,
                      runWaitKind: event.target.value as AutomationTriggerRunWaitKind,
                    }))}
                  >
                    <option value="immediate">Immediately run:</option>
                    <option value="busy">After "You are no longer busy." appears on screen run:</option>
                    <option value="seconds">After seconds run:</option>
                    <option value="screen-text">After this text appears on the player screen run:</option>
                    <option value="raw-text">After this text appears in the raw stream run:</option>
                  </select>
                  {selectedTrigger.runWaitKind === "seconds" && (
                    <div className="automation-seconds-control">
                      <input
                        type="number"
                        min="0"
                        step="1"
                        value={selectedTrigger.runWaitValue}
                        onChange={(event) => updateSelectedTrigger((trigger) => ({ ...trigger, runWaitValue: event.target.value }))}
                        aria-label="Seconds to wait before running trigger actions"
                      />
                      <span>seconds</span>
                    </div>
                  )}
                  {(selectedTrigger.runWaitKind === "screen-text" || selectedTrigger.runWaitKind === "raw-text") && (
                    <div className="automation-trigger-pattern">
                      <input
                        value={selectedTrigger.runWaitValue}
                        onChange={(event) => updateSelectedTrigger((trigger) => ({ ...trigger, runWaitValue: event.target.value }))}
                        placeholder="Enter text or regex pattern"
                        aria-label={selectedTrigger.runWaitKind === "screen-text"
                          ? "Screen text or regex pattern before trigger actions"
                          : "Raw stream text or regex pattern before trigger actions"}
                      />
                      <small>{selectedTrigger.runWaitKind === "screen-text"
                        ? "appears on player screen."
                        : "appears in raw stream."}</small>
                    </div>
                  )}
                </div>
                <div className="automation-settings-step-header">
                  <span>Step</span>
                  <span>action</span>
                  <span>Repeat on<br />Fail</span>
                  <span>Go to next action after</span>
                </div>
                <div className="automation-settings-steps">
                  {selectedTrigger.steps.map((step, index) => (
                    <div className="automation-settings-step" key={step.id}>
                      <div className="automation-step-order-cell">
                        <span className="automation-step-order">{step.id}</span>
                        {(step.action.trim() || step.waitKind === "loop") && (
                          <button
                            type="button"
                            className="automation-step-remove"
                            aria-label={`Remove trigger action ${step.id}`}
                            title={`Remove trigger action ${step.id}`}
                            onClick={() => removeTriggerStep(index)}
                          >×</button>
                        )}
                      </div>
                      {step.waitKind === "loop" ? (
                        <input className="automation-action-input automation-action-loop-placeholder" value="-" readOnly aria-label={`Trigger action ${step.id}: loop`} />
                      ) : (
                        <input
                          className="automation-action-input"
                          value={step.action}
                          onChange={(event) => updateTriggerStepAction(index, event.target.value)}
                          aria-label={`Trigger action ${step.id}`}
                          placeholder={step.action.trim() ? "" : "Next action"}
                        />
                      )}
                      <label className="automation-repeat-on-fail">
                        <input
                          type="checkbox"
                          checked={step.repeatOnFail === true}
                          disabled={step.waitKind === "loop"}
                          aria-label={`Repeat trigger action ${step.id} on fail`}
                          title={`Repeat trigger action ${step.id} on fail`}
                          onChange={(event) => updateTriggerStep(index, { ...step, repeatOnFail: event.target.checked })}
                        />
                      </label>
                      <AutomationWaitEditor
                        step={step}
                        actionNumbers={selectedTrigger.steps
                          .filter((candidate) => candidate.id <= step.id && candidate.action.trim())
                          .map((candidate) => candidate.id)}
                        onChange={(updated) => updateTriggerStep(index, updated)}
                      />
                    </div>
                  ))}
                </div>
                <h3>After the triggered script finishes</h3>
                <label className="automation-settings-radio">
                  <input
                    type="radio"
                    name={`after-trigger-${selectedTrigger.id}`}
                    checked={selectedTrigger.afterTrigger === "resume"}
                    onChange={() => updateSelectedTrigger((trigger) => ({ ...trigger, afterTrigger: "resume" }))}
                  />
                  Resume the previously running script or trigger
                </label>
                <label className="automation-settings-radio automation-settings-radio-script">
                  <input
                    type="radio"
                    name={`after-trigger-${selectedTrigger.id}`}
                    checked={selectedTrigger.afterTrigger === "switch"}
                    onChange={() => updateSelectedTrigger((trigger) => ({ ...trigger, afterTrigger: "switch" }))}
                  />
                  <span>Switch to another script:</span>
                  <select
                    aria-label="Script to switch to"
                    value={selectedTrigger.switchScriptId ?? ""}
                    disabled={settings.scripts.length === 0}
                    onChange={(event) => updateSelectedTrigger((trigger) => ({
                      ...trigger,
                      switchScriptId: event.target.value ? Number(event.target.value) : null,
                    }))}
                  >
                    {settings.scripts.map((script) => <option key={script.id} value={script.id}>{script.name || "Untitled script"}</option>)}
                    {!settings.scripts.length && <option value="">No scripts</option>}
                  </select>
                </label>
                <label className="automation-settings-radio">
                  <input
                    type="radio"
                    name={`after-trigger-${selectedTrigger.id}`}
                    checked={selectedTrigger.afterTrigger === "stop"}
                    onChange={() => updateSelectedTrigger((trigger) => ({ ...trigger, afterTrigger: "stop" }))}
                  />
                  Stop running script
                </label>
              </>
            )}
            {showTriggerPriority && selectedTrigger && (
              <div className="automation-priority-backdrop" onMouseDown={(event) => {
                if (event.target === event.currentTarget) setShowTriggerPriority(false);
              }}>
                <section className="automation-priority-dialog" role="dialog" aria-modal="true" aria-labelledby="automation-priority-title">
                  <div className="automation-priority-dialog-header">
                    <div>
                      <h3 id="automation-priority-title">Set trigger priority</h3>
                      <p>Priority 1 runs first. Drag to reorder, or use the arrow buttons.</p>
                    </div>
                    <button type="button" aria-label="Close priority settings" onClick={() => setShowTriggerPriority(false)}>×</button>
                  </div>
                  <ol className="automation-priority-list">
                    {priorityOrderedTriggers.map((trigger, index) => (
                      <li
                        key={trigger.id}
                        draggable
                        onDragStart={() => setDraggedTriggerId(trigger.id)}
                        onDragOver={(event) => event.preventDefault()}
                        onDrop={(event) => {
                          event.preventDefault();
                          if (draggedTriggerId !== null) reorderTriggers(draggedTriggerId, trigger.id);
                          setDraggedTriggerId(null);
                        }}
                        onDragEnd={() => setDraggedTriggerId(null)}
                        className={draggedTriggerId === trigger.id ? "automation-priority-item automation-priority-item-dragging" : "automation-priority-item"}
                      >
                        <span className="automation-priority-drag-handle" aria-hidden="true">⋮⋮</span>
                        <span className="automation-priority-number">Priority {index + 1}</span>
                        <strong>{trigger.name || "Untitled trigger"}</strong>
                        <div>
                          <button
                            type="button"
                            aria-label={`Move ${trigger.name || "trigger"} higher`}
                            disabled={index === 0}
                            onClick={() => reorderTriggers(trigger.id, priorityOrderedTriggers[index - 1].id)}
                          >↑</button>
                          <button
                            type="button"
                            aria-label={`Move ${trigger.name || "trigger"} lower`}
                            disabled={index === priorityOrderedTriggers.length - 1}
                            onClick={() => reorderTriggers(trigger.id, priorityOrderedTriggers[index + 1].id)}
                          >↓</button>
                        </div>
                      </li>
                    ))}
                  </ol>
                  <div className="automation-priority-dialog-footer">
                    <button type="button" className="automation-add-script-button" onClick={() => setShowTriggerPriority(false)}>Done</button>
                  </div>
                </section>
              </div>
            )}
            {!selectedTrigger && <p className="automation-settings-help">No triggers yet. Select Add Trigger to create one.</p>}
            <p className="automation-settings-help">Triggers can be enabled by a script when it starts and automatically disabled when that script stops.</p>
          </>
        )}
        <div className={`automation-settings-footer${saveError ? " automation-settings-footer-error" : ""}`}>
          <span role={saveError ? "alert" : undefined}>
            {saveError ?? "Changes are autosaved."}
          </span>
        </div>
      </div>
    </main>
  );
}

function openParserStateWindow() {
  if (!("__TAURI_INTERNALS__" in window)) {
    window.open("?window=parser-state", "iridine-parser-state", "width=1050,height=750,resizable=yes");
    return;
  }

  void WebviewWindow.getByLabel("parser-state").then((existing) => {
    if (existing) {
      void existing.show();
      void existing.setFocus();
      return;
    }

    const parserWindow = new WebviewWindow("parser-state", {
      title: "Iridine Character State",
      url: "/index.html?window=parser-state",
      width: 1050,
      height: 750,
      minWidth: 640,
      minHeight: 420,
      resizable: true,
    });
    parserWindow.once("tauri://error", (event) => console.error("Parser state window error", event));
  }).catch((error) => console.error("Could not open parser state window", error));
}

function openSyncWindow() {
  if (!("__TAURI_INTERNALS__" in window)) {
    window.open("?window=cross-device-sync", "iridine-cross-device-sync", "width=700,height=800,resizable=yes");
    return;
  }

  void WebviewWindow.getByLabel("cross-device-sync").then((existing) => {
    if (existing) {
      void existing.show();
      void existing.setFocus();
      return;
    }

    const syncWindow = new WebviewWindow("cross-device-sync", {
      title: "Cross-Device Sync",
      url: "/index.html?window=cross-device-sync",
      width: 700,
      height: 800,
      minWidth: 500,
      minHeight: 600,
      resizable: true,
    });
    syncWindow.once("tauri://error", (event) => console.error("Cross-device sync window error", event));
  }).catch((error) => console.error("Could not open cross-device sync window", error));
}

function mergeParserEvents(first: ParserEvent[], second: ParserEvent[]) {
  const entries = new Map<string, ParserEvent>();
  for (const event of [...first, ...second]) entries.set(event.id, event);
  return [...entries.values()].sort((a, b) => a.timestamp_ms - b.timestamp_ms).slice(-500);
}

function ParserStateWindow() {
  const [snapshot, setSnapshot] = useState<ParserSnapshot>({
    active_character: null,
    characters: [],
    events: [],
    pending_capture: null,
  });
  const [selectedCharacter, setSelectedCharacter] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [tab, setTab] = useState<"state" | "events" | "responses">("state");
  const [responseType, setResponseType] = useState<"stats" | "condition" | "skills" | "inhand" | "weight">("stats");
  const [autoScroll, setAutoScroll] = useState(true);
  const eventsRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    let active = true;
    let refreshTimer: number | undefined;
    const refreshSnapshot = async () => {
      try {
        const current = await invoke<ParserSnapshot>("get_parser_snapshot");
        if (active) {
          setSnapshot((previous) => ({
            ...current,
            events: mergeParserEvents(current.events, previous.events),
          }));
          setError(null);
        }
      } catch (reason) {
        if (active) setError(`Could not refresh parser state: ${String(reason)}`);
      } finally {
        if (active) refreshTimer = window.setTimeout(refreshSnapshot, 1000);
      }
    };

    const subscriptions = Promise.all([
      listen<ParserSnapshot>("parser-snapshot", (event) => {
        setSnapshot((current) => ({
          ...event.payload,
          events: mergeParserEvents(event.payload.events, current.events),
        }));
        setError(null);
      }),
      listen<ParserEvent>("parser-event", (event) => {
        setSnapshot((current) => ({
          ...current,
          events: [...current.events.filter((entry) => entry.id !== event.payload.id), event.payload].slice(-500),
        }));
      }),
      listen<string>("parser-error", (event) => setError(event.payload)),
    ]);
    void refreshSnapshot();
    subscriptions.then((cleanups) => {
      if (!active) cleanups.forEach((cleanup) => cleanup());
    });
    return () => {
      active = false;
      if (refreshTimer !== undefined) window.clearTimeout(refreshTimer);
      subscriptions.then((cleanups) => cleanups.forEach((cleanup) => cleanup()));
    };
  }, []);

  const selected = snapshot.characters.find((character) => character.name === selectedCharacter)
    ?? snapshot.characters.find((character) => character.name === snapshot.active_character)
    ?? snapshot.characters[0];

  useEffect(() => {
    if (autoScroll) eventsRef.current?.scrollTo({ top: eventsRef.current.scrollHeight });
  }, [snapshot.events, autoScroll]);

  return (
    <main className="raw-window-page parser-window">
      <header className="raw-window-header parser-window-header">
        <div>
          <div>Character State</div>
          <div className="parser-subtitle">
            Active character: {snapshot.active_character ?? "Not identified"} · {snapshot.characters.length} tracked
          </div>
        </div>
        <div className="raw-window-actions">
          {snapshot.pending_capture && <span className="parser-capture-status">Capturing {snapshot.pending_capture}</span>}
          <label className="raw-window-toggle"><input type="checkbox" checked={autoScroll} onChange={(event) => setAutoScroll(event.target.checked)} /> Follow events</label>
        </div>
      </header>
      {error && <div className="parser-error">{error}</div>}
      <nav className="parser-tabs">
        <button className={tab === "state" ? "parser-tab-active" : ""} onClick={() => setTab("state")}>Current state</button>
        <button className={tab === "events" ? "parser-tab-active" : ""} onClick={() => setTab("events")}>Recent events ({snapshot.events.length})</button>
        <button className={tab === "responses" ? "parser-tab-active" : ""} onClick={() => setTab("responses")}>Command responses</button>
      </nav>
      {tab === "state" && (
        <section className="parser-pane">
          <div className="parser-character-select">
            <label htmlFor="parser-character">Character</label>
            <select id="parser-character" value={selected?.name ?? ""} onChange={(event) => setSelectedCharacter(event.target.value)}>
              {snapshot.characters.length === 0 && <option value="">Waiting for stats output</option>}
              {snapshot.characters.map((character) => <option key={character.name} value={character.name}>{character.name}</option>)}
            </select>
          </div>
          {selected ? (
            <>
              <div className="parser-state-grid">
                <ParserStateValue label="Health" value={selected.health_percent !== null ? `${selected.health_percent}%` : selected.health_current === null ? null : `${selected.health_current}${selected.health_max === null ? "" : ` / ${selected.health_max}`}`} confidence={selected.health_percent !== null ? selected.state_confidence.health_percent : selected.state_confidence.health} />
                <ParserStateValue label="Fatigue" value={selected.fatigue_percent === null ? selected.fatigue_condition : `${selected.fatigue_percent}%`} confidence={selected.fatigue_percent === null ? selected.state_confidence.fatigue_condition : selected.state_confidence.fatigue_percent} />
                <ParserStateValue label="Load" value={selected.load_lbs === null ? null : `${selected.load_lbs} lbs.`} confidence={selected.state_confidence.load_lbs} />
                <ParserStateValue label="Lighting" value={selected.lighting} confidence={selected.state_confidence.lighting} />
                <ParserStateValue label="Stance" value={selected.stance} confidence={selected.state_confidence.stance} />
                <ParserStateValue label="Busy" value={selected.busy === null ? null : selected.busy ? "Yes" : "No"} confidence={selected.state_confidence.busy} />
                <ParserStateValue label="Position" value={selected.position} confidence={selected.state_confidence.position} />
                <ParserStateValue label="Stunned" value={selected.stunned === null ? null : selected.stunned ? "Yes" : "No"} confidence={selected.state_confidence.stunned} />
                <ParserStateValue label="Combat" value={selected.combat === null ? null : selected.combat ? "Fighting" : "Not fighting"} confidence={selected.state_confidence.combat} />
                <ParserStateValue label="Combat condition" value={selected.combat_condition} confidence={selected.state_confidence.combat_condition} />
                <ParserStateValue label="Target" value={selected.target} confidence={selected.state_confidence.target} />
                <ParserStateValue label="Room" value={selected.room} />
                <ParserStateValue label="Satiation" value={selected.satiation_status ?? selected.satiation_condition} confidence={selected.satiation_status !== null ? selected.state_confidence.satiation : selected.state_confidence.satiation_condition} />
                <ParserStateValue label="Hydration" value={selected.hydration_condition} confidence={selected.state_confidence.hydration_condition} />
                <ParserStateValue label="Encumbrance" value={selected.encumbrance_status ?? selected.encumbrance_condition} confidence={selected.encumbrance_status !== null ? selected.state_confidence.encumbrance : selected.state_confidence.encumbrance_condition} />
                <ParserStateValue label="Wound condition" value={selected.wound_condition} confidence={selected.state_confidence.wound_condition} />
                <ParserStateValue label="Left hand" value={selected.wielded_items.left ?? selected.held_items.left ?? null} status={selected.wielded_items.left ? "wielded" : undefined} />
                <ParserStateValue label="Right hand" value={selected.wielded_items.right ?? selected.held_items.right ?? null} status={selected.wielded_items.right ? "wielded" : undefined} />
                <ParserStateValue label="Last updated" value={selected.last_updated_ms === null ? null : formatRawTimestamp(selected.last_updated_ms)} />
              </div>
              <h3 className="parser-section-heading">Attributes</h3>
              <div className="parser-state-grid parser-attributes-grid">
                {Object.entries(selected.attributes).map(([attribute, value]) => (
                  <ParserStateValue key={attribute} label={attribute} value={value} confidence={selected.state_confidence.attributes} />
                ))}
                {Object.keys(selected.attributes).length === 0 && (
                  <p className="parser-empty">No attributes parsed yet. Run <code>stats</code> to load this character sheet.</p>
                )}
              </div>
              <h3 className="parser-section-heading">Skills</h3>
              <div className="parser-state-grid parser-attributes-grid">
                {Object.entries(selected.skills).map(([skill, rank]) => (
                  <ParserStateValue key={skill} label={skill} value={rank} confidence={selected.state_confidence.skills} />
                ))}
                {Object.keys(selected.skills).length === 0 && (
                  <p className="parser-empty">No skill ranks parsed yet. Run <code>skills</code> to load this character's skills.</p>
                )}
              </div>
              <details className="parser-raw-state">
                <summary>Full structured state</summary>
                <pre>{JSON.stringify(selected, null, 2)}</pre>
              </details>
              <div className="parser-state-recent">
                <strong>Latest parsed output</strong>
                {snapshot.events.length === 0 ? (
                  <p className="parser-empty">No parser events received yet. Try <code>stats</code> to identify this character and populate health/fatigue.</p>
                ) : [...snapshot.events].reverse().slice(0, 5).map((event) => (
                  <div className="parser-state-recent-event" key={event.id}>
                    <span>{event.event_type}</span>
                    <span>{event.message}</span>
                  </div>
                ))}
              </div>
            </>
          ) : <p className="parser-empty">No character state has been confirmed yet. Use <code>stats</code> to identify the active character.</p>}
        </section>
      )}
      {tab === "events" && (
        <div className="parser-events" ref={eventsRef}>
          {snapshot.events.length === 0 && <p className="parser-empty">No structured events parsed yet.</p>}
          {[...snapshot.events].reverse().map((event) => (
            <article className="parser-event" key={event.id}>
              <div className="parser-event-heading">
                <strong>{event.event_type}</strong>
                <time>{formatRawTimestamp(event.timestamp_ms)}</time>
              </div>
              <div className="parser-event-meta">
                {event.character ?? "Character unknown"} · {event.confidence}
                {event.correction && <span className="parser-correction"> · game correction</span>}
              </div>
              <div className="parser-event-message">{event.message}</div>
              <details><summary>Event data</summary><pre>{JSON.stringify(event.data, null, 2)}</pre></details>
            </article>
          ))}
        </div>
      )}
      {tab === "responses" && (
        <section className="parser-pane">
          <div className="parser-response-tabs">
            <button className={responseType === "stats" ? "parser-tab-active" : ""} onClick={() => setResponseType("stats")}>Stats</button>
            <button className={responseType === "condition" ? "parser-tab-active" : ""} onClick={() => setResponseType("condition")}>Condition</button>
            <button className={responseType === "skills" ? "parser-tab-active" : ""} onClick={() => setResponseType("skills")}>Skills</button>
            <button className={responseType === "inhand" ? "parser-tab-active" : ""} onClick={() => setResponseType("inhand")}>In hand</button>
            <button className={responseType === "weight" ? "parser-tab-active" : ""} onClick={() => setResponseType("weight")}>Weight</button>
          </div>
          <p className="parser-empty">Raw response lines are retained for the selected character. Parsed fields appear in Current state.</p>
          {selected?.[`${responseType}_response` as "stats_response" | "condition_response" | "skills_response" | "inhand_response" | "weight_response"].length ? (
            <pre className="parser-skills-response">{selected[`${responseType}_response` as "stats_response" | "condition_response" | "skills_response" | "inhand_response" | "weight_response"].join("\n")}</pre>
          ) : <p className="parser-empty">No {responseType} response captured. Run <code>{responseType === "inhand" ? "ih" : responseType}</code> after selecting a character.</p>}
        </section>
      )}
    </main>
  );
}

function ParserStateValue({ label, value, confidence, status }: { label: string; value: string | null; confidence?: string; status?: string }) {
  const detail = status ?? (confidence === "confirmed" ? undefined : confidence);
  return (
    <div className="parser-state-value">
      <span>{label}</span>
      <strong>{value ?? "Unknown"}</strong>
      {value !== null && detail && <small className={`parser-confidence parser-confidence-${detail}`}>{detail}</small>}
    </div>
  );
}

function App() {
  const windowType = new URLSearchParams(window.location.search).get("window");
  if (windowType === "parser-state") {
    return <ParserStateWindow />;
  }
  if (windowType === "raw-stream") {
    return <RawStreamWindow />;
  }
  if (windowType === "action-history") {
    return <ActionHistoryWindow />;
  }
  if (windowType === "skill-statistics") {
    return <SkillStatisticsWindow />;
  }
  if (windowType === "automation-settings") {
    return <AutomationSettingsWindow />;
  }
  if (windowType === "cross-device-sync") {
    return <SyncWindow />;
  }
  return <ClientApp />;
}

export default App;

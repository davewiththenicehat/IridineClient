import { useEffect, useRef, useState, type PointerEvent, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { WebviewWindow } from "@tauri-apps/api/webviewWindow";
import "./App.css";

type LineKind = "system" | "command" | "game" | "error";

type InputMode = "command" | "username" | "password";

type OutputLine = {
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

type RawStreamEvent = {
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
  target: string | null;
  sentAtMs: number;
  busyStartedAtMs: number | null;
  busyEndedAtMs: number | null;
  busyDurationMs: number | null;
  outcome: {
    success: number | null;
    roll: number | null;
    hit: boolean | null;
    attack: string | null;
    damage: { damage: string; location: string | null }[];
    crit: boolean;
    causedBleeding: boolean;
    causedStun: boolean;
    causedKnockdown: boolean;
    triggeredCo: boolean;
    brokeBone: boolean;
  };
  stateBefore: Record<string, unknown>;
  stateAfter: Record<string, unknown> | null;
  events: string[];
  status: string;
};

type CharacterState = {
  name: string;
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

function filterServerText(text: string) {
  const visibleLines: string[] = [];
  let compassExits: CompassExits | null = null;
  const rooms: MapRoom[] = [];
  const exits: MapExit[] = [];
  for (const line of text.split(/\r?\n/)) {
    const skoot7 = parseSkoot7(line);
    if (skoot7) compassExits = skoot7;
    else if (/^\s*SKOOT\s+6\b/i.test(line)) {
      for (const match of line.matchAll(/(-?\d+),(-?\d+),(\d+),(#[\da-f]+),[\d.]+/gi)) rooms.push({ x: Number(match[1]), y: Number(match[2]), size: Number(match[3]), color: match[4] });
    } else if (/^\s*SKOOT\s+10\b/i.test(line)) {
      for (const match of line.matchAll(/(-?\d+),(-?\d+),([a-z]+),(\d+)/gi)) exits.push({ x: Number(match[1]), y: Number(match[2]), direction: match[3].toLowerCase(), open: match[4] === "1" });
    } else if (!/^\s*SKOOT\s+[89]\b/i.test(line)) visibleLines.push(line);
  }
  return { visibleText: visibleLines.join("\n"), compassExits, rooms, exits };
}

const gameColors: Record<string, string> = {
  aqua: "aqua",
  averagepurple: "#9370a8",
  averagevioletred: "#c45a7a",
  black: "black",
  blue: "blue",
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
  "#0020ff": "#0020ff",
  "#00cd20": "#00cd20",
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

  // TEC normally sends a CSS color value (often a hex code). Accept any
  // browser-valid color so new game colors work without a client update.
  if (CSS.supports("color", color)) return color;

  // Keep aliases for TEC color names that are not standard CSS names.
  return gameColors[color] ?? inheritedColor;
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
  const document = new DOMParser().parseFromString(normalizedText, "text/html");
  return Array.from(document.body.childNodes).map((node, index) => (
    <span key={index}>{renderTextNode(node)}</span>
  ));
}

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

function MiniMap({ rooms, exits }: { rooms: MapRoom[]; exits: MapExit[] }) {
  return <section className="module minimap-module" aria-label="Mini map">
    <div className="module-header"><span>Mini map</span></div>
    <svg className="minimap-svg" viewBox="0 0 240 240" aria-label="Nearby rooms and exits">
      <rect width="240" height="240" className="minimap-background" />
      {rooms.map((room, index) => {
        const current = room.color.toLowerCase() === "#ff0000";
        const roomX = room.x + 122;
        const roomY = room.y + 122;
        const roomSize = Math.max(2, room.size - 4);
        return <g key={index}>
          <rect x={roomX} y={roomY} width={roomSize} height={roomSize} className="minimap-room" />
          {current && <g className="minimap-helmet" transform={`translate(${roomX + roomSize / 2}, ${roomY + roomSize / 2}) scale(${Math.max(.5, Math.min(.8, roomSize / 12))})`}>
            <circle cx="0" cy="-3" r="2" />
            <path d="M-4 5C-4 1-3-1 0-1C3-1 4 1 4 5L2 4L0 5L-2 4Z" />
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
          <line x1={cx - dx} y1={cy - dy} x2={cx + dx} y2={cy + dy} className="minimap-exit-line" />
          {!exit.open && <g className="minimap-lock" transform={`translate(${cx - 2}, ${cy - 3})`}><rect x="0" y="2" width="4" height="4" rx=".5" /><path d="M1 2V1a1 1 0 0 1 2 0v1" /></g>}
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

function AutomationPreview({ character, onEdit }: { character?: CharacterState; onEdit: (section: "scripts" | "triggers") => void }) {
  const fatigue = character?.fatigue_percent;

  return (
    <section className="automation-preview" aria-label="Automation design preview">
      <div className="automation-preview-banner">DISPLAY-ONLY MOCKUP</div>
      <div className="automation-preview-character">
        <span>{character?.name ?? "Character state unavailable"}</span>
        <strong>{fatigue === null || fatigue === undefined ? "Fatigue —" : `Fatigue ${fatigue}%`}</strong>
      </div>

      <section className="automation-group" aria-labelledby="automation-scripts-heading">
        <div className="automation-section-heading">
          <h3 id="automation-scripts-heading">Scripts</h3>
          <button type="button" className="automation-edit-button" onClick={() => onEdit("scripts")}>Edit</button>
        </div>
        <article className="automation-card">
          <div className="automation-card-heading">
            <strong>Dual Axe Training</strong>
            <span className="automation-badge automation-badge-running">RUNNING</span>
          </div>
          <button type="button" className="automation-state-button automation-state-running" disabled>Pause</button>
        </article>
        <article className="automation-card automation-card-secondary">
          <div className="automation-card-heading">
            <strong>Rest and Recover</strong>
            <span className="automation-badge automation-badge-stopped">STOPPED</span>
          </div>
          <button type="button" className="automation-state-button automation-state-start" disabled>Start</button>
        </article>
      </section>

      <section className="automation-group" aria-labelledby="automation-triggers-heading">
        <div className="automation-section-heading">
          <h3 id="automation-triggers-heading">Triggers</h3>
          <button type="button" className="automation-edit-button" onClick={() => onEdit("triggers")}>Edit</button>
        </div>
        <article className="automation-card automation-trigger">
          <div className="automation-card-heading">
            <strong>Recover when fatigued</strong>
            <span className="automation-badge automation-badge-trigger">ENABLED</span>
          </div>
          <div className="automation-condition">
            <span>WHEN</span>
            <strong>Fatigue ≤ 15%</strong>
            <small>{fatigue === null || fatigue === undefined
              ? "Current fatigue is unavailable"
              : `Current fatigue: ${fatigue}%${fatigue <= 15 ? " · condition met" : ""}`}</small>
          </div>
          <div className="automation-trigger-action">
            <span>THEN</span>
            <p>Pause currently running script</p>
            <span className="automation-flow-arrow">↓</span>
            <p>Run <strong>Rest and Recover</strong> script once</p>
          </div>
        </article>
      </section>
    </section>
  );
}

function Sidebar({ side, exits, onMove, rooms, mapExits, lines, rawStream, onCollapse, character }: { side: "left" | "right"; exits: CompassExits; onMove: (direction: CompassDirection) => void; rooms: MapRoom[]; mapExits: MapExit[]; lines: OutputLine[]; rawStream: RawStreamEvent[]; onCollapse?: () => void; character?: CharacterState }) {
  const [rightTab, setRightTab] = useState<"assistant" | "automation">("assistant");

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
          <MiniMap rooms={rooms} exits={mapExits} />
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
              : <AutomationPreview character={character} onEdit={openAutomationSettingsWindow} />}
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

function StatusStrip({ character }: { character?: CharacterState }) {
  const hpRatio = character?.health_current !== null && character?.health_current !== undefined
    && character.health_max !== null && character.health_max !== undefined && character.health_max > 0
    ? Math.round((character.health_current / character.health_max) * 100)
    : null;
  const health = character?.health_percent ?? hpRatio;
  const statuses = [
    { id: "health", label: "Health", value: health, max: 100, icon: "♥" },
    { id: "fatigue", label: "Fatigue", value: character?.fatigue_percent ?? null, max: 100, icon: "ϟ" },
    { id: "satiation", label: "Satiation", value: parseStatusValue(character?.satiation_status), max: 100, icon: "●" },
    { id: "encumbrance", label: "Encumbrance", value: parseStatusValue(character?.encumbrance_status), max: 100, icon: "◆" },
    { id: "lighting", label: "Lighting", value: parseStatusValue(character?.lighting), max: 150, icon: "☼" },
  ] as const;

  return (
    <section className="character-status-strip" aria-label={`${character?.name ?? "Character"} status`}>
      {statuses.map(({ id, label, value, max, icon }) => {
        const displayValue = value === null ? "—" : `${value}${id === "lighting" ? `/${max}` : "%"}`;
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

function ClientApp() {
  const defaultRawFolder = "C:\\Users\\David\\Documents\\Iridine Client\\Logs\\Raw";
  const defaultScreenFolder = "C:\\Users\\David\\Documents\\Iridine Client\\Logs\\Screen";
  const [lines, setLines] = useState<OutputLine[]>([
    { kind: "system", text: "Iridine client started." },
    { kind: "system", text: "Auto-connecting..." },
  ]);

  const [command, setCommand] = useState("");
  const [history, setHistory] = useState<string[]>([]);
  const [historyIndex, setHistoryIndex] = useState<number | null>(null);
  const [connectionStatus, setConnectionStatus] =
    useState<ConnectionStatus | null>(null);
  const [parserSnapshot, setParserSnapshot] = useState<ParserSnapshot | null>(null);
  const [openMenu, setOpenMenu] = useState<string | null>(null);
  const [rawStream, setRawStream] = useState<RawStreamEvent[]>([]);
  const [showRawStream, setShowRawStream] = useState(false);
  const [showErrorHistory, setShowErrorHistory] = useState(false);
  const [auditEvents, setAuditEvents] = useState<AuditEvent[]>([]);
  const [auditError, setAuditError] = useState<string | null>(null);
  const [logSettings, setLogSettings] = useState<"screen" | "raw" | null>(null);
  const [rawTimestamps, setRawTimestamps] = useState(() => localStorage.getItem("iridine.rawTimestamps") === "true");
  const [displayTimestamps, setDisplayTimestamps] = useState(() => localStorage.getItem("iridine.displayTimestamps") === "true");
  const [screenLogTimestamps, setScreenLogTimestamps] = useState(() => localStorage.getItem("iridine.screenLogTimestamps") === "true");
  const [rawFolder] = useState(() => localStorage.getItem("iridine.rawFolder") || defaultRawFolder);
  const [screenFolder] = useState(() => localStorage.getItem("iridine.screenFolder") || defaultScreenFolder);
  const [screenLoggingEnabled, setScreenLoggingEnabled] = useState(() => localStorage.getItem("iridine.screenEnabled") === "true");
  const [rawLoggingEnabled, setRawLoggingEnabled] = useState(() => localStorage.getItem("iridine.rawEnabled") === "true");
  const [inputMode, setInputMode] = useState<InputMode>("command");
  const [listenerReady, setListenerReady] = useState(false);
  const [compassExits, setCompassExits] = useState<CompassExits>(() => emptyCompassExits());
  const [mapRooms, setMapRooms] = useState<MapRoom[]>([]);
  const [mapExits, setMapExits] = useState<MapExit[]>([]);
  const [rightSidebarWidth, setRightSidebarWidth] = useState(260);
  const [leftSidebarWidth, setLeftSidebarWidth] = useState(260);
  const [rightSidebarCollapsed, setRightSidebarCollapsed] = useState(false);
  const [leftSidebarCollapsed, setLeftSidebarCollapsed] = useState(false);
  const resizingRightSidebar = useRef(false);
  const resizingLeftSidebar = useRef(false);

  const bottomRef = useRef<HTMLDivElement | null>(null);
  const autoConnectStartedRef = useRef(false);
  const loggedLineCountRef = useRef(0);
  const lineTimestampsRef = useRef<Record<number, number>>({});
  const errorHistoryRefreshRef = useRef(0);

  const activeCharacter = parserSnapshot?.characters.find(
    (character) => character.name === parserSnapshot.active_character,
  ) ?? parserSnapshot?.characters[0];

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

  useEffect(() => {
    bottomRef.current?.scrollIntoView({ behavior: "smooth" });
  }, [lines]);

  useEffect(() => {
    let unlisten: (() => void) | null = null;
    let active = true;

    listen<ServerOutput>("game-output", (event) => {
      const payload = event.payload;
      const filtered = filterServerText(payload.text);

      if (filtered.compassExits) {
        setCompassExits(filtered.compassExits);
      }
      if (filtered.rooms.length) { setMapRooms(filtered.rooms); setMapExits([]); }
      if (filtered.exits.length) setMapExits(filtered.exits);

      if (filtered.visibleText) {
        setLines((currentLines) => [
          ...currentLines,
          { kind: "game", text: filtered.visibleText },
        ]);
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
      setListenerReady(true);
    });

    const unlistenRaw = listen<RawStreamEvent>("raw-stream", (event) => {
      setRawStream((current) => [...current, event.payload]);
    });
    const unlistenAudit = listen<AuditEvent>("audit-event", (event) => {
      setAuditEvents((current) => {
        if (current.some((entry) => entry.id === event.payload.id)) return current;
        return [...current, event.payload].slice(-2000);
      });
    });
    const unlistenActionError = listen<string>("action-history-error", (event) => {
      setLines((currentLines) => [...currentLines, { kind: "error", text: `Action history error: ${event.payload}` }]);
    });
    const unlistenAuditError = listen<string>("audit-error", (event) => {
      setAuditError(event.payload);
      setLines((currentLines) => [
        ...currentLines,
        { kind: "error", text: `Audit history error: ${event.payload}` },
      ]);
    });

    return () => {
      active = false;
      unlisten?.();
      unlistenRaw.then((cleanup) => cleanup());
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
    const refreshSnapshot = async () => {
      try {
        const snapshot = await invoke<ParserSnapshot>("get_parser_snapshot");
        if (active) {
          setParserSnapshot(snapshot);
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
      setParserSnapshot(event.payload);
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
    if (lines.length < loggedLineCountRef.current) {
      loggedLineCountRef.current = 0;
    }
    const newLines = lines.slice(loggedLineCountRef.current);
    newLines.forEach((line) => {
      void invoke("append_screen_log", { text: screenLogText(line) });
    });
    loggedLineCountRef.current = lines.length;
  }, [lines]);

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

      setLines((currentLines) => [
        ...currentLines,
        {
          kind: status.connected ? "system" : "error",
          text: status.message,
        },
      ]);
    } catch (error) {
      setLines((currentLines) => [
        ...currentLines,
        { kind: "error", text: `Connection error: ${String(error)}` },
      ]);
    }
  }

  async function refreshConnectionStatus() {
    try {
      const status = await invoke<ConnectionStatus>("get_connection_status");
      setConnectionStatus(status);
      setInputMode(status.input_mode);
    } catch (error) {
      setLines((currentLines) => [
        ...currentLines,
        { kind: "error", text: `Status error: ${String(error)}` },
      ]);
    }
  }

  async function reconnectToGame() {
    try {
      const status = await invoke<ConnectionStatus>("reconnect_to_game");
      setConnectionStatus(status);
      setInputMode(status.input_mode);
      setLines((currentLines) => [
        ...currentLines,
        {
          kind: status.connected ? "system" : "error",
          text: status.message,
        },
      ]);
    } catch (error) {
      setLines((currentLines) => [
        ...currentLines,
        { kind: "error", text: `Reconnect error: ${String(error)}` },
      ]);
    }
  }

  async function sendCommand() {
    const trimmed = command.trim();

    if (!trimmed) return;

    if (inputMode === "command" && trimmed.toLowerCase() === "clear") {
      setLines([]);
      setHistory((currentHistory) => [...currentHistory, trimmed]);
      setHistoryIndex(null);
      setCommand("");
      return;
    }

    if (inputMode !== "password") {
      setLines((currentLines) => [
        ...currentLines,
        { kind: "command", text: `> ${trimmed}` },
      ]);
    } else {
      setLines((currentLines) => [
        ...currentLines,
        { kind: "command", text: "> ********" },
      ]);
    }

    if (inputMode === "command") {
      setHistory((currentHistory) => [...currentHistory, trimmed]);
    }

    setHistoryIndex(null);
    setCommand("");

    try {
      const result = await invoke<CommandResult>("send_command", {
        command: trimmed,
        source: "user",
        reason: "Command bar submission",
      });

      setInputMode(result.input_mode);

      if (result.text) {
        const filtered = filterServerText(result.text);
        if (filtered.compassExits) setCompassExits(filtered.compassExits);
        if (filtered.rooms.length) { setMapRooms(filtered.rooms); setMapExits([]); }
        if (filtered.exits.length) setMapExits(filtered.exits);
        if (filtered.visibleText) {
          setLines((currentLines) => [...currentLines, { kind: "game", text: filtered.visibleText }]);
        }
      }

      refreshConnectionStatus();
    } catch (error) {
      setInputMode("username");

      setLines((currentLines) => [
        ...currentLines,
        { kind: "error", text: `Command error: ${String(error)}` },
      ]);

      refreshConnectionStatus();
    }
  }

  async function sendMovement(direction: CompassDirection) {
    const commandByDirection: Record<CompassDirection, string> = {
      north: "n", northeast: "ne", east: "e", southeast: "se", south: "s",
      southwest: "sw", west: "w", northwest: "nw", up: "u", down: "d",
    };
    const command = commandByDirection[direction];
    try {
      const result = await invoke<CommandResult>("send_command", {
        command,
        source: "app",
        reason: `Compass movement: ${direction}`,
      });
      setInputMode(result.input_mode);
      if (result.text) {
        const filtered = filterServerText(result.text);
        if (filtered.compassExits) setCompassExits(filtered.compassExits);
        if (filtered.rooms.length) { setMapRooms(filtered.rooms); setMapExits([]); }
        if (filtered.exits.length) setMapExits(filtered.exits);
        if (filtered.visibleText) {
          setLines((currentLines) => [...currentLines, { kind: "game", text: filtered.visibleText }]);
        }
      }
      refreshConnectionStatus();
    } catch (error) {
      setLines((currentLines) => [...currentLines, { kind: "error", text: `Movement error: ${String(error)}` }]);
      refreshConnectionStatus();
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

  function saveScreenLogTimestamps(enabled: boolean) {
    setScreenLogTimestamps(enabled);
    localStorage.setItem("iridine.screenLogTimestamps", String(enabled));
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

  function formatTimestamp(timestamp: number) {
    const date = new Date(timestamp);
    const base = date.toISOString().replace("T", " ").replace("Z", "");
    return base;
  }

  return (
    <main className="client">
      <header className="top-bar">
        <div className="menu-bar">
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
                </div>
              )}

              {openMenu === menu.key && menu.key === "view" && (
                <div className="dropdown-menu">
                  <button type="button" className="dropdown-action" onClick={() => { setLines([]); setOpenMenu(null); }}>
                    Clear output
                  </button>
                  <label className="dropdown-check"><input type="checkbox" checked={displayTimestamps} onChange={(event) => saveDisplayTimestamps(event.target.checked)} /> Display timestamps</label>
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
                  <button type="button" className="dropdown-action" onClick={() => { void openErrorHistory(); setOpenMenu(null); }}>
                    Errors
                  </button>
                  <button type="button" className="dropdown-action" onClick={() => { setLogSettings("screen"); setOpenMenu(null); }}>
                    Play Text Logging
                  </button>
                  <button type="button" className="dropdown-action" onClick={() => { setLogSettings("raw"); setOpenMenu(null); }}>
                    Raw Text Logging
                  </button>
                </div>
              )}
            </div>
          ))}
        </div>

      </header>

      <StatusStrip character={activeCharacter} />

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
              <Sidebar side="left" exits={compassExits} onMove={sendMovement} rooms={mapRooms} mapExits={mapExits} lines={lines} rawStream={rawStream} onCollapse={() => setLeftSidebarCollapsed(true)} />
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
        <section className="text-window">
          {lines.map((line, index) => (
            <div key={index} className={`line line-${line.kind}`}>
              {displayTimestamps && <span className="line-timestamp">[{formatTimestamp(lineTimestampsRef.current[index] ?? (lineTimestampsRef.current[index] = Date.now()))}] </span>}
              {line.kind === "game" ? renderGameText(line.text) : line.text}
            </div>
          ))}
          <div ref={bottomRef} />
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
              <Sidebar side="right" exits={compassExits} onMove={sendMovement} rooms={mapRooms} mapExits={mapExits} lines={lines} rawStream={rawStream} onCollapse={() => setRightSidebarCollapsed(true)} character={activeCharacter} />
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
              <button type="button" onClick={() => navigator.clipboard.writeText(rawStream.map((entry) => `${entry.direction}: ${entry.text}`).join(""))}>Copy all</button>
              <button type="button" onClick={() => setRawStream([])}>Clear</button>
              <button type="button" onClick={() => setShowRawStream(false)}>Close</button>
            </div>
          </div>
          <pre className="raw-content">{rawStream.map((entry, index) => (
            <span key={index} className={entry.direction === "Receive" ? "raw-receive" : "raw-send"}>
              {rawTimestamps ? `[${formatTimestamp(entry.timestamp_ms)}] ` : ""}{entry.direction}: {entry.text}
            </span>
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

  useEffect(() => {
    let cleanup: (() => void) | undefined;
    invoke<RawStreamEvent[]>("get_raw_history").then((history) => setEntries(history)).catch(() => undefined);
    listen<RawStreamEvent>("raw-stream", (event) => {
      setEntries((current) => [...current, event.payload]);
    }).then((unlisten) => { cleanup = unlisten; });
    return () => cleanup?.();
  }, []);

  useEffect(() => {
    if (autoScroll) {
      rawContentRef.current?.scrollTo({ top: rawContentRef.current.scrollHeight });
    }
  }, [entries, autoScroll]);

  return (
    <main className="raw-window-page">
      <header className="raw-window-header">
        <span>Raw Stream</span>
        <div className="raw-window-actions">
          <label className="raw-window-toggle"><input type="checkbox" checked={timestamps} onChange={(event) => setTimestamps(event.target.checked)} /> Timestamps</label>
          <label className="raw-window-toggle"><input type="checkbox" checked={autoScroll} onChange={(event) => setAutoScroll(event.target.checked)} /> Autoscrolling</label>
          <button type="button" onClick={() => navigator.clipboard.writeText(entries.map((entry) => `${entry.direction}: ${entry.text}`).join(""))}>Copy all</button>
          <button type="button" onClick={() => setEntries([])}>Clear</button>
        </div>
      </header>
      <pre ref={rawContentRef} className="raw-content">{entries.map((entry, index) => (
        <span key={index} className={entry.direction === "Receive" ? "raw-receive" : "raw-send"}>
          {timestamps ? `[${formatRawTimestamp(entry.timestamp_ms)}] ` : ""}{entry.direction}: {entry.text}
        </span>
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

function mergeActionRecords(existing: ActionRecord[], incoming: ActionRecord[]) {
  const records = new Map(existing.map((record) => [record.id, record]));
  for (const record of incoming) records.set(record.id, record);
  return [...records.values()].sort((a, b) => a.sentAtMs - b.sentAtMs).slice(-2000);
}

function ActionHistoryWindow() {
  const [records, setRecords] = useState<ActionRecord[]>([]);
  const [error, setError] = useState<string | null>(null);

  async function refreshHistory() {
    try {
      const history = await invoke<ActionRecord[]>("get_action_history");
      setRecords((current) => mergeActionRecords(history, current));
      setError(null);
    } catch (reason) {
      setError(`Could not refresh action history: ${String(reason)}`);
    }
  }

  useEffect(() => {
    let active = true;
    let unlistenRecord: (() => void) | undefined;
    let unlistenError: (() => void) | undefined;
    void listen<ActionRecord>("action-record", (event) => {
      setRecords((current) => mergeActionRecords(current, [event.payload]));
    }).then((cleanup) => {
      if (active) unlistenRecord = cleanup;
      else cleanup();
    }).catch((reason) => {
      if (active) setError(`Could not subscribe to action history updates: ${String(reason)}`);
    });
    void listen<string>("action-history-error", (event) => {
      setError(`Action history error: ${event.payload}`);
    }).then((cleanup) => {
      if (active) unlistenError = cleanup;
      else cleanup();
    }).catch((reason) => {
      if (active) setError(`Could not subscribe to action history errors: ${String(reason)}`);
    });
    void refreshHistory();
    return () => {
      active = false;
      unlistenRecord?.();
      unlistenError?.();
    };
  }, []);

  return (
    <main className="raw-window-page">
      <header className="raw-window-header">
        <span>Action History ({records.length})</span>
        <div className="raw-window-actions">
          <button type="button" onClick={() => void refreshHistory()}>Refresh</button>
        </div>
      </header>
      {error && <div className="audit-error">{error}</div>}
      <div className="audit-content">
        {records.length === 0 && <div className="audit-empty">No action records yet. Matching combat and non-combat skill results are tracked.</div>}
        {[...records].reverse().map((record) => (
          <article className="audit-event action-record" key={record.id}>
            <div className="audit-event-heading">
              <span className="audit-event-type">{record.actionName}</span>
              <span>{formatRawTimestamp(record.sentAtMs)}</span>
            </div>
            <div className="audit-event-meta">
              {record.character && <>{record.character} · </>}{record.actionType} · {record.command}
              {record.target && <> · Target: {record.target}</>}
              {" · "}{record.status}
              {record.busyDurationMs !== null && <> · Busy {record.busyDurationMs} ms</>}
            </div>
            <div className="action-outcome">
              <span>{record.outcome.hit === null ? "Outcome pending" : record.outcome.hit ? "Hit" : "Miss"}</span>
              {record.outcome.success !== null && <span>Success {record.outcome.success}</span>}
              {record.outcome.roll !== null && <span>Roll {record.outcome.roll}</span>}
              {record.outcome.crit && <span>Critical</span>}
              {record.outcome.causedBleeding && <span>Bleeding</span>}
              {record.outcome.causedStun && <span>Stun</span>}
              {record.outcome.causedKnockdown && <span>Knockdown</span>}
              {record.outcome.triggeredCo && <span>Cunning Opportunist</span>}
              {record.outcome.brokeBone && <span>Bone break</span>}
            </div>
            {record.outcome.attack && <p className="action-attack">{record.outcome.attack}</p>}
            {record.outcome.damage.map((damage, index) => (
              <div className="action-damage" key={`${record.id}-damage-${index}`}>
                {damage.damage}{damage.location && <> · {damage.location}</>}
              </div>
            ))}
            <details>
              <summary>Action details</summary>
              <pre>{JSON.stringify({ outcome: record.outcome, stateBefore: record.stateBefore, stateAfter: record.stateAfter, events: record.events, commandId: record.commandId, busyStartedAtMs: record.busyStartedAtMs, busyEndedAtMs: record.busyEndedAtMs }, null, 2)}</pre>
            </details>
          </article>
        ))}
      </div>
    </main>
  );
}

function formatRawTimestamp(timestamp: number) {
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

function AutomationSettingsWindow() {
  const section = new URLSearchParams(window.location.search).get("section") === "triggers" ? "triggers" : "scripts";
  const [tab, setTab] = useState<"scripts" | "triggers">(section);

  return (
    <main className="raw-window-page automation-settings-window">
      <header className="raw-window-header">
        <div>
          <div>Scripts and Triggers</div>
          <small className="automation-settings-subtitle">Display-only design preview · Settings are not saved</small>
        </div>
      </header>
      <nav className="parser-tabs">
        <button type="button" className={tab === "scripts" ? "parser-tab-active" : ""} onClick={() => setTab("scripts")}>Scripts</button>
        <button type="button" className={tab === "triggers" ? "parser-tab-active" : ""} onClick={() => setTab("triggers")}>Triggers</button>
      </nav>
      <div className="automation-settings-content">
        {tab === "scripts" ? (
          <>
            <h2>Script settings</h2>
            <label className="automation-settings-field">
              Script
              <select value="dual-axe-training" disabled>
                <option value="dual-axe-training">Dual Axe Training</option>
                <option value="rest-and-recover">Rest and Recover</option>
              </select>
            </label>
            <label className="automation-settings-field">
              Name
              <input value="Dual Axe Training" readOnly />
            </label>
            <h3>Script steps</h3>
            <div className="automation-settings-step"><span>1</span><code>lb</code><span>Wait until no longer busy</span></div>
            <div className="automation-settings-step"><span>2</span><code>st</code><span>Wait until no longer busy</span></div>
            <button type="button" className="automation-add-button" disabled>+ Add step</button>
            <h3>Triggers controlled by this script</h3>
            <p className="automation-settings-help">When this script starts, its selected triggers are enabled. When it stops, the triggers it enabled are disabled.</p>
            <label className="automation-settings-check"><input type="checkbox" checked readOnly /> Recover when fatigued</label>
            <label className="automation-settings-check"><input type="checkbox" disabled /> Stop on health threshold</label>
          </>
        ) : (
          <>
            <h2>Trigger settings</h2>
            <label className="automation-settings-field">
              Trigger
              <select value="recover-when-fatigued" disabled>
                <option value="recover-when-fatigued">Recover when fatigued</option>
              </select>
            </label>
            <label className="automation-settings-field">
              Name
              <input value="Recover when fatigued" readOnly />
            </label>
            <h3>Condition</h3>
            <div className="automation-settings-condition">
              <span>Character state</span>
              <select value="fatigue" disabled><option value="fatigue">Fatigue</option></select>
              <select value="at-or-below" disabled><option value="at-or-below">is at or below</option></select>
              <input value="15" readOnly aria-label="Fatigue threshold" />
              <span>%</span>
            </div>
            <h3>When condition is met</h3>
            <ol className="automation-settings-actions">
              <li>Pause the currently running script</li>
              <li>Run <strong>Rest and Recover</strong> script once</li>
            </ol>
            <h3>After the triggered script finishes</h3>
            <label className="automation-settings-radio"><input type="radio" name="after-trigger" checked readOnly /> Resume the previously running script</label>
            <label className="automation-settings-radio"><input type="radio" name="after-trigger" disabled /> Leave it paused</label>
            <label className="automation-settings-radio"><input type="radio" name="after-trigger" disabled /> Switch to another script</label>
            <label className="automation-settings-radio"><input type="radio" name="after-trigger" disabled /> Stop automation</label>
            <p className="automation-settings-help">Triggers can be enabled by a script when it starts and automatically disabled when that script stops.</p>
          </>
        )}
        <div className="automation-settings-footer">
          <span>Controls are illustrative only.</span>
          <button type="button" disabled>Save</button>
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
  if (windowType === "automation-settings") {
    return <AutomationSettingsWindow />;
  }
  return <ClientApp />;
}

export default App;

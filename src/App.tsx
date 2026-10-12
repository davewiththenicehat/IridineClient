import { useEffect, useRef, useState, type ReactNode } from "react";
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
};

type ServerOutput = {
  text: string;
  input_mode: InputMode | null;
};

type RawStreamEvent = {
  direction: "Receive" | "Send";
  text: string;
  timestamp_ms: number;
};

type LoggingSettings = {
  raw_enabled: boolean;
  screen_enabled: boolean;
  raw_timestamps: boolean;
  screen_timestamps: boolean;
  raw_folder: string;
  screen_folder: string;
};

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

function screenLogText(line: OutputLine): string {
  if (line.kind !== "game") return line.text;
  const normalized = line.text.replace(/<\/font>(\s*)<\/font>/gi, "</font>$1");
  const document = new DOMParser().parseFromString(normalized, "text/html");
  return document.body.textContent ?? line.text;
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
  const [openMenu, setOpenMenu] = useState<string | null>(null);
  const [rawStream, setRawStream] = useState<RawStreamEvent[]>([]);
  const [showRawStream, setShowRawStream] = useState(false);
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

  const bottomRef = useRef<HTMLDivElement | null>(null);
  const autoConnectStartedRef = useRef(false);
  const loggedLineCountRef = useRef(0);
  const lineTimestampsRef = useRef<Record<number, number>>({});

  useEffect(() => {
    bottomRef.current?.scrollIntoView({ behavior: "smooth" });
  }, [lines]);

  useEffect(() => {
    let unlisten: (() => void) | null = null;
    let active = true;

    listen<ServerOutput>("game-output", (event) => {
      const payload = event.payload;

      if (payload.text) {
        setLines((currentLines) => [
          ...currentLines,
          { kind: "game", text: payload.text },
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

    return () => {
      active = false;
      unlisten?.();
      unlistenRaw.then((cleanup) => cleanup());
      setListenerReady(false);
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
      });

      setInputMode(result.input_mode);

      if (result.text) {
        setLines((currentLines) => [
          ...currentLines,
          { kind: "game", text: result.text },
        ]);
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
                  <button type="button" className="dropdown-action" onClick={() => { refreshConnectionStatus(); setOpenMenu(null); }}>
                    Refresh status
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
                  <button type="button" className="dropdown-action" onClick={() => { setLogSettings("screen"); setOpenMenu(null); }}>
                    Screen Log
                  </button>
                  <button type="button" className="dropdown-action" onClick={() => { setLogSettings("raw"); setOpenMenu(null); }}>
                    Raw Log
                  </button>
                </div>
              )}
            </div>
          ))}
        </div>

      </header>

      <section className="text-window">
        {lines.map((line, index) => (
          <div key={index} className={`line line-${line.kind}`}>
            {displayTimestamps && <span className="line-timestamp">[{formatTimestamp(lineTimestampsRef.current[index] ?? (lineTimestampsRef.current[index] = Date.now()))}] </span>}
            {line.kind === "game" ? renderGameText(line.text) : line.text}
          </div>
        ))}

        <div ref={bottomRef} />
      </section>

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

      {logSettings && (
        <section className="raw-window log-settings-window" aria-label={`${logSettings} log settings`}>
          <div className="raw-window-header">
            <span>{logSettings === "raw" ? "Raw Log" : "Screen Log"}</span>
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
            <p>{logSettings === "raw" ? "Raw Send and Receive data is written to one file for the session." : "This log mirrors the processed text shown on screen."}</p>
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

function formatRawTimestamp(timestamp: number) {
  return new Date(timestamp).toISOString().replace("T", " ").replace("Z", "");
}

function App() {
  if (new URLSearchParams(window.location.search).get("window") === "raw-stream") {
    return <RawStreamWindow />;
  }
  return <ClientApp />;
}

export default App;

import { useEffect, useRef, useState, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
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

function App() {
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
  const [loggingEnabled, setLoggingEnabled] = useState(false);
  const [inputMode, setInputMode] = useState<InputMode>("command");
  const [listenerReady, setListenerReady] = useState(false);

  const bottomRef = useRef<HTMLDivElement | null>(null);
  const autoConnectStartedRef = useRef(false);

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

    return () => {
      active = false;
      unlisten?.();
      setListenerReady(false);
    };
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

  function toggleLogging() {
    setLoggingEnabled((enabled) => {
      const nextEnabled = !enabled;
      setLines((currentLines) => [
        ...currentLines,
        {
          kind: "system",
          text: `Logging ${nextEnabled ? "enabled" : "disabled"}.`,
        },
      ]);
      return nextEnabled;
    });
    setOpenMenu(null);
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
                </div>
              )}

              {openMenu === menu.key && menu.key === "tools" && (
                <div className="dropdown-menu">
                  <button type="button" className="dropdown-action" onClick={toggleLogging}>
                    <span>{loggingEnabled ? "✓" : ""}</span> Logging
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
    </main>
  );
}

export default App;

import { useEffect, useRef, useState } from "react";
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
  const [showConnectionMenu, setShowConnectionMenu] = useState(false);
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

  return (
    <main className="client">
      <header className="top-bar">
        <div className="status">
          <span
            className={
              connectionStatus?.connected
                ? "status-dot status-connected"
                : "status-dot status-disconnected"
            }
          />

          <span>
            {connectionStatus?.connected ? "Connected" : "Disconnected"}
          </span>

          <span className="input-mode-label">{inputMode}</span>
        </div>

        <button
          type="button"
          className="menu-button"
          onClick={() => setShowConnectionMenu((current) => !current)}
        >
          Connection
        </button>

        {showConnectionMenu && (
          <div className="connection-menu">
            <div>Host: {connectionStatus?.host ?? "Unknown"}</div>
            <div>Port: {connectionStatus?.port ?? "Unknown"}</div>
            <div>Status: {connectionStatus?.message ?? "Unknown"}</div>
            <div>Input: {inputMode}</div>
          </div>
        )}
      </header>

      <section className="text-window">
        {lines.map((line, index) => (
          <div key={index} className={`line line-${line.kind}`}>
            {line.text}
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
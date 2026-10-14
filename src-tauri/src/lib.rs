use reqwest::cookie::{CookieStore, Jar};
use chrono::Local;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, VecDeque},
    fs::{self, OpenOptions},
    io::{BufRead, BufReader, ErrorKind, Read, Write},
    net::TcpStream,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    sync::OnceLock,
    thread,
    time::Duration,
    process::{Child, Command},
};
use tauri::{AppHandle, Emitter, Manager};

const GAME_HOST: &str = "game.eternalcitygame.com";
const GAME_PORT: u16 = 6730;
const SKOTOS_HANDSHAKE: &str = "SKOTOS Zealous 0.7.12.2";
const CHATGPT_BRIDGE_PORT: u16 = 34685;

struct ClientState {
    stream: Arc<Mutex<Option<TcpStream>>>,
    login_phase: Arc<Mutex<LoginPhase>>,
    username: Arc<Mutex<Option<String>>>,
    parser: Arc<Mutex<ParserState>>,
}

#[derive(Clone, Copy, PartialEq)]
enum LoginPhase {
    Disconnected,
    WaitingForSecret,
    WaitingForUsername,
    WaitingForPassword,
    Authenticated,
}

#[derive(Serialize, Clone)]
struct ServerOutput {
    text: String,
    input_mode: Option<String>,
}

#[derive(Serialize)]
struct ConnectionStatus {
    connected: bool,
    host: String,
    port: u16,
    message: String,
    input_mode: String,
}

#[derive(Serialize)]
struct CommandResult {
    text: String,
    input_mode: String,
    echo_command: bool,
    command_id: Option<String>,
}

#[derive(Clone, Serialize)]
struct ParserEvent {
    id: String,
    timestamp_ms: i64,
    event_type: String,
    character: Option<String>,
    confidence: String,
    correction: bool,
    message: String,
    data: serde_json::Value,
}

#[derive(Clone, Serialize, Default)]
struct CharacterState {
    name: String,
    health_current: Option<u32>,
    health_max: Option<u32>,
    health_percent: Option<u8>,
    fatigue_percent: Option<u8>,
    satiation_status: Option<String>,
    encumbrance_status: Option<String>,
    lighting: Option<String>,
    load_lbs: Option<u32>,
    held_items: BTreeMap<String, String>,
    wielded_items: BTreeMap<String, String>,
    attributes: BTreeMap<String, String>,
    fatigue_condition: Option<String>,
    satiation_condition: Option<String>,
    hydration_condition: Option<String>,
    encumbrance_condition: Option<String>,
    wound_condition: Option<String>,
    combat_condition: Option<String>,
    stance: Option<String>,
    busy: Option<bool>,
    position: Option<String>,
    stunned: Option<bool>,
    combat: Option<bool>,
    target: Option<String>,
    room: Option<String>,
    skills: BTreeMap<String, String>,
    skills_response: Vec<String>,
    stats_response: Vec<String>,
    condition_response: Vec<String>,
    inhand_response: Vec<String>,
    weight_response: Vec<String>,
    state_confidence: BTreeMap<String, String>,
    last_updated_ms: Option<i64>,
}

#[derive(Clone, Serialize)]
struct ParserSnapshot {
    active_character: Option<String>,
    characters: Vec<CharacterState>,
    events: Vec<ParserEvent>,
    pending_capture: Option<String>,
}

#[derive(Default)]
struct ParserState {
    active_character: Option<String>,
    characters: BTreeMap<String, CharacterState>,
    events: VecDeque<ParserEvent>,
    unemitted_events: Vec<ParserEvent>,
    line_buffer: String,
    pending_capture: Option<String>,
    captured_response_lines: Vec<String>,
}

#[derive(Deserialize)]
struct AiRequest {
    prompt: String,
    context: String,
}

#[derive(Deserialize)]
struct OllamaMessage {
    content: String,
}

#[derive(Deserialize)]
struct OllamaResponse {
    message: OllamaMessage,
}

fn ollama_is_running() -> bool {
    reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(Duration::from_millis(800))
        .build()
        .ok()
        .and_then(|client| client
        .get("http://127.0.0.1:11434/api/tags")
        .send()
        .ok())
        .map(|response| response.status().is_success())
        .unwrap_or(false)
}

#[tauri::command]
fn ensure_local_ai() -> Result<(), String> {
    if ollama_is_running() { return Ok(()); }

    let local_path = std::env::var_os("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .map(|path| path.join("Programs").join("Ollama").join("ollama.exe"));
    let executable = local_path
        .filter(|path| path.exists())
        .unwrap_or_else(|| std::path::PathBuf::from("ollama"));
    let mut command = Command::new(executable);
    command.arg("serve");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    command.spawn().map_err(|error| format!("Ollama is not installed or could not be started: {}", error))?;

    for _ in 0..80 {
        thread::sleep(Duration::from_millis(250));
        if ollama_is_running() { return Ok(()); }
    }

    Err("Ollama was started but did not become available yet.".to_string())
}

#[tauri::command]
fn ask_local_ai_blocking(request: AiRequest) -> Result<String, String> {
    ensure_local_ai()?;
    let system = "You are the read-only Iridine Client Assistant. Analyze the supplied game screen, server traffic, and logs. Be concise and practical. You may explain events, summarize rooms, identify patterns, and calculate statistics from supplied data. You must not control the character, send game commands, execute scripts, or invent data that is not present in the supplied context.";
    let prompt = format!("{}\n\nUSER QUESTION:\n{}\n\nCLIENT CONTEXT:\n{}", system, request.prompt, request.context);
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(180))
        .build()
        .map_err(|error| format!("Could not create local AI client: {}", error))?;
    let request_body = serde_json::json!({ "model": "qwen2.5:3b", "stream": false, "messages": [{ "role": "user", "content": prompt }] });
    let send_request = || client
        .post("http://127.0.0.1:11434/api/chat")
        .json(&request_body)
        .send();
    let response = match send_request() {
        Ok(response) => response,
        Err(first_error) => {
            ensure_local_ai()?;
            send_request().map_err(|second_error| format!("Could not connect to Ollama after retry: {:?} (first attempt: {:?})", second_error, first_error))?
        }
    };

    if !response.status().is_success() {
        return Err(format!("Ollama returned HTTP {}", response.status()));
    }

    response.json::<OllamaResponse>()
        .map(|value| value.message.content)
        .map_err(|error| format!("Could not read Ollama response: {}", error))
}

#[tauri::command]
async fn ask_local_ai(request: AiRequest) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || ask_local_ai_blocking(request))
        .await
        .map_err(|error| format!("AI task failed: {}", error))?
}

fn input_mode_for_phase(phase: LoginPhase) -> String {
    match phase {
        LoginPhase::WaitingForUsername => "username".to_string(),
        LoginPhase::WaitingForPassword => "password".to_string(),
        _ => "command".to_string(),
    }
}

fn emit_output(app: &AppHandle, text: impl Into<String>, input_mode: Option<String>) {
    let text = text.into();
    let _ = app.emit(
        "game-output",
        ServerOutput {
            text,
            input_mode,
        },
    );
}

#[derive(Serialize, Clone)]
struct RawStreamEvent {
    direction: String,
    text: String,
    timestamp_ms: i64,
    command_id: Option<String>,
}

#[derive(Serialize, Deserialize, Clone)]
struct AuditEvent {
    id: String,
    timestamp_ms: i64,
    event_type: String,
    source: String,
    reason: String,
    command_id: Option<String>,
    details: serde_json::Value,
}

fn log_directory() -> std::path::PathBuf {
    std::env::var_os("USERPROFILE")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_default())
        .join("Documents")
        .join("Iridine Client")
        .join("Logs")
}

static RAW_LOG_PATH: OnceLock<std::path::PathBuf> = OnceLock::new();
static SCREEN_LOG_PATH: OnceLock<std::path::PathBuf> = OnceLock::new();
static RAW_HISTORY: OnceLock<Mutex<Vec<RawStreamEvent>>> = OnceLock::new();
static LOGGING_SETTINGS: OnceLock<Mutex<LoggingSettings>> = OnceLock::new();
static CHATGPT_BRIDGE: OnceLock<Mutex<Option<Child>>> = OnceLock::new();
static AUDIT_WRITE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static NEXT_EVENT_ID: AtomicU64 = AtomicU64::new(1);
static NEXT_COMMAND_ID: AtomicU64 = AtomicU64::new(1);

fn next_event_id(timestamp_ms: i64) -> String {
    format!(
        "event_{}_{}",
        timestamp_ms,
        NEXT_EVENT_ID.fetch_add(1, Ordering::Relaxed)
    )
}

fn next_command_id(timestamp_ms: i64) -> String {
    format!(
        "command_{}_{}",
        timestamp_ms,
        NEXT_COMMAND_ID.fetch_add(1, Ordering::Relaxed)
    )
}

fn audit_file_path(app: &AppHandle) -> Result<std::path::PathBuf, String> {
    let directory = app
        .path()
        .app_data_dir()
        .map_err(|error| format!("Could not locate application data folder: {}", error))?;
    Ok(directory.join("automation-history.jsonl"))
}

fn write_audit_event(app: &AppHandle, event: AuditEvent) -> Result<(), String> {
    let _guard = AUDIT_WRITE_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .map_err(|_| "Could not lock audit history.".to_string())?;
    let path = audit_file_path(app)?;
    let directory = path
        .parent()
        .ok_or_else(|| "Audit history path has no parent folder.".to_string())?;
    fs::create_dir_all(directory)
        .map_err(|error| format!("Could not create audit history folder: {}", error))?;
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|error| format!("Could not open audit history: {}", error))?;
    let mut serialized = serde_json::to_vec(&event)
        .map_err(|error| format!("Could not serialize audit event: {}", error))?;
    serialized.push(b'\n');
    file.write_all(&serialized)
        .map_err(|error| format!("Could not finish writing audit event: {}", error))?;
    let _ = app.emit("audit-event", event);
    Ok(())
}

fn audit_event(
    app: &AppHandle,
    event_type: &str,
    source: &str,
    reason: &str,
    command_id: Option<String>,
    details: serde_json::Value,
) {
    let timestamp_ms = Local::now().timestamp_millis();
    let event = AuditEvent {
        id: next_event_id(timestamp_ms),
        timestamp_ms,
        event_type: event_type.to_string(),
        source: source.to_string(),
        reason: reason.to_string(),
        command_id,
        details,
    };
    if let Err(error) = write_audit_event(app, event) {
        eprintln!("Audit history write failed: {}", error);
        let _ = app.emit("audit-error", error);
    }
}

fn ensure_chatgpt_bridge() -> Result<(), String> {
    let client = reqwest::blocking::Client::builder().no_proxy().timeout(Duration::from_secs(2)).build().map_err(|e| e.to_string())?;
    if client.get(format!("http://127.0.0.1:{}/status", CHATGPT_BRIDGE_PORT)).send().map(|response| response.status().is_success()).unwrap_or(false) {
        return Ok(());
    }
    let bridge = CHATGPT_BRIDGE.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = bridge.lock() {
        let alive = guard
            .as_mut()
            .and_then(|child| child.try_wait().ok())
            .map(|status| status.is_none())
            .unwrap_or(false);
        if !alive {
            let script = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .unwrap_or_else(|| std::path::Path::new("."))
                .join("tools")
                .join("chatgpt-bridge")
                .join("index.mjs");
            let node_executable = std::env::var_os("ProgramFiles")
                .map(std::path::PathBuf::from)
                .map(|path| path.join("nodejs").join("node.exe"))
                .filter(|path| path.exists())
                .or_else(|| std::env::var_os("LOCALAPPDATA")
                    .map(std::path::PathBuf::from)
                    .map(|path| path.join("Programs").join("nodejs").join("node.exe"))
                    .filter(|path| path.exists()))
                .unwrap_or_else(|| std::path::PathBuf::from("node"));
            let mut command = Command::new(node_executable);
            command.arg(script).env("IRIDINE_CHATGPT_BRIDGE_PORT", CHATGPT_BRIDGE_PORT.to_string());
            *guard = Some(command.spawn().map_err(|error| format!("Could not start ChatGPT bridge: {}", error))?);
        }
    }
    for _ in 0..20 {
        if client.get(format!("http://127.0.0.1:{}/status", CHATGPT_BRIDGE_PORT)).send().is_ok() { return Ok(()); }
        thread::sleep(Duration::from_millis(100));
    }
    Err("ChatGPT bridge did not become available.".to_string())
}

fn chatgpt_bridge_request(path: &str, method: &str, payload: Option<serde_json::Value>) -> Result<serde_json::Value, String> {
    ensure_chatgpt_bridge()?;
    let client = reqwest::blocking::Client::builder().no_proxy().timeout(Duration::from_secs(600)).build().map_err(|e| e.to_string())?;
    let request = client.request(method.parse().map_err(|e| format!("HTTP method error: {}", e))?, format!("http://127.0.0.1:{}{}", CHATGPT_BRIDGE_PORT, path));
    let response = if let Some(value) = payload { request.json(&value).send() } else { request.send() }.map_err(|e| format!("ChatGPT bridge request failed: {}", e))?;
    let status = response.status();
    let value = response.json::<serde_json::Value>().map_err(|e| e.to_string())?;
    if !status.is_success() {
        let message = value.get("error").and_then(|v| v.as_str()).unwrap_or("ChatGPT request failed");
        return Err(format!("{} [bridge_status={}]", message, status));
    }
    Ok(value)
}

#[tauri::command]
fn chatgpt_status() -> Result<serde_json::Value, String> { chatgpt_bridge_request("/status", "GET", None) }

#[tauri::command]
fn chatgpt_disconnect() -> Result<serde_json::Value, String> { chatgpt_bridge_request("/disconnect", "POST", None) }

#[tauri::command]
async fn chatgpt_sign_in() -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(|| {
        chatgpt_bridge_request("/reset-pending", "POST", None)?;
        chatgpt_bridge_request("/signin", "POST", None)
    })
        .await
        .map_err(|error| format!("ChatGPT sign-in task failed: {}", error))?
}

#[tauri::command]
fn ask_chatgpt(prompt: String, context: String) -> Result<String, String> {
    let value = chatgpt_bridge_request("/ask", "POST", Some(serde_json::json!({ "prompt": format!("{}\n\nCLIENT CONTEXT:\n{}", prompt, context), "instructions": "You are the read-only Iridine Client Assistant. Be concise. Analyze supplied game output and logs. Never control the character, send commands, or execute scripts." })))?;
    value.get("text").and_then(|v| v.as_str()).map(str::to_string).ok_or_else(|| "ChatGPT returned no answer.".to_string())
}

#[derive(Clone, Serialize, Deserialize)]
struct LoggingSettings {
    raw_enabled: bool,
    screen_enabled: bool,
    raw_timestamps: bool,
    screen_timestamps: bool,
    raw_folder: String,
    screen_folder: String,
}

fn default_logging_settings() -> LoggingSettings {
    let root = std::env::var("USERPROFILE").unwrap_or_else(|_| "C:\\Users\\David".to_string());
    LoggingSettings { raw_enabled: false, screen_enabled: false, raw_timestamps: false, screen_timestamps: false, raw_folder: format!("{}\\Documents\\Iridine Client\\Logs\\Raw", root), screen_folder: format!("{}\\Documents\\Iridine Client\\Logs\\Screen", root) }
}

fn logging_settings() -> &'static Mutex<LoggingSettings> {
    LOGGING_SETTINGS.get_or_init(|| {
        let settings = fs::read_to_string(log_directory().join("logging-settings.json"))
            .ok().and_then(|value| serde_json::from_str(&value).ok())
            .unwrap_or_else(default_logging_settings);
        Mutex::new(settings)
    })
}

fn log_raw(app: &AppHandle, direction: &str, text: &str, command_id: Option<String>) {
    let settings = logging_settings().lock().map(|value| value.clone()).unwrap_or_else(|_| default_logging_settings());
    let timestamp = Local::now();
    let timestamp_ms = timestamp.timestamp_millis();
    let event = RawStreamEvent {
        direction: direction.to_string(),
        text: text.to_string(),
        timestamp_ms,
        command_id: command_id.clone(),
    };
    RAW_HISTORY.get_or_init(|| Mutex::new(Vec::new())).lock().map(|mut history| {
        history.push(event.clone());
        let excess = history.len().saturating_sub(5000);
        if excess > 0 { history.drain(..excess); }
    }).ok();
    let _ = app.emit("raw-stream", event.clone());

    if direction == "Receive" {
        audit_event(
            app,
            "game.raw.received",
            "game",
            "Raw data received from TEC",
            command_id,
            serde_json::json!({ "text": text }),
        );
    }

    if !settings.raw_enabled { return; }

    let directory = log_directory();
    if fs::create_dir_all(&directory).is_ok() {
        let path = RAW_LOG_PATH.get_or_init(|| {
            let raw_directory = std::path::PathBuf::from(&settings.raw_folder);
            let _ = fs::create_dir_all(&raw_directory);
            raw_directory.join(format!("Iridine_RawLog_{}.log", timestamp.format("%Y-%m-%d_%H-%M-%S")))
        });
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
            if settings.raw_timestamps { let _ = writeln!(file, "[{}] {}\n{}", timestamp.format("%Y-%m-%d %H:%M:%S%.3f"), direction, text); }
            else { let _ = writeln!(file, "{}\n{}", direction, text); }
        }
    }
}

#[tauri::command]
fn get_raw_history() -> Vec<RawStreamEvent> {
    RAW_HISTORY.get_or_init(|| Mutex::new(Vec::new())).lock().map(|history| history.clone()).unwrap_or_default()
}

#[tauri::command]
fn get_audit_history(app: AppHandle) -> Result<Vec<AuditEvent>, String> {
    let _guard = AUDIT_WRITE_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .map_err(|_| "Could not lock audit history.".to_string())?;
    let path = audit_file_path(&app)?;
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("Could not read audit history: {}", error)),
    };
    let mut events = VecDeque::with_capacity(2000);
    for (index, line) in BufReader::new(file).lines().enumerate() {
        let line = line.map_err(|error| {
            format!("Could not read audit history line {}: {}", index + 1, error)
        })?;
        let event = serde_json::from_str(&line).map_err(|error| {
            format!("Could not parse audit history line {}: {}", index + 1, error)
        })?;
        if events.len() == 2000 {
            events.pop_front();
        }
        events.push_back(event);
    }
    Ok(events.into_iter().collect())
}

#[tauri::command]
fn get_parser_snapshot(state: tauri::State<ClientState>) -> Result<ParserSnapshot, String> {
    let parser = state
        .parser
        .lock()
        .map_err(|_| "Could not lock parser state.".to_string())?;
    Ok(parser_snapshot(&parser))
}

fn parser_snapshot(parser: &ParserState) -> ParserSnapshot {
    ParserSnapshot {
        active_character: parser.active_character.clone(),
        characters: parser.characters.values().cloned().collect(),
        events: parser.events.iter().cloned().collect(),
        pending_capture: parser.pending_capture.clone(),
    }
}

fn push_parser_event(
    parser: &mut ParserState,
    event_type: &str,
    character: Option<String>,
    message: &str,
    confidence: &str,
    correction: bool,
    data: serde_json::Value,
) -> ParserEvent {
    let timestamp_ms = Local::now().timestamp_millis();
    let event = ParserEvent {
        id: next_command_id(timestamp_ms),
        timestamp_ms,
        event_type: event_type.to_string(),
        character,
        confidence: confidence.to_string(),
        correction,
        message: message.to_string(),
        data,
    };
    parser.events.push_back(event.clone());
    parser.unemitted_events.push(event.clone());
    if parser.events.len() > 500 {
        parser.events.pop_front();
    }
    event
}

fn clean_game_line(line: &str) -> String {
    let mut output = String::with_capacity(line.len());
    let mut inside_tag = false;
    let mut inside_escape = false;
    for character in line.chars() {
        if inside_escape {
            if character.is_ascii_alphabetic() {
                inside_escape = false;
            }
            continue;
        }
        match character {
            '\u{1b}' => inside_escape = true,
            '<' => inside_tag = true,
            '>' if inside_tag => inside_tag = false,
            _ if !inside_tag => output.push(character),
            _ => {}
        }
    }
    output
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .trim()
        .to_string()
}

fn parse_u32_pair(value: &str) -> Option<(u32, u32)> {
    let (current, maximum) = value.trim().split_once('/')?;
    Some((current.trim().parse().ok()?, maximum.trim().parse().ok()?))
}

fn parse_percent(value: &str) -> Option<u8> {
    let number = value.trim().trim_end_matches('%').parse::<u8>().ok()?;
    (number <= 100).then_some(number)
}

fn parse_skoot_metric(line: &str) -> Option<(&'static str, String)> {
    let line = line.trim();
    if !line.get(..6)?.eq_ignore_ascii_case("SKOOT ") {
        return None;
    }
    let body = line[6..].trim_start();
    let version_end = body.find(|character: char| !character.is_ascii_digit())?;
    let version = body[..version_end].parse::<u8>().ok()?;
    let payload = body[version_end..].trim_start_matches(|character: char| {
        character.is_whitespace() || matches!(character, ',' | ':' | '=')
    });

    let (metric, value) = if version == 9 {
        let lower_payload = payload.to_lowercase();
        if lower_payload.starts_with("lighting") {
            let value = payload["lighting".len()..]
                .trim_start_matches(|character: char| {
                    character.is_whitespace() || matches!(character, ',' | ':' | '=')
                })
                .split(|character: char| !character.is_ascii_digit() && character != '-')
                .next()?;
            ("lighting", value)
        } else {
            let value = payload
                .split(|character: char| !character.is_ascii_digit() && character != '-')
                .next()?;
            ("lighting", value)
        }
    } else if version == 8 {
        let (metric, value) = payload.split_once(',')?;
        let metric = match metric.trim().to_ascii_lowercase().as_str() {
            "health" => "health",
            "fatigue" => "fatigue",
            "satiation" => "satiation",
            "encumbrance" => "encumbrance",
            _ => return None,
        };
        let value = value.trim();
        (metric, value)
    } else {
        return None;
    };

    (!value.is_empty()).then(|| (metric, value.trim().to_string()))
}

fn parse_attribute_values(line: &str) -> Vec<(String, String)> {
    const ATTRIBUTES: [&str; 13] = [
        "Agility",
        "Appearance",
        "Charisma",
        "Dexterity",
        "Empathy",
        "Endurance",
        "Judgement",
        "Memory",
        "Perception",
        "Reasoning",
        "Speed",
        "Strength",
        "Willpower",
    ];

    let lower = line.to_lowercase();
    let mut labels: Vec<(usize, usize, &str)> = ATTRIBUTES
        .iter()
        .filter_map(|attribute| {
            let label = format!("{}:", attribute.to_lowercase());
            lower.find(&label).map(|start| (start, start + label.len(), *attribute))
        })
        .collect();
    labels.sort_by_key(|(start, _, _)| *start);

    labels
        .iter()
        .enumerate()
        .filter_map(|(index, (_, value_start, attribute))| {
            let value_end = labels
                .get(index + 1)
                .map(|(next_start, _, _)| *next_start)
                .unwrap_or(line.len());
            let value = line[*value_start..value_end].trim();
            (!value.is_empty()).then(|| (attribute.to_string(), value.to_string()))
        })
        .collect()
}

fn set_active_character(parser: &mut ParserState, name: &str, message: &str) {
    if name.trim().is_empty() {
        return;
    }
    let changed = parser.active_character.as_deref() != Some(name.trim());
    if let Some(previous) = parser.active_character.clone() {
        if previous == "Current character (unidentified)" && previous != name.trim() {
            if let Some(mut provisional) = parser.characters.remove(&previous) {
                provisional.name = name.trim().to_string();
                provisional
                    .state_confidence
                    .insert("identity".to_string(), "confirmed".to_string());
                parser
                    .characters
                    .entry(name.trim().to_string())
                    .or_insert(provisional);
            }
        }
    }
    parser.active_character = Some(name.trim().to_string());
    parser
        .characters
        .entry(name.trim().to_string())
        .or_insert_with(|| CharacterState {
            name: name.trim().to_string(),
            ..CharacterState::default()
        });
    if let Some(character) = parser.characters.get_mut(name.trim()) {
        character
            .state_confidence
            .insert("identity".to_string(), "confirmed".to_string());
    }
    if changed {
        push_parser_event(
            parser,
            "character.selected",
            Some(name.trim().to_string()),
            message,
            "confirmed",
            false,
            serde_json::json!({ "name": name.trim() }),
        );
    }
}

fn parse_held_items(line: &str) -> Option<BTreeMap<String, String>> {
    let lower = line.to_lowercase();
    let prefix = "you are holding ";
    let start = lower.find(prefix)? + prefix.len();
    let remainder = &line[start..];
    let remainder_lower = &lower[start..];
    let left_marker = " in your left hand and ";
    let left_end = remainder_lower.find(left_marker)?;
    let right_remainder = &remainder[left_end + left_marker.len()..];
    let right_remainder_lower = &remainder_lower[left_end + left_marker.len()..];
    let right_end = right_remainder_lower.find(" in your right hand")?;
    let left = remainder[..left_end].trim().trim_end_matches('.');
    let right = right_remainder[..right_end].trim().trim_end_matches('.');
    Some(BTreeMap::from([
        ("left".to_string(), left.to_string()),
        ("right".to_string(), right.to_string()),
    ]))
}

fn parse_wielded_item(line: &str) -> Option<(String, String)> {
    let lower = line.to_lowercase();
    let prefix_length = if lower.starts_with("you are wielding ") {
        "you are wielding ".len()
    } else if lower.starts_with("you wield ") {
        "you wield ".len()
    } else {
        return None;
    };
    let remainder = &line[prefix_length..];
    let lower_remainder = &lower[prefix_length..];
    for (marker, hand) in [
        (" in your left hand", "left"),
        (" with your left hand", "left"),
        (" in your right hand", "right"),
        (" with your right hand", "right"),
    ] {
        if let Some(index) = lower_remainder.find(marker) {
            return Some((
                hand.to_string(),
                remainder[..index].trim().trim_end_matches('.').to_string(),
            ));
        }
    }
    None
}

fn normalized_item_name(item: &str) -> String {
    let item = item.trim().trim_end_matches('.').to_lowercase();
    for prefix in ["your ", "a ", "an ", "the "] {
        if let Some(item) = item.strip_prefix(prefix) {
            return item.trim().to_string();
        }
    }
    item
}

fn update_held_items(
    parser: &mut ParserState,
    character_name: Option<String>,
    held_items: BTreeMap<String, String>,
    message: &str,
) {
    let previous = character_name
        .as_ref()
        .and_then(|name| parser.characters.get(name))
        .map(|character| character.held_items.clone())
        .unwrap_or_default();
    if previous == held_items {
        return;
    }
    if let Some(name) = character_name.as_ref() {
        if let Some(character) = parser.characters.get_mut(name) {
            character.held_items = held_items.clone();
            character
                .state_confidence
                .insert("held_items".to_string(), "confirmed".to_string());
            character.last_updated_ms = Some(Local::now().timestamp_millis());
        }
    }
    push_parser_event(
        parser,
        "character.inhand.changed",
        character_name,
        message,
        "confirmed",
        false,
        serde_json::json!({ "previous": previous, "held_items": held_items }),
    );
}

fn update_wielded_items(
    parser: &mut ParserState,
    character_name: Option<String>,
    wielded_items: BTreeMap<String, String>,
    message: &str,
) {
    let previous = character_name
        .as_ref()
        .and_then(|name| parser.characters.get(name))
        .map(|character| character.wielded_items.clone())
        .unwrap_or_default();
    if previous == wielded_items {
        return;
    }
    if let Some(name) = character_name.as_ref() {
        if let Some(character) = parser.characters.get_mut(name) {
            character.wielded_items = wielded_items.clone();
            character
                .state_confidence
                .insert("wielded_items".to_string(), "confirmed".to_string());
            character.last_updated_ms = Some(Local::now().timestamp_millis());
        }
    }
    push_parser_event(
        parser,
        "character.wielding.changed",
        character_name,
        message,
        "confirmed",
        false,
        serde_json::json!({ "previous": previous, "wielded_items": wielded_items }),
    );
}

fn process_game_line(parser: &mut ParserState, source_line: &str) {
    let line = clean_game_line(source_line);
    if line.is_empty() {
        return;
    }
    let lower = line.to_lowercase();
    let now = Local::now().timestamp_millis();

    if let Some(load) = lower
        .strip_prefix("load:")
        .or_else(|| {
            lower
                .strip_prefix("total current load:")
                .map(|value| value.trim().trim_start_matches("approx.").trim())
        })
        .and_then(|value| value.trim().split_whitespace().next())
        .and_then(|value| value.parse::<u32>().ok())
    {
        let previous = parser.active_character.as_ref().and_then(|name| {
            parser.characters.get(name).and_then(|character| character.load_lbs)
        });
        if let Some(name) = parser.active_character.as_ref() {
            if let Some(character) = parser.characters.get_mut(name) {
                character.load_lbs = Some(load);
                character
                    .state_confidence
                    .insert("load_lbs".to_string(), "confirmed".to_string());
                character.last_updated_ms = Some(now);
            }
        }
        if previous != Some(load) {
            push_parser_event(
                parser,
                "character.load.changed",
                parser.active_character.clone(),
                &line,
                "confirmed",
                false,
                serde_json::json!({ "previous_lbs": previous, "load_lbs": load }),
            );
        }
    }

    let attributes = parse_attribute_values(&line);
    if !attributes.is_empty() {
        let mut changed = serde_json::Map::new();
        if let Some(name) = parser.active_character.as_ref() {
            if let Some(character) = parser.characters.get_mut(name) {
                for (attribute, value) in attributes {
                    if character.attributes.get(&attribute) != Some(&value) {
                        changed.insert(attribute.clone(), serde_json::json!(&value));
                        character.attributes.insert(attribute, value);
                    }
                }
                if !changed.is_empty() {
                    character
                        .state_confidence
                        .insert("attributes".to_string(), "confirmed".to_string());
                    character.last_updated_ms = Some(now);
                }
            }
        }
        if !changed.is_empty() {
            push_parser_event(
                parser,
                "character.attributes.changed",
                parser.active_character.clone(),
                &line,
                "confirmed",
                false,
                serde_json::Value::Object(changed),
            );
        }
    }

    if let Some((metric, value)) = parse_skoot_metric(&line) {
        let event_type = match metric {
            "health" => "character.health.changed",
            "fatigue" => "character.fatigue.changed",
            "satiation" => "character.satiation.changed",
            "encumbrance" => "character.encumbrance.changed",
            "lighting" => "character.lighting.changed",
            _ => unreachable!(),
        };
        if let Some(name) = parser.active_character.clone() {
            if let Some(character) = parser.characters.get_mut(&name) {
                match metric {
                    "health" => {
                        character.health_percent = value.parse().ok();
                        character.state_confidence.insert("health_percent".to_string(), "confirmed".to_string());
                    }
                    "fatigue" => {
                        character.fatigue_percent = value.parse().ok();
                        character.state_confidence.insert("fatigue_percent".to_string(), "confirmed".to_string());
                    }
                    "satiation" => {
                        character.satiation_status = Some(value.clone());
                        character.state_confidence.insert("satiation".to_string(), "confirmed".to_string());
                    }
                    "encumbrance" => {
                        character.encumbrance_status = Some(value.clone());
                        character.state_confidence.insert("encumbrance".to_string(), "confirmed".to_string());
                    }
                    "lighting" => {
                        character.lighting = Some(value.clone());
                        character.state_confidence.insert("lighting".to_string(), "confirmed".to_string());
                    }
                    _ => unreachable!(),
                }
                character.last_updated_ms = Some(now);
            }
        }
        push_parser_event(
            parser,
            event_type,
            parser.active_character.clone(),
            &line,
            "confirmed",
            false,
            serde_json::json!({
                "source": if metric == "lighting" { "SKOOT 9" } else { "SKOOT 8" },
                "metric": metric,
                "value": value
            }),
        );
    }

    if lower.starts_with("name:") {
        if let Some(name) = line[5..]
            .split("  ")
            .next()
            .map(str::trim)
            .filter(|name| !name.is_empty())
        {
            set_active_character(parser, name, &line);
        }
    }

    if parser.active_character.is_none()
        && (lower.starts_with("you ")
            || lower.contains("] you ")
            || lower.starts_with("current combat posture:")
            || lower.starts_with("position:")
            || lower.starts_with("skoot "))
    {
        parser.active_character = Some("Current character (unidentified)".to_string());
        let mut character = CharacterState {
            name: "Current character (unidentified)".to_string(),
            ..CharacterState::default()
        };
        character
            .state_confidence
            .insert("identity".to_string(), "inferred".to_string());
        parser
            .characters
            .insert(character.name.clone(), character);
        push_parser_event(
            parser,
            "character.identity.inferred",
            parser.active_character.clone(),
            &line,
            "inferred",
            false,
            serde_json::json!({ "reason": "Self-referential game output before a stats sheet identified the character" }),
        );
    }

    let character_name = parser.active_character.clone();
    if let Some(capture) = parser.pending_capture.clone() {
        if lower.contains("you are no longer busy") {
            parser.pending_capture = None;
        } else if lower != capture && !(capture == "condition" && lower == "cond") {
            parser.captured_response_lines.push(line.clone());
            let response_lines = parser.captured_response_lines.clone();
            if let Some(name) = character_name.as_ref() {
                if let Some(character) = parser.characters.get_mut(name) {
                    match capture.as_str() {
                        "skills" => character.skills_response = response_lines,
                        "stats" => character.stats_response = response_lines,
                        "condition" => character.condition_response = response_lines,
                        "inhand" => character.inhand_response = response_lines,
                        "weight" => character.weight_response = response_lines,
                        _ => {}
                    }
                    if matches!(
                        capture.as_str(),
                        "skills" | "stats" | "condition" | "inhand" | "weight"
                    ) {
                        character.state_confidence.insert(
                            format!("{capture}_response"),
                            "confirmed".to_string(),
                        );
                        character.last_updated_ms = Some(now);
                    }
                }
            }
        }
    }

    if lower.starts_with("you are empty-handed") {
        update_held_items(
            parser,
            character_name.clone(),
            BTreeMap::from([
                ("left".to_string(), "nothing".to_string()),
                ("right".to_string(), "nothing".to_string()),
            ]),
            &line,
        );
        update_wielded_items(parser, character_name.clone(), BTreeMap::new(), &line);
    } else if let Some(held_items) = parse_held_items(&line) {
        update_held_items(parser, character_name.clone(), held_items, &line);
    }

    if let Some((hand, item)) = parse_wielded_item(&line) {
        let mut wielded = character_name
            .as_ref()
            .and_then(|name| parser.characters.get(name))
            .map(|character| character.wielded_items.clone())
            .unwrap_or_default();
        if item.is_empty() {
            wielded.remove(&hand);
        } else {
            wielded.insert(hand, item);
        }
        update_wielded_items(parser, character_name.clone(), wielded, &line);
    } else if lower.starts_with("you put ") {
        let line_lower = line.to_lowercase();
        if let Some(name) = character_name.as_ref() {
            if let Some(character) = parser.characters.get(name) {
                let mut wielded = character.wielded_items.clone();
                wielded.retain(|_, item| {
                    let item = normalized_item_name(item);
                    item.is_empty() || !line_lower.contains(&item)
                });
                let mut held = character.held_items.clone();
                held.retain(|_, item| {
                    let item = normalized_item_name(item);
                    item.is_empty() || !line_lower.contains(&item)
                });
                update_wielded_items(parser, character_name.clone(), wielded, &line);
                update_held_items(parser, character_name.clone(), held, &line);
            }
        }
    } else if let Some(item) = lower.strip_prefix("you stop wielding ").map(|_| {
        line["you stop wielding ".len()..].trim().trim_end_matches('.')
    }) {
            let mut wielded = character_name
                .as_ref()
                .and_then(|name| parser.characters.get(name))
                .map(|character| character.wielded_items.clone())
                .unwrap_or_default();
            wielded.retain(|_, existing| existing != item);
            update_wielded_items(parser, character_name.clone(), wielded, &line);
    }

    if let Some((health_current, health_max)) = line
        .split_once("Health Points:")
        .and_then(|(_, value)| value.split_whitespace().next())
        .and_then(parse_u32_pair)
    {
        let previous = character_name.as_ref().and_then(|name| {
            parser
                .characters
                .get(name)
                .and_then(|character| character.health_current)
        });
        if let Some(name) = character_name.as_ref() {
            if let Some(character) = parser.characters.get_mut(name) {
                character.health_current = Some(health_current);
                character.health_max = Some(health_max);
                character
                    .state_confidence
                    .insert("health".to_string(), "confirmed".to_string());
                character.last_updated_ms = Some(now);
            }
        }
        if previous != Some(health_current) {
            push_parser_event(
                parser,
                "character.health.changed",
                character_name.clone(),
                &line,
                "confirmed",
                false,
                serde_json::json!({
                    "previous": previous,
                    "current": health_current,
                    "maximum": health_max
                }),
            );
        }
    }

    if let Some(fatigue) = line
        .split_once("Fatigue:")
        .and_then(|(_, value)| value.split_whitespace().next())
        .and_then(parse_percent)
    {
        let previous = character_name.as_ref().and_then(|name| {
            parser
                .characters
                .get(name)
                .and_then(|character| character.fatigue_percent)
        });
        if let Some(name) = character_name.as_ref() {
            if let Some(character) = parser.characters.get_mut(name) {
                character.fatigue_percent = Some(fatigue);
                character
                    .state_confidence
                    .insert("fatigue_percent".to_string(), "confirmed".to_string());
                character.last_updated_ms = Some(now);
            }
        }
        if previous != Some(fatigue) {
            push_parser_event(
                parser,
                "character.fatigue.changed",
                character_name.clone(),
                &line,
                "confirmed",
                false,
                serde_json::json!({ "previous": previous, "percent": fatigue }),
            );
        }
    }

    if let Some((_, stance)) = line.split_once("Current combat posture:") {
        let stance = stance.trim().trim_end_matches('.').to_string();
        update_stance(parser, character_name.clone(), &stance, &line, false);
    } else if let Some(start) = lower.find("assumed a ") {
        if let Some(end) = lower[start + 10..].find(" combat posture") {
            let stance = line[start + 10..start + 10 + end].trim().to_string();
            let correction = lower.contains("forced") || lower.contains("against your will");
            update_stance(parser, character_name.clone(), &stance, &line, correction);
        }
    } else if lower.contains("forced into a defensive stance")
        || lower.contains("forced into defensive stance")
        || (lower.contains("forced into") && lower.contains("defensive") && lower.contains("posture"))
    {
        update_stance(parser, character_name.clone(), "defensive", &line, true);
    }

    if let Some((_, position)) = line.split_once("Position:") {
        update_position(
            parser,
            character_name.clone(),
            position.trim().trim_end_matches('.'),
            &line,
        );
    } else if lower.contains("you stand up") || lower.contains("you get to your feet") {
        update_position(parser, character_name.clone(), "standing", &line);
    } else if lower.contains("you are knocked to the ground")
        || lower.contains("you fall to the ground")
        || lower.contains("you have fallen")
    {
        update_position(parser, character_name.clone(), "prone", &line);
    }

    if lower.contains("you are no longer busy") {
        update_optional_bool(
            parser,
            character_name.clone(),
            "character.busy.ended",
            "busy",
            false,
            &line,
        );
    } else if lower.contains("you will be busy for")
        || lower.contains("you are busy for")
        || lower.contains("you will be busy")
    {
        update_optional_bool(
            parser,
            character_name.clone(),
            "character.busy.started",
            "busy",
            true,
            &line,
        );
    }

    if lower.contains("about to collapse from exhaustion") {
        update_condition(
            parser,
            character_name.clone(),
            "fatigue_condition",
            "character.fatigue.condition",
            "about to collapse",
            &line,
        );
    } else if lower.contains("feel well-rested")
        || lower.contains("feel well rested")
        || lower.contains("feel refreshed")
    {
        update_condition(
            parser,
            character_name.clone(),
            "fatigue_condition",
            "character.fatigue.condition",
            "well rested",
            &line,
        );
    }

    if lower.contains("you feel well-fed") {
        update_condition(
            parser,
            character_name.clone(),
            "satiation_condition",
            "character.satiation.changed",
            "well-fed",
            &line,
        );
    } else if lower.contains("you feel hungry") || lower.contains("you feel famished") {
        update_condition(
            parser,
            character_name.clone(),
            "satiation_condition",
            "character.satiation.changed",
            line.trim(),
            &line,
        );
    }

    if lower.contains("you feel extremely hydrated")
        || lower.contains("you feel well-hydrated")
        || lower.contains("you feel hydrated")
    {
        update_condition(
            parser,
            character_name.clone(),
            "hydration_condition",
            "character.hydration.changed",
            line.trim(),
            &line,
        );
    } else if lower.contains("you feel parched") || lower.contains("you feel thirsty") {
        update_condition(
            parser,
            character_name.clone(),
            "hydration_condition",
            "character.hydration.changed",
            line.trim(),
            &line,
        );
    }

    if lower.contains("you are bearing a ") {
        let condition = line
            .split_once("bearing a ")
            .map(|(_, value)| value.trim().trim_end_matches('.'))
            .unwrap_or(line.trim());
        update_condition(
            parser,
            character_name.clone(),
            "encumbrance_condition",
            "character.encumbrance.changed",
            condition,
            &line,
        );
    }

    if lower.contains("you are unwounded") {
        update_condition(
            parser,
            character_name.clone(),
            "wound_condition",
            "character.wounds.condition",
            "unwounded",
            &line,
        );
    } else if lower.contains("you are wounded")
        || lower.contains("you are badly hurt")
        || lower.contains("you are about to die")
    {
        update_condition(
            parser,
            character_name.clone(),
            "wound_condition",
            "character.wounds.condition",
            line.trim(),
            &line,
        );
    }

    if lower.contains("you are stunned") || lower.contains("you have been stunned") {
        update_optional_bool(
            parser,
            character_name.clone(),
            "character.stunned.changed",
            "stunned",
            true,
            &line,
        );
    } else if lower.contains("you are no longer stunned") {
        update_optional_bool(
            parser,
            character_name.clone(),
            "character.stunned.changed",
            "stunned",
            false,
            &line,
        );
    }

    if lower.contains("you are fighting") {
        update_condition(
            parser,
            character_name.clone(),
            "combat_condition",
            "character.combat.condition",
            line.trim(),
            &line,
        );
        update_optional_bool(
            parser,
            character_name.clone(),
            "character.combat.started",
            "combat",
            true,
            &line,
        );
    } else if lower.contains("you are no longer fighting") {
        update_condition(
            parser,
            character_name.clone(),
            "combat_condition",
            "character.combat.condition",
            "not fighting",
            &line,
        );
        update_optional_bool(
            parser,
            character_name.clone(),
            "character.combat.ended",
            "combat",
            false,
            &line,
        );
    }
    if lower == "you are passive." || lower == "you are passive" {
        update_condition(
            parser,
            character_name.clone(),
            "combat_condition",
            "character.combat.condition",
            "passive",
            &line,
        );
    }

    if lower.contains("exploit a gap in its defenses") {
        push_parser_event(
            parser,
            "trait.cunning_opportunist",
            character_name.clone(),
            &line,
            "confirmed",
            false,
            serde_json::json!({ "triggered": true }),
        );
    }

    if line.contains("[Success:") && line.contains("Roll:") {
        let is_miss = lower.contains("miss");
        if let Some(target) = infer_combat_target(&line) {
            update_target(parser, character_name.clone(), &target, &line);
        }
        push_parser_event(
            parser,
            if is_miss {
                "combat.attack.miss"
            } else {
                "combat.attack.hit"
            },
            character_name.clone(),
            &line,
            "confirmed",
            false,
            serde_json::json!({ "raw_result": line }),
        );
    }
    if lower.contains("suffers a ") || lower.contains("suffers an ") {
        push_parser_event(
            parser,
            "combat.damage",
            character_name,
            &line,
            "confirmed",
            false,
            serde_json::json!({ "raw_result": line }),
        );
    }
}

fn infer_combat_target(line: &str) -> Option<String> {
    let action = line
        .split_once(']')
        .map(|(_, action)| action.trim())
        .unwrap_or(line);
    if !action.to_lowercase().starts_with("you ") {
        return None;
    }
    let lower = action.to_lowercase();
    let (start, delimiters) = if let Some(start) = lower.find(" into ") {
        (start + 6, [" with ", " before ", " but ", "!", ".", ","].as_slice())
    } else if let Some(start) = lower.find(" at ") {
        (start + 4, [" with ", " before ", " but ", "!", ".", ","].as_slice())
    } else {
        return None;
    };
    let remainder = &action[start..];
    let remainder_lower = &lower[start..];
    let end = delimiters
        .iter()
        .filter_map(|delimiter| remainder_lower.find(delimiter))
        .min()
        .unwrap_or(remainder.len());
    let target = remainder[..end].trim();
    let target = target
        .strip_prefix("a ")
        .or_else(|| target.strip_prefix("an "))
        .or_else(|| target.strip_prefix("the "))
        .unwrap_or(target)
        .trim();
    (!target.is_empty()).then(|| target.to_string())
}

fn update_target(
    parser: &mut ParserState,
    character_name: Option<String>,
    target: &str,
    message: &str,
) {
    let previous = character_name
        .as_ref()
        .and_then(|name| parser.characters.get(name))
        .and_then(|character| character.target.clone());
    if previous.as_deref() == Some(target) {
        return;
    }
    if let Some(name) = character_name.as_ref() {
        if let Some(character) = parser.characters.get_mut(name) {
            character.target = Some(target.to_string());
            character
                .state_confidence
                .insert("target".to_string(), "inferred".to_string());
            character.last_updated_ms = Some(Local::now().timestamp_millis());
        }
    }
    push_parser_event(
        parser,
        "character.target.changed",
        character_name,
        message,
        "inferred",
        false,
        serde_json::json!({ "previous": previous, "target": target }),
    );
}

fn update_stance(
    parser: &mut ParserState,
    character_name: Option<String>,
    stance: &str,
    message: &str,
    correction: bool,
) {
    let previous = character_name.as_ref().and_then(|name| {
        parser
            .characters
            .get(name)
            .and_then(|character| character.stance.clone())
    });
    if previous.as_deref() == Some(stance) {
        return;
    }
    if let Some(name) = character_name.as_ref() {
        if let Some(character) = parser.characters.get_mut(name) {
            character.stance = Some(stance.to_string());
            character
                .state_confidence
                .insert("stance".to_string(), "confirmed".to_string());
            character.last_updated_ms = Some(Local::now().timestamp_millis());
        }
    }
    push_parser_event(
        parser,
        "character.stance.changed",
        character_name,
        message,
        "confirmed",
        correction,
        serde_json::json!({ "previous": previous, "stance": stance }),
    );
}

fn update_position(
    parser: &mut ParserState,
    character_name: Option<String>,
    position: &str,
    message: &str,
) {
    let position = position.trim().to_lowercase();
    let previous = character_name.as_ref().and_then(|name| {
        parser
            .characters
            .get(name)
            .and_then(|character| character.position.clone())
    });
    if previous.as_deref() == Some(position.as_str()) {
        return;
    }
    if let Some(name) = character_name.as_ref() {
        if let Some(character) = parser.characters.get_mut(name) {
            character.position = Some(position.clone());
            character
                .state_confidence
                .insert("position".to_string(), "confirmed".to_string());
            character.last_updated_ms = Some(Local::now().timestamp_millis());
        }
    }
    push_parser_event(
        parser,
        "character.position.changed",
        character_name,
        message,
        "confirmed",
        false,
        serde_json::json!({ "previous": previous, "position": position }),
    );
}

fn update_optional_bool(
    parser: &mut ParserState,
    character_name: Option<String>,
    event_type: &str,
    field: &str,
    value: bool,
    message: &str,
) {
    let previous = character_name
        .as_ref()
        .and_then(|name| parser.characters.get(name))
        .and_then(|character| match field {
            "busy" => character.busy,
            "stunned" => character.stunned,
            "combat" => character.combat,
            _ => None,
        });
    if previous == Some(value) {
        return;
    }
    if let Some(name) = character_name.as_ref() {
        if let Some(character) = parser.characters.get_mut(name) {
            match field {
                "busy" => character.busy = Some(value),
                "stunned" => character.stunned = Some(value),
                "combat" => character.combat = Some(value),
                _ => {}
            }
            character
                .state_confidence
                .insert(field.to_string(), "confirmed".to_string());
            character.last_updated_ms = Some(Local::now().timestamp_millis());
        }
    }
    push_parser_event(
        parser,
        event_type,
        character_name,
        message,
        "confirmed",
        false,
        serde_json::json!({ "previous": previous, "value": value }),
    );
}

fn update_condition(
    parser: &mut ParserState,
    character_name: Option<String>,
    field: &str,
    event_type: &str,
    value: &str,
    message: &str,
) {
    let previous = character_name
        .as_ref()
        .and_then(|name| parser.characters.get(name))
        .and_then(|character| match field {
            "fatigue_condition" => character.fatigue_condition.clone(),
            "wound_condition" => character.wound_condition.clone(),
            "satiation_condition" => character.satiation_condition.clone(),
            "hydration_condition" => character.hydration_condition.clone(),
            "encumbrance_condition" => character.encumbrance_condition.clone(),
            "combat_condition" => character.combat_condition.clone(),
            _ => None,
        });
    if previous.as_deref() == Some(value) {
        return;
    }
    if let Some(name) = character_name.as_ref() {
        if let Some(character) = parser.characters.get_mut(name) {
            match field {
                "fatigue_condition" => character.fatigue_condition = Some(value.to_string()),
                "wound_condition" => character.wound_condition = Some(value.to_string()),
                "satiation_condition" => character.satiation_condition = Some(value.to_string()),
                "hydration_condition" => character.hydration_condition = Some(value.to_string()),
                "encumbrance_condition" => character.encumbrance_condition = Some(value.to_string()),
                "combat_condition" => character.combat_condition = Some(value.to_string()),
                _ => {}
            }
            character
                .state_confidence
                .insert(field.to_string(), "confirmed".to_string());
            character.last_updated_ms = Some(Local::now().timestamp_millis());
        }
    }
    push_parser_event(
        parser,
        event_type,
        character_name,
        message,
        "confirmed",
        false,
        serde_json::json!({ "previous": previous, "value": value }),
    );
}

fn parse_incoming_text(app: &AppHandle, parser_state: &Arc<Mutex<ParserState>>, text: &str) {
    let (events, mut snapshot) = match parser_state.lock() {
        Ok(mut parser) => {
            process_input_chunk(&mut parser, text);
            let events = std::mem::take(&mut parser.unemitted_events);
            (events, parser_snapshot(&parser))
        }
        Err(_) => {
            let _ = app.emit("parser-error", "Could not lock parser state.");
            return;
        }
    };
    snapshot.events.clear();
    for event in events.into_iter().rev() {
        audit_event(
            app,
            &event.event_type,
            "parser",
            "Structured event parsed from incoming game text",
            None,
            serde_json::json!({
                "character": event.character,
                "confidence": event.confidence,
                "correction": event.correction,
                "message": event.message,
                "data": event.data
            }),
        );
        let _ = app.emit("parser-event", event);
    }
    let _ = app.emit("parser-snapshot", snapshot);
}

fn process_input_chunk(parser: &mut ParserState, text: &str) {
    parser.line_buffer.push_str(text);
    while let Some(delimiter) = parser
        .line_buffer
        .char_indices()
        .find_map(|(index, character)| matches!(character, '\r' | '\n').then_some(index))
    {
        let mut line: String = parser.line_buffer.drain(..=delimiter).collect();
        while parser.line_buffer.starts_with('\r') || parser.line_buffer.starts_with('\n') {
            parser.line_buffer.remove(0);
        }
        line.truncate(line.trim_end_matches(['\r', '\n']).len());
        process_game_line(parser, &line);
    }
}

fn set_parser_capture(app: &AppHandle, parser_state: &Arc<Mutex<ParserState>>, command: &str) {
    let command_name = command.trim().to_lowercase();
    let mut snapshot = match parser_state.lock() {
        Ok(mut parser) => {
            parser.pending_capture = match command_name.as_str() {
                "skills" | "stats" => Some(command_name.clone()),
                "condition" | "cond" => Some("condition".to_string()),
                "ih" | "inhand" => Some("inhand".to_string()),
                "iw" => Some("weight".to_string()),
                _ => None,
            };
            if parser.pending_capture.is_some() {
                parser.captured_response_lines.clear();
            }
            parser_snapshot(&parser)
        }
        Err(_) => {
            let _ = app.emit("parser-error", "Could not lock parser state to track command output.");
            audit_event(
                app,
                "parser.error",
                "parser",
                "Could not track command output",
                None,
                serde_json::json!({ "command": command.trim() }),
            );
            return;
        }
    };
    snapshot.events.clear();
    let _ = app.emit("parser-snapshot", snapshot);
}

fn record_command_send(
    app: &AppHandle,
    stream: &mut TcpStream,
    wire_text: &str,
    command: &str,
    source: &str,
    reason: &str,
) -> Result<String, String> {
    let command_id = next_command_id(Local::now().timestamp_millis());
    if let Err(error) = send_raw(stream, wire_text) {
        audit_event(
            app,
            "command.failed",
            source,
            reason,
            Some(command_id.clone()),
            serde_json::json!({ "command": command, "error": error }),
        );
        return Err(error);
    }
    audit_event(
        app,
        "command.sent",
        source,
        reason,
        Some(command_id.clone()),
        serde_json::json!({ "command": command }),
    );
    log_raw(app, "Send", wire_text, Some(command_id.clone()));
    Ok(command_id)
}

fn log_screen(text: &str) {
    let settings = logging_settings().lock().map(|value| value.clone()).unwrap_or_else(|_| default_logging_settings());
    if !settings.screen_enabled { return; }
    let directory = std::path::PathBuf::from(&settings.screen_folder);
    if fs::create_dir_all(&directory).is_err() { return; }
    let path = SCREEN_LOG_PATH.get_or_init(|| directory.join(format!("Iridine_ScreenLog_{}.log", Local::now().format("%Y-%m-%d_%H-%M-%S"))));
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        if settings.screen_timestamps { let _ = writeln!(file, "[{}] {}", Local::now().format("%Y-%m-%d %H:%M:%S"), text); }
        else { let _ = writeln!(file, "{}", text); }
    }
}

#[tauri::command]
fn save_logging_settings(settings: LoggingSettings) -> Result<(), String> {
    let directory = log_directory();
    fs::create_dir_all(&directory).map_err(|error| format!("Could not create log settings folder: {}", error))?;
    let json = serde_json::to_string_pretty(&settings).map_err(|error| error.to_string())?;
    fs::write(directory.join("logging-settings.json"), json).map_err(|error| error.to_string())?;
    *logging_settings().lock().map_err(|_| "Could not update logging settings.".to_string())? = settings;
    Ok(())
}

#[tauri::command]
fn get_logging_settings() -> LoggingSettings {
    logging_settings().lock().map(|value| value.clone()).unwrap_or_else(|_| default_logging_settings())
}

#[tauri::command]
fn append_screen_log(text: String) {
    log_screen(&text);
}

fn send_raw(stream: &mut TcpStream, text: &str) -> Result<(), String> {
    stream
        .write_all(text.as_bytes())
        .map_err(|error| format!("Could not send data: {}", error))?;

    stream
        .flush()
        .map_err(|error| format!("Could not flush data: {}", error))?;

    Ok(())
}

fn request_auth_key(username: &str, password: &str) -> Result<String, String> {
    let cookie_jar = Arc::new(Jar::default());

    let client = reqwest::blocking::Client::builder()
        .cookie_provider(cookie_jar.clone())
        .build()
        .map_err(|error| format!("Could not create HTTPS client: {}", error))?;

    let username_lower = username.to_lowercase();
    let login_url = reqwest::Url::parse("https://login.eternalcitygame.com/login.php")
        .map_err(|error| format!("Bad login URL: {}", error))?;

    let response = client
        .post(login_url.clone())
        .header("Cookie", "biscuit=test")
        .form(&[
            ("submit", "true"),
            ("uname", username_lower.as_str()),
            ("pwd", password),
        ])
        .send()
        .map_err(|error| format!("Could not request TEC auth key: {}", error))?;

    if !response.status().is_success() {
        return Err(format!("Login server returned HTTP {}", response.status()));
    }

    let cookie_header = cookie_jar
        .cookies(&login_url)
        .ok_or_else(|| "No cookies were saved from login response.".to_string())?;

    let cookie_text = cookie_header
        .to_str()
        .map_err(|error| format!("Could not read auth cookie: {}", error))?;

    for cookie_part in cookie_text.split(';') {
        let cookie_part = cookie_part.trim();

        if let Some(auth_key) = cookie_part.strip_prefix("pass=") {
            if !auth_key.is_empty() {
                return Ok(auth_key.to_string());
            }
        }
    }

    Err("Username or password incorrect, or TEC did not return an auth key.".to_string())
}

fn start_reader_thread(
    app: AppHandle,
    mut reader_stream: TcpStream,
    login_phase: Arc<Mutex<LoginPhase>>,
    parser: Arc<Mutex<ParserState>>,
) {
    thread::spawn(move || {
        let mut buffer = [0_u8; 4096];

        loop {
            match reader_stream.read(&mut buffer) {
                Ok(0) => {
                    if let Ok(mut phase) = login_phase.lock() {
                        *phase = LoginPhase::Disconnected;
                    }

                    emit_output(
                        &app,
                        "\nServer closed the connection.\n",
                        Some("command".to_string()),
                    );
                    break;
                }
                Ok(bytes_read) => {
                    let text = String::from_utf8_lossy(&buffer[..bytes_read]).to_string();

                    log_raw(&app, "Receive", &text, None);
                    parse_incoming_text(&app, &parser, &text);

                    emit_output(&app, text.clone(), None);

                    if text.contains("Login:") {
                        let authenticated = login_phase
                            .lock()
                            .map(|phase| *phase == LoginPhase::Authenticated)
                            .unwrap_or(false);

                        if !authenticated {
                            let handshake = format!("{}\n", SKOTOS_HANDSHAKE);
                            let _ = record_command_send(
                                &app,
                                &mut reader_stream,
                                &handshake,
                                SKOTOS_HANDSHAKE,
                                "app",
                                "TEC login handshake",
                            );

                            if let Ok(mut phase) = login_phase.lock() {
                                *phase = LoginPhase::WaitingForSecret;
                            }
                        }
                    }

                    if text.contains("SECRET NONE") {
                        if let Ok(mut phase) = login_phase.lock() {
                            *phase = LoginPhase::WaitingForUsername;
                        }

                        emit_output(
                            &app,
                            "\nPlease enter your username.\n",
                            Some("username".to_string()),
                        );
                    }

                    if text.contains("*** Login successful") {
                        if let Ok(mut phase) = login_phase.lock() {
                            *phase = LoginPhase::Authenticated;
                        }

                        emit_output(&app, "", Some("command".to_string()));
                    }
                }
                Err(error)
                    if error.kind() == ErrorKind::WouldBlock
                        || error.kind() == ErrorKind::TimedOut =>
                {
                    continue;
                }
                Err(error) => {
                    emit_output(
                        &app,
                        format!("\nRead error: {}\n", error),
                        Some("command".to_string()),
                    );
                    break;
                }
            }
        }
    });
}

#[tauri::command]
fn connect_to_game(
    app: AppHandle,
    state: tauri::State<ClientState>,
) -> Result<ConnectionStatus, String> {
    let mut stream_guard = state
        .stream
        .lock()
        .map_err(|_| "Could not lock connection state.".to_string())?;

    if stream_guard.is_some() {
        let phase = *state
            .login_phase
            .lock()
            .map_err(|_| "Could not lock login phase.".to_string())?;

        return Ok(ConnectionStatus {
            connected: true,
            host: GAME_HOST.to_string(),
            port: GAME_PORT,
            message: "Already connected.".to_string(),
            input_mode: input_mode_for_phase(phase),
        });
    }

    let address = format!("{}:{}", GAME_HOST, GAME_PORT);
    audit_event(
        &app,
        "connection.attempted",
        "app",
        "Client auto-connect requested",
        None,
        serde_json::json!({ "host": GAME_HOST, "port": GAME_PORT }),
    );

    match TcpStream::connect(&address) {
        Ok(stream) => {
            let _ = stream.set_nodelay(true);
            let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));

            let reader_stream = stream
                .try_clone()
                .map_err(|error| format!("Could not clone socket: {}", error))?;

            {
                let mut phase_guard = state
                    .login_phase
                    .lock()
                    .map_err(|_| "Could not lock login phase.".to_string())?;
                *phase_guard = LoginPhase::WaitingForSecret;
            }

            *stream_guard = Some(stream);

            start_reader_thread(
                app,
                reader_stream,
                state.login_phase.clone(),
                state.parser.clone(),
            );

            Ok(ConnectionStatus {
                connected: true,
                host: GAME_HOST.to_string(),
                port: GAME_PORT,
                message: format!("Connected to {}. Streaming server output.", address),
                input_mode: "command".to_string(),
            })
        }
        Err(error) => {
            audit_event(
                &app,
                "connection.failed",
                "app",
                "Could not connect to TEC",
                None,
                serde_json::json!({ "host": GAME_HOST, "port": GAME_PORT, "error": error.to_string() }),
            );
            let mut phase_guard = state
                .login_phase
                .lock()
                .map_err(|_| "Could not lock login phase.".to_string())?;
            *phase_guard = LoginPhase::Disconnected;

            Ok(ConnectionStatus {
                connected: false,
                host: GAME_HOST.to_string(),
                port: GAME_PORT,
                message: format!("Could not connect to {}: {}", address, error),
                input_mode: "command".to_string(),
            })
        }
    }
}

#[tauri::command]
fn get_connection_status(state: tauri::State<ClientState>) -> Result<ConnectionStatus, String> {
    let stream_guard = state
        .stream
        .lock()
        .map_err(|_| "Could not lock connection state.".to_string())?;

    let phase = *state
        .login_phase
        .lock()
        .map_err(|_| "Could not lock login phase.".to_string())?;

    Ok(ConnectionStatus {
        connected: stream_guard.is_some(),
        host: GAME_HOST.to_string(),
        port: GAME_PORT,
        message: if stream_guard.is_some() {
            "Connected.".to_string()
        } else {
            "Not connected.".to_string()
        },
        input_mode: input_mode_for_phase(phase),
    })
}

#[tauri::command]
fn send_command(
    app: AppHandle,
    command: String,
    source: Option<String>,
    reason: Option<String>,
    state: tauri::State<ClientState>,
) -> Result<CommandResult, String> {
    let mut stream_guard = state
        .stream
        .lock()
        .map_err(|_| "Could not lock connection state.".to_string())?;

    let phase = *state
        .login_phase
        .lock()
        .map_err(|_| "Could not lock login phase.".to_string())?;
    let source = source.as_deref().unwrap_or("user");
    let reason = reason.as_deref().unwrap_or("Command submitted in client");
    let stream = match stream_guard.as_mut() {
        Some(stream) => stream,
        None => {
            let error = "Not connected to the game server.";
            if phase != LoginPhase::WaitingForUsername
                && phase != LoginPhase::WaitingForPassword
            {
                let timestamp_ms = Local::now().timestamp_millis();
                let command_id = next_command_id(timestamp_ms);
                audit_event(
                    &app,
                    "command.failed",
                    source,
                    reason,
                    Some(command_id),
                    serde_json::json!({ "command": command.trim(), "error": error }),
                );
            }
            return Err(error.to_string());
        }
    };

    match phase {
        LoginPhase::WaitingForUsername => {
            let username = command.trim().to_lowercase();

            {
                let mut username_guard = state
                    .username
                    .lock()
                    .map_err(|_| "Could not lock username.".to_string())?;
                *username_guard = Some(username);
            }

            {
                let mut phase_guard = state
                    .login_phase
                    .lock()
                    .map_err(|_| "Could not lock login phase.".to_string())?;
                *phase_guard = LoginPhase::WaitingForPassword;
            }

            Ok(CommandResult {
                text: "Please enter your password.".to_string(),
                input_mode: "password".to_string(),
                echo_command: true,
                command_id: None,
            })
        }
        LoginPhase::WaitingForPassword => {
            let username = {
                let username_guard = state
                    .username
                    .lock()
                    .map_err(|_| "Could not lock username.".to_string())?;

                username_guard
                    .clone()
                    .ok_or_else(|| "Username missing. Please reconnect and try again.".to_string())?
            };

            let auth_key = match request_auth_key(&username, command.trim()) {
                Ok(auth_key) => auth_key,
                Err(error) => {
                    {
                        let mut username_guard = state
                            .username
                            .lock()
                            .map_err(|_| "Could not lock username.".to_string())?;
                        *username_guard = None;
                    }

                    {
                        let mut phase_guard = state
                            .login_phase
                            .lock()
                            .map_err(|_| "Could not lock login phase.".to_string())?;
                        *phase_guard = LoginPhase::WaitingForUsername;
                    }

                    return Err(format!("{} Please enter your username.", error));
                }
            };

            let hash_input = format!("{}{}NONE", username, auth_key);
            let login_hash = format!("{:x}", md5::compute(hash_input));

            let login_data = format!("USER {}\nSECRET NONE\nHASH {}\n", username, login_hash);
            if let Err(error) = send_raw(stream, &login_data) {
                audit_event(
                    &app,
                    "login.failed",
                    "app",
                    "Could not send authentication response",
                    None,
                    serde_json::json!({ "error": error }),
                );
                return Err(error);
            }
            audit_event(
                &app,
                "login.auth.sent",
                "app",
                "Authentication response sent",
                None,
                serde_json::json!({}),
            );
            log_raw(&app, "Send", &login_data, None);

            {
                let mut phase_guard = state
                    .login_phase
                    .lock()
                    .map_err(|_| "Could not lock login phase.".to_string())?;
                *phase_guard = LoginPhase::Authenticated;
            }

            Ok(CommandResult {
                text: "Login hash sent.".to_string(),
                input_mode: "command".to_string(),
                echo_command: false,
                command_id: None,
            })
        }
        _ => {
            let command_data = format!("{}\n", command);
            set_parser_capture(&app, &state.parser, command.trim());
            let command_id = match record_command_send(
                &app,
                stream,
                &command_data,
                command.trim(),
                source,
                reason,
            ) {
                Ok(command_id) => command_id,
                Err(error) => {
                    set_parser_capture(&app, &state.parser, "");
                    return Err(error);
                }
            };

            Ok(CommandResult {
                text: String::new(),
                input_mode: "command".to_string(),
                echo_command: true,
                command_id: Some(command_id),
            })
        }
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .manage(ClientState {
            stream: Arc::new(Mutex::new(None)),
            login_phase: Arc::new(Mutex::new(LoginPhase::Disconnected)),
            username: Arc::new(Mutex::new(None)),
            parser: Arc::new(Mutex::new(ParserState::default())),
        })
        .invoke_handler(tauri::generate_handler![
            connect_to_game,
            get_connection_status,
            send_command,
            save_logging_settings,
            get_logging_settings,
            append_screen_log,
            get_raw_history,
            get_audit_history,
            get_parser_snapshot,
            ask_local_ai,
            ensure_local_ai,
            chatgpt_status,
            chatgpt_disconnect,
            chatgpt_sign_in,
            ask_chatgpt
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_stats_into_per_character_state() {
        let mut parser = ParserState::default();
        process_input_chunk(
            &mut parser,
            "Character Sheet for Launrentinus\nName: Launrentinus Aelius                    Homeland: Altene\nHealth Points: 200/200   Fatigue: 27%        State: conscious\nPosition: standing\n",
        );

        let character = parser.characters.get("Launrentinus Aelius").unwrap();
        assert_eq!(character.health_current, Some(200));
        assert_eq!(character.health_max, Some(200));
        assert_eq!(character.fatigue_percent, Some(27));
        assert_eq!(character.position.as_deref(), Some("standing"));
        assert_eq!(parser.active_character.as_deref(), Some("Launrentinus Aelius"));

        process_input_chunk(
            &mut parser,
            "Character Sheet for Another\nName: Another Character                    Homeland: Altene\nHealth Points: 80/100   Fatigue: 64%\n",
        );
        assert_eq!(parser.characters.len(), 2);
        assert_eq!(
            parser.characters.get("Launrentinus Aelius").unwrap().health_current,
            Some(200)
        );
        assert_eq!(
            parser.characters.get("Another Character").unwrap().health_current,
            Some(80)
        );
    }

    #[test]
    fn buffers_fragmented_lines_and_parses_events() {
        let mut parser = ParserState::default();
        process_input_chunk(&mut parser, "Character Sheet for Launrentinus\r\nName: Launrentinus ");
        assert_eq!(parser.active_character, None);
        process_input_chunk(
            &mut parser,
            "Aelius                    Homeland: Altene\r\nYou will be busy for one more second.\r\n",
        );
        process_input_chunk(
            &mut parser,
            "You exploit a gap in its defenses, striking again! It suffers a major bruise.\r\nYou are no longer busy.\r\n",
        );

        let character = parser.characters.get("Launrentinus Aelius").unwrap();
        assert_eq!(character.busy, Some(false));
        assert!(parser.events.iter().any(|event| event.event_type == "character.busy.started"));
        assert!(parser.events.iter().any(|event| event.event_type == "character.busy.ended"));
        assert!(parser.events.iter().any(|event| event.event_type == "trait.cunning_opportunist"));
        assert!(parser.events.iter().any(|event| event.event_type == "combat.damage"));
    }

    #[test]
    fn identifies_confirmed_forced_stance_correction_and_attack_miss() {
        let mut parser = ParserState::default();
        process_input_chunk(
            &mut parser,
            "Character Sheet for Launrentinus\nName: Launrentinus Aelius\nCurrent combat posture: normal\nYou have been forced into a defensive combat posture.\n[Success: 5, Roll: 56] You swing at the rat but miss.\n",
        );

        assert_eq!(
            parser
                .characters
                .get("Launrentinus Aelius")
                .unwrap()
                .stance
                .as_deref(),
            Some("defensive")
        );
        assert!(parser.events.iter().any(|event| {
            event.event_type == "character.stance.changed" && event.correction
        }));
        assert!(parser.events.iter().any(|event| event.event_type == "combat.attack.miss"));
        assert_eq!(
            parser
                .characters
                .get("Launrentinus Aelius")
                .unwrap()
                .target
                .as_deref(),
            Some("rat")
        );
    }

    #[test]
    fn captures_raw_stats_response_for_inspection() {
        let mut parser = ParserState {
            pending_capture: Some("stats".to_string()),
            ..ParserState::default()
        };
        process_input_chunk(
            &mut parser,
            "stats\nName: Launrentinus Aelius                    Homeland: Altene\nHealth Points: 200/200   Fatigue: 27%\nYou are no longer busy.\n",
        );

        let character = parser.characters.get("Launrentinus Aelius").unwrap();
        assert!(character.stats_response.iter().any(|line| line.starts_with("Name:")));
        assert!(character.stats_response.iter().any(|line| line.starts_with("Health Points:")));
        assert_eq!(parser.pending_capture, None);
        assert_eq!(character.health_current, Some(200));
    }

    #[test]
    fn parses_cr_delimited_output_and_tracks_an_unidentified_character() {
        let mut parser = ParserState::default();
        process_input_chunk(
            &mut parser,
            "\u{1b}[32mYou will be busy for one more second.\u{1b}[0m\rYou are no longer busy.\r",
        );

        let character = parser
            .characters
            .get("Current character (unidentified)")
            .unwrap();
        assert_eq!(character.busy, Some(false));
        assert_eq!(character.state_confidence["identity"], "inferred");
        assert!(parser.events.iter().any(|event| event.event_type == "character.busy.started"));
        assert!(parser.events.iter().any(|event| event.event_type == "character.busy.ended"));
    }

    #[test]
    fn stats_identity_adopts_provisional_combat_state() {
        let mut parser = ParserState::default();
        process_input_chunk(
            &mut parser,
            "[Success: 5, Roll: 56] You pivot through a rotation, chopping into a gaunt grey rat but miss.\r",
        );
        process_input_chunk(
            &mut parser,
            "Name: Launrentinus Aelius                    Homeland: Altene\rHealth Points: 200/200   Fatigue: 27%\r",
        );

        assert!(!parser.characters.contains_key("Current character (unidentified)"));
        let character = parser.characters.get("Launrentinus Aelius").unwrap();
        assert_eq!(character.target.as_deref(), Some("gaunt grey rat"));
        assert_eq!(character.health_current, Some(200));
        assert_eq!(character.state_confidence["identity"], "confirmed");
    }

    #[test]
    fn skoot_eight_telemetry_updates_existing_character_state() {
        let mut parser = ParserState::default();
        process_input_chunk(
            &mut parser,
            "Name: Launrentinus Aelius                    Homeland: Altene\rSKOOT 8 Health,92\rSKOOT 8 Fatigue,99\rSKOOT 8 Fatigue,100\rSKOOT 8 Satiation,76\rSKOOT 8 Encumbrance,42\r",
        );

        let character = parser.characters.get("Launrentinus Aelius").unwrap();
        assert_eq!(character.health_current, None);
        assert_eq!(character.health_percent, Some(92));
        assert_eq!(character.fatigue_percent, Some(100));
        assert_eq!(character.satiation_status.as_deref(), Some("76"));
        assert_eq!(character.encumbrance_status.as_deref(), Some("42"));
        assert_eq!(
            parser
                .events
                .iter()
                .filter(|event| event.event_type == "character.fatigue.changed")
                .count(),
            2
        );
        assert_eq!(character.state_confidence["health_percent"], "confirmed");
        assert_eq!(character.state_confidence["fatigue_percent"], "confirmed");
    }

    #[test]
    fn parses_condition_messages_that_change_without_a_command() {
        let mut parser = ParserState::default();
        process_input_chunk(
            &mut parser,
            "Name: Launrentinus Aelius\rYou have assumed a berserk combat posture.\rYou are fighting with everything you have.\rYou are passive.\rYou are unwounded.\rYou feel well-rested.\rYou feel well-fed.\rYou feel extremely hydrated.\rYou are bearing a moderate load.\r",
        );
        {
            let character = parser.characters.get("Launrentinus Aelius").unwrap();
            assert_eq!(character.stance.as_deref(), Some("berserk"));
            assert_eq!(character.combat_condition.as_deref(), Some("passive"));
            assert_eq!(character.wound_condition.as_deref(), Some("unwounded"));
            assert_eq!(character.fatigue_condition.as_deref(), Some("well rested"));
            assert_eq!(character.satiation_condition.as_deref(), Some("well-fed"));
            assert_eq!(
                character.hydration_condition.as_deref(),
                Some("You feel extremely hydrated.")
            );
            assert_eq!(
                character.encumbrance_condition.as_deref(),
                Some("moderate load")
            );
        }
        process_input_chunk(&mut parser, "You feel thirsty.\rYou are bearing a heavy load.\r");
        let character = parser.characters.get("Launrentinus Aelius").unwrap();
        assert_eq!(
            character.hydration_condition.as_deref(),
            Some("You feel thirsty.")
        );
        assert_eq!(
            character.encumbrance_condition.as_deref(),
            Some("heavy load")
        );
    }

    #[test]
    fn parses_stats_load_and_paired_attribute_columns() {
        let mut parser = ParserState::default();
        process_input_chunk(
            &mut parser,
            "Name: Launrentinus Aelius                    Homeland: Altene\rLoad: 119 lbs.\rAttributes:\rAgility:    outstanding                Appearance: slightly below average\rCharisma:   average                    Dexterity:  exceptional\rEmpathy:    remarkable                 Endurance:  outstanding\rJudgement:  fairly good                Memory:     very good\rPerception: outstanding                Reasoning:  outstanding\rSpeed:      exceptional                Strength:   incredible\rWillpower:  exceptional\r",
        );
        let character = parser.characters.get("Launrentinus Aelius").unwrap();
        assert_eq!(character.load_lbs, Some(119));
        assert_eq!(character.attributes.len(), 13);
        assert_eq!(character.attributes["Agility"], "outstanding");
        assert_eq!(character.attributes["Appearance"], "slightly below average");
        assert_eq!(character.attributes["Dexterity"], "exceptional");
        assert_eq!(character.attributes["Willpower"], "exceptional");
        assert_eq!(
            character.state_confidence["attributes"],
            "confirmed"
        );
    }

    #[test]
    fn parses_iw_load_summary_and_ih_hands_and_wielded_items() {
        let mut parser = ParserState {
            active_character: Some("Launrentinus Aelius".to_string()),
            pending_capture: Some("inhand".to_string()),
            ..ParserState::default()
        };
        parser.characters.insert(
            "Launrentinus Aelius".to_string(),
            CharacterState {
                name: "Launrentinus Aelius".to_string(),
                ..CharacterState::default()
            },
        );
        process_input_chunk(
            &mut parser,
            "You are holding a keyring in your left hand and an iron shield in your right hand.\rYou are wielding a boison axe in your left hand.\rYou wield your iron shield with your right hand.\r",
        );
        let character = parser.characters.get("Launrentinus Aelius").unwrap();
        assert_eq!(character.held_items["left"], "a keyring");
        assert_eq!(character.held_items["right"], "an iron shield");
        assert_eq!(character.wielded_items["left"], "a boison axe");
        assert_eq!(character.wielded_items["right"], "your iron shield");
        assert_eq!(character.inhand_response.len(), 3);

        parser.pending_capture = Some("weight".to_string());
        parser.captured_response_lines.clear();
        process_input_chunk(
            &mut parser,
            "Total Current Load: Approx. 118 lbs.\rYou are bearing a moderate load.\r",
        );
        let character = parser.characters.get("Launrentinus Aelius").unwrap();
        assert_eq!(character.load_lbs, Some(118));
        assert_eq!(character.weight_response.len(), 2);
    }

    #[test]
    fn tracks_hand_state_from_wield_and_put_output_not_get_output() {
        let black_axe = "a finely crafted black walnut-hafted axe with a boar jawbone blade";
        let oak_axe = "a finely crafted oak-hafted axe with a wolf jawbone blade";
        let name = "Launrentinus Aelius";
        let mut parser = ParserState {
            active_character: Some(name.to_string()),
            ..ParserState::default()
        };
        parser.characters.insert(
            name.to_string(),
            CharacterState {
                name: name.to_string(),
                held_items: BTreeMap::from([
                    ("left".to_string(), black_axe.to_string()),
                    ("right".to_string(), oak_axe.to_string()),
                ]),
                ..CharacterState::default()
            },
        );

        process_input_chunk(
            &mut parser,
            &format!(
                "You wield {black_axe} in your left hand.\rYou wield your {oak_axe} with your right hand.\r"
            ),
        );
        process_input_chunk(
            &mut parser,
            &format!("You take {oak_axe} from a pale green leather backpack.\r"),
        );
        {
            let character = parser.characters.get(name).unwrap();
            assert_eq!(character.wielded_items["left"], black_axe);
            assert_eq!(character.wielded_items["right"], format!("your {oak_axe}"));
        }

        process_input_chunk(
            &mut parser,
            &format!(
                "You put {black_axe} in your pale green leather belt hoop.\rYou put {oak_axe} in your pale green leather backpack.\r"
            ),
        );
        let character = parser.characters.get(name).unwrap();
        assert!(character.wielded_items.is_empty());
        assert!(character.held_items.is_empty());
    }

    #[test]
    fn parses_skoot_nine_lighting_into_lighting_state() {
        let mut parser = ParserState::default();
        process_input_chunk(
            &mut parser,
            "Name: Launrentinus Aelius                    Homeland: Altene\rSKOOT 9 Lighting,47\r",
        );
        let character = parser.characters.get("Launrentinus Aelius").unwrap();
        assert_eq!(character.lighting.as_deref(), Some("47"));
        assert_eq!(character.state_confidence["lighting"], "confirmed");
        assert!(parser.events.iter().any(|event| {
            event.event_type == "character.lighting.changed"
                && event.data["value"] == "47"
        }));
    }

    #[test]
    fn parses_only_complete_skoot_lines_and_ignores_minimap_metrics() {
        let mut parser = ParserState::default();
        process_input_chunk(
            &mut parser,
            "Name: Launrentinus Aelius                    Homeland: Altene\rSKOOT 9 47\rSKOOT 8 Health,92\rSKOOT 6 room payload\rSKOOT 7 exit payload\rSKOOT 10 map payload\rSKOOT 9 48",
        );

        let character = parser.characters.get("Launrentinus Aelius").unwrap();
        assert_eq!(character.lighting.as_deref(), Some("47"));
        assert_eq!(character.health_percent, Some(92));
        assert_eq!(character.room, None);
        assert_eq!(character.state_confidence.get("lighting").map(String::as_str), Some("confirmed"));
        assert_eq!(
            parser.events.iter().filter(|event| event.event_type == "character.lighting.changed").count(),
            1
        );

        process_input_chunk(&mut parser, "\r");
        let character = parser.characters.get("Launrentinus Aelius").unwrap();
        assert_eq!(character.lighting.as_deref(), Some("48"));
        assert_eq!(
            parser.events.iter().filter(|event| event.event_type == "character.lighting.changed").count(),
            2
        );
    }

    #[test]
    fn parses_skoot_nine_numeric_delimiters_without_clamping() {
        for line in ["SKOOT 9 50", "SKOOT 9,50", "SKOOT 9:50", "SKOOT 9=50"] {
            assert_eq!(parse_skoot_metric(line), Some(("lighting", "50".to_string())));
        }
    }
}

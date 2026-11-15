use chrono::{DateTime, TimeZone};
use reqwest::cookie::{CookieStore, Jar};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, VecDeque},
    fs::{self, OpenOptions},
    io::{BufRead, BufReader, ErrorKind, Read, Write},
    net::{Shutdown, TcpStream},
    process::{Child, Command},
    sync::OnceLock,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::Duration,
};
use tauri::{AppHandle, Emitter, Manager};

mod sync;

thread_local! {
    // Set only by the log replay thread so parser code sees log time instead of wall-clock time.
    static CLOCK_OVERRIDE_MS: std::cell::Cell<Option<i64>> = const { std::cell::Cell::new(None) };
}

/// Drop-in for `chrono::Local` whose `now()` honours the replay clock on the current thread.
struct Local;

impl Local {
    fn now() -> DateTime<chrono::Local> {
        CLOCK_OVERRIDE_MS
            .with(|clock| clock.get())
            .and_then(|ms| chrono::Local.timestamp_millis_opt(ms).single())
            .unwrap_or_else(chrono::Local::now)
    }
}

struct ClockOverrideGuard;

impl ClockOverrideGuard {
    fn new() -> Self {
        Self
    }

    fn set(&self, ms: i64) {
        CLOCK_OVERRIDE_MS.with(|clock| clock.set(Some(ms)));
    }
}

impl Drop for ClockOverrideGuard {
    fn drop(&mut self) {
        CLOCK_OVERRIDE_MS.with(|clock| clock.set(None));
    }
}

const GAME_HOST: &str = "game.eternalcitygame.com";
const GAME_PORT: u16 = 6730;
const SKOTOS_HANDSHAKE: &str = "SKOTOS Zealous 0.7.12.2";
const CHATGPT_BRIDGE_PORT: u16 = 34685;

struct ClientState {
    stream: Arc<Mutex<Option<TcpStream>>>,
    connection_generation: Arc<AtomicU64>,
    login_phase: Arc<Mutex<LoginPhase>>,
    username: Arc<Mutex<Option<String>>>,
    parser: Arc<Mutex<ParserState>>,
}

#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct ActionOutcome {
    success: Option<u32>,
    roll: Option<u32>,
    hit: Option<bool>,
    action: Option<String>,
    damage: Vec<DamageOutcome>,
    crit: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    caused_bleeding: Option<bool>,
    caused_stun: bool,
    caused_knockdown: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    triggered_co: Option<bool>,
    broke_bone: bool,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DamageOutcome {
    damage: String,
    location: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ActionRecord {
    id: String,
    command_id: String,
    character: Option<String>,
    action_name: String,
    action_type: String,
    command: String,
    sent_at_ms: i64,
    busy_started_at_ms: Option<i64>,
    busy_ended_at_ms: Option<i64>,
    busy_duration_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    post_attack_momentum: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    skill_ranks: Option<u32>,
    outcome: ActionOutcome,
    #[serde(flatten)]
    state_before: ActionStateSnapshot,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fatigue_after: Option<u8>,
    events: Vec<String>,
    status: String,
}

#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct ActionStateSnapshot {
    encumbrance: Option<String>,
    fatigue: Option<u8>,
    health: Option<u8>,
    health_max: Option<u32>,
    health_points: Option<u32>,
    hydration_condition: Option<String>,
    lighting: Option<String>,
    position: Option<String>,
    satiation: Option<String>,
    stance: Option<String>,
    stunned: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    target: Option<String>,
    wielded_items: BTreeMap<String, String>,
}

#[derive(Clone)]
struct PendingCommand {
    command_id: String,
    command: String,
    character: Option<String>,
    sent_at_ms: i64,
    state_before: ActionStateSnapshot,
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
    offensive_color: Option<String>,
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
    handed: Option<String>,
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
    pending_command: Option<PendingCommand>,
    active_action: Option<ActionRecord>,
    action_updates: Vec<ActionRecord>,
    offensive_colors: BTreeMap<String, String>,
    dual_axes_momentum: Option<u8>,
    preceding_red_stun_message: Option<String>,
    preceding_player_stun_recovery: bool,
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
        .and_then(|client| client.get("http://127.0.0.1:11434/api/tags").send().ok())
        .map(|response| response.status().is_success())
        .unwrap_or(false)
}

#[tauri::command]
fn ensure_local_ai() -> Result<(), String> {
    if ollama_is_running() {
        return Ok(());
    }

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
    command
        .spawn()
        .map_err(|error| format!("Ollama is not installed or could not be started: {}", error))?;

    for _ in 0..80 {
        thread::sleep(Duration::from_millis(250));
        if ollama_is_running() {
            return Ok(());
        }
    }

    Err("Ollama was started but did not become available yet.".to_string())
}

#[tauri::command]
fn ask_local_ai_blocking(request: AiRequest) -> Result<String, String> {
    ensure_local_ai()?;
    let system = "You are the read-only Iridine Client Assistant. Analyze the supplied game screen, server traffic, and logs. Be concise and practical. You may explain events, summarize rooms, identify patterns, and calculate statistics from supplied data. You must not control the character, send game commands, execute scripts, or invent data that is not present in the supplied context.";
    let prompt = format!(
        "{}\n\nUSER QUESTION:\n{}\n\nCLIENT CONTEXT:\n{}",
        system, request.prompt, request.context
    );
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(180))
        .build()
        .map_err(|error| format!("Could not create local AI client: {}", error))?;
    let request_body = serde_json::json!({ "model": "qwen2.5:3b", "stream": false, "messages": [{ "role": "user", "content": prompt }] });
    let send_request = || {
        client
            .post("http://127.0.0.1:11434/api/chat")
            .json(&request_body)
            .send()
    };
    let response = match send_request() {
        Ok(response) => response,
        Err(first_error) => {
            ensure_local_ai()?;
            send_request().map_err(|second_error| {
                format!(
                    "Could not connect to Ollama after retry: {:?} (first attempt: {:?})",
                    second_error, first_error
                )
            })?
        }
    };

    if !response.status().is_success() {
        return Err(format!("Ollama returned HTTP {}", response.status()));
    }

    response
        .json::<OllamaResponse>()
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
    let _ = app.emit("game-output", ServerOutput { text, input_mode });
}

#[derive(Serialize, Clone)]
struct RawStreamEvent {
    id: u64,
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
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("USERPROFILE")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_default())
            .join("Documents")
            .join("Iridine Client")
            .join("Logs")
    }
    
    #[cfg(target_os = "linux")]
    {
        std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_default())
            .join(".local")
            .join("share")
            .join("iridine-client")
            .join("logs")
    }
    
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_default())
            .join("Library")
            .join("Application Support")
            .join("Iridine Client")
            .join("Logs")
    }
}

static RAW_LOG_PATH: OnceLock<std::path::PathBuf> = OnceLock::new();
static SCREEN_LOG_PATH: OnceLock<std::path::PathBuf> = OnceLock::new();
static RAW_HISTORY: OnceLock<Mutex<Vec<RawStreamEvent>>> = OnceLock::new();
static NEXT_RAW_STREAM_ID: AtomicU64 = AtomicU64::new(1);
static LOGGING_SETTINGS: OnceLock<Mutex<LoggingSettings>> = OnceLock::new();
static CHATGPT_BRIDGE: OnceLock<Mutex<Option<Child>>> = OnceLock::new();
static AUDIT_WRITE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static ACTION_WRITE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static ACTION_HISTORY_SNAPSHOT: OnceLock<Mutex<BTreeMap<String, (u64, Vec<ActionRecord>)>>> =
    OnceLock::new();
static NEXT_ACTION_SNAPSHOT_ID: AtomicU64 = AtomicU64::new(1);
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
    Ok(directory.join("audit-history.jsonl"))
}

fn legacy_audit_file_path(app: &AppHandle) -> Result<std::path::PathBuf, String> {
    let directory = app
        .path()
        .app_data_dir()
        .map_err(|error| format!("Could not locate application data folder: {}", error))?;
    Ok(directory.join("automation-history.jsonl"))
}

fn offensive_color_path(app: &AppHandle) -> Result<std::path::PathBuf, String> {
    let directory = app
        .path()
        .app_data_dir()
        .map_err(|error| format!("Could not locate application data folder: {}", error))?;
    Ok(directory.join("offensive-colors.json"))
}

fn is_valid_font_color(color: &str) -> bool {
    color.len() == 7
        && color.starts_with('#')
        && color[1..].bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn persist_offensive_colors(
    app: &AppHandle,
    colors: &BTreeMap<String, String>,
) -> Result<(), String> {
    let colors: BTreeMap<&String, &String> = colors
        .iter()
        .filter(|(name, color)| !name.trim().is_empty() && is_valid_font_color(color))
        .collect();
    if colors.is_empty() {
        return Ok(());
    }
    let path = offensive_color_path(app)?;
    let directory = path
        .parent()
        .ok_or_else(|| "Offensive color path has no parent folder.".to_string())?;
    fs::create_dir_all(directory)
        .map_err(|error| format!("Could not create application data folder: {}", error))?;
    let json = serde_json::to_vec_pretty(&colors)
        .map_err(|error| format!("Could not serialize offensive action colors: {}", error))?;
    fs::write(path, json)
        .map_err(|error| format!("Could not save offensive action color: {}", error))
}

fn automation_directory(app: &AppHandle, kind: &str) -> Result<std::path::PathBuf, String> {
    let directory = match kind {
        "scripts" => app
            .path()
            .document_dir()
            .map_err(|error| format!("Could not locate the Documents folder: {}", error))?
            .join("Iridine Client")
            .join("Automation")
            .join("Scripts"),
        "triggers" => {
            std::path::PathBuf::from(r"C:\Users\David\Documents\Iridine Client\Automation\Triggers")
        }
        _ => return Err("Automation item type must be scripts or triggers.".to_string()),
    };
    fs::create_dir_all(&directory)
        .map_err(|error| format!("Could not create automation folder: {}", error))?;
    Ok(directory)
}

fn automation_json_path(
    app: &AppHandle,
    kind: &str,
    selected_path: &str,
) -> Result<std::path::PathBuf, String> {
    automation_directory(app, kind)?;
    let path = std::path::PathBuf::from(selected_path);
    if !path.is_absolute()
        || !path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
    {
        return Err("Automation files must use the .json extension.".to_string());
    }
    let parent = path
        .parent()
        .ok_or_else(|| "Selected automation file has no parent folder.".to_string())?
        .canonicalize()
        .map_err(|error| format!("Could not resolve selected file folder: {}", error))?;
    Ok(parent.join(
        path.file_name()
            .ok_or_else(|| "Selected automation file has no file name.".to_string())?,
    ))
}

#[tauri::command]
fn get_automation_directory(app: AppHandle, kind: String) -> Result<String, String> {
    Ok(automation_directory(&app, &kind)?
        .to_string_lossy()
        .into_owned())
}

#[tauri::command]
fn read_automation_json(app: AppHandle, kind: String, path: String) -> Result<String, String> {
    let path = automation_json_path(&app, &kind, &path)?;
    fs::read_to_string(path).map_err(|error| format!("Could not read automation JSON: {}", error))
}

#[tauri::command]
fn write_automation_json(
    app: AppHandle,
    kind: String,
    path: String,
    contents: String,
) -> Result<(), String> {
    let path = automation_json_path(&app, &kind, &path)?;
    let json: serde_json::Value = serde_json::from_str(&contents)
        .map_err(|error| format!("Could not serialize automation JSON: {}", error))?;
    let pretty_json = serde_json::to_string_pretty(&json)
        .map_err(|error| format!("Could not format automation JSON: {}", error))?;
    fs::write(path, pretty_json)
        .map_err(|error| format!("Could not write automation JSON: {}", error))
}

fn is_combat_action_type(action_type: &str) -> bool {
    action_type.starts_with("combat.") || action_type.starts_with("dual_axes.")
}

fn is_combat_defense_action_type(action_type: &str) -> bool {
    action_type == "combat.defense"
}

fn is_noncombat_action_type(action_type: &str) -> bool {
    action_type.starts_with("noncombat.")
}

fn action_history_file_name(action_type: &str) -> &'static str {
    if is_combat_defense_action_type(action_type) {
        "combat-defensive.jsonl"
    } else if is_combat_action_type(action_type) {
        "combat-offensive.jsonl"
    } else if is_noncombat_action_type(action_type) {
        "noncombat.jsonl"
    } else {
        "action-history.jsonl"
    }
}

const ACTION_HISTORY_FILE_NAMES: [&str; 4] = [
    "combat-offensive.jsonl",
    "combat-defensive.jsonl",
    "noncombat.jsonl",
    "action-history.jsonl",
];

fn app_data_directory(app: &AppHandle) -> Result<std::path::PathBuf, String> {
    app.path()
        .app_data_dir()
        .map_err(|error| format!("Could not locate application data folder: {}", error))
}

fn write_action_record_to(
    directory: &std::path::Path,
    record: &ActionRecord,
) -> Result<(), String> {
    let _guard = ACTION_WRITE_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .map_err(|_| "Could not lock action history.".to_string())?;
    let path = directory.join(action_history_file_name(&record.action_type));
    fs::create_dir_all(directory)
        .map_err(|error| format!("Could not create action history folder: {}", error))?;
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|error| format!("Could not open action history: {}", error))?;
    let mut serialized = serde_json::to_vec(record)
        .map_err(|error| format!("Could not serialize action record: {}", error))?;
    serialized.push(b'\n');
    file.write_all(&serialized)
        .map_err(|error| format!("Could not write action record: {}", error))
}

fn write_action_record(app: &AppHandle, record: ActionRecord) -> Result<(), String> {
    write_action_record_to(&app_data_directory(app)?, &record)?;
    let _ = app.emit("action-record", record);
    Ok(())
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
    if !is_error_audit_event(event_type) {
        return;
    }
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

fn is_error_audit_event(event_type: &str) -> bool {
    event_type.ends_with(".error") || event_type.ends_with(".failed")
}

fn ensure_chatgpt_bridge() -> Result<(), String> {
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(2))
        .build()
        .map_err(|e| e.to_string())?;
    if client
        .get(format!("http://127.0.0.1:{}/status", CHATGPT_BRIDGE_PORT))
        .send()
        .map(|response| response.status().is_success())
        .unwrap_or(false)
    {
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
                .or_else(|| {
                    std::env::var_os("LOCALAPPDATA")
                        .map(std::path::PathBuf::from)
                        .map(|path| path.join("Programs").join("nodejs").join("node.exe"))
                        .filter(|path| path.exists())
                })
                .unwrap_or_else(|| std::path::PathBuf::from("node"));
            let mut command = Command::new(node_executable);
            command.arg(script).env(
                "IRIDINE_CHATGPT_BRIDGE_PORT",
                CHATGPT_BRIDGE_PORT.to_string(),
            );
            *guard = Some(
                command
                    .spawn()
                    .map_err(|error| format!("Could not start ChatGPT bridge: {}", error))?,
            );
        }
    }
    for _ in 0..20 {
        if client
            .get(format!("http://127.0.0.1:{}/status", CHATGPT_BRIDGE_PORT))
            .send()
            .is_ok()
        {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(100));
    }
    Err("ChatGPT bridge did not become available.".to_string())
}

fn chatgpt_bridge_request(
    path: &str,
    method: &str,
    payload: Option<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    ensure_chatgpt_bridge()?;
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(600))
        .build()
        .map_err(|e| e.to_string())?;
    let request = client.request(
        method
            .parse()
            .map_err(|e| format!("HTTP method error: {}", e))?,
        format!("http://127.0.0.1:{}{}", CHATGPT_BRIDGE_PORT, path),
    );
    let response = if let Some(value) = payload {
        request.json(&value).send()
    } else {
        request.send()
    }
    .map_err(|e| format!("ChatGPT bridge request failed: {}", e))?;
    let status = response.status();
    let value = response
        .json::<serde_json::Value>()
        .map_err(|e| e.to_string())?;
    if !status.is_success() {
        let message = value
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("ChatGPT request failed");
        return Err(format!("{} [bridge_status={}]", message, status));
    }
    Ok(value)
}

#[tauri::command]
fn chatgpt_status() -> Result<serde_json::Value, String> {
    chatgpt_bridge_request("/status", "GET", None)
}

#[tauri::command]
fn chatgpt_disconnect() -> Result<serde_json::Value, String> {
    chatgpt_bridge_request("/disconnect", "POST", None)
}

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
    let value = chatgpt_bridge_request(
        "/ask",
        "POST",
        Some(
            serde_json::json!({ "prompt": format!("{}\n\nCLIENT CONTEXT:\n{}", prompt, context), "instructions": "You are the read-only Iridine Client Assistant. Be concise. Analyze supplied game output and logs. Never control the character, send commands, or execute scripts." }),
        ),
    )?;
    value
        .get("text")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .ok_or_else(|| "ChatGPT returned no answer.".to_string())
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
    #[cfg(target_os = "windows")]
    {
        let root = std::env::var("USERPROFILE").unwrap_or_else(|_| "C:\\Users\\David".to_string());
        LoggingSettings {
            raw_enabled: false,
            screen_enabled: false,
            raw_timestamps: false,
            screen_timestamps: false,
            raw_folder: format!("{}\\Documents\\Iridine Client\\Logs\\Raw", root),
            screen_folder: format!("{}\\Documents\\Iridine Client\\Logs\\Screen", root),
        }
    }
    
    #[cfg(target_os = "linux")]
    {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/root".to_string());
        LoggingSettings {
            raw_enabled: false,
            screen_enabled: false,
            raw_timestamps: false,
            screen_timestamps: false,
            raw_folder: format!("{}/.local/share/iridine-client/logs/raw", home),
            screen_folder: format!("{}/.local/share/iridine-client/logs/screen", home),
        }
    }
    
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/Users/guest".to_string());
        LoggingSettings {
            raw_enabled: false,
            screen_enabled: false,
            raw_timestamps: false,
            screen_timestamps: false,
            raw_folder: format!("{}/Library/Application Support/Iridine Client/Logs/Raw", home),
            screen_folder: format!("{}/Library/Application Support/Iridine Client/Logs/Screen", home),
        }
    }
}

fn logging_settings() -> &'static Mutex<LoggingSettings> {
    LOGGING_SETTINGS.get_or_init(|| {
        let settings = fs::read_to_string(log_directory().join("logging-settings.json"))
            .ok()
            .and_then(|value| serde_json::from_str(&value).ok())
            .unwrap_or_else(default_logging_settings);
        Mutex::new(settings)
    })
}

fn log_raw(app: &AppHandle, direction: &str, text: &str, command_id: Option<String>) {
    let settings = logging_settings()
        .lock()
        .map(|value| value.clone())
        .unwrap_or_else(|_| default_logging_settings());
    let timestamp = Local::now();
    let timestamp_ms = timestamp.timestamp_millis();
    let event = RawStreamEvent {
        id: NEXT_RAW_STREAM_ID.fetch_add(1, Ordering::Relaxed),
        direction: direction.to_string(),
        text: text.to_string(),
        timestamp_ms,
        command_id: command_id.clone(),
    };
    RAW_HISTORY
        .get_or_init(|| Mutex::new(Vec::new()))
        .lock()
        .map(|mut history| {
            history.push(event.clone());
            let excess = history.len().saturating_sub(5000);
            if excess > 0 {
                history.drain(..excess);
            }
        })
        .ok();
    let _ = app.emit("raw-stream", event.clone());

    if !settings.raw_enabled {
        return;
    }

    let directory = log_directory();
    if fs::create_dir_all(&directory).is_ok() {
        let path = RAW_LOG_PATH.get_or_init(|| {
            let raw_directory = std::path::PathBuf::from(&settings.raw_folder);
            let _ = fs::create_dir_all(&raw_directory);
            raw_directory.join(format!(
                "Iridine_RawLog_{}.log",
                timestamp.format("%Y-%m-%d_%H-%M-%S")
            ))
        });
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
            if settings.raw_timestamps {
                let _ = writeln!(
                    file,
                    "[{}] {}\n{}",
                    timestamp.format("%Y-%m-%d %H:%M:%S%.3f"),
                    direction,
                    text
                );
            } else {
                let _ = writeln!(file, "{}\n{}", direction, text);
            }
        }
    }
}

#[tauri::command]
fn get_raw_history() -> Vec<RawStreamEvent> {
    RAW_HISTORY
        .get_or_init(|| Mutex::new(Vec::new()))
        .lock()
        .map(|history| history.clone())
        .unwrap_or_default()
}

#[tauri::command]
fn get_audit_history(app: AppHandle) -> Result<Vec<AuditEvent>, String> {
    let _guard = AUDIT_WRITE_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .map_err(|_| "Could not lock audit history.".to_string())?;
    let paths = [legacy_audit_file_path(&app)?, audit_file_path(&app)?];
    let mut events = VecDeque::with_capacity(2000);
    for path in paths {
        let file = match fs::File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(format!(
                    "Could not read audit history {}: {}",
                    path.display(),
                    error
                ));
            }
        };
        for (index, line) in BufReader::new(file).lines().enumerate() {
            let line = line.map_err(|error| {
                format!(
                    "Could not read audit history {} line {}: {}",
                    path.display(),
                    index + 1,
                    error
                )
            })?;
            let event = serde_json::from_str::<AuditEvent>(&line).map_err(|error| {
                format!(
                    "Could not parse audit history {} line {}: {}",
                    path.display(),
                    index + 1,
                    error
                )
            })?;
            if !is_error_audit_event(&event.event_type) {
                continue;
            }
            if events.len() == 2000 {
                events.pop_front();
            }
            events.push_back(event);
        }
    }
    Ok(events.into_iter().collect())
}

const MAX_ACTION_HISTORY_RECORDS: usize = 100_000;
const ACTION_HISTORY_BATCH_SIZE: usize = 500;

type ActionHistoryFileSnapshot = (std::path::PathBuf, fs::File, u64);

fn snapshot_action_history_files(
    directory: &std::path::Path,
) -> Result<Vec<ActionHistoryFileSnapshot>, String> {
    let _guard = ACTION_WRITE_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .map_err(|_| "Could not lock action history.".to_string())?;
    let mut files = Vec::new();
    for name in [
        "action-history.jsonl",
        "combat-offensive.jsonl",
        "combat-defensive.jsonl",
        "noncombat.jsonl",
    ] {
        let path = directory.join(name);
        let file = match fs::File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(format!("Could not read action history {}: {}", path.display(), error));
            }
        };
        let length = file
            .metadata()
            .map_err(|error| format!("Could not inspect action history {}: {}", path.display(), error))?
            .len();
        files.push((path, file, length));
    }
    Ok(files)
}

fn read_action_history_files(
    files: Vec<ActionHistoryFileSnapshot>,
) -> Result<Vec<ActionRecord>, String> {
    let mut latest = BTreeMap::new();
    for (path, file, length) in files {
        for (index, line) in BufReader::new(file.take(length)).lines().enumerate() {
            let line = line.map_err(|error| {
                format!(
                    "Could not read action history {} line {}: {}",
                    path.display(),
                    index + 1,
                    error
                )
            })?;
            // A torn last line (for example after a crash) must not hide the whole history.
            let Ok(record) = serde_json::from_str::<ActionRecord>(&line) else {
                eprintln!(
                    "Skipping unreadable action history {} line {}.",
                    path.display(),
                    index + 1
                );
                continue;
            };
            latest.insert(record.id.clone(), record);
        }
    }
    let mut records: Vec<_> = latest.into_values().collect();
    records.sort_by_key(|record| record.sent_at_ms);
    if records.len() > MAX_ACTION_HISTORY_RECORDS {
        records.drain(..records.len() - MAX_ACTION_HISTORY_RECORDS);
    }
    for record in &mut records {
        if is_combat_action_type(&record.action_type) {
            record.outcome.hit = combat_hit(record.outcome.success, record.outcome.roll);
        }
    }
    Ok(records)
}

fn read_action_history(directory: &std::path::Path) -> Result<Vec<ActionRecord>, String> {
    read_action_history_files(snapshot_action_history_files(directory)?)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ActionHistorySnapshotInfo {
    id: u64,
    count: usize,
}

#[tauri::command]
async fn begin_action_history_load(
    app: AppHandle,
    window: tauri::WebviewWindow,
) -> Result<ActionHistorySnapshotInfo, String> {
    let label = window.label().to_string();
    let directory = app_data_directory(&app)?;
    let records = tauri::async_runtime::spawn_blocking(move || read_action_history(&directory))
        .await
        .map_err(|error| format!("Action history loading failed: {}", error))??;
    let mut snapshot = ACTION_HISTORY_SNAPSHOT
        .get_or_init(|| Mutex::new(BTreeMap::new()))
        .lock()
        .map_err(|_| "Could not lock action history snapshot.".to_string())?;
    if app.get_webview_window(&label).is_none() {
        return Err("Window was closed during action history loading.".to_string());
    }
    let id = NEXT_ACTION_SNAPSHOT_ID.fetch_add(1, Ordering::Relaxed);
    let count = records.len();
    let old = snapshot.insert(label, (id, records));
    drop(snapshot);
    drop(old);
    Ok(ActionHistorySnapshotInfo { id, count })
}

#[tauri::command]
fn get_action_history_batch(id: u64, offset: usize) -> Result<Vec<ActionRecord>, String> {
    let snapshot = ACTION_HISTORY_SNAPSHOT
        .get_or_init(|| Mutex::new(BTreeMap::new()))
        .lock()
        .map_err(|_| "Could not lock action history snapshot.".to_string())?;
    let (_, records) = snapshot
        .values()
        .find(|(snapshot_id, _)| *snapshot_id == id)
        .ok_or_else(|| "Action history snapshot is no longer available.".to_string())?;
    if offset > records.len() {
        return Err("Action history batch offset is out of range.".to_string());
    }
    let end = records.len().min(offset.saturating_add(ACTION_HISTORY_BATCH_SIZE));
    Ok(records[offset..end].to_vec())
}

#[tauri::command]
async fn release_action_history_snapshot(id: u64) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let old = {
            let mut snapshot = ACTION_HISTORY_SNAPSHOT
                .get_or_init(|| Mutex::new(BTreeMap::new()))
                .lock()
                .map_err(|_| "Could not lock action history snapshot.".to_string())?;
            let label = snapshot
                .iter()
                .find_map(|(label, (snapshot_id, _))| (*snapshot_id == id).then(|| label.clone()));
            label.and_then(|label| snapshot.remove(&label))
        };
        drop(old);
        Ok(())
    })
    .await
    .map_err(|error| format!("Could not release action history snapshot: {}", error))?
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

fn action_state_snapshot(parser: &ParserState) -> ActionStateSnapshot {
    parser
        .active_character
        .as_ref()
        .and_then(|name| parser.characters.get(name))
        .map(|character| ActionStateSnapshot {
            encumbrance: character.encumbrance_status.clone(),
            fatigue: character.fatigue_percent,
            health: character.health_percent,
            health_max: character.health_max,
            health_points: character.health_current,
            hydration_condition: character.hydration_condition.clone(),
            lighting: character.lighting.clone(),
            position: character.position.clone(),
            satiation: character.satiation_status.clone(),
            stance: character.stance.clone(),
            stunned: character.stunned,
            target: character.target.clone(),
            wielded_items: character.wielded_items.clone(),
        })
        .unwrap_or_default()
}

fn is_wolfs_gyre_miss(lower: &str) -> bool {
    lower.contains("you pivot through a rotational chop at ")
        && lower.contains("but fail to connect")
}

fn classify_action_output(line: &str) -> Option<(&'static str, &'static str)> {
    let lower = line.to_lowercase();
    if lower.contains("you bring both your ")
        && lower.contains(" downward at ")
        && lower.contains(", but miss")
    {
        Some(("Dual Axes Twin Fangs", "dual_axes.twin_fangs"))
    } else if lower.contains("you pivot and jab the horn of your off-hand")
        && lower.contains(" at ")
        && lower.contains(", but miss")
    {
        Some((
            "Dual Axes Offhand Pivoting Jab",
            "dual_axes.offhand_pivoting_jab",
        ))
    } else if lower.contains("you pivot and chop with your")
        && lower.contains(" at ")
        && lower.contains(", but miss")
    {
        Some(("Dual Axes Offhand Chop", "dual_axes.offhand_chop"))
    } else if lower.contains("you drive the poll of your")
        && lower.contains(" forward at ")
        && lower.contains(", but miss")
    {
        Some(("Dual Axes Offhand Crush", "dual_axes.offhand_crush"))
    } else if lower.contains("you step forward to chop at ")
        && lower.contains(" with your ")
        && lower.contains(", but miss")
    {
        Some(("Dual Axes Wolf's Hew", "dual_axes.wolfs_hew"))
    } else if lower.contains("you chop at ")
        && lower.contains("'s weapon hand with your")
        && lower.contains(", but miss")
    {
        Some(("Dual Axes Hand Cleave", "dual_axes.hand_cleave"))
    } else if lower.contains("you swing your")
        && lower.contains(" into a rotating chop at ")
        && lower.contains(", but miss")
    {
        Some(("Dual Axes Rotating Chop", "dual_axes.rotating_chop"))
    } else if lower.contains("you step forward to strike ")
        && lower.contains(" with your ")
        && lower.contains(", but miss")
    {
        Some(("Dual Axes Harrowing", "dual_axes.harrowing"))
    } else if lower.contains("you sweep your")
        && lower.contains(" in a cleaving arc at ")
        && lower.contains(", but miss")
    {
        Some(("Dual Axes Sweeping Cleave", "dual_axes.sweeping_cleave"))
    } else if is_wolfs_gyre_miss(&lower) {
        Some(("Dual Axes Wolf's Gyre", "dual_axes.wolfs_gyre"))
    } else if lower.contains("you pivot through a complete rotation, chopping into") {
        Some(("Dual Axes Wolf's Gyre", "dual_axes.wolfs_gyre"))
    } else if lower.contains("rapid, alternating sequence of heavy chops") {
        Some(("Dual Axes Harrowing", "dual_axes.harrowing"))
    } else if lower.contains("snapping a vicious chop into") {
        Some(("Dual Axes Offhand Chop", "dual_axes.offhand_chop"))
    } else if lower.contains("pivot sharply on your lead foot") && lower.contains("top horn") {
        Some((
            "Dual Axes Offhand Pivoting Jab",
            "dual_axes.offhand_pivoting_jab",
        ))
    } else if lower.contains("driving a rotating chop") {
        Some(("Dual Axes Rotating Chop", "dual_axes.rotating_chop"))
    } else if lower.contains("slam the blunt poll") {
        Some(("Dual Axes Offhand Crush", "dual_axes.offhand_crush"))
    } else if lower.contains("sudden, erratic arc") || lower.contains("in an erratic arc") {
        Some(("Dual Axes Onslaught", "dual_axes.onslaught"))
    } else if lower.contains("heavy poll") && lower.contains("heavy smash") {
        Some(("Dual Axes Poll Smash", "dual_axes.poll_smash"))
    } else if lower.contains("low, wide cleaving arc") || lower.contains("low cleave") {
        Some(("Dual Axes Sweeping Cleave", "dual_axes.sweeping_cleave"))
    } else if lower.contains("heavy sundering chop") {
        Some(("Dual Axes Sundering Chop", "dual_axes.sundering_chop"))
    } else if lower.contains("bring them down like twin fangs") {
        Some(("Dual Axes Twin Fangs", "dual_axes.twin_fangs"))
    } else if lower.contains("chop the bearded edge of your")
        && lower.contains("levering hard against")
    {
        Some(("Dual Axes Hand Cleave", "dual_axes.hand_cleave"))
    } else if lower.contains("hacking strike from your") {
        Some(("Dual Axes Wolf's Hew", "dual_axes.wolfs_hew"))
    } else if lower.contains("you take up a menacing, rhythmic harrower's guard") {
        Some((
            "Dual Axes Harrower's Guard Stance",
            "dual_axes.harrowers_guard",
        ))
    } else {
        None
    }
}

fn make_action_record(
    pending: PendingCommand,
    action_name: &str,
    action_type: &str,
) -> ActionRecord {
    let is_defense = is_combat_defense_action_type(action_type);
    let mut outcome = ActionOutcome::default();
    if !is_defense {
        outcome.caused_bleeding = Some(false);
        outcome.triggered_co = Some(false);
    }
    ActionRecord {
        id: format!("action_{}", pending.command_id),
        command_id: pending.command_id,
        character: pending.character.clone(),
        action_name: action_name.to_string(),
        action_type: action_type.to_string(),
        command: pending.command,
        sent_at_ms: pending.sent_at_ms,
        busy_started_at_ms: None,
        busy_ended_at_ms: None,
        busy_duration_ms: None,
        post_attack_momentum: None,
        skill_ranks: None,
        outcome,
        state_before: pending.state_before,
        fatigue_after: None,
        events: vec!["command.sent".to_string()],
        status: "sent".to_string(),
    }
}

fn set_action_momentum(action: &mut ActionRecord, momentum: Option<u8>) {
    if action.action_type.starts_with("dual_axes.") {
        action.post_attack_momentum = momentum;
    }
}

fn begin_action_command(
    parser_state: &Arc<Mutex<ParserState>>,
    command_id: &str,
    command: &str,
) -> Result<(), String> {
    let mut parser = parser_state
        .lock()
        .map_err(|_| "Could not lock parser state to track action.".to_string())?;
    begin_action_command_in(&mut parser, command_id, command);
    Ok(())
}

fn begin_action_command_in(parser: &mut ParserState, command_id: &str, command: &str) {
    let timestamp_ms = Local::now().timestamp_millis();
    let pending = PendingCommand {
        command_id: command_id.to_string(),
        command: command.trim().to_string(),
        character: parser.active_character.clone(),
        sent_at_ms: timestamp_ms,
        state_before: action_state_snapshot(parser),
    };
    parser.pending_command = Some(pending);
}

fn parse_success_result(line: &str) -> Option<(u32, Option<u32>)> {
    // Matches \[Success: \d+, Roll: \d+\]; both numbers are required.
    let start = line.find("[Success:")?;
    let end = line[start..].find(']')? + start;
    let fields = line[start + "[Success:".len()..end].trim();
    let (success_text, roll_text) = fields.split_once(',')?;
    let success = success_text.trim().parse::<u32>().ok()?;
    let (label, value) = roll_text.split_once(':')?;
    if !label.trim().eq_ignore_ascii_case("roll") {
        return None;
    }
    let roll = value.trim().parse::<u32>().ok()?;
    Some((success, Some(roll)))
}

fn html_color_at_success(line: &str) -> Option<String> {
    let success_index = line.find("[Success:")?;
    let prefix = &line[..success_index];
    let lower_prefix = prefix.to_ascii_lowercase();
    let tag_start = lower_prefix.rfind("<font")?;
    let tag_end = line[tag_start..].find('>')? + tag_start;
    let tag = &line[tag_start..tag_end];
    let lower_tag = tag.to_ascii_lowercase();
    let color_index = lower_tag.find("color")? + "color".len();
    let attribute = tag.get(color_index..)?.trim_start();
    let value = attribute.strip_prefix('=')?.trim_start();
    let quote = value.chars().next()?;
    let color = if quote == '"' || quote == '\'' {
        let value = &value[quote.len_utf8()..];
        value.get(..value.find(quote)?)?
    } else {
        value
            .split(|character: char| character.is_whitespace() || character == '>')
            .next()?
    };
    (!color.is_empty()).then(|| color.to_ascii_lowercase())
}

fn action_result_kind(
    parser: &mut ParserState,
    source_line: &str,
    line: &str,
) -> Option<&'static str> {
    let (_, roll) = parse_success_result(line)?;
    let action_text = line
        .split_once(']')
        .map(|(_, action)| action.trim_start())
        .unwrap_or_default();
    let starts_with_you = action_text.to_ascii_lowercase().starts_with("you ");
    let active_character = parser.active_character.clone();
    if let Some(color) = html_color_at_success(source_line) {
        if starts_with_you && roll.is_some() {
            if let Some(name) = active_character.clone() {
                parser.offensive_colors.insert(name.clone(), color.clone());
                parser
                    .characters
                    .entry(name.clone())
                    .or_insert_with(|| CharacterState {
                        name: name.clone(),
                        ..CharacterState::default()
                    })
                    .offensive_color = Some(color.clone());
            }
        }
        let known_color = active_character.as_ref().and_then(|name| {
            parser
                .characters
                .get(name)
                .and_then(|character| character.offensive_color.as_ref())
                .or_else(|| parser.offensive_colors.get(name))
        });
        if known_color.is_some_and(|known_color| known_color == &color) {
            return Some("combat.offense");
        }
        if known_color.is_some_and(|offensive_color| offensive_color != &color) {
            return Some("combat.defense");
        }
        return None;
    }
    source_line.starts_with("[Success:").then_some("noncombat")
}

fn parse_damage_outcomes(line: &str) -> Vec<DamageOutcome> {
    let lower = line.to_ascii_lowercase();
    let mut outcomes = Vec::new();
    let mut search_from = 0;
    while search_from < line.len() {
        let next_a = lower[search_from..]
            .find("suffers a ")
            .map(|index| (search_from + index, "suffers a ".len()));
        let next_an = lower[search_from..]
            .find("suffers an ")
            .map(|index| (search_from + index, "suffers an ".len()));
        let Some((phrase_start, phrase_length)) = [next_a, next_an]
            .into_iter()
            .flatten()
            .min_by_key(|(index, _)| *index)
        else {
            break;
        };
        let start = phrase_start + phrase_length;
        let end_sentence = lower[start..]
            .find(['.', '!', '?'])
            .map(|index| start + index)
            .unwrap_or(line.len());
        let Some(to_index) = lower[start..end_sentence].find(" to ") else {
            search_from = start;
            continue;
        };
        let damage_end = start + to_index;
        let damage = line[start..damage_end].trim();
        let location_start = damage_end + " to ".len();
        let location = line[location_start..end_sentence]
            .trim()
            .trim_end_matches(['.', '!', '?'])
            .trim();
        let location = strip_location_article(location);
        if !damage.is_empty() {
            outcomes.push(DamageOutcome {
                damage: damage.to_string(),
                location: (!location.is_empty()).then(|| location.to_string()),
            });
        }
        search_from = end_sentence.saturating_add(1);
    }

    if outcomes.is_empty() {
        let mut start = 0;
        while let Some(relative_index) = lower[start..].find("absorb") {
            let index = start + relative_index;
            let sentence_start = lower[..index]
                .rfind(['.', '!', '?'])
                .map(|position| position + 1)
                .unwrap_or(0);
            let sentence_end = lower[index..]
                .find(['.', '!', '?'])
                .map(|position| index + position)
                .unwrap_or(line.len());
            let damage = line[sentence_start..sentence_end].trim();
            if !damage.is_empty() {
                outcomes.push(DamageOutcome {
                    damage: damage.to_string(),
                    location: None,
                });
            }
            start = sentence_end.saturating_add(1);
            if start >= line.len() {
                break;
            }
        }
    }
    outcomes
}

fn strip_location_article(location: &str) -> &str {
    [
        "his ", "her ", "its ", "their ", "your ", "the ", "a ", "an ",
    ]
    .iter()
    .find_map(|prefix| {
        location
            .get(..prefix.len())
            .filter(|start| start.eq_ignore_ascii_case(prefix))
            .map(|_| &location[prefix.len()..])
    })
    .unwrap_or(location)
}

fn is_cunning_opportunist_trigger(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    lower.contains("you hone in on an opening and land another strike!")
        || ["his", "her", "its", "their"]
            .iter()
            .any(|pronoun| lower.contains(&format!("you exploit a gap in {pronoun} defenses")))
}

fn html_font_color(line: &str) -> Option<String> {
    let lower = line.to_ascii_lowercase();
    let tag_start = lower.rfind("<font")?;
    let tag_end = line[tag_start..].find('>')? + tag_start;
    let tag = &line[tag_start..tag_end];
    let lower_tag = tag.to_ascii_lowercase();
    let color_index = lower_tag.find("color")? + "color".len();
    let attribute = tag.get(color_index..)?.trim_start();
    let value = attribute.strip_prefix('=')?.trim_start();
    let quote = value.chars().next()?;
    let color = if quote == '"' || quote == '\'' {
        let value = &value[quote.len_utf8()..];
        value.get(..value.find(quote)?)?
    } else {
        value
            .split(|character: char| character.is_whitespace() || character == '>')
            .next()?
    };
    (!color.is_empty()).then(|| color.to_ascii_lowercase())
}

fn red_stun_message(source_line: &str, line: &str) -> Option<String> {
    if html_font_color(source_line)?.as_str() != "#e12000" {
        return None;
    }
    let lower = line.to_ascii_lowercase();
    lower
        .contains(" is stunned!")
        .then(|| line.trim().to_string())
}

fn is_player_stun_recovery_message(source_line: &str, line: &str) -> bool {
    html_font_color(source_line).as_deref() == Some("#e12000")
        && line
            .trim()
            .eq_ignore_ascii_case("You are no longer stunned.")
}

fn indicates_bone_break(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    let break_phrases = [
        "a painful crack is heard",
        "something cracks!",
        "sound of cracking bones fills your ears",
        "you hear a gut-wrenching crack",
        "you hear something shatter!",
        "shattering it!",
        "you hear the sounds of bone shattering",
        "bone-shattering blow to",
        "shoulder joint shatters bones",
    ];
    let shatters_pronoun = lower.split("shattering ").skip(1).any(|remainder| {
        [
            "he", "him", "his", "she", "her", "it", "they", "them", "their",
        ]
        .iter()
        .any(|pronoun| {
            remainder
                .strip_prefix(pronoun)
                .and_then(|suffix| suffix.chars().next())
                .map_or(true, |character| !character.is_ascii_alphabetic())
        })
    });
    break_phrases.iter().any(|phrase| lower.contains(phrase)) || shatters_pronoun
}

fn combat_hit(success: Option<u32>, roll: Option<u32>) -> Option<bool> {
    success.zip(roll).map(|(success, roll)| roll > success)
}

fn update_action_outcome(
    action: &mut ActionRecord,
    line: &str,
    is_result_line: bool,
    preceding_red_stun_message: Option<&str>,
) {
    if line.contains("[Success:") && !is_result_line {
        return;
    }
    let lower = line.to_lowercase();
    if is_result_line {
        if let Some((success, roll)) = parse_success_result(line) {
            action.outcome.success = Some(success);
            action.outcome.roll = roll;
            if is_combat_action_type(&action.action_type) {
                action.outcome.hit = combat_hit(Some(success), roll);
            }
        }
        action.outcome.action = Some(line.trim().to_string());
        if is_combat_action_type(&action.action_type) {
            action.outcome.damage = parse_damage_outcomes(line);
        }
    }
    action.outcome.crit |= lower.contains("critical hit");
    if let Some(caused_bleeding) = action.outcome.caused_bleeding.as_mut() {
        *caused_bleeding |= lower.contains("bleed");
    }
    if is_result_line {
        action.outcome.caused_stun = action.action_type != "combat.defense"
            && is_combat_action_type(&action.action_type)
            && preceding_red_stun_message.is_some_and(|stun_message| {
                infer_combat_target(line)
                    .or_else(|| action.state_before.target.clone())
                    .is_some_and(|target| {
                        !target.trim().is_empty()
                            && stun_message.to_lowercase().contains(&target.to_lowercase())
                    })
            });
    }
    action.outcome.caused_knockdown |= lower.contains("knock")
        || lower.contains("knocks it sprawling")
        || lower.contains("to the ground");
    if let Some(triggered_co) = action.outcome.triggered_co.as_mut() {
        *triggered_co |= is_cunning_opportunist_trigger(line);
    }
    action.outcome.broke_bone |= is_result_line && indicates_bone_break(line);
}

fn ensure_action_for_result(
    parser: &mut ParserState,
    source_line: &str,
    line: &str,
    timestamp_ms: i64,
) -> Option<&'static str> {
    let Some(result_kind) = action_result_kind(parser, source_line, line) else {
        return None;
    };
    if result_kind == "noncombat" {
        if let Some(pending) = parser
            .pending_command
            .clone()
            .filter(|pending| timestamp_ms.saturating_sub(pending.sent_at_ms) <= 60_000)
        {
            let mut action =
                make_action_record(pending, "Unclassified Action", "action.unclassified");
            update_action_outcome(
                &mut action,
                line,
                true,
                parser.preceding_red_stun_message.as_deref(),
            );
            action.status = "result_received".to_string();
            parser.action_updates.push(action);
        }
        return Some(result_kind);
    }
    if result_kind == "combat.defense" {
        let pending = PendingCommand {
            command_id: next_command_id(timestamp_ms),
            command: parser
                .pending_command
                .as_ref()
                .map(|pending| pending.command.clone())
                .unwrap_or_else(|| "defense".to_string()),
            character: parser.active_character.clone(),
            sent_at_ms: timestamp_ms,
            state_before: action_state_snapshot(parser),
        };
        let mut action = make_action_record(pending, "Defensive Action", "combat.defense");
        action.state_before.target = None;
        update_action_outcome(
            &mut action,
            line,
            true,
            parser.preceding_red_stun_message.as_deref(),
        );
        action.outcome.caused_stun = parser.preceding_player_stun_recovery;
        action.status = "completed".to_string();
        parser.action_updates.push(action);
        return Some(result_kind);
    }
    let classified = (result_kind == "combat.offense")
        .then(|| classify_action_output(line))
        .flatten();
    let pending = parser
        .pending_command
        .clone()
        .filter(|pending| timestamp_ms.saturating_sub(pending.sent_at_ms) <= 60_000);
    if let Some(action) = parser.active_action.as_mut() {
        if pending
            .as_ref()
            .is_some_and(|pending| pending.command_id == action.command_id)
        {
            if let Some((action_name, action_type)) = classified {
                action.action_name = action_name.to_string();
                action.action_type = action_type.to_string();
            } else if action.action_type == "action.unclassified" {
                action.action_name = "Combat Action".to_string();
                action.action_type = "combat.unclassified".to_string();
            }
            parser.action_updates.push(action.clone());
            return Some(result_kind);
        }
    }
    if let Some(pending) = pending {
        let (name, kind) = classified.unwrap_or(("Combat Action", "combat.unclassified"));
        let mut action = make_action_record(pending, name, kind);
        set_action_momentum(&mut action, parser.dual_axes_momentum);
        if parser.active_action.is_some() {
            update_action_outcome(
                &mut action,
                line,
                true,
                parser.preceding_red_stun_message.as_deref(),
            );
            action.status = "result_received".to_string();
            parser.action_updates.push(action);
        } else {
            action.status = "result_received".to_string();
            // The success line is the game's "you are now busy"; the busy period starts here.
            action.busy_started_at_ms = Some(timestamp_ms);
            parser.active_action = Some(action.clone());
            parser.action_updates.push(action);
        }
    }
    Some(result_kind)
}

fn update_active_action_line(parser: &mut ParserState, parsed_line: &str, is_result_line: bool) {
    let synthetic_defense = is_result_line
        && parser
            .active_action
            .as_ref()
            .is_some_and(|action| action.command == "defense");
    let state_after = synthetic_defense.then(|| action_state_snapshot(parser));
    if let Some(action) = parser.active_action.as_mut() {
        update_action_outcome(
            action,
            parsed_line,
            is_result_line,
            parser.preceding_red_stun_message.as_deref(),
        );
        set_action_momentum(action, parser.dual_axes_momentum);
        if action.outcome.action.is_some() {
            action.skill_ranks = action
                .character
                .as_ref()
                .and_then(|name| parser.characters.get(name))
                .and_then(|character| character.skills.get(&action.action_name))
                .and_then(|rank| rank.parse::<u32>().ok());
        }
        if action.outcome.hit.is_some() {
            action.status = "result_received".to_string();
        }
        if synthetic_defense {
            if let Some(state_after) = state_after {
                action.fatigue_after = state_after.fatigue;
                if state_after.target.is_some() {
                    action.state_before.target = state_after.target;
                }
            }
            action.status = "completed".to_string();
        }
        parser.action_updates.push(action.clone());
    }
    if synthetic_defense {
        parser.active_action = None;
    }
}

fn update_dual_axes_momentum(parser: &mut ParserState, line: &str) {
    let lower = line.to_lowercase();
    let new_momentum = if lower
        .contains("you feel the weight of your axes settle into an alternating rhythm")
    {
        Some(1)
    } else if lower.contains("the heavy axe heads swing smoothly into a continuous rotation") {
        Some(2)
    } else if lower
        .contains("the rotational cadence quickens, your shoulders driving each recovery")
    {
        Some(3)
    } else if lower
        .contains("centrifugal force pulls your strikes forward in rapid, heavy succession")
    {
        Some(4)
    } else if lower.contains("your axes flow in a seamless, relentless cycle of momentum") {
        Some(5)
    } else if lower
        .contains("you exhaust the rotational momentum of your axes, settling back into balance")
    {
        Some(0)
    } else if lower.contains(
        "you channel the momentum of your axes into the strike, releasing the rotational build",
    ) {
        parser
            .dual_axes_momentum
            .map(|momentum| momentum.saturating_sub(2))
    } else if lower.contains("repeating your strike breaks the cadence, stalling your momentum") {
        parser.dual_axes_momentum
    } else {
        return;
    };
    parser.dual_axes_momentum = new_momentum;
    if let Some(action) = parser.active_action.as_mut() {
        set_action_momentum(action, new_momentum);
        parser.action_updates.push(action.clone());
    }
}

fn latest_action_updates(updates: Vec<ActionRecord>) -> Vec<ActionRecord> {
    let mut latest = BTreeMap::new();
    for record in updates {
        latest.insert(record.id.clone(), record);
    }
    let mut records: Vec<_> = latest.into_values().collect();
    records.sort_by_key(|record| record.sent_at_ms);
    records
}

fn take_action_updates(parser: &mut ParserState) -> Vec<ActionRecord> {
    latest_action_updates(std::mem::take(&mut parser.action_updates))
}

fn flush_action_updates(app: &AppHandle, parser_state: &Arc<Mutex<ParserState>>) {
    let updates = match parser_state.lock() {
        Ok(mut parser) => take_action_updates(&mut parser),
        Err(_) => {
            let _ = app.emit(
                "action-history-error",
                "Could not lock parser state to save action history.",
            );
            return;
        }
    };
    for record in updates {
        if let Err(error) = write_action_record(app, record) {
            eprintln!("Action history write failed: {}", error);
            let _ = app.emit("action-history-error", error);
        }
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
    let action_state_after =
        (event_type == "character.busy.ended").then(|| action_state_snapshot(parser));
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
    if let Some(action) = parser.active_action.as_mut() {
        if !action.events.iter().any(|existing| existing == event_type) {
            action.events.push(event_type.to_string());
        }
        if event_type == "character.busy.ended" {
            action.busy_ended_at_ms = Some(timestamp_ms);
            let start = action.busy_started_at_ms.unwrap_or(action.sent_at_ms);
            action.busy_duration_ms = Some(timestamp_ms.saturating_sub(start));
            if let Some(state_after) = action_state_after {
                action.fatigue_after = state_after.fatigue;
                if state_after.target.is_some() {
                    action.state_before.target = state_after.target;
                }
            }
            action.status = "completed".to_string();
        }
        parser.action_updates.push(action.clone());
    }
    if event_type == "character.busy.ended" {
        let completed_command_id = parser
            .active_action
            .as_ref()
            .map(|action| action.command_id.clone());
        parser.active_action = None;
        if parser
            .pending_command
            .as_ref()
            .zip(completed_command_id.as_ref())
            .is_some_and(|(pending, completed)| &pending.command_id == completed)
        {
            parser.pending_command = None;
        }
    }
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
            lower
                .find(&label)
                .map(|start| (start, start + label.len(), *attribute))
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

fn parse_skill_rank(line: &str) -> Option<(String, String)> {
    const RANK_DESCRIPTIONS: [&str; 10] = [
        "grand master",
        "novice",
        "capable",
        "learned",
        "familiar",
        "practiced",
        "outstanding",
        "expert",
        "master",
        "adept",
    ];
    let line = line.trim();
    for (start, character) in line.char_indices() {
        if !character.is_ascii_digit()
            || (start > 0
                && line[..start]
                    .chars()
                    .next_back()
                    .is_some_and(|previous| previous.is_ascii_digit()))
        {
            continue;
        }
        let end = line[start..]
            .find(|character: char| !character.is_ascii_digit())
            .map(|offset| start + offset)
            .unwrap_or(line.len());
        let suffix = line[end..].trim_start().to_ascii_lowercase();
        if !RANK_DESCRIPTIONS
            .iter()
            .any(|description| suffix.starts_with(description))
        {
            continue;
        }
        let name = line[..start]
            .trim()
            .trim_end_matches(|character: char| character.is_ascii_digit())
            .trim();
        if name.is_empty() || !name.chars().any(char::is_alphabetic) {
            return None;
        }
        return Some((name.to_string(), line[start..end].to_string()));
    }
    None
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
                if let Some(color) = parser.offensive_colors.remove(&previous) {
                    parser
                        .offensive_colors
                        .entry(name.trim().to_string())
                        .or_insert(color);
                }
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
    if let Some(color) = parser.offensive_colors.get(name.trim()).cloned() {
        if let Some(character) = parser.characters.get_mut(name.trim()) {
            character.offensive_color = Some(color);
        }
    }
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

fn parse_acquired_item(line: &str) -> Option<String> {
    let lower = line.to_ascii_lowercase();
    let prefix_length = if lower.starts_with("you take ") && !lower.starts_with("you take up ") {
        "you take ".len()
    } else if lower.starts_with("you get ") {
        "you get ".len()
    } else {
        return None;
    };
    let remainder = line[prefix_length..].trim();
    let item = remainder
        .split_once(" from ")
        .map(|(item, _)| item)
        .unwrap_or(remainder)
        .trim()
        .trim_end_matches(['.', '!', '?'])
        .trim();
    (!item.is_empty()).then(|| item.to_string())
}

fn parse_wielded_items(line: &str) -> Option<Vec<(String, String)>> {
    let lower = line.to_lowercase();
    let prefix_length = if lower.starts_with("you are wielding ") {
        "you are wielding ".len()
    } else if lower.starts_with("you wield ") {
        "you wield ".len()
    } else if lower.starts_with("you grab onto ") {
        "you grab onto ".len()
    } else {
        return None;
    };
    let remainder = &line[prefix_length..];
    let lower_remainder = &lower[prefix_length..];
    if let Some(index) = lower_remainder.find(" in both hands") {
        let item = remainder[..index].trim().trim_end_matches('.').to_string();
        return Some(vec![
            ("left".to_string(), item.clone()),
            ("right".to_string(), item),
        ]);
    }
    for (marker, hand) in [
        (" in your left hand", "left"),
        (" with your left hand", "left"),
        (" in your right hand", "right"),
        (" with your right hand", "right"),
    ] {
        if let Some(index) = lower_remainder.find(marker) {
            return Some(vec![(
                hand.to_string(),
                remainder[..index].trim().trim_end_matches('.').to_string(),
            )]);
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
        parser.preceding_red_stun_message = None;
        parser.preceding_player_stun_recovery = false;
        return;
    }
    let current_red_stun_message = red_stun_message(source_line, &line);
    let current_player_stun_recovery = is_player_stun_recovery_message(source_line, &line);
    let lower = line.to_lowercase();
    let now = Local::now().timestamp_millis();
    let action_result = if line.starts_with("[Success:") {
        ensure_action_for_result(parser, source_line, &line, now)
    } else {
        None
    };
    // Targets are collected only from offensive results, and before the action
    // record is updated so the recorded action sees the new target.
    let offense_target = (action_result == Some("combat.offense"))
        .then(|| infer_combat_target(&line))
        .flatten();
    if let Some(target) = offense_target.as_deref() {
        let character_name = parser.active_character.clone();
        update_target(parser, character_name, target, &line);
    }
    update_dual_axes_momentum(parser, &line);
    let updates_active_action = action_result == Some("combat.offense")
        && parser
            .active_action
            .as_ref()
            .zip(parser.pending_command.as_ref())
            .is_some_and(|(action, pending)| action.command_id == pending.command_id);
    update_active_action_line(parser, &line, updates_active_action);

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
            parser
                .characters
                .get(name)
                .and_then(|character| character.load_lbs)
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
                        character
                            .state_confidence
                            .insert("health_percent".to_string(), "confirmed".to_string());
                    }
                    "fatigue" => {
                        character.fatigue_percent = value.parse().ok();
                        character
                            .state_confidence
                            .insert("fatigue_percent".to_string(), "confirmed".to_string());
                    }
                    "satiation" => {
                        character.satiation_status = Some(value.clone());
                        character
                            .state_confidence
                            .insert("satiation".to_string(), "confirmed".to_string());
                    }
                    "encumbrance" => {
                        character.encumbrance_status = Some(value.clone());
                        character
                            .state_confidence
                            .insert("encumbrance".to_string(), "confirmed".to_string());
                    }
                    "lighting" => {
                        character.lighting = Some(value.clone());
                        character
                            .state_confidence
                            .insert("lighting".to_string(), "confirmed".to_string());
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
        parser.characters.insert(character.name.clone(), character);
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
        let capture_finished = lower.contains("you are no longer busy")
            || (capture == "stats"
                && lower.starts_with(
                    "to see a list of skills and actions your character knows, type: skills",
                ))
            || (capture == "skills"
                && lower.starts_with("for action syntax and use, type: skills"));
        if capture_finished {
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
                        character
                            .state_confidence
                            .insert(format!("{capture}_response"), "confirmed".to_string());
                        character.last_updated_ms = Some(now);
                    }
                }
            }
        }
    }

    if let Some((skill, rank)) = parse_skill_rank(&line) {
        let mut changed = serde_json::Map::new();
        if let Some(name) = character_name.as_ref() {
            if let Some(character) = parser.characters.get_mut(name) {
                if character.skills.get(&skill) != Some(&rank) {
                    character.skills.insert(skill.clone(), rank.clone());
                    changed.insert(skill, serde_json::json!(rank));
                    character
                        .state_confidence
                        .insert("skills".to_string(), "confirmed".to_string());
                    character.last_updated_ms = Some(now);
                }
            }
        }
        if !changed.is_empty() {
            push_parser_event(
                parser,
                "character.skills.changed",
                character_name.clone(),
                &line,
                "confirmed",
                false,
                serde_json::Value::Object(changed),
            );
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
    } else if let Some(item) = parse_acquired_item(&line) {
        if let Some(name) = character_name.as_ref() {
            if let Some(character) = parser.characters.get(name) {
                let primary_hand = character.handed.as_deref().unwrap_or("left");
                let off_hand = if primary_hand == "left" {
                    "right"
                } else {
                    "left"
                };
                let hand_is_occupied = |hand: &str| {
                    character
                        .wielded_items
                        .get(hand)
                        .or_else(|| character.held_items.get(hand))
                        .is_some_and(|item| !item.eq_ignore_ascii_case("nothing"))
                };
                let destination = if !hand_is_occupied(primary_hand) {
                    Some(primary_hand)
                } else if !hand_is_occupied(off_hand) {
                    Some(off_hand)
                } else {
                    None
                };
                if let Some(hand) = destination {
                    let mut held_items = character.held_items.clone();
                    held_items.insert(hand.to_string(), item);
                    update_held_items(parser, character_name.clone(), held_items, &line);
                }
            }
        }
    }

    if let Some((_, handed)) = line
        .split_once("Handed:")
        .or_else(|| line.split_once("handed:"))
    {
        let handed = handed
            .split_whitespace()
            .next()
            .map(str::to_ascii_lowercase)
            .filter(|handed| matches!(handed.as_str(), "left" | "right"));
        if let (Some(name), Some(handed)) = (character_name.as_ref(), handed) {
            let previous = parser
                .characters
                .get(name)
                .and_then(|character| character.handed.clone());
            if previous.as_deref() != Some(handed.as_str()) {
                if let Some(character) = parser.characters.get_mut(name) {
                    character.handed = Some(handed.clone());
                    character
                        .state_confidence
                        .insert("handed".to_string(), "confirmed".to_string());
                    character.last_updated_ms = Some(now);
                }
                push_parser_event(
                    parser,
                    "character.handed.changed",
                    character_name.clone(),
                    &line,
                    "confirmed",
                    false,
                    serde_json::json!({ "previous": previous, "handed": handed }),
                );
            }
        }
    }

    if let Some(items) = parse_wielded_items(&line) {
        let mut wielded = character_name
            .as_ref()
            .and_then(|name| parser.characters.get(name))
            .map(|character| character.wielded_items.clone())
            .unwrap_or_default();
        for (hand, item) in items {
            if item.is_empty() {
                wielded.remove(&hand);
            } else {
                wielded.insert(hand, item);
            }
        }
        update_wielded_items(parser, character_name.clone(), wielded, &line);
    } else if lower.starts_with("you put ") {
        let line_lower = line.to_lowercase();
        if let Some(name) = character_name.as_ref() {
            if let Some(character) = parser.characters.get(name) {
                let mut wielded = character.wielded_items.clone();
                wielded.retain(|_, item| {
                    let normalized = normalized_item_name(item);
                    normalized.is_empty() || !line_lower.contains(&normalized)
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
    } else if let Some(item) = lower
        .strip_prefix("you stop wielding ")
        .map(|_| &line["you stop wielding ".len()..])
    {
        let mut wielded = character_name
            .as_ref()
            .and_then(|name| parser.characters.get(name))
            .map(|character| character.wielded_items.clone())
            .unwrap_or_default();
        let item = normalized_item_name(item);
        wielded.retain(|_, existing| normalized_item_name(existing) != item);
        update_wielded_items(parser, character_name.clone(), wielded, &line);
    } else if lower.starts_with("you release ") && lower.contains(" with your off hand") {
        let item = line["you release ".len()..]
            .split_once(" with your off hand")
            .map(|(item, _)| normalized_item_name(item));
        let handed = character_name
            .as_ref()
            .and_then(|name| parser.characters.get(name))
            .and_then(|character| character.handed.as_deref());
        if let Some(item) = item {
            let off_hand = if handed == Some("left") {
                "right"
            } else {
                "left"
            };
            let mut wielded = character_name
                .as_ref()
                .and_then(|name| parser.characters.get(name))
                .map(|character| character.wielded_items.clone())
                .unwrap_or_default();
            if wielded
                .get(off_hand)
                .is_some_and(|existing| normalized_item_name(existing) == item)
            {
                wielded.remove(off_hand);
                update_wielded_items(parser, character_name.clone(), wielded, &line);
            }
        }
    } else if lower.starts_with("you sling ") && lower.contains(" onto your back") {
        let item = line["you sling ".len()..]
            .split_once(" across your shoulder")
            .or_else(|| line["you sling ".len()..].split_once(" onto your back"))
            .map(|(item, _)| normalized_item_name(item));
        if let Some(item) = item {
            let mut wielded = character_name
                .as_ref()
                .and_then(|name| parser.characters.get(name))
                .map(|character| character.wielded_items.clone())
                .unwrap_or_default();
            wielded.retain(|_, existing| normalized_item_name(existing) != item);
            update_wielded_items(parser, character_name.clone(), wielded, &line);
        }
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
        || (lower.contains("forced into")
            && lower.contains("defensive")
            && lower.contains("posture"))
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
        if parser.active_action.is_some() {
            push_parser_event(
                parser,
                "character.busy.ended",
                character_name.clone(),
                &line,
                "confirmed",
                false,
                serde_json::json!({ "value": false }),
            );
        }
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

    let is_condition_response = parser.pending_capture.as_deref() == Some("condition");
    if is_condition_response && lower.contains("you are unwounded") {
        update_condition(
            parser,
            character_name.clone(),
            "wound_condition",
            "character.wounds.condition",
            "unwounded",
            &line,
        );
    } else if is_condition_response
        && (lower.contains("you are wounded")
            || lower.contains("you are badly hurt")
            || lower.contains("you are about to die"))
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

    if is_cunning_opportunist_trigger(&line) {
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

    if !source_line.trim_start().starts_with("[Success:") {
        if let Some((success, Some(roll))) = parse_success_result(&line) {
            let hit = roll > success;
            let target = offense_target.clone();
            push_parser_event(
                parser,
                if hit {
                    "combat.attack.hit"
                } else {
                    "combat.attack.miss"
                },
                character_name.clone(),
                &line,
                "confirmed",
                false,
                serde_json::json!({
                    "success": success,
                    "roll": roll,
                    "hit": hit,
                    "target": target
                }),
            );
        }
    }
    parser.preceding_red_stun_message = current_red_stun_message;
    parser.preceding_player_stun_recovery = current_player_stun_recovery;
}

fn infer_combat_target(line: &str) -> Option<String> {
    let action = line
        .split_once(']')
        .map(|(_, action)| action.trim())
        .unwrap_or(line);
    let lower = action.to_ascii_lowercase();
    if !lower.contains("you ") {
        return None;
    }
    // The target is named in the opening sentence; later sentences describe
    // follow-up strikes and wounds and name body parts or other things.
    let sentence_end = action.find('!').unwrap_or(action.len());
    let sentence = &action[..sentence_end];
    let sentence_lower = &lower[..sentence_end];
    let start = [
        " into ", " at ", " toward ", " across ", " inside ", " kick ",
    ]
    .iter()
    .filter_map(|marker| {
        sentence_lower
            .find(marker)
            .map(|index| index + marker.len())
    })
    .min()?;
    let remainder = &sentence[start..];
    let remainder_lower = &sentence_lower[start..];
    let end = [
        " with ", " before ", " but ", " and ", " while ", " in the ", ",", ".", "'s",
    ]
    .iter()
    .filter_map(|delimiter| remainder_lower.find(delimiter))
    .min()
    .unwrap_or(remainder.len());
    let target = remainder[..end].trim();
    // "into a rotating chop at a <target>" and "the head of a <target>" name the
    // technique or a body part first; the target follows the last such marker.
    let target_lower = target.to_ascii_lowercase();
    let target = [
        " at ", " toward ", " into ", " across ", " inside ", " of a ", " of an ", " of the ",
    ]
    .iter()
    .filter_map(|marker| target_lower.rfind(marker).map(|index| index + marker.len()))
    .max()
    .map_or(target, |index| target[index..].trim());
    let target = target
        .strip_prefix("a ")
        .or_else(|| target.strip_prefix("an "))
        .or_else(|| target.strip_prefix("the "))
        .unwrap_or(target)
        .trim();
    let target_lower = target.to_ascii_lowercase();
    (!target.is_empty() && target_lower != "you" && !target_lower.starts_with("your "))
        .then(|| target.to_string())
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
                "encumbrance_condition" => {
                    character.encumbrance_condition = Some(value.to_string())
                }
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

struct IngestedText {
    events: Vec<ParserEvent>,
    action_updates: Vec<ActionRecord>,
    updated_offensive_colors: Option<BTreeMap<String, String>>,
    stats_capture_completed: bool,
}

// Single receive-path step shared by live play and log replay.
fn ingest_received_text(parser: &mut ParserState, text: &str) -> IngestedText {
    let previous_offensive_colors = parser.offensive_colors.clone();
    let stats_capture_active = parser.pending_capture.as_deref() == Some("stats");
    process_input_chunk(parser, text);
    let events = std::mem::take(&mut parser.unemitted_events);
    let action_updates = take_action_updates(parser);
    let updated_offensive_colors = (parser.offensive_colors != previous_offensive_colors)
        .then(|| parser.offensive_colors.clone());
    IngestedText {
        events,
        action_updates,
        updated_offensive_colors,
        stats_capture_completed: stats_capture_active && parser.pending_capture.is_none(),
    }
}

fn parse_incoming_text(
    app: &AppHandle,
    parser_state: &Arc<Mutex<ParserState>>,
    text: &str,
) -> bool {
    let (ingested, mut snapshot) = match parser_state.lock() {
        Ok(mut parser) => {
            let ingested = ingest_received_text(&mut parser, text);
            (ingested, parser_snapshot(&parser))
        }
        Err(_) => {
            let _ = app.emit("parser-error", "Could not lock parser state.");
            return false;
        }
    };
    let IngestedText {
        events,
        action_updates,
        updated_offensive_colors,
        stats_capture_completed,
    } = ingested;
    snapshot.events.clear();
    if let Some(colors) = updated_offensive_colors {
        if let Err(error) = persist_offensive_colors(app, &colors) {
            eprintln!("Could not save offensive action color: {}", error);
            let _ = app.emit("parser-error", error);
        }
    }
    for record in action_updates {
        if let Err(error) = write_action_record(app, record) {
            eprintln!("Action history write failed: {}", error);
            let _ = app.emit("action-history-error", error);
        }
    }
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
                "data": event.data
            }),
        );
        let _ = app.emit("parser-event", event);
    }
    let _ = app.emit("parser-snapshot", snapshot);
    stats_capture_completed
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

fn apply_parser_capture(parser: &mut ParserState, command: &str) {
    let command_name = command.trim().to_lowercase();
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
}

fn set_parser_capture(app: &AppHandle, parser_state: &Arc<Mutex<ParserState>>, command: &str) {
    let mut snapshot = match parser_state.lock() {
        Ok(mut parser) => {
            apply_parser_capture(&mut parser, command);
            parser_snapshot(&parser)
        }
        Err(_) => {
            let _ = app.emit(
                "parser-error",
                "Could not lock parser state to track command output.",
            );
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

fn request_queued_game_command(app: &AppHandle, command: &str, reason: &str) {
    if let Err(error) = app.emit(
        "client-command-request",
        serde_json::json!({
            "command": command,
            "source": "app",
            "reason": reason
        }),
    ) {
        let message = format!("Could not queue automatic {} command: {}", command, error);
        eprintln!("{}", message);
        audit_event(
            app,
            "command.failed",
            "app",
            reason,
            None,
            serde_json::json!({ "command": command, "error": message }),
        );
        emit_output(app, format!("\n{}\n", message), Some("command".to_string()));
    }
}

fn log_screen(text: &str) {
    let settings = logging_settings()
        .lock()
        .map(|value| value.clone())
        .unwrap_or_else(|_| default_logging_settings());
    if !settings.screen_enabled {
        return;
    }
    let directory = std::path::PathBuf::from(&settings.screen_folder);
    if fs::create_dir_all(&directory).is_err() {
        return;
    }
    let path = SCREEN_LOG_PATH.get_or_init(|| {
        directory.join(format!(
            "Iridine_ScreenLog_{}.log",
            Local::now().format("%Y-%m-%d_%H-%M-%S")
        ))
    });
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        if settings.screen_timestamps {
            let _ = writeln!(
                file,
                "[{}] {}",
                Local::now().format("%Y-%m-%d %H:%M:%S"),
                text
            );
        } else {
            let _ = writeln!(file, "{}", text);
        }
    }
}

#[tauri::command]
fn save_logging_settings(settings: LoggingSettings) -> Result<(), String> {
    let directory = log_directory();
    fs::create_dir_all(&directory)
        .map_err(|error| format!("Could not create log settings folder: {}", error))?;
    let json = serde_json::to_string_pretty(&settings).map_err(|error| error.to_string())?;
    fs::write(directory.join("logging-settings.json"), json).map_err(|error| error.to_string())?;
    *logging_settings()
        .lock()
        .map_err(|_| "Could not update logging settings.".to_string())? = settings;
    Ok(())
}

#[tauri::command]
fn get_logging_settings() -> LoggingSettings {
    logging_settings()
        .lock()
        .map(|value| value.clone())
        .unwrap_or_else(|_| default_logging_settings())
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

fn contains_login_success(buffer: &mut String, text: &str) -> bool {
    const LOGIN_MARKER: &str = "<center>*** login successful";

    buffer.push_str(text);
    if buffer.to_ascii_lowercase().contains(LOGIN_MARKER) {
        buffer.clear();
        return true;
    }

    *buffer = buffer
        .chars()
        .rev()
        .take(LOGIN_MARKER.chars().count() - 1)
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    false
}

fn should_request_character_stats(login_success_count: &mut usize) -> bool {
    *login_success_count += 1;
    *login_success_count == 2
}

fn start_reader_thread(
    app: AppHandle,
    mut reader_stream: TcpStream,
    stream: Arc<Mutex<Option<TcpStream>>>,
    connection_generation: Arc<AtomicU64>,
    generation: u64,
    login_phase: Arc<Mutex<LoginPhase>>,
    parser: Arc<Mutex<ParserState>>,
) {
    // The raw log shows the server holds output until it receives client data (a 27s
    // gap ended the instant a command was sent). A telnet NOP nudges it while idle.
    if let Ok(mut nudge_stream) = reader_stream.try_clone() {
        let nudge_generation = connection_generation.clone();
        thread::spawn(move || {
            while nudge_generation.load(Ordering::SeqCst) == generation {
                thread::sleep(Duration::from_millis(750));
                if nudge_stream.write_all(&[0xFF, 0xF1]).is_err() {
                    break;
                }
            }
        });
    }

    thread::spawn(move || {
        let mut buffer = [0_u8; 4096];
        let mut stats_requested = false;
        let mut skills_requested = false;
        let mut login_success_count = 0;
        let mut login_detection_buffer = String::new();

        loop {
            if connection_generation.load(Ordering::SeqCst) != generation {
                break;
            }

            match reader_stream.read(&mut buffer) {
                Ok(0) => {
                    if finish_reader_connection(
                        generation,
                        &connection_generation,
                        &stream,
                        &login_phase,
                    ) {
                        emit_output(
                            &app,
                            "\nServer closed the connection.\n",
                            Some("command".to_string()),
                        );
                    }
                    break;
                }
                Ok(bytes_read) => {
                    if connection_generation.load(Ordering::SeqCst) != generation {
                        break;
                    }
                    let text = String::from_utf8_lossy(&buffer[..bytes_read]).to_string();

                    log_raw(&app, "Receive", &text, None);
                    let stats_capture_completed = parse_incoming_text(&app, &parser, &text);

                    emit_output(&app, text.clone(), None);

                    if stats_capture_completed && stats_requested && !skills_requested {
                        skills_requested = true;
                        request_queued_game_command(
                            &app,
                            "skills",
                            "Load character skills after login",
                        );
                    }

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

                    if contains_login_success(&mut login_detection_buffer, &text) {
                        if let Ok(mut phase) = login_phase.lock() {
                            *phase = LoginPhase::Authenticated;
                        }

                        emit_output(&app, "", Some("command".to_string()));

                        if !stats_requested
                            && should_request_character_stats(&mut login_success_count)
                        {
                            stats_requested = true;
                            // The game rejects stats until its world-entry transition has settled.
                            thread::sleep(Duration::from_secs(1));
                            if connection_generation.load(Ordering::SeqCst) != generation {
                                break;
                            }
                            request_queued_game_command(
                                &app,
                                "stats",
                                "Load character state after login",
                            );
                        }
                    }
                }
                Err(error)
                    if error.kind() == ErrorKind::WouldBlock
                        || error.kind() == ErrorKind::TimedOut =>
                {
                    continue;
                }
                Err(error) => {
                    if finish_reader_connection(
                        generation,
                        &connection_generation,
                        &stream,
                        &login_phase,
                    ) {
                        emit_output(
                            &app,
                            format!("\nRead error: {}\n", error),
                            Some("command".to_string()),
                        );
                    }
                    break;
                }
            }
        }
    });
}

fn finish_reader_connection(
    generation: u64,
    connection_generation: &AtomicU64,
    stream: &Mutex<Option<TcpStream>>,
    login_phase: &Mutex<LoginPhase>,
) -> bool {
    let Ok(mut stream) = stream.lock() else {
        eprintln!("Could not lock connection state after reader stopped.");
        return false;
    };
    if connection_generation.load(Ordering::SeqCst) != generation {
        return false;
    }
    let Ok(mut phase) = login_phase.lock() else {
        eprintln!("Could not lock login phase after reader stopped.");
        return false;
    };

    *stream = None;
    *phase = LoginPhase::Disconnected;
    true
}

#[tauri::command]
fn connect_to_game(
    app: AppHandle,
    state: tauri::State<ClientState>,
) -> Result<ConnectionStatus, String> {
    if REPLAY_RUNNING.load(Ordering::SeqCst) {
        return Err(
            "Wait for the action history log replay to finish before connecting.".to_string(),
        );
    }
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
            // No read timeout: on Windows a timed-out recv leaves the socket state
            // indeterminate and can drop data after idle periods. Disconnect uses
            // shutdown() to wake the blocking reader.
            // Keep idle connections alive through NAT/firewall idle timeouts.
            let keepalive = socket2::TcpKeepalive::new()
                .with_time(Duration::from_secs(30))
                .with_interval(Duration::from_secs(15));
            let _ = socket2::SockRef::from(&stream).set_tcp_keepalive(&keepalive);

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

            let generation = state
                .connection_generation
                .fetch_add(1, Ordering::SeqCst)
                .wrapping_add(1);
            *stream_guard = Some(stream);

            start_reader_thread(
                app,
                reader_stream,
                state.stream.clone(),
                state.connection_generation.clone(),
                generation,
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
fn reconnect_to_game(
    app: AppHandle,
    state: tauri::State<ClientState>,
) -> Result<ConnectionStatus, String> {
    state.connection_generation.fetch_add(1, Ordering::SeqCst);
    {
        let mut stream_guard = state
            .stream
            .lock()
            .map_err(|_| "Could not lock connection state.".to_string())?;
        if let Some(stream) = stream_guard.take() {
            let _ = stream.shutdown(Shutdown::Both);
        }
        let mut phase_guard = state
            .login_phase
            .lock()
            .map_err(|_| "Could not lock login phase.".to_string())?;
        *phase_guard = LoginPhase::Disconnected;
    }
    {
        let mut username_guard = state
            .username
            .lock()
            .map_err(|_| "Could not lock username.".to_string())?;
        *username_guard = None;
    }

    let mut status = connect_to_game(app, state)?;
    status.message = format!("Reconnect attempt: {}", status.message);
    Ok(status)
}

#[tauri::command]
fn disconnect_from_game(state: tauri::State<ClientState>) -> Result<ConnectionStatus, String> {
    // Bumping the generation makes the reader thread discard its stale socket quietly.
    state.connection_generation.fetch_add(1, Ordering::SeqCst);
    {
        let mut stream_guard = state
            .stream
            .lock()
            .map_err(|_| "Could not lock connection state.".to_string())?;
        if let Some(stream) = stream_guard.take() {
            let _ = stream.shutdown(Shutdown::Both);
        }
        let mut phase_guard = state
            .login_phase
            .lock()
            .map_err(|_| "Could not lock login phase.".to_string())?;
        *phase_guard = LoginPhase::Disconnected;
    }
    *state
        .username
        .lock()
        .map_err(|_| "Could not lock username.".to_string())? = None;
    Ok(ConnectionStatus {
        connected: false,
        host: GAME_HOST.to_string(),
        port: GAME_PORT,
        message: "Disconnected.".to_string(),
        input_mode: "command".to_string(),
    })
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
            if phase != LoginPhase::WaitingForUsername && phase != LoginPhase::WaitingForPassword {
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

                username_guard.clone().ok_or_else(|| {
                    "Username missing. Please reconnect and try again.".to_string()
                })?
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
            if let Err(error) = begin_action_command(&state.parser, &command_id, command.trim()) {
                eprintln!("Could not track sent action: {}", error);
                let _ = app.emit("action-history-error", error.clone());
                audit_event(
                    &app,
                    "action.history.error",
                    "parser",
                    "Could not start action record",
                    Some(command_id.clone()),
                    serde_json::json!({ "command": command.trim(), "error": error }),
                );
            } else {
                flush_action_updates(&app, &state.parser);
            }

            Ok(CommandResult {
                text: String::new(),
                input_mode: "command".to_string(),
                echo_command: true,
                command_id: Some(command_id),
            })
        }
    }
}

static REPLAY_RUNNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[derive(Clone, Copy, Debug, PartialEq)]
enum RawLogDirection {
    Receive,
    Send,
}

#[derive(Debug, PartialEq)]
struct RawLogEntry {
    timestamp_ms: i64,
    direction: RawLogDirection,
    text: String,
}

enum RawLogHeader {
    Valid(i64, RawLogDirection),
    // Logs written without timestamps use a bare "Receive" / "Send" header line.
    Bare(RawLogDirection),
    // Looks like a header but is damaged (the live logger can interleave concurrent writes).
    Malformed,
    NotHeader,
}

fn parse_raw_log_header(line: &str) -> RawLogHeader {
    let trimmed = line.trim_end_matches(['\r', '\n']);
    match trimmed {
        "Receive" => return RawLogHeader::Bare(RawLogDirection::Receive),
        "Send" => return RawLogHeader::Bare(RawLogDirection::Send),
        _ => {}
    }
    let (bracketed, rest) = match trimmed.strip_prefix('[') {
        Some(rest) => (true, rest),
        None => (false, trimmed),
    };
    let Some(stamp) = rest.get(..23) else {
        return RawLogHeader::NotHeader;
    };
    let Ok(naive) = chrono::NaiveDateTime::parse_from_str(stamp, "%Y-%m-%d %H:%M:%S%.3f") else {
        return RawLogHeader::NotHeader;
    };
    let Some(tail) = rest[23..].strip_prefix(']') else {
        return RawLogHeader::NotHeader;
    };
    let direction = match tail {
        " Receive" => Some(RawLogDirection::Receive),
        " Send" => Some(RawLogDirection::Send),
        _ => None,
    };
    let timestamp_ms = chrono::Local
        .from_local_datetime(&naive)
        .earliest()
        .map(|time| time.timestamp_millis());
    match (bracketed, direction, timestamp_ms) {
        (true, Some(direction), Some(ms)) => RawLogHeader::Valid(ms, direction),
        _ => RawLogHeader::Malformed,
    }
}

fn log_start_ms_from_file_name(file_name: &str) -> Option<i64> {
    let stamp = file_name
        .strip_prefix("Iridine_RawLog_")?
        .strip_suffix(".log")?;
    let naive = chrono::NaiveDateTime::parse_from_str(stamp, "%Y-%m-%d_%H-%M-%S").ok()?;
    chrono::Local
        .from_local_datetime(&naive)
        .earliest()
        .map(|time| time.timestamp_millis())
}

// The logger writes "[timestamp] Direction\n" + text + "\n", so each entry body is everything up to
// the next header minus exactly one trailing "\n". Header lines never reach the parser.
// Entries without a timestamp get the previous entry's time plus 1 ms, starting at `start_ms`
// (the session start time from the file name), so order is kept but durations are not real.
fn parse_raw_log(content: &str, start_ms: i64) -> (Vec<RawLogEntry>, usize) {
    fn finish(current: Option<RawLogEntry>, entries: &mut Vec<RawLogEntry>) {
        if let Some(mut entry) = current {
            if entry.text.ends_with('\n') {
                entry.text.pop();
            }
            entries.push(entry);
        }
    }
    let mut entries = Vec::new();
    let mut malformed = 0;
    let mut current: Option<RawLogEntry> = None;
    let mut last_ms = start_ms;
    for line in content.split_inclusive('\n') {
        match parse_raw_log_header(line) {
            RawLogHeader::Valid(timestamp_ms, direction) => {
                finish(current.take(), &mut entries);
                last_ms = timestamp_ms;
                current = Some(RawLogEntry {
                    timestamp_ms,
                    direction,
                    text: String::new(),
                });
            }
            RawLogHeader::Bare(direction) => {
                finish(current.take(), &mut entries);
                last_ms += 1;
                current = Some(RawLogEntry {
                    timestamp_ms: last_ms,
                    direction,
                    text: String::new(),
                });
            }
            RawLogHeader::Malformed => {
                finish(current.take(), &mut entries);
                malformed += 1;
            }
            RawLogHeader::NotHeader => {
                if let Some(entry) = current.as_mut() {
                    entry.text.push_str(line);
                }
            }
        }
    }
    finish(current, &mut entries);
    (entries, malformed)
}

fn is_login_handshake_send(text: &str) -> bool {
    let first = text.lines().next().unwrap_or_default();
    ["SKOTOS ", "USER ", "SECRET ", "HASH "]
        .iter()
        .any(|prefix| first.starts_with(prefix))
}

#[derive(Default)]
struct ReplayTally {
    records_written: usize,
    lines: usize,
    receive_entries: usize,
    send_entries: usize,
    commands_sent: usize,
    latest_by_id: BTreeMap<String, (&'static str, bool)>,
}

fn write_replay_records(
    directory: &std::path::Path,
    records: Vec<ActionRecord>,
    tally: &mut ReplayTally,
    errors: &mut Vec<String>,
) {
    for record in records {
        match write_action_record_to(directory, &record) {
            Ok(()) => {
                tally.records_written += 1;
                tally.latest_by_id.insert(
                    record.id.clone(),
                    (
                        action_history_file_name(&record.action_type),
                        record.outcome.caused_stun,
                    ),
                );
            }
            Err(error) => errors.push(error),
        }
    }
}

// Feeds log entries through the same parser entry points as live play: sent commands use
// apply_parser_capture + begin_action_command_in, received text uses ingest_received_text.
fn replay_entries(
    parser: &mut ParserState,
    entries: &[RawLogEntry],
    directory: &std::path::Path,
    clock: &ClockOverrideGuard,
    tally: &mut ReplayTally,
    errors: &mut Vec<String>,
) {
    for entry in entries {
        clock.set(entry.timestamp_ms);
        match entry.direction {
            RawLogDirection::Receive => {
                tally.receive_entries += 1;
                tally.lines += entry.text.matches('\n').count();
                let ingested = ingest_received_text(parser, &entry.text);
                write_replay_records(directory, ingested.action_updates, tally, errors);
            }
            RawLogDirection::Send => {
                tally.send_entries += 1;
                if is_login_handshake_send(&entry.text) {
                    continue;
                }
                for command in entry.text.split_terminator('\n') {
                    let command = command.trim_end_matches('\r');
                    tally.commands_sent += 1;
                    apply_parser_capture(parser, command.trim());
                    let command_id = next_command_id(entry.timestamp_ms);
                    begin_action_command_in(parser, &command_id, command.trim());
                    let updates = take_action_updates(parser);
                    write_replay_records(directory, updates, tally, errors);
                }
            }
        }
    }
}

#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct ReplaySummary {
    files: usize,
    entries: usize,
    receive_entries: usize,
    send_entries: usize,
    commands_sent: usize,
    malformed_entries: usize,
    lines: usize,
    records_written: usize,
    actions: usize,
    combat_offensive: usize,
    combat_defensive: usize,
    noncombat: usize,
    other: usize,
    caused_stun: usize,
    errors: Vec<String>,
    duration_ms: u128,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ReplayProgress {
    file_index: usize,
    files_total: usize,
    file_name: String,
    lines: usize,
    records_written: usize,
}

fn list_raw_log_files(directory: &std::path::Path) -> Result<Vec<std::path::PathBuf>, String> {
    let mut files: Vec<_> = fs::read_dir(directory)
        .map_err(|error| {
            format!(
                "Could not read raw log folder {}: {}",
                directory.display(),
                error
            )
        })?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("log"))
        })
        .collect();
    // File names embed the session start time, so name order is chronological.
    files.sort();
    Ok(files)
}

// Records are appended on every update (busy, result, completed); this keeps only the
// latest line per action so files hold one line per action. Unreadable lines are dropped.
fn compact_action_history_files(directory: &std::path::Path) -> Result<(), String> {
    let _guard = ACTION_WRITE_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .map_err(|_| "Could not lock action history.".to_string())?;
    for name in ACTION_HISTORY_FILE_NAMES {
        let path = directory.join(name);
        let file = match fs::File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => return Err(format!("Could not read {}: {}", name, error)),
        };
        let mut latest: BTreeMap<String, (i64, String)> = BTreeMap::new();
        let mut total_lines = 0usize;
        for line in BufReader::new(file).lines().map_while(Result::ok) {
            total_lines += 1;
            if let Ok(record) = serde_json::from_str::<ActionRecord>(&line) {
                latest.insert(record.id.clone(), (record.sent_at_ms, line));
            }
        }
        if latest.len() == total_lines {
            continue;
        }
        let mut lines: Vec<_> = latest.into_values().collect();
        lines.sort_by_key(|(sent_at_ms, _)| *sent_at_ms);
        let temporary = directory.join(format!("{}.tmp", name));
        let mut output = String::new();
        for (_, line) in lines {
            output.push_str(&line);
            output.push('\n');
        }
        fs::write(&temporary, output)
            .map_err(|error| format!("Could not write compacted {}: {}", name, error))?;
        fs::rename(&temporary, &path)
            .map_err(|error| format!("Could not replace {}: {}", name, error))?;
    }
    Ok(())
}

fn clear_action_history_files(directory: &std::path::Path) -> Result<(), String> {
    let _guard = ACTION_WRITE_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .map_err(|_| "Could not lock action history.".to_string())?;
    for name in ACTION_HISTORY_FILE_NAMES {
        match fs::remove_file(directory.join(name)) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(format!("Could not clear {}: {}", name, error)),
        }
    }
    Ok(())
}

fn rebuild_action_history(
    log_directory: &std::path::Path,
    output_directory: &std::path::Path,
    mut on_progress: impl FnMut(&ReplayProgress),
) -> Result<ReplaySummary, String> {
    let started = std::time::Instant::now();
    let files = list_raw_log_files(log_directory)?;
    if files.is_empty() {
        return Err(format!(
            "No .log files found in {}; action history was not changed.",
            log_directory.display()
        ));
    }
    clear_action_history_files(output_directory)?;

    let clock = ClockOverrideGuard::new();
    let mut summary = ReplaySummary {
        files: files.len(),
        ..ReplaySummary::default()
    };
    let mut tally = ReplayTally::default();
    // Learned offensive colors persist across sessions like offensive-colors.json does live.
    let mut offensive_colors = BTreeMap::new();
    for (index, path) in files.iter().enumerate() {
        let file_name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        match fs::read(path) {
            Ok(bytes) => {
                let start_ms = log_start_ms_from_file_name(&file_name).unwrap_or(0);
                let (entries, malformed) =
                    parse_raw_log(&String::from_utf8_lossy(&bytes), start_ms);
                summary.entries += entries.len();
                summary.malformed_entries += malformed;
                // Each raw log file is one app run, and the live parser is never reset within a run.
                let mut parser = ParserState {
                    offensive_colors: std::mem::take(&mut offensive_colors),
                    ..ParserState::default()
                };
                replay_entries(
                    &mut parser,
                    &entries,
                    output_directory,
                    &clock,
                    &mut tally,
                    &mut summary.errors,
                );
                offensive_colors = std::mem::take(&mut parser.offensive_colors);
            }
            Err(error) => summary
                .errors
                .push(format!("Could not read {}: {}", file_name, error)),
        }
        on_progress(&ReplayProgress {
            file_index: index + 1,
            files_total: files.len(),
            file_name,
            lines: tally.lines,
            records_written: tally.records_written,
        });
    }

    summary.receive_entries = tally.receive_entries;
    summary.send_entries = tally.send_entries;
    summary.commands_sent = tally.commands_sent;
    summary.lines = tally.lines;
    summary.records_written = tally.records_written;
    summary.actions = tally.latest_by_id.len();
    for (file_name, caused_stun) in tally.latest_by_id.values() {
        match *file_name {
            "combat-offensive.jsonl" => summary.combat_offensive += 1,
            "combat-defensive.jsonl" => summary.combat_defensive += 1,
            "noncombat.jsonl" => summary.noncombat += 1,
            _ => summary.other += 1,
        }
        if *caused_stun {
            summary.caused_stun += 1;
        }
    }
    compact_action_history_files(output_directory)?;
    summary.duration_ms = started.elapsed().as_millis();
    Ok(summary)
}

struct ReplayRunningGuard;

impl Drop for ReplayRunningGuard {
    fn drop(&mut self) {
        REPLAY_RUNNING.store(false, Ordering::SeqCst);
    }
}

#[tauri::command]
async fn parse_logs_to_action_history(
    app: AppHandle,
    state: tauri::State<'_, ClientState>,
) -> Result<ReplaySummary, String> {
    let connected = state
        .stream
        .lock()
        .map_err(|_| "Could not lock connection state.".to_string())?
        .is_some();
    if connected {
        return Err(
            "Disconnect from the game before rebuilding action history from logs.".to_string(),
        );
    }
    if REPLAY_RUNNING.swap(true, Ordering::SeqCst) {
        return Err("A log replay is already running.".to_string());
    }
    let guard = ReplayRunningGuard;
    let output_directory = app_data_directory(&app)?;
    let log_directory = std::path::PathBuf::from(
        logging_settings()
            .lock()
            .map(|value| value.raw_folder.clone())
            .unwrap_or_else(|_| default_logging_settings().raw_folder),
    );
    let progress_app = app.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let _guard = guard;
        rebuild_action_history(&log_directory, &output_directory, |progress| {
            let _ = progress_app.emit("action-replay-progress", progress.clone());
        })
    })
    .await
    .map_err(|error| format!("Log replay failed: {}", error))??;
    let _ = app.emit("action-history-rebuilt", result.clone());
    Ok(result)
}

// ============================================================================
// Cross-Device Sync Commands
// ============================================================================

#[tauri::command]
async fn sync_generate_auth_url(client_id: String) -> Result<String, String> {
    let redirect_uri = "http://localhost:9000/auth/callback";
    Ok(sync::generate_oauth_auth_url(&client_id, redirect_uri))
}

#[tauri::command]
async fn sync_exchange_code(
    client_id: String,
    client_secret: String,
    code: String,
    app: AppHandle,
) -> Result<(), String> {
    let data_dir = app_data_directory(&app)?;
    let redirect_uri = "http://localhost:9000/auth/callback";
    
    let token = sync::exchange_code_for_token(&client_id, &client_secret, &code, redirect_uri)
        .await?;
    
    sync::save_token(&data_dir, &token)?;
    Ok(())
}

#[tauri::command]
async fn sync_setup_folders(app: AppHandle) -> Result<String, String> {
    let data_dir = app_data_directory(&app)?;
    let token = sync::load_token(&data_dir)?;
    
    // Get or create root folder
    let root_folder_id = sync::get_or_create_iridine_folder(&token.access_token)
        .await?;
    
    // Get or create device folder
    let device_name = sync::get_computer_name();
    let device_folder_id = sync::get_or_create_device_folder(
        &token.access_token,
        &root_folder_id,
        &device_name,
    )
    .await?;
    
    // Update metadata with folder IDs
    let mut metadata = sync::load_metadata(&data_dir)?;
    metadata.google_drive_folder_id = Some(device_folder_id.clone());
    sync::save_metadata(&data_dir, &metadata)?;
    
    Ok(device_folder_id)
}

#[tauri::command]
async fn sync_list_remote_files(app: AppHandle) -> Result<Vec<sync::DriveFile>, String> {
    let data_dir = app_data_directory(&app)?;
    let token = sync::load_token(&data_dir)?;
    let metadata = sync::load_metadata(&data_dir)?;
    
    let folder_id = metadata
        .google_drive_folder_id
        .ok_or("Device folder not configured")?;
    
    sync::list_drive_files(&token.access_token, &folder_id, None)
        .await
}

#[tauri::command]
async fn sync_get_device_name() -> Result<String, String> {
    Ok(sync::get_computer_name())
}

#[tauri::command]
async fn get_sync_device_name() -> Result<String, String> {
    Ok(sync::get_computer_name())
}

#[tauri::command]
async fn get_sync_metadata(app: AppHandle) -> Result<sync::SyncMetadata, String> {
    let data_dir = app_data_directory(&app)?;
    sync::load_metadata(&data_dir)
}

#[tauri::command]
async fn sync_perform_upload(app: AppHandle) -> Result<sync::SyncMetadata, String> {
    let data_dir = app_data_directory(&app)?;
    let token = sync::load_token(&data_dir)?;
    let metadata = sync::load_metadata(&data_dir)?;
    let settings = logging_settings()
        .lock()
        .map_err(|_| "Could not read logging settings for sync.".to_string())?
        .clone();
    
    let device_folder_id = metadata
        .google_drive_folder_id
        .ok_or("Device folder not configured")?;
    
    let log_dir = log_directory();
    let raw_log_dir = std::path::PathBuf::from(settings.raw_folder);
    sync::perform_full_sync(
        &token.access_token,
        &data_dir,
        &log_dir,
        &raw_log_dir,
        &device_folder_id,
        |progress| {
            if let Err(error) = app.emit("sync-upload-progress", progress) {
                eprintln!("Could not report sync upload progress: {error}");
            }
        },
    )
        .await
}

#[tauri::command]
async fn sync_perform_download(app: AppHandle) -> Result<(), String> {
    let data_dir = app_data_directory(&app)?;
    let token = sync::load_token(&data_dir)?;
    let metadata = sync::load_metadata(&data_dir)?;
    
    let device_folder_id = metadata
        .google_drive_folder_id
        .as_ref()
        .ok_or("Device folder not configured")?
        .clone();
    
    sync::download_and_merge_deltas(
        &token.access_token,
        &data_dir,
        &log_directory(),
        &device_folder_id,
        &metadata,
    )
        .await
}

#[tauri::command]
async fn upload_sync_profile(app: AppHandle) -> Result<String, String> {
    let data_dir = app_data_directory(&app)?;
    
    // Load current metadata
    let metadata = sync::load_metadata(&data_dir)?;
    
    let timestamp = chrono::Local::now().format("%Y-%m-%d-%H%M").to_string();
    let profile_name = format!("{}-{}", metadata.device_name, timestamp);
    
    Ok(profile_name)
}

#[tauri::command]
async fn check_cloud_updates(app: AppHandle) -> Result<Vec<sync::DriveFile>, String> {
    let data_dir = app_data_directory(&app)?;
    let metadata = sync::load_metadata(&data_dir)?;
    
    // Check if we have token and device folder
    let token = sync::load_token(&data_dir)?;
    let device_folder_id = metadata
        .google_drive_folder_id
        .ok_or("Device folder not configured")?;
    
    // Get list of remote files
    sync::list_drive_files(&token.access_token, &device_folder_id, None)
        .await
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .on_window_event(|window, event| {
            if matches!(event, tauri::WindowEvent::Destroyed) {
                match ACTION_HISTORY_SNAPSHOT
                    .get_or_init(|| Mutex::new(BTreeMap::new()))
                    .lock()
                {
                    Ok(mut snapshot) => {
                        let old = snapshot.remove(window.label());
                        tauri::async_runtime::spawn_blocking(move || drop(old));
                    }
                    Err(_) => eprintln!("Could not lock action history snapshot on window close."),
                }
            }
            if window.label() == "main"
                && matches!(event, tauri::WindowEvent::CloseRequested { .. })
            {
                window.app_handle().exit(0);
            }
        })
        .manage(ClientState {
            stream: Arc::new(Mutex::new(None)),
            connection_generation: Arc::new(AtomicU64::new(0)),
            login_phase: Arc::new(Mutex::new(LoginPhase::Disconnected)),
            username: Arc::new(Mutex::new(None)),
            parser: Arc::new(Mutex::new(ParserState::default())),
        })
        .setup(|app| {
            // Initialize log directories on first run
            let log_dir = log_directory();
            if let Err(e) = fs::create_dir_all(&log_dir) {
                eprintln!("Warning: Could not create log directory {}: {}", log_dir.display(), e);
            }
            
            // Try to load logging settings to create configured directories
            if let Ok(json) = fs::read_to_string(log_dir.join("logging-settings.json")) {
                if let Ok(settings) = serde_json::from_str::<LoggingSettings>(&json) {
                    let _ = fs::create_dir_all(&settings.raw_folder);
                    let _ = fs::create_dir_all(&settings.screen_folder);
                } else {
                    // Create default directories if settings file is invalid
                    let defaults = default_logging_settings();
                    let _ = fs::create_dir_all(&defaults.raw_folder);
                    let _ = fs::create_dir_all(&defaults.screen_folder);
                }
            } else {
                // Create default directories if no settings file exists
                let defaults = default_logging_settings();
                let _ = fs::create_dir_all(&defaults.raw_folder);
                let _ = fs::create_dir_all(&defaults.screen_folder);
            }
            
            // Initialize Cross-Device Sync
            if let Ok(data_dir) = app_data_directory(app.handle()) {
                sync::start_sync_thread(data_dir.clone(), log_dir.clone());
            }
            
            if let Ok(directory) = app_data_directory(app.handle()) {
                if let Err(error) = compact_action_history_files(&directory) {
                    eprintln!("Action history compaction failed: {}", error);
                }
            }
            let path = offensive_color_path(app.handle()).map_err(std::io::Error::other)?;
            match fs::read_to_string(path) {
                Ok(json) => match serde_json::from_str::<BTreeMap<String, String>>(&json) {
                    Ok(colors) => {
                        let valid_colors: BTreeMap<String, String> = colors
                            .into_iter()
                            .filter_map(|(name, color)| {
                                let color = color.trim().to_ascii_lowercase();
                                if name.trim().is_empty() || !is_valid_font_color(&color) {
                                    eprintln!(
                                        "Ignoring invalid stored offensive color for character '{}'.",
                                        name
                                    );
                                    None
                                } else {
                                    Some((name, color))
                                }
                            })
                            .collect();
                        if let Ok(mut parser) = app.state::<ClientState>().parser.lock() {
                            parser.offensive_colors = valid_colors;
                        } else {
                            eprintln!(
                                "Could not lock parser state to load offensive action colors."
                            );
                        }
                    }
                    Err(error) => {
                        eprintln!("Could not parse stored offensive action colors: {}", error);
                    }
                },
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => {
                    eprintln!("Could not load offensive action colors: {}", error);
                }
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            connect_to_game,
            reconnect_to_game,
            disconnect_from_game,
            get_connection_status,
            sync_generate_auth_url,
            sync_exchange_code,
            sync_setup_folders,
            sync_list_remote_files,
            sync_get_device_name,
            sync_perform_upload,
            sync_perform_download,
            get_sync_device_name,
            get_sync_metadata,
            upload_sync_profile,
            check_cloud_updates,
            send_command,
            save_logging_settings,
            get_logging_settings,
            append_screen_log,
            get_raw_history,
            get_audit_history,
            begin_action_history_load,
            get_action_history_batch,
            release_action_history_snapshot,
            parse_logs_to_action_history,
            read_automation_json,
            write_automation_json,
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

    fn history_test_record(id: &str, timestamp: i64, status: &str) -> ActionRecord {
        ActionRecord {
            id: id.to_string(),
            command_id: id.to_string(),
            character: None,
            action_name: "test".to_string(),
            action_type: "combat.attack".to_string(),
            command: "attack".to_string(),
            sent_at_ms: timestamp,
            busy_started_at_ms: None,
            busy_ended_at_ms: None,
            busy_duration_ms: None,
            post_attack_momentum: None,
            skill_ranks: None,
            outcome: ActionOutcome::default(),
            state_before: ActionStateSnapshot::default(),
            fatigue_after: None,
            events: Vec::new(),
            status: status.to_string(),
        }
    }

    #[test]
    fn recognizes_cunning_opportunist_trigger_messages() {
        assert!(is_cunning_opportunist_trigger(
            "You hone in on an opening and land another strike!"
        ));
        assert!(is_cunning_opportunist_trigger(
            "You exploit a gap in their defenses, striking again!"
        ));
        assert!(!is_cunning_opportunist_trigger(
            "You land another strike!"
        ));
    }

    #[test]
    fn action_history_snapshot_ignores_later_appends_and_keeps_latest_record() {
        let directory = std::env::temp_dir().join(format!(
            "iridine-history-test-{}-{}",
            std::process::id(),
            NEXT_EVENT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&directory).unwrap();
        let first = history_test_record("first", 20, "started");
        let second = history_test_record("second", 10, "completed");
        write_action_record_to(&directory, &first).unwrap();
        write_action_record_to(&directory, &second).unwrap();
        let mut updated = first.clone();
        updated.status = "completed".to_string();
        write_action_record_to(&directory, &updated).unwrap();
        let files = snapshot_action_history_files(&directory).unwrap();
        updated.status = "later".to_string();
        write_action_record_to(&directory, &updated).unwrap();
        let records = read_action_history_files(files).unwrap();
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].id, "second");
        assert_eq!(records[1].status, "completed");
        fs::remove_file(directory.join("combat-offensive.jsonl")).unwrap();
        fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn combat_hits_use_roll_and_success_instead_of_result_text() {
        let miss = "[Success: 5, Roll: 5] You pivot through a rotational chop at a soldier with your axes, but fail to connect. A soldier avoids your attack.";
        let hit = "[Success: 5, Roll: 94] You pivot through a complete rotation, chopping into a soldier with your axe before bringing your other axe around!";
        let mut action = history_test_record("gyre", 0, "completed");
        action.action_type = "dual_axes.wolfs_gyre".to_string();
        update_action_outcome(&mut action, miss, true, None);
        assert_eq!(action.outcome.success, Some(5));
        assert_eq!(action.outcome.hit, Some(false));
        update_action_outcome(&mut action, &miss.replace("Roll: 5", "Roll: 6"), true, None);
        assert_eq!(action.outcome.hit, Some(true));
        update_action_outcome(&mut action, hit, true, None);
        assert_eq!(action.outcome.hit, Some(true));
        update_action_outcome(&mut action, &hit.replace("Roll: 94", "Roll: 4"), true, None);
        assert_eq!(action.outcome.hit, Some(false));
        update_action_outcome(&mut action, hit, true, None);
        update_action_outcome(&mut action, "A follow-up strike fails to connect.", false, None);
        assert_eq!(action.outcome.hit, Some(true));

        for action_type in ["combat.defense", "combat.unclassified", "dual_axes.harrowing"] {
            action.action_type = action_type.to_string();
            for (success, roll, expected) in [(50, 49, false), (50, 50, false), (50, 51, true)] {
                let result = format!("[Success: {success}, Roll: {roll}] The attack misses.");
                update_action_outcome(&mut action, &result, true, None);
                assert_eq!(action.outcome.hit, Some(expected), "{action_type}: {result}");
            }
        }

        let character = "Test character";
        let parser = Arc::new(Mutex::new(ParserState {
            active_character: Some(character.to_string()),
            offensive_colors: BTreeMap::from([(character.to_string(), "#00cd20".to_string())]),
            ..ParserState::default()
        }));
        begin_action_command(&parser, "gyre-command", "attack").unwrap();
        process_input_chunk(&mut parser.lock().unwrap(), &format!("<font color=\"#00CD20\">{miss}</font>\r"));
        let parser = parser.lock().unwrap();
        let recorded = parser.action_updates.last().unwrap();
        assert_eq!(recorded.action_type, "dual_axes.wolfs_gyre");
        assert_eq!(recorded.outcome.hit, Some(false));
    }

    #[test]
    fn action_history_recalculates_saved_combat_hits() {
        let directory = std::env::temp_dir().join(format!(
            "iridine-gyre-history-test-{}-{}",
            std::process::id(),
            NEXT_EVENT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&directory).unwrap();
        let mut miss = history_test_record("miss", 1, "completed");
        miss.action_type = "dual_axes.wolfs_gyre".to_string();
        miss.outcome.hit = Some(true);
        miss.outcome.success = Some(5);
        miss.outcome.roll = Some(5);
        miss.outcome.action = Some("[Success: 5, Roll: 5] You pivot through a rotational chop at a soldier, but fail to connect.".to_string());
        let mut hit = miss.clone();
        hit.id = "hit".to_string();
        hit.sent_at_ms = 2;
        hit.outcome.hit = Some(false);
        hit.outcome.roll = Some(94);
        hit.outcome.action = Some("[Success: 5, Roll: 94] You pivot through a complete rotation, chopping into a soldier!".to_string());
        let mut other = miss.clone();
        other.id = "other".to_string();
        other.sent_at_ms = 3;
        other.action_type = "combat.defense".to_string();
        other.outcome.roll = Some(6);
        let mut unknown = miss.clone();
        unknown.id = "unknown".to_string();
        unknown.sent_at_ms = 4;
        unknown.outcome.roll = None;
        let mut noncombat = miss.clone();
        noncombat.id = "noncombat".to_string();
        noncombat.sent_at_ms = 5;
        noncombat.action_type = "action.unclassified".to_string();
        write_action_record_to(&directory, &miss).unwrap();
        write_action_record_to(&directory, &hit).unwrap();
        write_action_record_to(&directory, &other).unwrap();
        write_action_record_to(&directory, &unknown).unwrap();
        write_action_record_to(&directory, &noncombat).unwrap();
        let records = read_action_history(&directory).unwrap();
        assert_eq!(records.iter().map(|record| record.outcome.hit).collect::<Vec<_>>(),
            vec![Some(false), Some(true), Some(true), None, Some(true)]);
        fs::remove_file(directory.join("combat-offensive.jsonl")).unwrap();
        fs::remove_file(directory.join("combat-defensive.jsonl")).unwrap();
        fs::remove_file(directory.join("action-history.jsonl")).unwrap();
        fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn action_history_batches_are_bounded_and_validate_snapshot() {
        let records: Vec<_> = (0..501).map(|i| history_test_record(&i.to_string(), i, "completed")).collect();
        ACTION_HISTORY_SNAPSHOT
            .get_or_init(|| Mutex::new(BTreeMap::new()))
            .lock().unwrap()
            .insert("test-action-history".to_string(), (42, records));
        ACTION_HISTORY_SNAPSHOT.get().unwrap().lock().unwrap().insert(
            "test-skill-statistics".to_string(),
            (43, vec![history_test_record("other", 0, "completed")]),
        );
        assert_eq!(get_action_history_batch(42, 0).unwrap().len(), 500);
        assert_eq!(get_action_history_batch(42, 500).unwrap().len(), 1);
        assert_eq!(get_action_history_batch(42, 501).unwrap().len(), 0);
        assert!(get_action_history_batch(42, 502).is_err());
        assert_eq!(get_action_history_batch(43, 0).unwrap()[0].id, "other");
        assert!(get_action_history_batch(44, 0).is_err());
        tauri::async_runtime::block_on(release_action_history_snapshot(42)).unwrap();
        assert!(get_action_history_batch(42, 0).is_err());
        assert_eq!(get_action_history_batch(43, 0).unwrap()[0].id, "other");
        ACTION_HISTORY_SNAPSHOT.get().unwrap().lock().unwrap().remove("test-skill-statistics");
    }

    #[test]
    fn detects_login_success_split_across_socket_reads() {
        let mut buffer = String::new();

        assert!(!contains_login_success(
            &mut buffer,
            "It is early evening.\r\n<center>*** Login suc"
        ));
        assert!(contains_login_success(
            &mut buffer,
            "cessful (71.10.155.172) ***\r\n"
        ));
        assert!(!contains_login_success(
            &mut buffer,
            "You see a small lean-to."
        ));
    }

    #[test]
    fn requests_character_stats_after_world_entry_banner() {
        let mut login_success_count = 0;

        assert!(!should_request_character_stats(&mut login_success_count));
        assert!(should_request_character_stats(&mut login_success_count));
        assert!(!should_request_character_stats(&mut login_success_count));
    }

    #[test]
    fn detects_centered_login_success_among_multiple_lines_in_one_packet() {
        let mut buffer = String::new();

        assert!(contains_login_success(
            &mut buffer,
            "SKOOT 8 Health,100\r\n\
             SKOOT 8 Fatigue,100\r\n\
             <center>*** Login successful (71.10.155.172) ***</center>\r\n\
             <center>** Last connection at 4:08 pm **</center>\r\n"
        ));
    }

    #[test]
    fn ignores_login_success_text_without_centered_banner() {
        let mut buffer = String::new();

        assert!(!contains_login_success(
            &mut buffer,
            "Another player says: *** Login successful"
        ));
        assert!(!contains_login_success(
            &mut buffer,
            "<center>** Login successful"
        ));
    }

    #[test]
    fn error_history_accepts_only_error_and_failure_events() {
        assert!(is_error_audit_event("connection.failed"));
        assert!(is_error_audit_event("command.failed"));
        assert!(is_error_audit_event("parser.error"));
        assert!(is_error_audit_event("action.history.error"));
        assert!(!is_error_audit_event("command.sent"));
        assert!(!is_error_audit_event("combat.attack.hit"));
        assert!(!is_error_audit_event("character.health.changed"));
    }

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
        assert_eq!(
            parser.active_character.as_deref(),
            Some("Launrentinus Aelius")
        );

        process_input_chunk(
            &mut parser,
            "Character Sheet for Another\nName: Another Character                    Homeland: Altene\nHealth Points: 80/100   Fatigue: 64%\n",
        );
        assert_eq!(parser.characters.len(), 2);
        assert_eq!(
            parser
                .characters
                .get("Launrentinus Aelius")
                .unwrap()
                .health_current,
            Some(200)
        );
        assert_eq!(
            parser
                .characters
                .get("Another Character")
                .unwrap()
                .health_current,
            Some(80)
        );
    }

    #[test]
    fn buffers_fragmented_lines_and_parses_events() {
        let mut parser = ParserState::default();
        process_input_chunk(
            &mut parser,
            "Character Sheet for Launrentinus\r\nName: Launrentinus ",
        );
        assert_eq!(parser.active_character, None);
        process_input_chunk(
            &mut parser,
            "Aelius                    Homeland: Altene\r\nYou will be busy for one more second.\r\n",
        );
        process_input_chunk(
            &mut parser,
            "You exploit a gap in her defenses, striking again! It suffers a major bruise.\r\nYou are no longer busy.\r\n",
        );

        let character = parser.characters.get("Launrentinus Aelius").unwrap();
        assert_eq!(character.busy, Some(false));
        assert!(
            parser
                .events
                .iter()
                .any(|event| event.event_type == "character.busy.started")
        );
        assert!(
            parser
                .events
                .iter()
                .any(|event| event.event_type == "character.busy.ended")
        );
        assert!(
            parser
                .events
                .iter()
                .any(|event| event.event_type == "trait.cunning_opportunist")
        );
        assert!(
            parser
                .events
                .iter()
                .all(|event| event.event_type != "combat.damage")
        );
    }

    #[test]
    fn identifies_confirmed_forced_stance_correction_and_attack_hit() {
        let mut parser = ParserState::default();
        process_input_chunk(
            &mut parser,
            "Character Sheet for Launrentinus\nName: Launrentinus Aelius\nCurrent combat posture: normal\nYou have been forced into a defensive combat posture.\n<font color=\"red\">[Success: 5, Roll: 56] You swing at the rat but miss.</font>\n",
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
        assert!(
            parser.events.iter().any(|event| {
                event.event_type == "character.stance.changed" && event.correction
            })
        );
        assert!(
            parser
                .events
                .iter()
                .any(|event| event.event_type == "combat.attack.hit" && event.data["hit"] == true)
        );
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
        assert!(
            character
                .stats_response
                .iter()
                .any(|line| line.starts_with("Name:"))
        );
        assert!(
            character
                .stats_response
                .iter()
                .any(|line| line.starts_with("Health Points:"))
        );
        assert_eq!(parser.pending_capture, None);
        assert_eq!(character.health_current, Some(200));
    }

    #[test]
    fn completes_stats_capture_at_skills_hint() {
        let mut parser = ParserState {
            pending_capture: Some("stats".to_string()),
            ..ParserState::default()
        };
        process_input_chunk(
            &mut parser,
            "Name: Launrentinus Aelius\rHealth Points: 200/200\r\
             To see a list of skills and actions your character knows, type: skills\r",
        );

        assert_eq!(parser.pending_capture, None);
        assert!(
            parser
                .characters
                .get("Launrentinus Aelius")
                .unwrap()
                .stats_response
                .iter()
                .any(|line| line.starts_with("Health Points:"))
        );
    }

    #[test]
    fn parses_skill_ranks_from_skills_response() {
        let character_name = "Launrentinus Aelius";
        let mut parser = ParserState {
            active_character: Some(character_name.to_string()),
            pending_capture: Some("skills".to_string()),
            ..ParserState::default()
        };
        parser.characters.insert(
            character_name.to_string(),
            CharacterState {
                name: character_name.to_string(),
                ..CharacterState::default()
            },
        );
        process_input_chunk(
            &mut parser,
            "skills\rSkills/Actions           Rank                     Rank Bonus  Skill Points\r\
             -----------------------  -----------------------  ----------  ------------\r\
             Dual Axes Combat         90        grand master   110         13.79\r\
             Dual Axes Offhand Pivotin5         novice         48\r\
             Total Combat Ranks:      9094\r\
             For action syntax and use, type: skills ?\r",
        );

        let character = parser.characters.get(character_name).unwrap();
        assert_eq!(character.skills["Dual Axes Combat"], "90");
        assert_eq!(character.skills["Dual Axes Offhand Pivotin"], "5");
        assert_eq!(character.skills.len(), 2);
        assert_eq!(character.state_confidence["skills"], "confirmed");
        assert!(
            character.skills_response.iter().any(|line| line
                == "Dual Axes Combat         90        grand master   110         13.79")
        );
        assert!(parser.pending_capture.is_none());
        assert!(
            parser
                .events
                .iter()
                .any(|event| event.event_type == "character.skills.changed")
        );
        process_input_chunk(
            &mut parser,
            "Basic Shot               30        learned        55\r",
        );
        assert_eq!(parser.pending_capture, None);
        assert_eq!(parser.characters[character_name].skills["Basic Shot"], "30");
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
        assert!(
            parser
                .events
                .iter()
                .any(|event| event.event_type == "character.busy.started")
        );
        assert!(
            parser
                .events
                .iter()
                .any(|event| event.event_type == "character.busy.ended")
        );
    }

    #[test]
    fn stats_identity_adopts_provisional_combat_state() {
        let mut parser = ParserState::default();
        process_input_chunk(
            &mut parser,
            "<font color=\"red\">[Success: 5, Roll: 56] You pivot through a rotation, chopping into a gaunt grey rat but miss.</font>\r",
        );
        process_input_chunk(
            &mut parser,
            "Name: Launrentinus Aelius                    Homeland: Altene\rHealth Points: 200/200   Fatigue: 27%\r",
        );

        assert!(
            !parser
                .characters
                .contains_key("Current character (unidentified)")
        );
        let character = parser.characters.get("Launrentinus Aelius").unwrap();
        assert_eq!(character.target, None);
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
    fn parses_condition_response_for_character_wounds_and_other_conditions() {
        let mut parser = ParserState {
            pending_capture: Some("condition".to_string()),
            ..ParserState::default()
        };
        process_input_chunk(
            &mut parser,
            "cond\rName: Launrentinus Aelius\rYou have assumed a berserk combat posture.\rYou are fighting with everything you have.\rYou are passive.\rYou are unwounded.\rYou feel well-rested.\rYou feel well-fed.\rYou feel extremely hydrated.\rYou are bearing a moderate load.\r",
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
        process_input_chunk(
            &mut parser,
            "You feel thirsty.\rYou are bearing a heavy load.\r",
        );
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
    fn ignores_room_damage_for_character_wound_tracking() {
        let mut parser = ParserState::default();
        process_input_chunk(
            &mut parser,
            "Name: Launrentinus Aelius\rA nearby archer suffers a deep puncture to his chest.\rYou suffer a severe cut to your arm.\r",
        );

        let character = parser.characters.get("Launrentinus Aelius").unwrap();
        assert_eq!(character.wound_condition, None);
        assert!(
            !parser
                .events
                .iter()
                .any(|event| event.event_type == "combat.damage")
        );
    }

    #[test]
    fn parses_stats_load_and_paired_attribute_columns() {
        let mut parser = ParserState::default();
        process_input_chunk(
            &mut parser,
            "Name: Launrentinus Aelius                    Homeland: Altene\rHanded: Left\rLoad: 119 lbs.\rAttributes:\rAgility:    outstanding                Appearance: slightly below average\rCharisma:   average                    Dexterity:  exceptional\rEmpathy:    remarkable                 Endurance:  outstanding\rJudgement:  fairly good                Memory:     very good\rPerception: outstanding                Reasoning:  outstanding\rSpeed:      exceptional                Strength:   incredible\rWillpower:  exceptional\r",
        );
        let character = parser.characters.get("Launrentinus Aelius").unwrap();
        assert_eq!(character.load_lbs, Some(119));
        assert_eq!(character.handed.as_deref(), Some("left"));
        assert_eq!(character.attributes.len(), 13);
        assert_eq!(character.attributes["Agility"], "outstanding");
        assert_eq!(character.attributes["Appearance"], "slightly below average");
        assert_eq!(character.attributes["Dexterity"], "exceptional");
        assert_eq!(character.attributes["Willpower"], "exceptional");
        assert_eq!(character.state_confidence["attributes"], "confirmed");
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
    fn tracks_two_handed_weapons_and_offhand_release_by_handedness() {
        let character_name = "Launrentinus Aelius";
        let mut parser = ParserState {
            active_character: Some(character_name.to_string()),
            ..ParserState::default()
        };
        parser.characters.insert(
            character_name.to_string(),
            CharacterState {
                name: character_name.to_string(),
                handed: Some("left".to_string()),
                ..CharacterState::default()
            },
        );
        let bow = "a finely crafted oak bow bearing finely carved white wolf leg bone nocks";
        process_input_chunk(
            &mut parser,
            &format!("You wield {bow} in both hands.\rYou release {bow} with your off hand.\r"),
        );
        let character = parser.characters.get(character_name).unwrap();
        assert_eq!(
            character.wielded_items.get("left").map(String::as_str),
            Some(bow)
        );
        assert!(!character.wielded_items.contains_key("right"));
        process_input_chunk(
            &mut parser,
            &format!("You sling {bow} across your shoulder and onto your back.\r"),
        );
        assert!(
            parser
                .characters
                .get(character_name)
                .unwrap()
                .wielded_items
                .is_empty()
        );

        process_input_chunk(
            &mut parser,
            &format!(
                "You wield a boison axe in your left hand.\rYou grab onto a boison axe with your right hand.\rYou stop wielding a boison axe.\r"
            ),
        );
        let character = parser.characters.get(character_name).unwrap();
        assert!(!character.wielded_items.contains_key("left"));
        assert!(!character.wielded_items.contains_key("right"));

        process_input_chunk(
            &mut parser,
            &format!(
                "You wield {bow} in both hands.\rYou put {bow} in your pale green leather backpack.\r"
            ),
        );
        assert!(
            parser
                .characters
                .get(character_name)
                .unwrap()
                .wielded_items
                .is_empty()
        );
    }

    #[test]
    fn assigns_taken_items_to_primary_or_free_offhand() {
        let character_name = "Launrentinus Aelius";
        let mut parser = ParserState {
            active_character: Some(character_name.to_string()),
            ..ParserState::default()
        };
        parser.characters.insert(
            character_name.to_string(),
            CharacterState {
                name: character_name.to_string(),
                handed: Some("left".to_string()),
                wielded_items: BTreeMap::from([(
                    "left".to_string(),
                    "a finely crafted oak bow".to_string(),
                )]),
                ..CharacterState::default()
            },
        );

        process_input_chunk(
            &mut parser,
            "You take an iron round shield from a pale green leather backpack.\r",
        );
        let character = parser.characters.get(character_name).unwrap();
        assert_eq!(
            character.held_items.get("right").map(String::as_str),
            Some("an iron round shield")
        );
        assert!(!character.held_items.contains_key("left"));

        process_input_chunk(
            &mut parser,
            "You stop wielding a finely crafted oak bow.\rYou are holding nothing in your left hand and nothing in your right hand.\rYou get a keyring from a table.\r",
        );
        let character = parser.characters.get(character_name).unwrap();
        assert_eq!(
            character.held_items.get("left").map(String::as_str),
            Some("a keyring")
        );
        assert_eq!(
            character.held_items.get("right").map(String::as_str),
            Some("nothing")
        );
    }

    #[test]
    fn records_dual_axes_action_outcome_and_busy_duration() {
        let character_name = "Launrentinus Aelius";
        let parser = Arc::new(Mutex::new(ParserState {
            active_character: Some(character_name.to_string()),
            ..ParserState::default()
        }));
        parser.lock().unwrap().characters.insert(
            character_name.to_string(),
            CharacterState {
                name: character_name.to_string(),
                health_current: Some(188),
                health_max: Some(200),
                health_percent: Some(94),
                fatigue_percent: Some(61),
                stance: Some("normal".to_string()),
                target: Some("reeking recruit".to_string()),
                ..CharacterState::default()
            },
        );
        begin_action_command(&parser, "command_test_1", "harrow dummy").unwrap();
        {
            let mut parser = parser.lock().unwrap();
            process_input_chunk(
                &mut parser,
                "<font color=\"red\">[Success: 72, Roll: 41] You deliver a rapid, alternating sequence of heavy chops with your paired axes into a dummy! It suffers a severe cut to its torso. It suffers a bruise to its arm.</font>\rYou hone in on an opening and land another strike!\rYou will be busy for one more second.\rYou are no longer busy.\r",
            );
        }

        let parser = parser.lock().unwrap();
        let action = parser.action_updates.last().unwrap();
        assert_eq!(action.action_name, "Dual Axes Harrowing");
        assert_eq!(action.action_type, "dual_axes.harrowing");
        assert_eq!(action.state_before.target.as_deref(), Some("dummy"));
        assert_eq!(action.outcome.success, Some(72));
        assert_eq!(action.outcome.roll, Some(41));
        assert_eq!(action.outcome.hit, Some(false));
        assert_eq!(action.outcome.triggered_co, Some(true));
        assert!(action.busy_started_at_ms.is_some());
        assert!(action.busy_ended_at_ms.is_some());
        assert_eq!(
            action.busy_duration_ms,
            Some(action.busy_ended_at_ms.unwrap() - action.busy_started_at_ms.unwrap())
        );
        assert_eq!(action.status, "completed");
        assert!(
            action
                .events
                .iter()
                .any(|event| event == "combat.attack.miss")
        );
        assert!(
            parser
                .events
                .iter()
                .any(|event| event.event_type == "trait.cunning_opportunist")
        );
        assert!(
            action
                .events
                .iter()
                .any(|event| event == "character.busy.ended")
        );
        assert_eq!(action.state_before.health, Some(94));
        assert_eq!(action.fatigue_after, Some(61));
        let serialized = serde_json::to_value(action).unwrap();
        assert_eq!(serialized["actionType"], "dual_axes.harrowing");
        assert_eq!(serialized["health"], 94);
        assert_eq!(serialized["fatigue"], 61);
        assert_eq!(serialized["fatigueAfter"], 61);
        assert_eq!(serialized["target"], "dummy");
        assert!(serialized.get("actionTarget").is_none());
        assert!(serialized.get("stateBefore").is_none());
        assert!(serialized.get("stateAfter").is_none());
        assert_eq!(serialized["outcome"]["triggeredCo"], true);
        assert_eq!(
            serialized["busyDurationMs"],
            action.busy_duration_ms.unwrap()
        );
        assert!(serialized.get("message").is_none());
    }

    #[test]
    fn infers_the_attacked_target_from_the_opening_sentence() {
        for (attack, expected) in [
            (
                "[Success: 8, Roll: 39] You step inside a rotting recruit's guard with a hacking strike from your boison axe! He suffers a severe cut to his head. Following the axe impact, you snap your forehead forward into a rotting recruit! He suffers a ugly bruise to his head. a rotting recruit stumbles backward, momentarily dazed!",
                "rotting recruit",
            ),
            (
                "[Success: 5, Roll: 57] You step in and swing your boison axe in a sudden, erratic arc toward a ruffian with a scarred forehead! He suffers a gaping wound to his right thigh.",
                "ruffian",
            ),
            (
                "[Success: 5, Roll: 100] You sweep your bone axe in a low, wide cleaving arc across a reeking recruit, rotating smoothly into your follow-through!",
                "reeking recruit",
            ),
            (
                "[Success: 5, Roll: 89] You kick a huge reeking recruit in the legs! Your toe strikes precisely at the joint and a huge reeking recruit crumples down in pain!",
                "huge reeking recruit",
            ),
            (
                "[Success: 5, Roll: 59] Putting your weight behind the heavy wedge of your boison axe, you drive a heavy sundering chop into a decomposed old soldier's defenses!",
                "decomposed old soldier",
            ),
            (
                "[Success: 11, Roll: 10] You swing your boison axe into a rotating chop at a slimy old soldier, but miss.",
                "slimy old soldier",
            ),
            (
                "[Success: 5, Roll: 71] You raise both your boison axe and finely crafted black walnut-hafted axe with a boar jawbone blade overhead and bring them down like twin fangs toward a decaying recruit!",
                "decaying recruit",
            ),
        ] {
            assert_eq!(
                infer_combat_target(attack).as_deref(),
                Some(expected),
                "{attack}"
            );
        }
        assert_eq!(
            infer_combat_target(
                "[Success: 53, Roll: 77] You take up a menacing, rhythmic harrower's guard, weaving your paired axes in tight, measured arcs."
            ),
            None
        );
    }

    #[test]
    fn records_stun_when_the_immediately_preceding_red_message_contains_action_target() {
        fn caused_stun(
            stun_line: Option<&str>,
            intervening_line: Option<&str>,
            attack: &str,
            recorded_target: Option<&str>,
        ) -> bool {
            let character_name = "Launrentinus Aelius";
            let parser = Arc::new(Mutex::new(ParserState {
                active_character: Some(character_name.to_string()),
                offensive_colors: BTreeMap::from([(
                    character_name.to_string(),
                    "#228b22".to_string(),
                )]),
                ..ParserState::default()
            }));
            parser.lock().unwrap().characters.insert(
                character_name.to_string(),
                CharacterState {
                    name: character_name.to_string(),
                    offensive_color: Some("#228b22".to_string()),
                    target: recorded_target.map(str::to_string),
                    ..CharacterState::default()
                },
            );
            begin_action_command(&parser, "command_stun_test", "ofcht decaying recruit").unwrap();

            let mut lines = Vec::new();
            if let Some(stun_line) = stun_line {
                lines.push(stun_line);
            }
            if let Some(intervening_line) = intervening_line {
                lines.push(intervening_line);
            }
            lines.push(attack);
            process_input_chunk(
                &mut parser.lock().unwrap(),
                &format!("{}\r", lines.join("\r")),
            );

            let parser = parser.lock().unwrap();
            let action = parser
                .action_updates
                .iter()
                .rev()
                .find(|action| action.command_id == "command_stun_test")
                .unwrap();
            action.outcome.caused_stun
        }

        let stun = "   </font><font color=\"#e12000\">   A massive aralex is stunned!</font>";
        let hit = "</font><font color=\"#228B22\">[Success: 40, Roll: 75] Tilting your shield forward, you slam the rim up into a massive aralex! </font><font color=\"#7CFC00\"> Critical Hit! </font>";
        let observed_stun =
            "   </font><font color=\"#e12000\">   An oversized aralex is stunned!</font>";
        let observed_hit = "</font><font color=\"#228B22\">[Success: 25, Roll: 91] Tilting your shield forward, you slam the rim up into an oversized aralex! </font><font color=\"#7CFC00\"> Critical Hit! </font><font color=\"#7CFC00\">Shocking slash to the head. </font><font color=\"#228B22\"></font></font>";
        let miss = "<font color=\"#228b22\">[Success: 40, Roll: 75] You swing at a massive aralex, but miss.</font>";
        let targetless_hit = "<font color=\"#228b22\">[Success: 40, Roll: 75] You perform a powerful maneuver!</font>";

        assert_eq!(
            red_stun_message(stun, &clean_game_line(stun)).as_deref(),
            Some("A massive aralex is stunned!")
        );
        assert!(caused_stun(Some(stun), None, hit, Some("massive aralex")));
        assert!(caused_stun(Some(stun), None, hit, Some("MASSIVE ARalex")));
        assert!(caused_stun(Some(stun), None, hit, Some("reeking recruit")));
        assert!(caused_stun(
            Some(observed_stun),
            None,
            observed_hit,
            Some("massive aralex")
        ));
        assert!(caused_stun(Some(observed_stun), None, observed_hit, None));
        // A stun message right before the attack counts even if a follow-up strike misses.
        assert!(caused_stun(Some(stun), None, miss, Some("massive aralex")));
        assert!(!caused_stun(
            Some("<font color=\"#e12000\">A massive aralex is no longer stunned!</font>"),
            None,
            hit,
            Some("massive aralex")
        ));
        assert!(!caused_stun(
            Some("<font color=\"red\">A massive aralex is stunned!</font>"),
            None,
            hit,
            Some("massive aralex")
        ));
        assert!(!caused_stun(
            Some(stun),
            Some("You hear a distant shout."),
            hit,
            Some("massive aralex")
        ));
        assert!(!caused_stun(Some(stun), None, targetless_hit, None));

        let ruffian_stun = "   </font><font color=\"#e12000\">   A ruffian with a scarred forehead is stunned!</font>";
        let toward_hit = "</font><font color=\"#228B22\">[Success: 5, Roll: 57] You step in and swing your boison axe in a sudden, erratic arc toward a ruffian with a scarred forehead! He suffers a gaping wound to his right thigh. You whip the heavy poll of your finely crafted black walnut-hafted axe with a boar jawbone blade around on the follow-through!</font>";
        assert!(caused_stun(
            Some(ruffian_stun),
            None,
            toward_hit,
            Some("your legs")
        ));
        let rogue_stun = "   </font><font color=\"#e12000\">   A scarred rogue is stunned!</font>";
        let guard_hit = "</font><font color=\"#228B22\">[Success: 5, Roll: 61] You step inside a scarred rogue's guard with a hacking strike from your boison axe! He suffers a devastating cut to his left shoulder.</font></font>";
        assert!(caused_stun(
            Some(rogue_stun),
            None,
            guard_hit,
            Some("horizontal")
        ));
        let other_rogue_stun = "   </font><font color=\"#e12000\">   A rogue is stunned!</font>";
        assert!(!caused_stun(
            Some(other_rogue_stun),
            None,
            guard_hit,
            Some("scarred rogue")
        ));
        let huge_hit = "</font><font color=\"#228B22\">[Success: 5, Roll: 61] You chop into a huge reeking recruit!</font>";
        let recruit_stun =
            "   </font><font color=\"#e12000\">   A reeking recruit is stunned!</font>";
        assert!(!caused_stun(Some(recruit_stun), None, huge_hit, None));
        let player_stun = "</font><font color=\"#e12000\">YOU ARE STUNNED!</font>";
        assert_eq!(
            red_stun_message(player_stun, &clean_game_line(player_stun)),
            None
        );
        assert!(!caused_stun(Some(player_stun), None, guard_hit, None));
    }

    #[test]
    fn records_post_attack_dual_axes_momentum() {
        let parser = Arc::new(Mutex::new(ParserState {
            active_character: Some("Launrentinus Aelius".to_string()),
            offensive_colors: BTreeMap::from([(
                "Launrentinus Aelius".to_string(),
                "#00cd20".to_string(),
            )]),
            ..ParserState::default()
        }));

        begin_action_command(&parser, "command_momentum_1", "offchop dummy").unwrap();
        {
            let mut parser = parser.lock().unwrap();
            process_input_chunk(
                &mut parser,
                "<font color=\"#00CD20\">[Success: 22, Roll: 31] You pivot smoothly on your back foot, snapping a vicious chop into a dummy with your off-hand axe!</font>\rThe rotational cadence quickens, your shoulders driving each recovery.\rYou are no longer busy.\r",
            );
        }
        {
            let parser = parser.lock().unwrap();
            let action = parser.action_updates.last().unwrap();
            assert_eq!(action.post_attack_momentum, Some(3));
            assert_eq!(parser.dual_axes_momentum, Some(3));
        }

        begin_action_command(&parser, "command_momentum_2", "sweepcleave dummy").unwrap();
        {
            let mut parser = parser.lock().unwrap();
            process_input_chunk(
                &mut parser,
                "<font color=\"#00CD20\">[Success: 22, Roll: 31] You sweep your axe in a low, wide cleaving arc across a dummy, rotating smoothly into your follow-through!</font>\rYou channel the momentum of your axes into the strike, releasing the rotational build.\rYou are no longer busy.\r",
            );
        }

        let parser = parser.lock().unwrap();
        let action = parser.action_updates.last().unwrap();
        assert_eq!(action.post_attack_momentum, Some(1));
        let serialized = serde_json::to_value(action).unwrap();
        assert_eq!(serialized["postAttackMomentum"], 1);
    }

    #[test]
    fn records_offensive_attack_damage_location_and_wielded_items() {
        let character_name = "Launrentinus Aelius";
        let parser = Arc::new(Mutex::new(ParserState {
            active_character: Some(character_name.to_string()),
            ..ParserState::default()
        }));
        parser.lock().unwrap().characters.insert(
            character_name.to_string(),
            CharacterState {
                name: character_name.to_string(),
                wielded_items: BTreeMap::from([("left".to_string(), "a boison axe".to_string())]),
                skills: BTreeMap::from([("Dual Axes Offhand Chop".to_string(), "12".to_string())]),
                ..CharacterState::default()
            },
        );

        begin_action_command(&parser, "command_attack_details", "ofcht dummy").unwrap();
        let attack = "</font><font color=\"#00CD20\">[Success: 5, Roll: 43] You pivot smoothly on your back foot, snapping a vicious chop into a soldier in dark green armor with your off-hand boison axe! He suffers a deep puncture to his right thigh. He suffers an abrasion to his left arm.</font>";
        process_input_chunk(&mut parser.lock().unwrap(), &format!("{attack}\r"));

        let parser = parser.lock().unwrap();
        let action = parser.action_updates.last().unwrap();
        assert_eq!(action.outcome.success, Some(5));
        assert_eq!(action.skill_ranks, Some(12));
        assert_eq!(
            action.outcome.action.as_deref(),
            Some(
                "[Success: 5, Roll: 43] You pivot smoothly on your back foot, snapping a vicious chop into a soldier in dark green armor with your off-hand boison axe! He suffers a deep puncture to his right thigh. He suffers an abrasion to his left arm."
            )
        );
        assert_eq!(action.outcome.damage.len(), 2);
        assert_eq!(action.outcome.damage[0].damage, "deep puncture");
        assert_eq!(
            action.outcome.damage[0].location.as_deref(),
            Some("right thigh")
        );
        assert_eq!(action.outcome.damage[1].damage, "abrasion");
        assert_eq!(
            action.outcome.damage[1].location.as_deref(),
            Some("left arm")
        );
        let absorbed = parse_damage_outcomes("The impact is absorbed by your armor.");
        assert_eq!(absorbed.len(), 1);
        assert_eq!(absorbed[0].damage, "The impact is absorbed by your armor");
        assert_eq!(absorbed[0].location, None);
        assert_eq!(
            action
                .state_before
                .wielded_items
                .get("left")
                .map(String::as_str),
            Some("a boison axe")
        );
        let serialized_action = serde_json::to_value(action).unwrap();
        assert_eq!(
            serialized_action["outcome"]["action"].as_str(),
            action.outcome.action.as_deref()
        );
        assert!(serialized_action["outcome"].get("attack").is_none());
        assert_eq!(serialized_action["skillRanks"], 12);
        assert_eq!(serialized_action["wieldedItems"]["left"], "a boison axe");
        assert!(serialized_action.get("busy").is_none());
        assert!(serialized_action.get("stateBefore").is_none());
        assert_eq!(
            parser
                .offensive_colors
                .get(character_name)
                .map(String::as_str),
            Some("#00cd20")
        );
    }

    #[test]
    fn records_bone_breaks_from_attack_indicators() {
        for example in [
            "A painful CRACK is heard when the weapon strikes!",
            "Jolting bash to the left hand. Something cracks!",
            "The sound of cracking bones fills your ears.",
            "You hear a gut-wrenching CRACK!",
            "You hear something shatter!",
            "You hear the sounds of bone shattering.",
            "Bone-shattering blow to the shoulder.",
            "A blow shattering her elbow!",
            "A blow shattering him!",
            "The shoulder joint shatters bones.",
        ] {
            assert!(
                indicates_bone_break(example),
                "expected bone-break indicator in: {example}"
            );
        }
        assert!(!indicates_bone_break("He suffers a fracture to his hand."));
        assert!(!indicates_bone_break(
            "A painful blow leaves a broken bone-shaped weapon on the ground."
        ));

        let character_name = "Launrentinus Aelius";
        let parser = Arc::new(Mutex::new(ParserState {
            active_character: Some(character_name.to_string()),
            offensive_colors: BTreeMap::from([(character_name.to_string(), "#228b22".to_string())]),
            ..ParserState::default()
        }));
        parser.lock().unwrap().characters.insert(
            character_name.to_string(),
            CharacterState {
                name: character_name.to_string(),
                offensive_color: Some("#228b22".to_string()),
                ..CharacterState::default()
            },
        );
        begin_action_command(&parser, "command_bone_break_test", "attack target").unwrap();
        process_input_chunk(
            &mut parser.lock().unwrap(),
            "<font color=\"#228B22\">[Success: 5, Roll: 63] You deliver a heavy blow! </font><font color=\"#7CFC00\">A painful CRACK is heard when the weapon strikes!</font>\r",
        );

        let parser = parser.lock().unwrap();
        let action = parser
            .action_updates
            .iter()
            .rev()
            .find(|action| action.command_id == "command_bone_break_test")
            .unwrap();
        assert!(action.outcome.broke_bone);
    }

    #[test]
    fn defensive_lines_never_change_the_collected_target() {
        let character_name = "Launrentinus Aelius";
        let mut parser = ParserState {
            active_character: Some(character_name.to_string()),
            offensive_colors: BTreeMap::from([(character_name.to_string(), "#00cd20".to_string())]),
            ..ParserState::default()
        };
        parser.characters.insert(
            character_name.to_string(),
            CharacterState {
                name: character_name.to_string(),
                offensive_color: Some("#00cd20".to_string()),
                ..CharacterState::default()
            },
        );
        process_input_chunk(
            &mut parser,
            "<font color=\"#00cd20\">[Success: 5, Roll: 57] You pivot smoothly on your heels, driving a rotating chop with your boison axe into an oversized aralex! Critical Hit!</font>\r",
        );
        assert_eq!(
            parser.characters[character_name].target.as_deref(),
            Some("oversized aralex")
        );
        process_input_chunk(
            &mut parser,
            "<font color=\"#FFD700\">[Success: 95, roll: 36] An oversized aralex lunges at thin air as it misses your legs.</font>\r",
        );
        assert_eq!(
            parser.characters[character_name].target.as_deref(),
            Some("oversized aralex")
        );
    }

    #[test]
    fn records_defensive_actions_against_the_active_character() {
        let character_name = "Launrentinus Aelius";
        let mut parser = ParserState {
            active_character: Some(character_name.to_string()),
            offensive_colors: BTreeMap::from([(character_name.to_string(), "#00cd20".to_string())]),
            ..ParserState::default()
        };
        parser.characters.insert(
            character_name.to_string(),
            CharacterState {
                name: character_name.to_string(),
                offensive_color: Some("#00cd20".to_string()),
                target: Some("attacker".to_string()),
                ..CharacterState::default()
            },
        );
        process_input_chunk(
            &mut parser,
            "</font><font color=\"#e12000\">   YOU ARE STUNNED!</font>\r",
        );
        assert_eq!(parser.characters[character_name].stunned, Some(true));
        let attack = "<font color=\"#FFD700\">[Success: 95, roll: 36] A lean man tries to head butt you, but fails. You duck, allowing a lean man's attack to pass over your head.</font>";
        process_input_chunk(&mut parser, &format!("{attack}\r"));

        let action = parser.action_updates.last().unwrap();
        assert_eq!(action.action_type, "combat.defense");
        assert_eq!(action.action_name, "Defensive Action");
        assert_eq!(action.outcome.success, Some(95));
        assert_eq!(action.outcome.roll, Some(36));
        assert_eq!(action.outcome.hit, Some(false));
        assert_eq!(action.state_before.stunned, Some(true));
        assert_eq!(action.outcome.caused_bleeding, None);
        assert_eq!(action.outcome.triggered_co, None);
        assert_eq!(action.state_before.target, None);
        assert!(
            action
                .outcome
                .action
                .as_deref()
                .unwrap()
                .contains("A lean man")
        );
        let serialized = serde_json::to_value(action).unwrap();
        assert!(serialized.get("fatigueAfter").is_none());
        assert!(serialized.get("postAttackMomentum").is_none());
        assert!(serialized.get("skillRanks").is_none());
        assert!(serialized.get("target").is_none());
        assert!(serialized["outcome"].get("causedBleeding").is_none());
        assert!(serialized["outcome"].get("triggeredCo").is_none());
        assert_eq!(serialized["stunned"], true);

        let missed_attack = "<font color=\"#FFD700\">[Success: 95, roll: 36] A lean man misses you with a head butt.</font>";
        process_input_chunk(&mut parser, &format!("{missed_attack}\r"));
        let missed_action = parser.action_updates.last().unwrap();
        assert_eq!(missed_action.outcome.hit, Some(false));

        let recovery = "</font><font color=\"#e12000\">   You are no longer stunned.</font>";
        assert!(is_player_stun_recovery_message(
            recovery,
            &clean_game_line(recovery)
        ));
        process_input_chunk(&mut parser, &format!("{recovery}\r"));
        assert_eq!(parser.characters[character_name].stunned, Some(false));
        let attack_after_recovery =
            "<font color=\"#FFD700\">[Success: 95, roll: 36] A lean man strikes at you.</font>";
        process_input_chunk(&mut parser, &format!("{attack_after_recovery}\r"));
        let caused_stun_action = parser.action_updates.last().unwrap();
        assert_eq!(caused_stun_action.action_type, "combat.defense");
        assert!(caused_stun_action.outcome.caused_stun);
    }

    #[test]
    fn classifies_dual_axes_actions_from_server_output_patterns() {
        assert_eq!(
            classify_action_output(
                "[Success: 5, Roll: 17] You pivot smoothly on your heels, driving a rotating chop into a rat!"
            ),
            Some(("Dual Axes Rotating Chop", "dual_axes.rotating_chop"))
        );
        assert_eq!(
            classify_action_output(
                "[Success: 5, Roll: 63] You deliver a rapid, alternating sequence of heavy chops with your paired axes."
            ),
            Some(("Dual Axes Harrowing", "dual_axes.harrowing"))
        );
        for (attack, action) in [
            (
                "[Success: 5, Roll: 35] Putting your weight behind the heavy wedge of your bone axe, you drive a heavy sundering chop into a man with a crooked nose's defenses, biting deep into his protection!",
                ("Dual Axes Sundering Chop", "dual_axes.sundering_chop"),
            ),
            (
                "[Success: 51, Roll: 65] You raise both your boison axe and another axe overhead and bring them down like twin fangs toward a gigantic aralex!",
                ("Dual Axes Twin Fangs", "dual_axes.twin_fangs"),
            ),
            (
                "[Success: 25, Roll: 76] You chop the bearded edge of your bone axe into a man with a crooked nose's guard, levering hard against his weapon grip!",
                ("Dual Axes Hand Cleave", "dual_axes.hand_cleave"),
            ),
            (
                "[Success: 5, Roll: 75] You step inside a reeking recruit's guard with a hacking strike from your boison axe!",
                ("Dual Axes Wolf's Hew", "dual_axes.wolfs_hew"),
            ),
            (
                "[Success: 5, Roll: 16] You swing your bone axe in an erratic arc at a man with a crooked nose, but miss.",
                ("Dual Axes Onslaught", "dual_axes.onslaught"),
            ),
        ] {
            assert_eq!(classify_action_output(attack), Some(action), "{attack}");
        }
        for (attack, action) in [
            (
                "[Success: 49, Roll: 11] You bring both your boison axe and finely crafted black walnut-hafted axe with a boar jawbone blade downward at a decomposed old soldier, but miss. Knees slightly bent, a decomposed old soldier blocks upward against your boison axe with his tarnished tin gladius!",
                ("Dual Axes Twin Fangs", "dual_axes.twin_fangs"),
            ),
            (
                "[Success: 50, Roll: 38] You pivot and jab the horn of your off-hand finely crafted black walnut-hafted axe with a boar jawbone blade at a decomposed old soldier, but miss. Holding the blade of his tarnished tin gladius in front of him, a decomposed old soldier blocks your boison axe!",
                (
                    "Dual Axes Offhand Pivoting Jab",
                    "dual_axes.offhand_pivoting_jab",
                ),
            ),
            (
                "[Success: 48, Roll: 23] You pivot and chop with your finely crafted black walnut-hafted axe with a boar jawbone blade at a decomposed old soldier, but miss. Knees slightly bent, a decomposed old soldier blocks upward against your boison axe with his tarnished tin gladius!",
                ("Dual Axes Offhand Chop", "dual_axes.offhand_chop"),
            ),
            (
                "[Success: 40, Roll: 14] You drive the poll of your finely crafted black walnut-hafted axe with a boar jawbone blade forward at a decomposed old soldier, but miss. A decomposed old soldier steps to the side, avoiding your attack.",
                ("Dual Axes Offhand Crush", "dual_axes.offhand_crush"),
            ),
            (
                "[Success: 85, Roll: 75] You step forward to chop at a decomposed old soldier with your boison axe, but miss. Knees slightly bent, a decomposed old soldier blocks upward against your boison axe with his tarnished tin gladius!",
                ("Dual Axes Wolf's Hew", "dual_axes.wolfs_hew"),
            ),
            (
                "[Success: 87, Roll: 83] You chop at a decomposed old soldier's weapon hand with your boison axe, but miss. A decomposed old soldier dodges your attack.",
                ("Dual Axes Hand Cleave", "dual_axes.hand_cleave"),
            ),
            (
                "[Success: 5, Roll: 2] You swing your boison axe into a rotating chop at a decomposed old soldier, but miss.",
                ("Dual Axes Rotating Chop", "dual_axes.rotating_chop"),
            ),
            (
                "[Success: 61, Roll: 11] You step forward to strike a decomposed old soldier with your boison axe and finely crafted black walnut-hafted axe with a boar jawbone blade, but miss. Knees slightly bent, a decomposed old soldier blocks upward against your boison axe with his chipped tin gladius!",
                ("Dual Axes Harrowing", "dual_axes.harrowing"),
            ),
            (
                "[Success: 5, Roll: 1] You sweep your boison axe in a cleaving arc at a rotting recruit, but miss. A rotting recruit jumps upward, his legs avoiding your attack!",
                ("Dual Axes Sweeping Cleave", "dual_axes.sweeping_cleave"),
            ),
            (
                "[Success: 5, Roll: 5] You pivot through a rotational chop at a rotting old soldier with your boison axe and finely crafted black walnut-hafted axe with a boar jawbone blade, but fail to connect. A rotting old soldier sways to the side, gracefully avoiding your attack.",
                ("Dual Axes Wolf's Gyre", "dual_axes.wolfs_gyre"),
            ),
        ] {
            assert_eq!(classify_action_output(attack), Some(action), "{attack}");
        }
        for attack in [
            "[Success: 16, Roll: 65] You pivot through a complete rotation, chopping into a slimy old soldier with your bone axe before bringing your other axe around!",
            "[Success: 5, Roll: 94] You pivot through a complete rotation, chopping into a young brown-haired man with your bone axe before bringing your other axe around!",
            "[Success: 16, Roll: 60] You pivot through a complete rotation, chopping into a slimy old soldier with your bone axe before bringing your other axe around!",
            "[Success: 5, Roll: 17] You pivot through a complete rotation, chopping into a rotting old soldier with your bone axe before bringing your other axe around!",
        ] {
            assert_eq!(
                classify_action_output(attack),
                Some(("Dual Axes Wolf's Gyre", "dual_axes.wolfs_gyre"))
            );
        }

        let character_name = "Launrentinus Aelius";
        let parser = Arc::new(Mutex::new(ParserState {
            active_character: Some(character_name.to_string()),
            offensive_colors: BTreeMap::from([(character_name.to_string(), "#00cd20".to_string())]),
            ..ParserState::default()
        }));
        parser.lock().unwrap().characters.insert(
            character_name.to_string(),
            CharacterState {
                name: character_name.to_string(),
                offensive_color: Some("#00cd20".to_string()),
                ..CharacterState::default()
            },
        );
        begin_action_command(&parser, "command_wolfs_gyre", "unknown target").unwrap();
        process_input_chunk(
            &mut parser.lock().unwrap(),
            "<font color=\"#00CD20\">[Success: 16, Roll: 65] You pivot through a complete rotation, chopping into a slimy old soldier with your bone axe before bringing your finely crafted oak-hafted axe with a wolf jawbone blade around on the follow-through! He suffers a deep cut to his chest.</font>\r",
        );
        assert_eq!(
            parser
                .lock()
                .unwrap()
                .action_updates
                .last()
                .unwrap()
                .action_type,
            "dual_axes.wolfs_gyre"
        );

        for (command_id, command) in [
            ("command_frenzied_hack", "fhat target"),
            ("command_flank_hew", "fht target"),
        ] {
            {
                let mut parser = parser.lock().unwrap();
                parser.active_action = None;
                parser.pending_command = None;
                parser.action_updates.clear();
            }
            begin_action_command(&parser, command_id, command).unwrap();
            process_input_chunk(
                &mut parser.lock().unwrap(),
                "<font color=\"#00CD20\">[Success: 20, Roll: 30] You perform a successful axe maneuver!</font>\r",
            );
            assert_eq!(
                parser
                    .lock()
                    .unwrap()
                    .action_updates
                    .last()
                    .unwrap()
                    .action_type,
                "combat.unclassified"
            );
        }
    }

    #[test]
    fn learns_offensive_colors_per_character_and_classifies_dual_axes_output() {
        let parser = Arc::new(Mutex::new(ParserState {
            active_character: Some("Launrentinus Aelius".to_string()),
            ..ParserState::default()
        }));
        begin_action_command(&parser, "command_1", "unrelated input").unwrap();
        {
            let mut parser = parser.lock().unwrap();
            process_input_chunk(
                &mut parser,
                "<font color=\"#228B22\">[Success: 62, Roll: 47] You pivot smoothly, snapping a vicious chop into a target.</font>\r",
            );

            let laun = parser.characters.get("Launrentinus Aelius").unwrap();
            assert_eq!(laun.offensive_color.as_deref(), Some("#228b22"));
            assert_eq!(parser.offensive_colors["Launrentinus Aelius"], "#228b22");
            let action = parser.action_updates.last().unwrap();
            assert_eq!(action.action_type, "dual_axes.offhand_chop");
            assert!(
                action
                    .outcome
                    .action
                    .as_deref()
                    .unwrap()
                    .starts_with("[Success:")
            );

            parser.active_action = None;
            parser.pending_command = None;
            parser.action_updates.clear();
            set_active_character(&mut parser, "Second Character", "Character identified");
        }
        begin_action_command(&parser, "command_2", "another unrelated input").unwrap();
        {
            let mut parser = parser.lock().unwrap();
            process_input_chunk(
                &mut parser,
                "<font color=\"#00CD20\">[Success: 42, Roll: 17] You pivot sharply on your lead foot, punching the sharp top horn of your off-hand axe directly into a target.</font>\r",
            );

            let second = parser.characters.get("Second Character").unwrap();
            assert_eq!(second.offensive_color.as_deref(), Some("#00cd20"));
            assert_eq!(parser.offensive_colors["Second Character"], "#00cd20");
            assert_eq!(
                parser.action_updates.last().unwrap().action_type,
                "dual_axes.offhand_pivoting_jab"
            );

            parser.active_action = None;
            parser.pending_command = None;
            set_active_character(&mut parser, "Launrentinus Aelius", "Character selected");
            assert_eq!(
                action_result_kind(
                    &mut parser,
                    "<font color=\"#228B22\">[Success: 5, Roll: 60] You attack.</font>",
                    "[Success: 5, Roll: 60] You attack."
                ),
                Some("combat.offense")
            );
            assert_eq!(
                parser
                    .characters
                    .get("Launrentinus Aelius")
                    .unwrap()
                    .offensive_color
                    .as_deref(),
                Some("#228b22")
            );
            assert_eq!(
                parser
                    .characters
                    .get("Second Character")
                    .unwrap()
                    .offensive_color
                    .as_deref(),
                Some("#00cd20")
            );
            assert_eq!(
                action_result_kind(
                    &mut parser,
                    "<font color=\"#228B22\">[Success: 5, Roll: 60] Stepping inside a target's guard, you strike.</font>",
                    "[Success: 5, Roll: 60] Stepping inside a target's guard, you strike."
                ),
                Some("combat.offense")
            );
            assert_eq!(
                action_result_kind(
                    &mut parser,
                    "<font color=\"#ff4500\">[Success: 5, Roll: 60] You attack.</font>",
                    "[Success: 5, Roll: 60] You attack."
                ),
                Some("combat.offense")
            );
            assert_eq!(
                parser
                    .characters
                    .get("Launrentinus Aelius")
                    .unwrap()
                    .offensive_color
                    .as_deref(),
                Some("#ff4500")
            );
            assert_eq!(parser.offensive_colors["Launrentinus Aelius"], "#ff4500");
            assert_eq!(
                action_result_kind(
                    &mut parser,
                    "<font color=\"#ff4500\">[Success: 5, Roll: 60] You attack.</font>",
                    "[Success: 5, Roll: 60] You attack."
                ),
                Some("combat.offense")
            );
        }
    }

    #[test]
    fn associates_unclassified_busy_action_with_attack_result() {
        let parser = Arc::new(Mutex::new(ParserState {
            active_character: Some("Launrentinus Aelius".to_string()),
            ..ParserState::default()
        }));
        begin_action_command(&parser, "command_test_2", "macro_target").unwrap();
        {
            let mut parser = parser.lock().unwrap();
            process_input_chunk(
                &mut parser,
                "You will be busy for one more second.\r<font color=\"#00CD20\">[Success: 8, Roll: 41] You swing at a misshapen rat, but miss.</font>\rYou are no longer busy.\r",
            );
        }
        let parser = parser.lock().unwrap();
        let action = parser.action_updates.last().unwrap();
        assert_eq!(action.action_type, "combat.unclassified");
        assert_eq!(action.command, "macro_target");
        assert_eq!(action.outcome.hit, Some(true));
        assert!(action.busy_duration_ms.is_some());
        assert_eq!(action.status, "completed");
    }

    #[test]
    fn completes_action_when_busy_is_already_false() {
        let character_name = "Current character (unidentified)";
        let mut parser = ParserState {
            active_character: Some(character_name.to_string()),
            ..ParserState::default()
        };
        parser.characters.insert(
            character_name.to_string(),
            CharacterState {
                name: character_name.to_string(),
                busy: Some(false),
                ..CharacterState::default()
            },
        );
        let pending = PendingCommand {
            command_id: "command_busy_already_false".to_string(),
            command: "shoot rabid hound".to_string(),
            character: Some(character_name.to_string()),
            sent_at_ms: Local::now().timestamp_millis(),
            state_before: action_state_snapshot(&parser),
        };
        let mut action = make_action_record(pending, "Combat Action", "combat.unclassified");
        action.status = "result_received".to_string();
        action.outcome.hit = Some(true);
        parser.active_action = Some(action);

        process_input_chunk(&mut parser, "You are no longer busy.\r");

        assert!(parser.active_action.is_none());
        let action = parser.action_updates.last().unwrap();
        assert_eq!(action.status, "completed");
        assert!(action.busy_ended_at_ms.is_some());
        assert_eq!(
            action.busy_duration_ms,
            Some(action.busy_ended_at_ms.unwrap() - action.sent_at_ms)
        );
        assert!(
            action
                .events
                .iter()
                .any(|event| event == "character.busy.ended")
        );
    }

    #[test]
    fn detects_combat_by_learned_color_and_noncombat_by_untagged_result() {
        assert!(is_combat_action_type("combat.unclassified"));
        assert!(!is_combat_defense_action_type("combat.unclassified"));
        assert!(is_combat_defense_action_type("combat.defense"));
        assert!(is_combat_action_type("dual_axes.harrowing"));
        assert!(!is_combat_defense_action_type("dual_axes.harrowing"));
        assert!(!is_combat_action_type("noncombat.unclassified"));
        assert!(is_noncombat_action_type("noncombat.unclassified"));

        let mut unknown_color_parser = ParserState {
            active_character: Some("Launrentinus Aelius".to_string()),
            ..ParserState::default()
        };
        assert_eq!(
            action_result_kind(
                &mut unknown_color_parser,
                "<font color=\"#8844AA\">[Success: 18, Roll: 52] An unfamiliar maneuver strikes at a rat.</font>",
                "[Success: 18, Roll: 52] An unfamiliar maneuver strikes at a rat."
            ),
            None
        );

        let combat_parser = Arc::new(Mutex::new(ParserState {
            active_character: Some("Launrentinus Aelius".to_string()),
            ..ParserState::default()
        }));
        begin_action_command(&combat_parser, "command_attack", "sweep rat").unwrap();
        {
            let mut parser = combat_parser.lock().unwrap();
            process_input_chunk(
                &mut parser,
                "<font color=\"#00CD20\">[Success: 22, Roll: 48] You sweep into a rat.</font>\r",
            );
            assert_eq!(
                parser
                    .offensive_colors
                    .get("Launrentinus Aelius")
                    .map(String::as_str),
                Some("#00cd20")
            );
            assert_eq!(
                parser.active_action.as_ref().unwrap().action_type,
                "combat.unclassified"
            );
            parser.active_action = None;
            parser.pending_command = None;
            parser.action_updates.clear();
            parser
                .offensive_colors
                .insert("Launrentinus Aelius".to_string(), "#00cd20".to_string());
            parser
                .characters
                .get_mut("Launrentinus Aelius")
                .unwrap()
                .offensive_color = Some("#00cd20".to_string());
            parser.pending_command = Some(PendingCommand {
                command_id: "command_defense".to_string(),
                command: "parry".to_string(),
                character: parser.active_character.clone(),
                sent_at_ms: Local::now().timestamp_millis(),
                state_before: ActionStateSnapshot::default(),
            });
            process_input_chunk(
                &mut parser,
                "<font color=\"#FFD700\">[Success: 72, Roll: 43] The rat strikes at you.</font>\r",
            );
            assert_eq!(
                parser.action_updates.last().unwrap().action_type,
                "combat.defense"
            );
            assert!(parser.active_action.is_none());
        }

        let unknown_combat_parser = Arc::new(Mutex::new(ParserState {
            active_character: Some("Launrentinus Aelius".to_string()),
            offensive_colors: BTreeMap::from([(
                "Launrentinus Aelius".to_string(),
                "#8844aa".to_string(),
            )]),
            ..ParserState::default()
        }));
        begin_action_command(
            &unknown_combat_parser,
            "command_unknown_attack",
            "unknown move",
        )
        .unwrap();
        {
            let mut parser = unknown_combat_parser.lock().unwrap();
            process_input_chunk(&mut parser, "You will be busy for one more second.\r");
            process_input_chunk(
                &mut parser,
                "<font color=\"#8844AA\">[Success: 18, Roll: 52] An unfamiliar maneuver strikes at a rat, but misses.</font>\r",
            );
            let action = parser.active_action.as_ref().unwrap();
            assert_eq!(action.action_type, "combat.unclassified");
            assert_eq!(action.outcome.hit, Some(true));
            assert!(
                action
                    .outcome
                    .action
                    .as_deref()
                    .unwrap()
                    .contains("An unfamiliar maneuver")
            );
        }

        let noncombat_parser = Arc::new(Mutex::new(ParserState {
            active_character: Some("Launrentinus Aelius".to_string()),
            ..ParserState::default()
        }));
        begin_action_command(&noncombat_parser, "command_skill", "cook stew").unwrap();
        {
            let mut parser = noncombat_parser.lock().unwrap();
            process_input_chunk(&mut parser, "[Success: 67, Roll: 31] You prepare a stew.\r");
            let action = parser.action_updates.last().unwrap();
            assert_eq!(action.action_type, "action.unclassified");
            assert_eq!(action.action_name, "Unclassified Action");
            assert_eq!(action.outcome.success, Some(67));
            assert_eq!(action.outcome.roll, Some(31));
            assert_eq!(action.outcome.hit, None);
            assert_eq!(
                action.outcome.action.as_deref(),
                Some("[Success: 67, Roll: 31] You prepare a stew.")
            );
        }

        let parser = Arc::new(Mutex::new(ParserState {
            active_character: Some("Launrentinus Aelius".to_string()),
            offensive_colors: BTreeMap::from([(
                "Launrentinus Aelius".to_string(),
                "#00cd20".to_string(),
            )]),
            ..ParserState::default()
        }));
        begin_action_command(&parser, "command_shot", "st").unwrap();
        {
            let mut parser = parser.lock().unwrap();
            process_input_chunk(&mut parser, "You will be busy for one more second.\r");
            process_input_chunk(
                &mut parser,
                "<font color=\"#FFD700\">[Success: 95, Roll: 65] A mottled wiry rat misses you with its claws.</font>\r",
            );
            let defense = parser
                .action_updates
                .iter()
                .find(|action| action.action_type == "combat.defense")
                .unwrap()
                .clone();
            assert_eq!(defense.outcome.success, Some(95));
            assert!(parser.active_action.is_none());

            process_input_chunk(
                &mut parser,
                "<font color=\"#00CD20\">[Success: 5, Roll: 19] Stepping inside a hound's guard, you fire an arrow.</font>\r",
            );
            let shot = parser.active_action.as_ref().unwrap();
            assert_eq!(shot.command_id, "command_shot");
            assert_eq!(shot.action_type, "combat.unclassified");
            assert_eq!(shot.outcome.success, Some(5));
            assert!(
                shot.outcome
                    .action
                    .as_deref()
                    .unwrap()
                    .contains("fire an arrow")
            );
            let defense_after = parser
                .action_updates
                .iter()
                .find(|action| action.id == defense.id)
                .unwrap();
            assert_eq!(defense_after.action_type, "combat.defense");
            assert_eq!(defense_after.outcome.success, Some(95));
            assert!(
                !defense_after
                    .outcome
                    .action
                    .as_deref()
                    .unwrap()
                    .contains("fire an arrow")
            );
        }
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
            event.event_type == "character.lighting.changed" && event.data["value"] == "47"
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
        assert_eq!(
            character
                .state_confidence
                .get("lighting")
                .map(String::as_str),
            Some("confirmed")
        );
        assert_eq!(
            parser
                .events
                .iter()
                .filter(|event| event.event_type == "character.lighting.changed")
                .count(),
            1
        );

        process_input_chunk(&mut parser, "\r");
        let character = parser.characters.get("Launrentinus Aelius").unwrap();
        assert_eq!(character.lighting.as_deref(), Some("48"));
        assert_eq!(
            parser
                .events
                .iter()
                .filter(|event| event.event_type == "character.lighting.changed")
                .count(),
            2
        );
    }

    #[test]
    fn parses_skoot_nine_numeric_delimiters_without_clamping() {
        for line in ["SKOOT 9 50", "SKOOT 9,50", "SKOOT 9:50", "SKOOT 9=50"] {
            assert_eq!(
                parse_skoot_metric(line),
                Some(("lighting", "50".to_string()))
            );
        }
    }

    fn synthetic_log() -> String {
        let stun = "   </font><font color=\"#e12000\">   A massive aralex is stunned!</font>";
        let miss = "<font color=\"#228b22\">[Success: 40, Roll: 75] You swing at a massive aralex, but miss.</font>";
        let hit = "</font><font color=\"#228B22\">[Success: 40, Roll: 75] Tilting your shield forward, you slam the rim up into a massive aralex! </font><font color=\"#7CFC00\"> Critical Hit! </font>";
        let (hit_head, hit_tail) = hit.split_at(60);
        // Mirrors log_raw: "[stamp] Direction\n" + text + "\n".
        [
            "[2026-10-22 15:00:00.000] Receive\nLogin: \r\nYou see a quiet room.\r\n\n",
            "[2026-10-22 15:00:01.000] Send\nSKOTOS Zealous 0.7.12.2\n\n",
            "[2026-10-22 15:00:02.000] Send\nofcht massive aralex\n\n",
            &format!("[2026-10-22 15:00:02.500] Receive\n{miss}\r\n\r\n\n"),
            "[2026-10-22 15:00:09.000] Receive\n\r\nYou are no longer busy.\r\n\n",
            "[2026-10-22 15:00:10.000] Send\nofcht massive aralex\n\n",
            &format!("[2026-10-22 15:00:10.500] Receive\n{stun}\r\n{hit_head}\n"),
            &format!("[2026-10-22 15:00:10.600] Receive\n{hit_tail}\r\n\r\n\n"),
            "[2026-10-22 15:00:17.000] Receive\n\r\nYou are no longer busy.\r\n\n",
        ]
        .concat()
    }

    #[test]
    fn parses_raw_log_headers_directions_and_multiline_entries() {
        let log = "[2026-10-22 15:00:00.000] Receive\nfirst\r\nsecond\r\n\n\
                   [2026-10-22 15:00:01.250] Send\nlook\n\n\
                   [2026-10-22 15:00:02.000] Receive\npartial line";
        let (entries, malformed) = parse_raw_log(log, 0);
        assert_eq!(malformed, 0);
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].direction, RawLogDirection::Receive);
        assert_eq!(entries[0].text, "first\r\nsecond\r\n");
        assert_eq!(entries[1].direction, RawLogDirection::Send);
        assert_eq!(entries[1].text, "look\n");
        assert_eq!(entries[2].text, "partial line");
        assert_eq!(entries[1].timestamp_ms - entries[0].timestamp_ms, 1250);
        assert!(
            entries
                .iter()
                .all(|entry| !entry.text.contains("] Receive"))
        );
    }

    #[test]
    fn raw_log_parser_drops_damaged_interleaved_entries() {
        let log = "[2026-10-22 15:00:00.000] Receive\nok\r\n\n\
                   [2026-10-22 15:00:02.222] Send[\nrocht\n\n\
                   2026-10-22 15:00:02.221] Receive\nleaked?\n\n\
                   [2026-10-22 15:00:03.000] Receive\nafter\r\n\n";
        let (entries, malformed) = parse_raw_log(log, 0);
        assert_eq!(malformed, 2);
        let texts: Vec<_> = entries.iter().map(|entry| entry.text.as_str()).collect();
        assert_eq!(texts, ["ok\r\n", "after\r\n"]);
    }

    #[test]
    fn parses_logs_written_without_timestamps() {
        let log = "Receive\nYou see a room.\r\n\nSend\nrocht\n\nReceive\n[Success: 8, Roll: 41] hit\r\n\n";
        let start = log_start_ms_from_file_name("Iridine_RawLog_2026-10-22_15-00-00.log").unwrap();
        let (entries, malformed) = parse_raw_log(log, start);
        assert_eq!(malformed, 0);
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[1].direction, RawLogDirection::Send);
        assert_eq!(entries[1].text, "rocht\n");
        assert!(entries[0].timestamp_ms > start && entries[2].timestamp_ms > entries[1].timestamp_ms);
        assert!(log_start_ms_from_file_name("other.log").is_none());
    }

    #[test]
    fn replay_matches_live_path_and_uses_log_time() {
        let log = synthetic_log();
        let (entries, _) = parse_raw_log(&log, 0);

        // Live path: same helpers the connection reader and send_command call.
        let live = Arc::new(Mutex::new(ParserState::default()));
        let mut live_records = Vec::new();
        for entry in &entries {
            match entry.direction {
                RawLogDirection::Receive => {
                    let ingested = ingest_received_text(&mut live.lock().unwrap(), &entry.text);
                    live_records.extend(ingested.action_updates);
                }
                RawLogDirection::Send if !is_login_handshake_send(&entry.text) => {
                    let command = entry.text.trim_end();
                    apply_parser_capture(&mut live.lock().unwrap(), command);
                    begin_action_command(
                        &live,
                        &format!("live_command_{}", entry.timestamp_ms),
                        command,
                    )
                    .unwrap();
                    live_records.extend(take_action_updates(&mut live.lock().unwrap()));
                }
                RawLogDirection::Send => {}
            }
        }

        let directory = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("replay-test-synthetic");
        let logs = directory.join("logs");
        let output = directory.join("out");
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&logs).unwrap();
        fs::write(logs.join("Iridine_RawLog_2026-10-22_15-00-00.log"), &log).unwrap();
        // Stale history must be cleared, but unrelated files must survive.
        fs::create_dir_all(&output).unwrap();
        fs::write(output.join("combat-offensive.jsonl"), "stale\n").unwrap();
        fs::write(output.join("offensive-colors.json"), "{}").unwrap();

        let summary = rebuild_action_history(&logs, &output, |_| {}).unwrap();
        assert!(summary.errors.is_empty(), "{:?}", summary.errors);
        assert_eq!(summary.files, 1);
        assert_eq!(summary.entries, 9);
        assert!(output.join("offensive-colors.json").exists());

        let written = fs::read_to_string(output.join("combat-offensive.jsonl")).unwrap();
        assert!(!written.contains("stale"));
        let mut replayed: BTreeMap<String, ActionRecord> = BTreeMap::new();
        for line in written.lines() {
            let record: ActionRecord = serde_json::from_str(line).unwrap();
            replayed.insert(record.id.clone(), record);
        }
        let live_final = latest_action_updates(live_records);
        assert_eq!(replayed.len(), live_final.len());
        assert_eq!(summary.actions, live_final.len());
        assert!(!live_final.is_empty());

        let replayed: Vec<_> = {
            let mut records: Vec<_> = replayed.into_values().collect();
            records.sort_by_key(|record| record.sent_at_ms);
            records
        };
        for (replayed, live) in replayed.iter().zip(&live_final) {
            assert_eq!(
                serde_json::to_value(&replayed.outcome).unwrap(),
                serde_json::to_value(&live.outcome).unwrap()
            );
            assert_eq!(replayed.action_type, live.action_type);
            assert_eq!(replayed.command, live.command);
            assert_eq!(replayed.status, live.status);
        }
        let action = &replayed[1];
        assert!(!replayed[0].outcome.caused_stun);
        assert!(action.outcome.caused_stun);
        assert_eq!(action.command, "ofcht massive aralex");
        assert_eq!(action.sent_at_ms, entries[5].timestamp_ms);
        assert_eq!(replayed[0].sent_at_ms, entries[2].timestamp_ms);
        assert_eq!(summary.caused_stun, 1);
        assert!(!output.join("action-history.jsonl").exists());
        let _ = fs::remove_dir_all(&directory);
    }
}

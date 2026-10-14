use reqwest::cookie::{CookieStore, Jar};
use chrono::Local;
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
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

            start_reader_thread(app, reader_stream, state.login_phase.clone());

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
            let command_id = record_command_send(
                &app,
                stream,
                &command_data,
                command.trim(),
                source,
                reason,
            )?;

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

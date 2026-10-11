use reqwest::cookie::{CookieStore, Jar};
use serde::Serialize;
use std::{
    io::{ErrorKind, Read, Write},
    net::TcpStream,
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};
use tauri::{AppHandle, Emitter};

const GAME_HOST: &str = "game.eternalcitygame.com";
const GAME_PORT: u16 = 6730;
const SKOTOS_HANDSHAKE: &str = "SKOTOS Zealous 0.7.12.2";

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
}

fn input_mode_for_phase(phase: LoginPhase) -> String {
    match phase {
        LoginPhase::WaitingForUsername => "username".to_string(),
        LoginPhase::WaitingForPassword => "password".to_string(),
        _ => "command".to_string(),
    }
}

fn emit_output(app: &AppHandle, text: impl Into<String>, input_mode: Option<String>) {
    let _ = app.emit(
        "game-output",
        ServerOutput {
            text: text.into(),
            input_mode,
        },
    );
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

                    emit_output(&app, text.clone(), None);

                    if text.contains("Login:") {
                        let authenticated = login_phase
                            .lock()
                            .map(|phase| *phase == LoginPhase::Authenticated)
                            .unwrap_or(false);

                        if !authenticated {
                            let _ = send_raw(
                                &mut reader_stream,
                                &format!("{}\n", SKOTOS_HANDSHAKE),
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
fn send_command(command: String, state: tauri::State<ClientState>) -> Result<CommandResult, String> {
    let mut stream_guard = state
        .stream
        .lock()
        .map_err(|_| "Could not lock connection state.".to_string())?;

    let stream = stream_guard
        .as_mut()
        .ok_or_else(|| "Not connected to the game server.".to_string())?;

    let phase = *state
        .login_phase
        .lock()
        .map_err(|_| "Could not lock login phase.".to_string())?;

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

            send_raw(
                stream,
                &format!("USER {}\nSECRET NONE\nHASH {}\n", username, login_hash),
            )?;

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
            })
        }
        _ => {
            send_raw(stream, &format!("{}\n", command))?;

            Ok(CommandResult {
                text: String::new(),
                input_mode: "command".to_string(),
                echo_command: true,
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
            send_command
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
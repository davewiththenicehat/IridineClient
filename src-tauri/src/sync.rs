use chrono::Local;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

/// Sync metadata tracking
#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct SyncMetadata {
    pub device_name: String,
    pub last_sync_time: String,
    pub last_synced_delta: Option<String>,
    pub last_synced_record_id: u64,
    #[serde(default)]
    pub last_synced_line_counts: BTreeMap<String, usize>,
    pub google_drive_folder_id: Option<String>,
}

impl Default for SyncMetadata {
    fn default() -> Self {
        Self {
            device_name: get_computer_name(),
            last_sync_time: Local::now().to_rfc3339(),
            last_synced_delta: None,
            last_synced_record_id: 0,
            last_synced_line_counts: BTreeMap::new(),
            google_drive_folder_id: None,
        }
    }
}

/// Get computer name from OS
pub fn get_computer_name() -> String {
    #[cfg(target_os = "windows")]
    {
        std::env::var("COMPUTERNAME")
            .or_else(|_| std::env::var("USERNAME"))
            .unwrap_or_else(|_| "Unknown-PC".to_string())
    }

    #[cfg(target_os = "linux")]
    {
        std::env::var("HOSTNAME")
            .or_else(|_| {
                fs::read_to_string("/etc/hostname")
                    .map(|s| s.trim().to_string())
            })
            .unwrap_or_else(|_| "Unknown-Linux".to_string())
    }

    #[cfg(target_os = "macos")]
    {
        std::env::var("HOSTNAME")
            .unwrap_or_else(|_| "Unknown-Mac".to_string())
    }
}

/// Get sync metadata file path
pub fn get_metadata_path(data_dir: &Path) -> PathBuf {
    data_dir.join("sync_metadata.json")
}

/// Load sync metadata
pub fn load_metadata(data_dir: &Path) -> Result<SyncMetadata, String> {
    let path = get_metadata_path(data_dir);
    match fs::read_to_string(&path) {
        Ok(content) => serde_json::from_str(&content)
            .map_err(|e| format!("Failed to parse metadata: {}", e)),
        Err(_) => Ok(SyncMetadata::default()),
    }
}

/// Save sync metadata
pub fn save_metadata(data_dir: &Path, metadata: &SyncMetadata) -> Result<(), String> {
    let path = get_metadata_path(data_dir);
    let json = serde_json::to_string_pretty(metadata)
        .map_err(|e| format!("Failed to serialize metadata: {}", e))?;
    fs::write(&path, json)
        .map_err(|e| format!("Failed to write metadata: {}", e))
}

/// Get list of local log files
pub fn get_local_log_files(log_dir: &Path) -> Result<Vec<String>, String> {
    if !log_dir.exists() {
        return Ok(Vec::new());
    }

    let mut files = Vec::new();
    for entry in fs::read_dir(log_dir)
        .map_err(|e| format!("Failed to read log directory: {}", e))?
    {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        if path.is_file() {
            if let Some(filename) = path.file_name() {
                if let Some(name) = filename.to_str() {
                    if name.starts_with("Iridine_RawLog_") && name.ends_with(".log") {
                        files.push(name.to_string());
                    }
                }
            }
        }
    }
    files.sort();
    Ok(files)
}

/// Get list of JSONL files that need syncing
pub fn get_jsonl_files(data_dir: &Path) -> Result<Vec<PathBuf>, String> {
    let jsonl_files = vec![
        "combat-offensive.jsonl",
        "combat-defensive.jsonl",
        "noncombat.jsonl",
        "action-history.jsonl",
        "audit-history.jsonl",
    ];

    let mut found_files = Vec::new();
    for filename in jsonl_files {
        let path = data_dir.join(filename);
        if path.exists() {
            found_files.push(path);
        }
    }
    Ok(found_files)
}

/// Get new records from JSONL file since last sync ID
pub fn get_new_records_since(
    jsonl_path: &Path,
    last_id: u64,
) -> Result<Vec<String>, String> {
    if !jsonl_path.exists() {
        return Ok(Vec::new());
    }

    let content = fs::read_to_string(jsonl_path)
        .map_err(|e| format!("Failed to read JSONL: {}", e))?;

    let mut new_records = Vec::new();
    for line in content.lines() {
        if line.trim().is_empty() {
            continue;
        }

        // Extract ID from JSON record
        if let Ok(record) = serde_json::from_str::<serde_json::Value>(line) {
            // Try to get ID field (could be different names)
            let record_id: u64 = record
                .get("id")
                .and_then(|v| v.as_str())
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);

            if record_id > last_id {
                new_records.push(line.to_string());
            }
        }
    }

    Ok(new_records)
}

/// Create delta filename with timestamp
pub fn create_delta_filename(base_name: &str, timestamp: &str) -> String {
    let base = base_name.replace(".jsonl", "");
    format!("{}.delta.{}.jsonl", base, timestamp)
}

/// Merge delta files into main JSONL (deduplicating by ID)
pub fn merge_delta_into_main(
    main_path: &Path,
    delta_content: &str,
) -> Result<(), String> {
    // Read existing main file
    let mut existing_records: Vec<serde_json::Value> = Vec::new();
    let mut existing_ids: std::collections::HashSet<String> = std::collections::HashSet::new();

    if main_path.exists() {
        let content = fs::read_to_string(main_path)
            .map_err(|e| format!("Failed to read main file: {}", e))?;
        for line in content.lines() {
            if let Ok(record) = serde_json::from_str::<serde_json::Value>(line) {
                if let Some(id) = record.get("id").and_then(|v| v.as_str()) {
                    existing_ids.insert(id.to_string());
                    existing_records.push(record);
                }
            }
        }
    }

    // Add new records from delta (skip duplicates)
    for line in delta_content.lines() {
        if let Ok(record) = serde_json::from_str::<serde_json::Value>(line) {
            if let Some(id) = record.get("id").and_then(|v| v.as_str()).map(|s| s.to_string()) {
                if !existing_ids.contains(&id) {
                    existing_records.push(record);
                    existing_ids.insert(id);
                }
            }
        }
    }

    // Write merged file
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .open(main_path)
        .map_err(|e| format!("Failed to open main file for writing: {}", e))?;

    for record in existing_records {
        let line = serde_json::to_string(&record)
            .map_err(|e| format!("Failed to serialize record: {}", e))?;
        writeln!(file, "{}", line)
            .map_err(|e| format!("Failed to write record: {}", e))?;
    }

    Ok(())
}

/// OAuth token storage
#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct SyncToken {
    pub refresh_token: String,
    pub access_token: String,
    pub token_type: String,
    pub expires_at: i64,
}

/// Get OAuth token file path
pub fn get_token_path(data_dir: &Path) -> PathBuf {
    data_dir.join("sync_token.json")
}

/// Load OAuth token
pub fn load_token(data_dir: &Path) -> Result<SyncToken, String> {
    let path = get_token_path(data_dir);
    match fs::read_to_string(&path) {
        Ok(content) => serde_json::from_str(&content)
            .map_err(|e| format!("Failed to parse token: {}", e)),
        Err(_) => Err("Token not found".to_string()),
    }
}

/// Save OAuth token
pub fn save_token(data_dir: &Path, token: &SyncToken) -> Result<(), String> {
    let path = get_token_path(data_dir);
    let json = serde_json::to_string_pretty(token)
        .map_err(|e| format!("Failed to serialize token: {}", e))?;
    fs::write(&path, json)
        .map_err(|e| format!("Failed to write token: {}", e))
}

/// Initialize the sync background thread
pub fn start_sync_thread(
    data_dir: PathBuf,
    _log_dir: PathBuf,
) -> Arc<Mutex<Option<SyncMetadata>>> {
    let metadata = Arc::new(Mutex::new(None));
    let metadata_clone = Arc::clone(&metadata);

    thread::spawn(move || {
        // Initial load
        if let Ok(meta) = load_metadata(&data_dir) {
            if let Ok(mut m) = metadata_clone.lock() {
                *m = Some(meta);
            }
        }

        // Sync every 60 seconds
        loop {
            thread::sleep(Duration::from_secs(60));

            // Check for changes and upload
            // This is placeholder - actual Google Drive implementation will go here
            if let Ok(meta) = load_metadata(&data_dir) {
                if let Ok(mut m) = metadata_clone.lock() {
                    *m = Some(meta);
                }
            }
        }
    });

    metadata
}

/// Generate OAuth authorization URL for user browser login
pub fn generate_oauth_auth_url(client_id: &str, redirect_uri: &str) -> String {
    format!(
        "https://accounts.google.com/o/oauth2/v2/auth?client_id={}&redirect_uri={}&response_type=code&scope=https://www.googleapis.com/auth/drive&access_type=offline&prompt=consent",
        client_id,
        urlencoding::encode(redirect_uri)
    )
}

/// Exchange authorization code for access token
pub async fn exchange_code_for_token(
    client_id: &str,
    client_secret: &str,
    code: &str,
    redirect_uri: &str,
) -> Result<SyncToken, String> {
    let params = [
        ("code", code),
        ("client_id", client_id),
        ("client_secret", client_secret),
        ("redirect_uri", redirect_uri),
        ("grant_type", "authorization_code"),
    ];

    let client = reqwest::Client::new();
    let response = client
        .post("https://oauth2.googleapis.com/token")
        .form(&params)
        .send()
        .await
        .map_err(|e| format!("Failed to exchange code: {}", e))?;

    let token_data: serde_json::Value = response
        .json()
        .await
        .map_err(|e| format!("Failed to parse token response: {}", e))?;

    let token = SyncToken {
        refresh_token: token_data["refresh_token"]
            .as_str()
            .ok_or("No refresh token in response")?
            .to_string(),
        access_token: token_data["access_token"]
            .as_str()
            .ok_or("No access token in response")?
            .to_string(),
        token_type: token_data["token_type"]
            .as_str()
            .unwrap_or("Bearer")
            .to_string(),
        expires_at: chrono::Utc::now().timestamp()
            + token_data["expires_in"].as_i64().unwrap_or(3600),
    };

    Ok(token)
}

/// Refresh an access token using refresh token
pub async fn refresh_access_token(
    client_id: &str,
    client_secret: &str,
    refresh_token: &str,
) -> Result<String, String> {
    let params = [
        ("client_id", client_id),
        ("client_secret", client_secret),
        ("refresh_token", refresh_token),
        ("grant_type", "refresh_token"),
    ];

    let client = reqwest::Client::new();
    let response = client
        .post("https://oauth2.googleapis.com/token")
        .form(&params)
        .send()
        .await
        .map_err(|e| format!("Failed to refresh token: {}", e))?;

    let token_data: serde_json::Value = response
        .json()
        .await
        .map_err(|e| format!("Failed to parse refresh response: {}", e))?;

    Ok(token_data["access_token"]
        .as_str()
        .ok_or("No access token in response")?
        .to_string())
}

/// Google Drive file info
#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct DriveFile {
    pub id: String,
    pub name: String,
    pub modified_time: String,
    pub size: u64,
    #[serde(default)]
    pub md5_checksum: Option<String>,
}

#[derive(Clone, Serialize, Debug)]
pub struct SyncUploadProgress {
    pub current: usize,
    pub total: usize,
    pub file_name: String,
    pub uploading: bool,
}

fn settings_need_upload(local_checksum: &str, remote_settings: Option<&DriveFile>) -> bool {
    remote_settings.and_then(|file| file.md5_checksum.as_deref()) != Some(local_checksum)
}

async fn parse_drive_json_response(
    response: reqwest::Response,
    operation: &str,
) -> Result<serde_json::Value, String> {
    let status = response.status();
    let body = response
        .text()
        .await
        .map_err(|e| format!("Failed to read Google Drive {operation} response: {e}"))?;

    if !status.is_success() {
        return Err(format!(
            "Google Drive {operation} failed (HTTP {status}): {body}"
        ));
    }

    serde_json::from_str(&body)
        .map_err(|e| format!("Failed to parse Google Drive {operation} response: {e}"))
}

/// Find or create the IridineClient root folder on Google Drive
pub async fn get_or_create_iridine_folder(
    access_token: &str,
) -> Result<String, String> {
    let client = reqwest::Client::new();

    // Search for existing IridineClient folder
    let query = "name='IridineClient' and mimeType='application/vnd.google-apps.folder' and trashed=false";
    let search_url = format!(
        "https://www.googleapis.com/drive/v3/files?q={}&spaces=drive&fields=files(id,name)",
        urlencoding::encode(query)
    );

    let response = client
        .get(&search_url)
        .bearer_auth(access_token)
        .send()
        .await
        .map_err(|e| format!("Failed to search for folder: {}", e))?;

    let data = parse_drive_json_response(response, "folder search").await?;

    // If folder exists, return its ID
    if let Some(files) = data["files"].as_array() {
        if !files.is_empty() {
            if let Some(id) = files[0]["id"].as_str() {
                return Ok(id.to_string());
            }
        }
    }

    // Create folder if it doesn't exist
    let create_payload = serde_json::json!({
        "name": "IridineClient",
        "mimeType": "application/vnd.google-apps.folder"
    });

    let response = client
        .post("https://www.googleapis.com/drive/v3/files?fields=id")
        .bearer_auth(access_token)
        .json(&create_payload)
        .send()
        .await
        .map_err(|e| format!("Failed to create folder: {}", e))?;

    let data = parse_drive_json_response(response, "folder creation").await?;

    Ok(data["id"]
        .as_str()
        .ok_or_else(|| format!("Google Drive folder creation response did not contain an ID: {data}"))?
        .to_string())
}

/// Get or create device-specific subfolder on Google Drive
pub async fn get_or_create_device_folder(
    access_token: &str,
    parent_folder_id: &str,
    device_name: &str,
) -> Result<String, String> {
    let client = reqwest::Client::new();

    // Search for existing device folder
    let query = format!(
        "name='{}' and mimeType='application/vnd.google-apps.folder' and '{}' in parents and trashed=false",
        device_name, parent_folder_id
    );
    let search_url = format!(
        "https://www.googleapis.com/drive/v3/files?q={}&spaces=drive&fields=files(id,name)",
        urlencoding::encode(&query)
    );

    let response = client
        .get(&search_url)
        .bearer_auth(access_token)
        .send()
        .await
        .map_err(|e| format!("Failed to search for device folder: {}", e))?;

    let data = parse_drive_json_response(response, "device-folder search").await?;

    if let Some(files) = data["files"].as_array() {
        if !files.is_empty() {
            if let Some(id) = files[0]["id"].as_str() {
                return Ok(id.to_string());
            }
        }
    }

    // Create device folder
    let create_payload = serde_json::json!({
        "name": device_name,
        "mimeType": "application/vnd.google-apps.folder",
        "parents": [parent_folder_id]
    });

    let response = client
        .post("https://www.googleapis.com/drive/v3/files?fields=id")
        .bearer_auth(access_token)
        .json(&create_payload)
        .send()
        .await
        .map_err(|e| format!("Failed to create device folder: {}", e))?;

    let data = parse_drive_json_response(response, "device-folder creation").await?;

    Ok(data["id"]
        .as_str()
        .ok_or_else(|| format!("Google Drive device-folder creation response did not contain an ID: {data}"))?
        .to_string())
}

fn drive_upload_body(
    file_name: &str,
    parent_folder_id: Option<&str>,
    file_data: &[u8],
) -> Result<(String, Vec<u8>), String> {
    let mut file_metadata = serde_json::json!({
        "name": file_name,
        "mimeType": "application/octet-stream"
    });
    if let Some(parent_folder_id) = parent_folder_id {
        file_metadata["parents"] = serde_json::json!([parent_folder_id]);
    }
    let metadata = serde_json::to_vec(&file_metadata)
        .map_err(|e| format!("Failed to serialize upload metadata: {e}"))?;

    let boundary = (0u64..)
        .map(|index| format!("iridine-client-upload-{index}"))
        .find(|candidate| {
            let bytes = candidate.as_bytes();
            !metadata.windows(bytes.len()).any(|window| window == bytes)
                && !file_data.windows(bytes.len()).any(|window| window == bytes)
        })
        .ok_or("Could not generate an upload boundary")?;

    let mut body = Vec::new();
    body.extend_from_slice(
        format!("--{boundary}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n")
            .as_bytes(),
    );
    body.extend_from_slice(&metadata);
    body.extend_from_slice(
        format!("\r\n--{boundary}\r\nContent-Type: application/octet-stream\r\n\r\n").as_bytes(),
    );
    body.extend_from_slice(file_data);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    Ok((boundary, body))
}

async fn parse_drive_upload_response(response: reqwest::Response) -> Result<String, String> {
    let data = parse_drive_json_response(response, "upload").await?;
    data["id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .map(str::to_string)
        .ok_or_else(|| format!("Google Drive upload response did not contain an ID: {data}"))
}

/// Upload a file to Google Drive
pub async fn upload_file_to_drive(
    access_token: &str,
    file_path: &Path,
    parent_folder_id: &str,
    file_name: &str,
    existing_file_id: Option<&str>,
) -> Result<String, String> {
    let file_data = fs::read(file_path)
        .map_err(|e| format!("Failed to read file: {}", e))?;

    let client = reqwest::Client::new();

    let (boundary, body) = drive_upload_body(
        file_name,
        existing_file_id.is_none().then_some(parent_folder_id),
        &file_data,
    )?;
    let url = match existing_file_id {
        Some(file_id) => format!(
            "https://www.googleapis.com/upload/drive/v3/files/{}?uploadType=multipart&fields=id",
            urlencoding::encode(file_id)
        ),
        None => "https://www.googleapis.com/upload/drive/v3/files?uploadType=multipart&fields=id".to_string(),
    };
    let request = match existing_file_id {
        Some(_) => client.patch(url),
        None => client.post(url),
    };
    let response = request
        .bearer_auth(access_token)
        .header(
            reqwest::header::CONTENT_TYPE,
            format!("multipart/related; boundary={boundary}"),
        )
        .body(body)
        .send()
        .await
        .map_err(|e| format!("Failed to upload file: {}", e))?;

    parse_drive_upload_response(response).await
}

/// List files in a Google Drive folder
pub async fn list_drive_files(
    access_token: &str,
    folder_id: &str,
    _file_pattern: Option<&str>,
) -> Result<Vec<DriveFile>, String> {
    let client = reqwest::Client::new();

    let query = format!("'{}' in parents and trashed=false", folder_id);

    let search_url = format!(
        "https://www.googleapis.com/drive/v3/files?q={}&spaces=drive&fields=files(id,name,modifiedTime,size,md5Checksum)",
        urlencoding::encode(&query)
    );

    let mut files = Vec::new();
    let mut page_token: Option<String> = None;
    loop {
        let mut request = client.get(&search_url).bearer_auth(access_token);
        if let Some(token) = &page_token {
            request = request.query(&[("pageToken", token)]);
        }
        let response = request
            .send()
            .await
            .map_err(|e| format!("Failed to list files: {}", e))?;
        let data = parse_drive_json_response(response, "file list").await?;

        if let Some(file_list) = data["files"].as_array() {
            for file in file_list {
                files.push(DriveFile {
                    id: file["id"].as_str().unwrap_or("").to_string(),
                    name: file["name"].as_str().unwrap_or("").to_string(),
                    modified_time: file["modifiedTime"].as_str().unwrap_or("").to_string(),
                    size: file["size"].as_str().and_then(|s| s.parse().ok()).unwrap_or(0),
                    md5_checksum: file["md5Checksum"].as_str().map(str::to_string),
                });
            }
        }
        page_token = data["nextPageToken"].as_str().map(str::to_string);
        if page_token.is_none() {
            break;
        }
    }

    Ok(files)
}

/// Download a file from Google Drive
pub async fn download_file_from_drive(
    access_token: &str,
    file_id: &str,
    output_path: &Path,
) -> Result<(), String> {
    let client = reqwest::Client::new();
    let url = format!("https://www.googleapis.com/drive/v3/files/{}", file_id);

    let response = client
        .get(&url)
        .bearer_auth(access_token)
        .query(&[("alt", "media")])
        .send()
        .await
        .map_err(|e| format!("Failed to download file: {}", e))?;

    let content = response
        .bytes()
        .await
        .map_err(|e| format!("Failed to read file content: {}", e))?;

    fs::write(output_path, content)
        .map_err(|e| format!("Failed to write file: {}", e))
}

/// Create a zip archive of configuration files
pub fn create_config_zip(
    data_dir: &Path,
    log_dir: &Path,
    output_path: &Path,
) -> Result<(), String> {
    use zip::ZipWriter;

    let zip_file = fs::File::create(output_path)
        .map_err(|e| format!("Failed to create zip file: {}", e))?;

    let mut zip = ZipWriter::new(zip_file);
    let options = zip::write::FileOptions::default();

    // Add settings file if it exists
    let settings_path = log_dir.join("logging-settings.json");
    if settings_path.exists() {
        let content = fs::read(&settings_path)
            .map_err(|e| format!("Failed to read settings: {}", e))?;
        zip.start_file("logging-settings.json", options)
            .map_err(|e| format!("Failed to add settings to zip: {}", e))?;
        zip.write_all(&content)
            .map_err(|e| format!("Failed to write settings to zip: {}", e))?;
    }

    // Add automations file if it exists
    let automation_path = data_dir.join("automation.json");
    if automation_path.exists() {
        let content = fs::read(&automation_path)
            .map_err(|e| format!("Failed to read automations: {}", e))?;
        zip.start_file("automation.json", options)
            .map_err(|e| format!("Failed to add automations to zip: {}", e))?;
        zip.write_all(&content)
            .map_err(|e| format!("Failed to write automations to zip: {}", e))?;
    }

    zip.finish()
        .map_err(|e| format!("Failed to finalize zip: {}", e))?;

    Ok(())
}

/// Extract delta records from a JSONL file since last sync
pub fn extract_delta_records(
    jsonl_path: &Path,
    last_synced_id: u64,
) -> Result<(Vec<String>, u64), String> {
    if !jsonl_path.exists() {
        return Ok((Vec::new(), last_synced_id));
    }

    let content = fs::read_to_string(jsonl_path)
        .map_err(|e| format!("Failed to read JSONL: {}", e))?;

    let mut new_records = Vec::new();
    let mut max_id = last_synced_id;

    for line in content.lines() {
        if line.trim().is_empty() {
            continue;
        }

        if let Ok(record) = serde_json::from_str::<serde_json::Value>(line) {
            let record_id: u64 = record
                .get("id")
                .and_then(|v| v.as_str())
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);

            if record_id > last_synced_id {
                new_records.push(line.to_string());
                max_id = max_id.max(record_id);
            }
        }
    }

    Ok((new_records, max_id))
}

/// Create and save a delta file
pub fn create_delta_file(
    output_path: &Path,
    records: &[String],
) -> Result<(), String> {
    let mut file = fs::File::create(output_path)
        .map_err(|e| format!("Failed to create delta file: {}", e))?;

    for record in records {
        writeln!(file, "{}", record)
            .map_err(|e| format!("Failed to write delta record: {}", e))?;
    }

    Ok(())
}

/// Perform a full sync: detect changes and upload
pub async fn perform_full_sync(
    access_token: &str,
    data_dir: &Path,
    log_dir: &Path,
    raw_log_dir: &Path,
    device_folder_id: &str,
    mut on_progress: impl FnMut(SyncUploadProgress),
) -> Result<SyncMetadata, String> {
    let mut metadata = load_metadata(data_dir)?;
    let timestamp = chrono::Local::now().format("%Y-%m-%d-%H%M%S").to_string();
    let temp_dir = std::env::temp_dir().join(format!("iridine-sync-{}", timestamp));
    fs::create_dir_all(&temp_dir)
        .map_err(|e| format!("Failed to create temp dir: {}", e))?;

    // 1. Upload config zip
    let config_zip = temp_dir.join("settings.zip");
    create_config_zip(data_dir, log_dir, &config_zip)?;
    let remote_files = list_drive_files(access_token, device_folder_id, None).await?;
    let mut uploads: Vec<(PathBuf, String, Option<String>)> = Vec::new();
    let has_config_files = log_dir.join("logging-settings.json").is_file()
        || data_dir.join("automation.json").is_file();
    if has_config_files {
        let settings_checksum = format!(
            "{:x}",
            md5::compute(fs::read(&config_zip).map_err(|e| e.to_string())?)
        );
        let existing_settings = remote_files
            .iter()
            .find(|file| file.name == "settings.zip")
            .or_else(|| {
                remote_files
                    .iter()
                    .find(|file| file.name.starts_with("settings-") && file.name.ends_with(".zip"))
            });
        if settings_need_upload(&settings_checksum, existing_settings) {
            uploads.push((
                config_zip.clone(),
                "settings.zip".to_string(),
                existing_settings.map(|file| file.id.clone()),
            ));
        }
    }

    // 2. Stage JSONL deltas using per-file line counts.
    let jsonl_files = vec![
        "combat-offensive.jsonl",
        "combat-defensive.jsonl",
        "noncombat.jsonl",
        "action-history.jsonl",
        "audit-history.jsonl",
    ];

    let mut next_line_counts = metadata.last_synced_line_counts.clone();

    for filename in &jsonl_files {
        let jsonl_path = data_dir.join(filename);
        if !jsonl_path.exists() {
            continue;
        }

        let previous_count = metadata.last_synced_line_counts.get(*filename).copied().unwrap_or(0);
        let (delta_records, current_count) = extract_delta_records_since_line(&jsonl_path, previous_count)?;
        next_line_counts.insert((*filename).to_string(), current_count);

        if !delta_records.is_empty() {
            let delta_filename = format!("{}.delta.{}.jsonl", filename.trim_end_matches(".jsonl"), timestamp);
            let delta_path = temp_dir.join(&delta_filename);
            create_delta_file(&delta_path, &delta_records)?;
            uploads.push((delta_path, delta_filename, None));
        }
    }

    // 3. Upload raw logs that are not already in Drive.
    if raw_log_dir.exists() {
        let remote_log_names: std::collections::HashSet<String> = remote_files
            .iter()
            .map(|f| f.name.clone())
            .collect();

        let mut raw_logs = Vec::new();
        for entry in fs::read_dir(raw_log_dir)
            .map_err(|e| format!("Failed to read log directory: {}", e))?
        {
            let entry = entry.map_err(|e| e.to_string())?;
            let path = entry.path();
            if path.is_file() {
                if let Some(filename) = path.file_name().and_then(|n| n.to_str()) {
                    if filename.starts_with("Iridine_RawLog_") && filename.ends_with(".log") {
                        if !remote_log_names.contains(filename) {
                            let file_name = filename.to_string();
                            raw_logs.push((path, file_name, None));
                        }
                    }
                }
            }
        }
        raw_logs.sort_by(|a, b| a.1.cmp(&b.1));
        uploads.extend(raw_logs);
    }

    let total = uploads.len();
    on_progress(SyncUploadProgress {
        current: 0,
        total,
        file_name: String::new(),
        uploading: false,
    });
    for (index, (path, file_name, existing_file_id)) in uploads.into_iter().enumerate() {
        on_progress(SyncUploadProgress {
            current: index,
            total,
            file_name: file_name.clone(),
            uploading: true,
        });
        upload_file_to_drive(
            access_token,
            &path,
            device_folder_id,
            &file_name,
            existing_file_id.as_deref(),
        )
        .await?;
        on_progress(SyncUploadProgress {
            current: index + 1,
            total,
            file_name,
            uploading: false,
        });
    }

    // 4. Update metadata after every upload succeeds.
    metadata.last_sync_time = chrono::Local::now().to_rfc3339();
    metadata.last_synced_line_counts = next_line_counts;
    metadata.last_synced_delta = Some(format!("sync-{}", timestamp));
    save_metadata(data_dir, &metadata)?;

    // 5. Cleanup temp directory
    let _ = fs::remove_dir_all(&temp_dir);

    Ok(metadata)
}

fn extract_delta_records_since_line(
    jsonl_path: &Path,
    last_synced_line: usize,
) -> Result<(Vec<String>, usize), String> {
    let content = match fs::read_to_string(jsonl_path) {
        Ok(content) => content,
        Err(error) => return Err(format!("Failed to read JSONL: {error}")),
    };
    let lines: Vec<&str> = content.lines().filter(|line| !line.trim().is_empty()).collect();
    let start = if last_synced_line > lines.len() { 0 } else { last_synced_line };
    Ok((lines[start..].iter().map(|line| (*line).to_string()).collect(), lines.len()))
}

/// Download and merge remote deltas
pub async fn download_and_merge_deltas(
    access_token: &str,
    data_dir: &Path,
    log_dir: &Path,
    device_folder_id: &str,
    _remote_metadata: &SyncMetadata,
) -> Result<(), String> {
    let temp_dir = std::env::temp_dir().join(format!(
        "iridine-download-{}",
        chrono::Local::now().format("%Y%m%d-%H%M%S")
    ));
    fs::create_dir_all(&temp_dir)
        .map_err(|e| format!("Failed to create temp dir: {}", e))?;

    let remote_files = list_drive_files(access_token, device_folder_id, None)
        .await?;

    // Download and merge JSONL deltas
    for file in &remote_files {
        if file.name.contains(".delta.") && file.name.ends_with(".jsonl") {
            let Some((base_name, _)) = file.name.split_once(".delta.") else { continue };
            let local_jsonl = data_dir.join(format!("{base_name}.jsonl"));

            // Download delta
            let delta_temp = temp_dir.join(&file.name);
            download_file_from_drive(access_token, &file.id, &delta_temp)
                .await?;

            // Read delta content
            let delta_content = fs::read_to_string(&delta_temp)
                .map_err(|e| format!("Failed to read delta: {}", e))?;

            // Merge into main JSONL
            merge_delta_into_main(&local_jsonl, &delta_content)?;
        }
    }

    // Download and restore settings
    for file in &remote_files {
        if file.name.starts_with("settings-") && file.name.ends_with(".zip") {
            let zip_temp = temp_dir.join(&file.name);
            download_file_from_drive(access_token, &file.id, &zip_temp)
                .await?;

            // Extract zip contents
            extract_config_zip(&zip_temp, data_dir, log_dir)?;
        }
    }

    // Cleanup
    let _ = fs::remove_dir_all(&temp_dir);

    Ok(())
}

/// Extract config files from a zip archive
pub fn extract_config_zip(zip_path: &Path, data_dir: &Path, log_dir: &Path) -> Result<(), String> {
    use zip::ZipArchive;

    let file = fs::File::open(zip_path)
        .map_err(|e| format!("Failed to open zip file: {}", e))?;

    let mut archive = ZipArchive::new(file)
        .map_err(|e| format!("Failed to read zip archive: {}", e))?;

    for i in 0..archive.len() {
        let mut file = archive
            .by_index(i)
            .map_err(|e| format!("Failed to read zip entry: {}", e))?;

        let output_path = if file.name() == "logging-settings.json" {
            log_dir.join(file.name())
        } else {
            data_dir.join(file.name())
        };

        if file.is_dir() {
            fs::create_dir_all(&output_path)
                .map_err(|e| format!("Failed to create directory: {}", e))?;
        } else {
            if let Some(parent) = output_path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("Failed to create parent dir: {}", e))?;
            }

            let mut outfile = fs::File::create(&output_path)
                .map_err(|e| format!("Failed to create output file: {}", e))?;

            std::io::copy(&mut file, &mut outfile)
                .map_err(|e| format!("Failed to extract file: {}", e))?;
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_get_computer_name() {
        let name = get_computer_name();
        assert!(!name.is_empty());
        assert_ne!(name, "Unknown-PC");
    }

    #[test]
    fn test_delta_filename() {
        let delta = create_delta_filename("combat-offensive.jsonl", "2026-11-14-2250");
        assert_eq!(delta, "combat-offensive.delta.2026-11-14-2250.jsonl");
    }

    #[test]
    fn jsonl_deltas_use_per_file_line_offsets_and_reset_after_truncation() {
        let directory = std::env::temp_dir().join(format!(
            "iridine-sync-lines-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap()
        ));
        fs::create_dir(&directory).unwrap();
        let path = directory.join("actions.jsonl");
        fs::write(&path, "{\"id\":\"action-a\"}\n{\"id\":\"action-b\"}\n").unwrap();

        assert_eq!(
            extract_delta_records_since_line(&path, 1).unwrap(),
            (vec![r#"{"id":"action-b"}"#.to_string()], 2)
        );
        fs::write(&path, "{\"id\":\"action-new\"}\n").unwrap();
        assert_eq!(
            extract_delta_records_since_line(&path, 2).unwrap(),
            (vec![r#"{"id":"action-new"}"#.to_string()], 1)
        );

        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn config_archive_reads_settings_from_log_directory() {
        let directory = std::env::temp_dir().join(format!(
            "iridine-sync-settings-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap()
        ));
        let data_dir = directory.join("data");
        let log_dir = directory.join("Logs");
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(&log_dir).unwrap();
        fs::write(log_dir.join("logging-settings.json"), "{\"raw_enabled\":true}").unwrap();
        let archive_path = directory.join("settings.zip");

        create_config_zip(&data_dir, &log_dir, &archive_path).unwrap();

        let mut archive = zip::ZipArchive::new(fs::File::open(&archive_path).unwrap()).unwrap();
        let mut settings = String::new();
        use std::io::Read;
        archive.by_name("logging-settings.json").unwrap().read_to_string(&mut settings).unwrap();
        assert_eq!(settings, "{\"raw_enabled\":true}");

        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn unchanged_settings_are_not_scheduled_for_upload() {
        let remote = DriveFile {
            id: "settings-id".to_string(),
            name: "settings.zip".to_string(),
            modified_time: String::new(),
            size: 12,
            md5_checksum: Some("same".to_string()),
        };
        assert!(!settings_need_upload("same", Some(&remote)));
        assert!(settings_need_upload("changed", Some(&remote)));
        assert!(settings_need_upload("same", None));
    }

    #[test]
    fn drive_upload_body_contains_metadata_and_unmodified_file() {
        let file = b"binary \x00\r\n--iridine-client-upload-0\r\n\xff";
        let (boundary, body) = drive_upload_body("a\"b.zip", Some("parent"), file).unwrap();
        assert_eq!(boundary, "iridine-client-upload-1");
        let header =
            format!("--{boundary}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n");
        let separator =
            format!("\r\n--{boundary}\r\nContent-Type: application/octet-stream\r\n\r\n");
        let ending = format!("\r\n--{boundary}--\r\n");
        let mut expected = header.into_bytes();
        expected.extend_from_slice(
            br#"{"mimeType":"application/octet-stream","name":"a\"b.zip","parents":["parent"]}"#,
        );
        expected.extend_from_slice(separator.as_bytes());
        expected.extend_from_slice(file);
        expected.extend_from_slice(ending.as_bytes());
        assert_eq!(body, expected);
    }

    #[tokio::test]
    async fn drive_upload_response_reports_errors_and_requires_an_id() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        async fn response(status: u16, body: &'static str) -> reqwest::Response {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = [0; 1024];
                stream.read(&mut request).await.unwrap();
                let reply = format!(
                    "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(reply.as_bytes()).await.unwrap();
            });
            reqwest::get(format!("http://{address}")).await.unwrap()
        }

        assert_eq!(
            parse_drive_upload_response(response(200, r#"{"id":"file-123"}"#).await)
                .await
                .unwrap(),
            "file-123"
        );
        let error =
            parse_drive_upload_response(response(403, r#"{"error":{"message":"Access denied"}}"#).await)
                .await
                .unwrap_err();
        assert!(error.contains("403"));
        assert!(error.contains("Access denied"));
        assert!(parse_drive_upload_response(response(200, "{}").await)
            .await
            .unwrap_err()
            .contains("did not contain an ID"));
    }
}

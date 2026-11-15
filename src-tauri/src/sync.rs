use chrono::Local;
use serde::{Deserialize, Serialize};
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
    pub google_drive_folder_id: Option<String>,
}

impl Default for SyncMetadata {
    fn default() -> Self {
        Self {
            device_name: get_computer_name(),
            last_sync_time: Local::now().to_rfc3339(),
            last_synced_delta: None,
            last_synced_record_id: 0,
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

    let data: serde_json::Value = response
        .json()
        .await
        .map_err(|e| format!("Failed to parse search response: {}", e))?;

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

    let data: serde_json::Value = response
        .json()
        .await
        .map_err(|e| format!("Failed to parse create response: {}", e))?;

    Ok(data["id"]
        .as_str()
        .ok_or("No folder ID in response")?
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

    let data: serde_json::Value = response
        .json()
        .await
        .map_err(|e| format!("Failed to parse device search response: {}", e))?;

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

    let data: serde_json::Value = response
        .json()
        .await
        .map_err(|e| format!("Failed to parse device create response: {}", e))?;

    Ok(data["id"]
        .as_str()
        .ok_or("No device folder ID in response")?
        .to_string())
}

/// Upload a file to Google Drive
pub async fn upload_file_to_drive(
    access_token: &str,
    file_path: &Path,
    parent_folder_id: &str,
    file_name: &str,
) -> Result<String, String> {
    let file_data = fs::read(file_path)
        .map_err(|e| format!("Failed to read file: {}", e))?;

    let client = reqwest::Client::new();

    // Create multipart form
    let part_metadata = serde_json::json!({
        "name": file_name,
        "parents": [parent_folder_id],
        "mimeType": "application/octet-stream"
    });

    let form = reqwest::multipart::Form::new()
        .text("metadata", part_metadata.to_string())
        .part("file", reqwest::multipart::Part::bytes(file_data)
            .file_name(file_name.to_string()));

    let response = client
        .post("https://www.googleapis.com/upload/drive/v3/files?uploadType=multipart&fields=id")
        .bearer_auth(access_token)
        .multipart(form)
        .send()
        .await
        .map_err(|e| format!("Failed to upload file: {}", e))?;

    let data: serde_json::Value = response
        .json()
        .await
        .map_err(|e| format!("Failed to parse upload response: {}", e))?;

    Ok(data["id"]
        .as_str()
        .ok_or("No file ID in response")?
        .to_string())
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
        "https://www.googleapis.com/drive/v3/files?q={}&spaces=drive&fields=files(id,name,modifiedTime,size)",
        urlencoding::encode(&query)
    );

    let response = client
        .get(&search_url)
        .bearer_auth(access_token)
        .send()
        .await
        .map_err(|e| format!("Failed to list files: {}", e))?;

    let data: serde_json::Value = response
        .json()
        .await
        .map_err(|e| format!("Failed to parse list response: {}", e))?;

    let mut files = Vec::new();
    if let Some(file_list) = data["files"].as_array() {
        for file in file_list {
            files.push(DriveFile {
                id: file["id"].as_str().unwrap_or("").to_string(),
                name: file["name"].as_str().unwrap_or("").to_string(),
                modified_time: file["modifiedTime"].as_str().unwrap_or("").to_string(),
                size: file["size"].as_str().and_then(|s| s.parse().ok()).unwrap_or(0),
            });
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
}

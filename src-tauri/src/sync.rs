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

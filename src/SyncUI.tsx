import { useState, useEffect, useCallback } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { openUrl } from "@tauri-apps/plugin-opener";

type DriveFile = {
  id: string;
  name: string;
  modified_time: string;
  size: number;
};

type SyncMetadata = {
  device_name: string;
  last_sync_time: string;
  last_synced_delta: string | null;
  last_synced_record_id: number;
  google_drive_folder_id: string | null;
};

type SyncUploadProgress = {
  current: number;
  total: number;
  file_name: string;
  uploading: boolean;
};

export const SyncUIComponent = () => {
  const [isAuthenticated, setIsAuthenticated] = useState(false);
  const [metadata, setMetadata] = useState<SyncMetadata | null>(null);
  const [showAuthDialog, setShowAuthDialog] = useState(false);
  const [showVersionDialog, setShowVersionDialog] = useState(false);
  const [remoteFiles, setRemoteFiles] = useState<DriveFile[]>([]);
  const [syncStatus, setSyncStatus] = useState<string>("Ready");
  const [isSyncing, setIsSyncing] = useState(false);
  const [uploadProgress, setUploadProgress] = useState<SyncUploadProgress | null>(null);
  const [clientId, setClientId] = useState("");
  const [clientSecret, setClientSecret] = useState("");
  const [authCode, setAuthCode] = useState("");
  const [authStarted, setAuthStarted] = useState(false);
  const [tokenExchanged, setTokenExchanged] = useState(false);

  // Load metadata on mount
  useEffect(() => {
    loadMetadata();
  }, []);

  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | undefined;
    void listen<SyncUploadProgress>("sync-upload-progress", (event) => {
      if (active) setUploadProgress(event.payload);
    }).then((cleanup) => {
      if (!active) cleanup();
      else unlisten = cleanup;
    }).catch((error) => {
      console.error("Could not listen for sync upload progress:", error);
      if (active) setSyncStatus(`Could not listen for upload progress: ${String(error)}`);
    });
    return () => {
      active = false;
      unlisten?.();
    };
  }, []);

  // Auto-sync every 60 seconds
  useEffect(() => {
    const interval = setInterval(() => {
      if (isAuthenticated && !isSyncing) {
        performUpload();
      }
    }, 60000);
    return () => clearInterval(interval);
  }, [isAuthenticated, isSyncing]);

  const loadMetadata = async () => {
    try {
      const data = await invoke<SyncMetadata>("get_sync_metadata");
      setMetadata(data);
      setIsAuthenticated(!!data.google_drive_folder_id);
    } catch (error) {
      console.error("Failed to load sync metadata:", error);
    }
  };

  const startAuth = async () => {
    try {
      // In production, these should come from secure config
      // For now, they should be provided by the user
      if (!clientId || !clientSecret) {
        setSyncStatus("Error: Client ID and Secret required");
        return;
      }

      setSyncStatus("Generating authorization URL...");
      const authUrl = await invoke<string>("sync_generate_auth_url", { clientId });

      if ("__TAURI_INTERNALS__" in window) {
        await openUrl(authUrl);
      } else {
        window.open(authUrl, "_blank", "noopener,noreferrer");
      }
      setAuthStarted(true);
      setSyncStatus("Please authorize in your browser, then enter the code below");
    } catch (error) {
      setSyncStatus(`Error: ${error}`);
    }
  };

  const completeAuth = async () => {
    try {
      if (!tokenExchanged && !authCode.trim()) {
        setSyncStatus("Error: Authorization code required");
        return;
      }

      setIsSyncing(true);
      if (!tokenExchanged) {
        setSyncStatus("Exchanging authorization code...");
        await invoke("sync_exchange_code", { clientId, clientSecret, code: authCode.trim() });
        setTokenExchanged(true);
      }

      setSyncStatus("Setting up folders...");
      await invoke("sync_setup_folders");

      setSyncStatus("Authentication successful!");
      setShowAuthDialog(false);
      setAuthCode("");
      await loadMetadata();
      setIsAuthenticated(true);
    } catch (error) {
      setSyncStatus(`Error: ${error}`);
    } finally {
      setIsSyncing(false);
    }
  };

  const checkForUpdates = async () => {
    try {
      setSyncStatus("Checking for remote updates...");
      const files = await invoke<DriveFile[]>("check_cloud_updates");
      setRemoteFiles(files);

      if (files.length > 0) {
        setSyncStatus(`Found ${files.length} remote file(s). Review in version dialog.`);
        setShowVersionDialog(true);
      } else {
        setSyncStatus("No updates available");
      }
    } catch (error) {
      setSyncStatus(`Error checking updates: ${error}`);
    }
  };

  const performUpload = useCallback(async () => {
    if (!isAuthenticated) {
      setSyncStatus("Not authenticated");
      return;
    }

    try {
      setIsSyncing(true);
      setUploadProgress(null);
      setSyncStatus("Uploading changes...");
      const newMetadata = await invoke<SyncMetadata>("sync_perform_upload");
      setMetadata(newMetadata);
      setSyncStatus(`Upload complete. Last sync: ${formatTime(newMetadata.last_sync_time)}`);
    } catch (error) {
      setSyncStatus(`Upload failed: ${error}`);
    } finally {
      setIsSyncing(false);
    }
  }, [isAuthenticated]);

  const performDownload = async () => {
    if (!isAuthenticated) {
      setSyncStatus("Not authenticated");
      return;
    }

    try {
      setIsSyncing(true);
      setSyncStatus("Downloading and merging changes...");
      await invoke("sync_perform_download");
      await loadMetadata();
      setSyncStatus("Download complete. Data merged successfully.");
      setShowVersionDialog(false);
    } catch (error) {
      setSyncStatus(`Download failed: ${error}`);
    } finally {
      setIsSyncing(false);
    }
  };

  const formatTime = (isoTime: string) => {
    try {
      const date = new Date(isoTime);
      return date.toLocaleString();
    } catch {
      return isoTime;
    }
  };

  const formatFileSize = (bytes: number) => {
    if (bytes === 0) return "0 B";
    const k = 1024;
    const sizes = ["B", "KB", "MB", "GB"];
    const i = Math.floor(Math.log(bytes) / Math.log(k));
    return parseFloat((bytes / Math.pow(k, i)).toFixed(2)) + " " + sizes[i];
  };

  return (
    <div className="sync-ui">
      {/* Toolbar button */}
      <div className="sync-toolbar">
        <button
          className="sync-button"
          onClick={() => (!isAuthenticated ? setShowAuthDialog(true) : checkForUpdates())}
          disabled={isSyncing}
          title={isAuthenticated ? "Check for updates" : "Setup Google Drive sync"}
        >
          {isSyncing ? "⟳ Syncing..." : isAuthenticated ? "☁ Sync" : "☁ Setup"}
        </button>
        {metadata && (
          <span className="sync-status-text">
            {metadata.device_name} • {formatTime(metadata.last_sync_time)}
          </span>
        )}
      </div>

      {/* Status message */}
      <div className="sync-status-message">{syncStatus}</div>
      {isSyncing && uploadProgress && (
        <div className="sync-upload-progress" role="status" aria-live="polite">
          <progress
            max={Math.max(uploadProgress.total, 1)}
            value={uploadProgress.current}
            aria-label="Upload progress"
          />
          <span>
            {uploadProgress.total === 0
              ? "Nothing new to upload"
              : uploadProgress.uploading
                ? `Uploading ${uploadProgress.file_name} · ${uploadProgress.current} of ${uploadProgress.total} complete`
                : `Uploaded ${uploadProgress.current} of ${uploadProgress.total}${uploadProgress.file_name ? ` · ${uploadProgress.file_name}` : ""}`}
          </span>
        </div>
      )}

      {/* Authentication Dialog */}
      {showAuthDialog && !isAuthenticated && (
        <div
          className="modal-overlay"
          onClick={() => {
            setShowAuthDialog(false);
            setAuthStarted(false);
            setAuthCode("");
            setTokenExchanged(false);
          }}
        >
          <div className="modal-content" onClick={(e) => e.stopPropagation()}>
            <div className="modal-header">
              <h3>Setup Cross-Device Sync</h3>
              <button
                className="modal-close"
                onClick={() => {
                  setShowAuthDialog(false);
                  setAuthStarted(false);
                  setAuthCode("");
                  setTokenExchanged(false);
                }}
              >
                ✕
              </button>
            </div>

            <div className="modal-body">
              <p>
                To enable Cross-Device Sync, you need to authorize access to Google Drive.
              </p>

              <div className="form-group">
                <label>Google OAuth Client ID:</label>
                <input
                  type="text"
                  value={clientId}
                  onChange={(e) => setClientId(e.target.value)}
                  placeholder="Your OAuth 2.0 Client ID"
                  className="form-input"
                />
              </div>

              <div className="form-group">
                <label>Google OAuth Client Secret:</label>
                <input
                  type="password"
                  value={clientSecret}
                  onChange={(e) => setClientSecret(e.target.value)}
                  placeholder="Your OAuth 2.0 Client Secret"
                  className="form-input"
                />
              </div>

              {authStarted && !tokenExchanged && (
                <>
                  <p>
                    After approving access, copy the value of <code>code</code> from the browser address bar.
                    The browser may show “localhost refused to connect”; that is expected with this manual
                    callback step. Copy only the code value, not the full URL, and do not share it.
                  </p>
                  <div className="form-group">
                    <label>Authorization Code:</label>
                    <input
                      type="text"
                      value={authCode}
                      onChange={(e) => setAuthCode(e.target.value)}
                      placeholder="Paste the code from the browser"
                      className="form-input"
                    />
                  </div>
                  <button className="button-primary" onClick={completeAuth} disabled={!authCode.trim() || isSyncing}>
                    {isSyncing ? "Completing..." : "Complete Authorization"}
                  </button>
                </>
              )}
              {tokenExchanged && (
                <>
                  <p>Your Google authorization was received. Drive folder setup did not finish.</p>
                  <button className="button-primary" onClick={completeAuth} disabled={isSyncing}>
                    {isSyncing ? "Setting up..." : "Retry Drive Setup"}
                  </button>
                </>
              )}
              {!authStarted && (
                <button
                  className="button-primary"
                  onClick={startAuth}
                  disabled={!clientId.trim() || !clientSecret.trim() || isSyncing}
                >
                  {isSyncing ? "Opening browser..." : "Open Google Authorization"}
                </button>
              )}
              {syncStatus !== "Ready" && (
                <p className="sync-status-message" role="status" aria-live="polite">
                  {syncStatus}
                </p>
              )}
            </div>
          </div>
        </div>
      )}

      {/* Version Selection Dialog */}
      {showVersionDialog && isAuthenticated && (
        <div className="modal-overlay" onClick={() => setShowVersionDialog(false)}>
          <div className="modal-content" onClick={(e) => e.stopPropagation()}>
            <div className="modal-header">
              <h3>Remote Versions Available</h3>
              <button
                className="modal-close"
                onClick={() => setShowVersionDialog(false)}
              >
                ✕
              </button>
            </div>

            <div className="modal-body">
              {remoteFiles.length === 0 ? (
                <p>No remote files available.</p>
              ) : (
                <>
                  <p>
                    Select files to download and merge with your local data. Only new
                    records will be added (duplicates are skipped).
                  </p>
                  <div className="file-list">
                    {remoteFiles.map((file) => (
                      <div key={file.id} className="file-item">
                        <div className="file-info">
                          <div className="file-name">{file.name}</div>
                          <div className="file-meta">
                            {formatFileSize(file.size)} •{" "}
                            {formatTime(file.modified_time)}
                          </div>
                        </div>
                      </div>
                    ))}
                  </div>
                  <button
                    className="button-primary"
                    onClick={performDownload}
                    disabled={isSyncing}
                  >
                    {isSyncing ? "Downloading..." : "Download & Merge"}
                  </button>
                </>
              )}
            </div>
          </div>
        </div>
      )}

      {/* Manual upload button (visible when authenticated) */}
      {isAuthenticated && (
        <button
          className="sync-upload-button"
          onClick={performUpload}
          disabled={isSyncing}
          title="Manually upload changes now"
        >
          {isSyncing ? "⟳" : "⬆"} Upload
        </button>
      )}
    </div>
  );
};

// For backward compatibility and inline use
export const SyncUI = SyncUIComponent;

// For window mode
export const SyncWindow = () => {
  return (
    <div style={{ width: "100%", height: "100%", display: "flex", flexDirection: "column" }}>
      <style>{`
        body { margin: 0; padding: 0; }
      `}</style>
      <SyncUIComponent />
    </div>
  );
};

# Cross-Device Sync Setup Guide

## Overview

Cross-Device Sync allows you to seamlessly transfer your IridineClient data (settings, automations, action history, and logs) between computers using Google Drive. Your data is automatically synced every 60 seconds when enabled.

## What Gets Synced

✅ **Synced Automatically:**
- `logging-settings.json` - Your logging preferences
- `automation.json` - Your automation scripts and configurations
- JSONL action history files:
  - `combat-offensive.jsonl` - Offensive combat actions
  - `combat-defensive.jsonl` - Defensive combat actions
  - `noncombat.jsonl` - Non-combat actions
  - `action-history.jsonl` - All action records
  - `audit-history.jsonl` - Audit trail
- Raw log files - Immutable daily logs (uploaded once)

❌ **NOT Synced:**
- `offensive-colors.json` - Auto-generated color mappings (regenerated locally)
- Temporary files or cache
- Application binaries

## Step 1: Create a Google OAuth Application

1. Go to [Google Cloud Console](https://console.cloud.google.com/)
2. Create a new project or select an existing one
3. Enable the Google Drive API:
   - Navigate to "APIs & Services" > "Library"
   - Search for "Google Drive API"
   - Click "Enable"
4. Create OAuth 2.0 credentials:
   - Go to "APIs & Services" > "Credentials"
   - Click "Create Credentials" > "OAuth client ID"
   - Choose "Desktop application"
   - Add authorized redirect URI: `http://localhost:9000/auth/callback`
   - Click "Create"
5. Copy your **Client ID** and **Client Secret**

## Step 2: Configure IridineClient

1. Launch IridineClient
2. Click the **☁ Setup** button in the toolbar (bottom of screen)
3. A dialog will appear asking for:
   - **Google OAuth Client ID** - Paste from Step 1
   - **Google OAuth Client Secret** - Paste from Step 1
4. Click **"Open Google Authorization"** button
5. Your default browser will open a Google login page
6. Authorize access to Google Drive when prompted
7. Google will redirect you with an authorization code
8. Copy the authorization code from the browser URL
9. Paste it into the IridineClient dialog
10. Click **"Complete Authorization"**

## Step 3: Start Syncing

Once authenticated, the toolbar will show:
- **☁ Sync** button - Click to manually check for updates
- **Device name** - Your computer name
- **Last sync time** - When data was last synced
- **⬆ Upload** button - Manually trigger an upload

### Automatic Sync

After authentication, IridineClient will automatically:
- Upload changes every 60 seconds
- Detect new action records by comparing IDs
- Upload only new/changed files (no duplicates)
- Preserve all your local data while merging remote changes

### Manual Sync

**Upload changes now:**
Click the **⬆ Upload** button

**Check for remote updates:**
Click the **☁ Sync** button to see available versions on Google Drive

**Download and merge:**
1. Click **☁ Sync** to check for updates
2. Review the remote files in the dialog
3. Click **"Download & Merge"** to pull changes
4. Local files are automatically updated with remote data (no duplicates)

## Sync Behavior

### Upload (Your Local → Google Drive)

When uploading, IridineClient:
1. Creates timestamped zip file: `settings-2026-11-14-231045.zip`
2. Detects new JSONL records by checking record IDs
3. Creates delta files: `combat-offensive.delta.2026-11-14-231045.jsonl`
4. Uploads immutable log files (one per day)
5. Updates metadata with new highest record ID
6. Cleans up temporary files

### Download (Google Drive → Your Local)

When downloading, IridineClient:
1. Lists all files in your device folder on Google Drive
2. Downloads delta files and merges by record ID (no duplicates)
3. Extracts settings from latest zip file
4. Preserves local data while adding missing records
5. Updates metadata to track what was synced

## Multiple Computers

Each computer appears as a separate folder on Google Drive:

```
IridineClient/
├── DavesPC/
│   ├── settings-2026-11-14-231045.zip
│   ├── combat-offensive.delta.2026-11-14-231045.jsonl
│   └── Iridine_RawLog_2026-11-14_10-30-45.log
├── DavesLaptop/
│   ├── settings-2026-11-14-151000.zip
│   ├── combat-offensive.delta.2026-11-14-151000.jsonl
│   └── Iridine_RawLog_2026-11-14_11-22-33.log
└── DavesPhone/
    └── ...
```

## Conflict Resolution

**Version Selection Dialog:**

When you click **☁ Sync**, if remote files exist, you'll see:
- File names with timestamps
- File sizes
- Last modified dates

This lets you choose which version to download. The merge strategy is:
- **Downloads**: All remote delta files
- **Merges**: New records only (duplicates skipped)
- **Preserves**: Local data not overwritten

**Recommended Workflow:**

1. Work on Computer A
2. Computer A auto-syncs every 60 seconds
3. Switch to Computer B
4. Click **☁ Sync** to see updates from A
5. Click **"Download & Merge"** to get latest data
6. Continue working on B

There are no conflicts because:
- Settings are overwritten with latest version
- JSONL records are merged by ID (no duplicates)
- Log files are immutable (identified by timestamp)

## Troubleshooting

### "Not authenticated"
- Run the authentication flow again
- Check that your Google credentials are still valid
- Ensure the OAuth app is still configured correctly

### "Device folder not configured"
- Complete the authentication flow with the dialog
- Make sure "Complete Authorization" was clicked
- Try clicking **☁ Setup** again

### "Failed to upload/download"
- Check your internet connection
- Verify Google Drive storage quota
- Check that OAuth tokens haven't expired
- Try again - temporary network issues are retried

### Data not syncing automatically
- Check that you've completed authentication
- Open browser console (F12) for error messages
- Restart IridineClient
- Ensure the app window is active (sync runs in background)

### Accidental merge
Since the sync strategy is merge-only (never overwrite local):
- Local data is always preserved
- Remote deltas only ADD new records
- To start fresh on a computer, manually delete the JSONL files

## Privacy & Security

- **No encryption**: Data is stored plaintext on Google Drive (consider your Google account security)
- **Local storage**: Tokens are stored locally, not in cloud
- **Google Drive permissions**: Only your app and Google Drive can access the files
- **No server**: All operations are peer-to-peer via Google Drive

## Advanced Usage

### Manual Token Refresh

Tokens are automatically refreshed when needed. To force a refresh:
1. Click **☁ Setup** again
2. Complete the authentication flow
3. New tokens will be generated and stored

### Disable Auto-Sync

Auto-sync happens every 60 seconds after authentication. To stop it:
1. Close IridineClient
2. Auto-sync only happens when the app is running

### Clear Sync History

To reset sync state and start fresh:
1. Delete `~/.local/share/iridine-client/sync_token.json` (Linux/macOS)
   or `%APPDATA%\IridineClient\sync_token.json` (Windows)
2. Delete `~/.local/share/iridine-client/sync_metadata.json` (Linux/macOS)
   or `%APPDATA%\IridineClient\sync_metadata.json` (Windows)
3. Click **☁ Setup** to re-authenticate
4. New folder structure will be created on Google Drive

## See Also

- [LINUX_SETUP.md](./LINUX_SETUP.md) - Setting up IridineClient on Linux
- [README.md](./README.md) - Main documentation

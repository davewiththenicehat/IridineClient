# Cross-Device Sync - Quick Start

## 30-Second Setup

1. **Create Google OAuth App**
   - Go to [Google Cloud Console](https://console.cloud.google.com/)
   - Create project → Enable Google Drive API → Create OAuth 2.0 credentials
   - Add redirect URI: `http://localhost:9000/auth/callback`
   - Copy Client ID and Client Secret

2. **Authenticate in IridineClient**
   - Click **☁ Setup** button
   - Paste Client ID and Secret
   - Click "Open Google Authorization"
   - Authorize in browser
   - Paste code back into dialog
   - ✅ Done!

3. **Start Syncing**
   - Changes upload automatically every 60 seconds
   - Click **☁ Sync** to check for updates
   - Click **"Download & Merge"** to get remote data
   - Click **⬆ Upload** to upload now

## What Syncs

✅ Settings, automations, action history, logs
❌ Auto-generated color maps

## How It Works

- **Upload**: Detects new records by ID, uploads deltas
- **Download**: Merges remote data (no duplicates)
- **Multiple Computers**: Each has separate folder on Drive

## Troubleshooting

| Issue | Solution |
|-------|----------|
| "Not authenticated" | Run setup dialog again |
| "Device folder not configured" | Complete auth flow fully |
| Upload/download fails | Check internet, try again |
| Data not syncing | Restart IridineClient |

## See Also

- [Full Setup Guide](./CROSS_DEVICE_SYNC.md)
- [Implementation Details](./SYNC_IMPLEMENTATION_SUMMARY.md)

---

**Status**: ✅ Ready to use
**Auto-Sync**: Every 60 seconds
**Conflicts**: None (merge-only strategy)

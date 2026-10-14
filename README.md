# IridineClient
Web client for the game, The Eternal City

## Automation history (Phase 1)

The client keeps an always-on, append-only JSON Lines audit history in the
Tauri application data folder as `automation-history.jsonl`. It records raw
server traffic received from TEC and commands sent by the user or client, with
timestamps, event types, reasons, and command IDs. Use **Tools → Audit / action
history** to inspect recent events. The viewer loads the latest 2,000 entries;
history remains stored on disk across restarts.

This history is separate from the optional Raw Log and Screen Log settings.
Password input and the generated login hash are not included in audit events.

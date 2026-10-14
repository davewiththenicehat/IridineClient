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

## Parser and character state (Phase 3)

Use **Tools → Parser / character state** to inspect structured events and the
latest state confirmed by parsed game output. The parser handles incoming
TCP data incrementally, so a line split across network reads is held until
complete, including CR-only as well as LF/CRLF line endings. It currently
recognizes character identity and the `stats` health,
fatigue, position, load (from `stats` and `iw`), held/wielded hand contents
(from `ih`/`inhand` and on-screen `wield`/`put` messages), and all 13 character attributes from the paired-column
stats sheet; `SKOOT 8` health, fatigue, satiation, and encumbrance feed their
existing state fields; and the numeric `SKOOT 9` lighting value is shown
verbatim as Lighting. Unrecognized SKOOT versions, including minimap room and
exit payloads, are ignored by character-state parsing. SKOOT records are
processed only after a complete line ending, even when multiple records arrive
in one TCP read;
condition-based wound, fatigue, satiation, hydration, and encumbrance information;
stance, busy, prone/standing, combat and stun changes; combat hit/miss and
damage lines; and the Cunning Opportunist message. Parser events are also
written to the audit history with their source text and confidence.

The main client displays a compact status strip for health, fatigue, satiation,
encumbrance, and lighting. Its meters use ranges of 0–100 except lighting,
which currently assumes a maximum of 150. Health from `SKOOT 8` is stored separately from absolute
health points reported by `stats`.

State is tracked separately for each character identified by a `stats`
character sheet. Until then, self-referential output is assigned to a
provisional “Current character (unidentified)” entry and adopted when a
character name is confirmed. A target inferred from a player attack result is
labeled inferred; room stays unknown until the feed provides a reliable room label.
The latest `stats`, `condition` (also `cond`), `skills`, `iw`, and `ih`
responses are
captured as raw lines so their full contents can be inspected even before
every field is modeled. The available sample log did not contain the actual
skills listing format. Unknown values stay unknown; qualitative condition
messages are not converted into numeric values. Parser state and recent
events are currently in memory for the running client, while raw received
text and structured events remain available in the Phase 1 audit history.
Parsed state is updated from incoming server output whether it follows a
command or arrives as an unsolicited status change; it does not require the
client to have sent a command immediately beforehand.

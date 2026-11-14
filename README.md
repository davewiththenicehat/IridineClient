# IridineClient
Web client for the game, The Eternal City

Ideas and research for a future persistent mapper are in
[Iridine Map](./IridineMapReadme.md).

## Connection

Use **Connection → Verify Connection Status** to refresh the displayed
connection state. **Connection → Reconnect** closes the current game socket,
opens a new one, and restarts the login flow; log in again when prompted.
**Connection → Disconnect** closes the game socket without reconnecting (it is
disabled while not connected).

## View and fonts

Use **View → Font** to set the main transcript font family and size, and the
menu font family and size. The transcript setting also controls the command
bar; Communications remains 3px smaller and Current Events 4px smaller than
the main transcript. Font settings are saved in the browser. Defaults preserve
the original appearance: Consolas, 16px for the transcript, and 14px for menus.

When reading earlier transcript output, click the **Current Events** header to
dismiss its preview and return to the bottom of the transcript. Scrolling up
again brings the preview back.

Clicking around the main window returns keyboard focus to the command bar.
Text fields and selectors keep focus when you use them; separate windows retain
their own keyboard focus.

## Error history

The client appends detected failures and errors to `audit-history.jsonl`
in the Tauri application data folder. This includes connection, command,
login, parser, and action-history failures. Normal commands, character state
changes, combat results, and raw server traffic are not written to this file.
Use **Tools → Errors** to inspect the latest 2,000
error entries; the file persists across restarts. Older entries from before
this error-only behavior may remain in the legacy `automation-history.jsonl`
file, but the viewer omits non-error entries and includes its errors.

This history is separate from the optional Raw Text Logging and Play Text
Logging settings.
Password input and the generated login hash are not included.

The live screen keeps the latest 1,000 output entries, and the raw stream
view keeps the latest 1,000 traffic events, to keep long-running sessions
responsive. When enabled, Play Text Logging and Raw Text Logging continue to
write the full session to disk.

## Mini map SKOOT messages

Notes for future maintainers and AI runs. The code is `filterServerText` and
`updateMapData` in `src/App.tsx`.

- `SKOOT 6` carries room records (`x,y,size,#color,scale`) and `SKOOT 10`
  carries exit records (`x,y,direction,open`). `SKOOT 7` is the compass
  (direction,show|hide pairs); `SKOOT 8`/`9` are dropped.
- The server sometimes splits a `SKOOT 6`/`10` message across several packets.
  The continuation lines have no `SKOOT` prefix. `filterServerText` tracks the
  last map message kind (room or exit) and appends continuation fragments
  (lines matching a room/exit record, or a bare comma-separated run of record
  characters) to that kind's last full message. The map then redraws from the
  rebuilt string. The last kind is kept in `lastMapSkootKindRef`, so a
  fragment arriving in a later chunk still joins the right message. Ordinary
  text resets it. Fragments are hidden from the transcript.
- Fragments are concatenated as-is with no added comma, because a split can
  fall in the middle of a record.
- A new `SKOOT 6` with no `SKOOT 10` in the same batch clears the stored
  exits, so a room without exits does not show the previous room's exits.
  An all-hidden `SKOOT 7` also suppresses and clears exits.
- The latest `You arrive at` description is retained for `SKOOT 6` room lists,
  including refreshes after opening containers. A description alone does not
  recolor the current map; split room-list fragments continue to use the
  description associated with that list. Ordinary `You are at` looks do not
  replace the arrival description.
- Editing `src/App.tsx` from PowerShell with `Set-Content` corrupts its
  non-ASCII characters (icons, curly quotes). Use the editor tools or write
  UTF-8 without a BOM.

## Parser and character state (Phase 3)

Use **Tools → Character State** to inspect structured events and the
latest state confirmed by parsed game output. The parser handles incoming
TCP data incrementally, so a line split across network reads is held until
complete, including CR-only as well as LF/CRLF line endings. It currently
recognizes character identity and the `stats` health,
fatigue, position, load (from `stats` and `iw`), held/wielded hand contents
(from `ih`/`inhand`, on-screen wield/release/put messages, and assigning
acquired items to the primary hand or free off hand), handedness and
all 13 character attributes from the stats sheet; a weapon wielded in both
hands appears in each hand slot. Off-hand release preserves a two-handed
weapon in the main hand, while putting or explicitly unwielding it clears both
slots. `SKOOT 8` health, fatigue, satiation, and encumbrance feed their
existing state fields; and the numeric `SKOOT 9` lighting value is shown
verbatim as Lighting. Unrecognized SKOOT versions, including minimap room and
exit payloads, are ignored by character-state parsing. SKOOT records are
processed only after a complete line ending, even when multiple records arrive
in one TCP read;
condition-based wound, fatigue, satiation, hydration, and encumbrance information;
stance, busy, prone/standing, combat and stun changes; combat hit/miss and
the Cunning Opportunist message. Action history attributes a stun only when a
`#e12000` enemy-stun message (`<enemy name> is stunned!`) immediately precedes
an offensive action and contains the character's target (partial names match,
and a missed follow-up strike in the same action still counts). The target is
read from the opening sentence of the attack text (for example "into", "at",
"toward", "across", "inside X's guard", or "kick X"), not from later sentences;
a "no longer stunned" message does not count. The player's own `YOU ARE
STUNNED!` message is not an enemy stun. Numeric skill
ranks from the `skills`
response are tracked per character and shown in Character State, while the
complete response remains available for inspection. Wound condition is
updated from the character's `cond` response; room-wide damage text is not
used to infer character wounds. Structured parser events are available in the
parser view but are not written to the error history.

The main client displays a compact status strip for health, fatigue, satiation,
encumbrance, and lighting. Its meters use ranges of 0–100 except lighting,
which currently assumes a maximum of 150. Health from `SKOOT 8` is stored separately from absolute
health points reported by `stats`.
The right sidebar has **AI Assistant** and **Automation** tabs. The assistant
is identified as **Local Running AI**. Automation runs scripts and enabled
triggers configured in the separate Scripts and Triggers settings window.
Script actions have editable commands and next-action conditions for the
standard busy message, elapsed seconds, player-screen patterns, raw-stream
patterns, or looping a selected range of action numbers a specified number of
additional times. Scripts restart at their first action when they reach the
end. The same action and loop controls are available in trigger action lists.
Each script and trigger action can optionally repeat on failure (unchecked by
default). When enabled, repeat detection reads raw server output: an uncolored
success/roll result at the start of a line is treated as the player's
non-combat action, while a colored result counts only when its font color
matches the active character's saved offensive color. The action repeats if
its roll is equal to or lower than its success value; a higher roll advances
to the next step.
Scripts can be created, renamed, and assigned triggers; individual scripts and
triggers can be imported from and exported to JSON. The default folders are
`Documents/Iridine Client/Automation/Scripts` and
`C:\Users\David\Documents\Iridine Client\Automation\Triggers`; settings autosave
in the browser.
Each script and trigger can be assigned to a known character or to **Any**;
existing and newly created items default to **Any**. The Automation sidebar's
separate character selectors show that character's items plus **Any** items and
follow the active character when it changes. Character-specific scripts and
triggers only run for their assigned active character. A running
character-specific script or trigger stops if the active character changes;
enabled triggers remain eligible for their character unless the stopped script
is configured to disable them.
Script-trigger assignments and trigger script switches still obey those
character restrictions. Imported and exported JSON includes the assignment;
older files without one apply to **Any**.
Each script's trigger assignments include a setting to disable that trigger
when the script is stopped. Starting a script enables its assigned triggers;
stopping it disables only those configured to be disabled. Enabled triggers
are evaluated by priority (1 is highest). A higher-priority trigger pauses the
current script or trigger, then resumes the interrupted automation at its
pending action when the higher-priority trigger completes. Character-state
trigger conditions fire when they transition from unmet to met; screen and raw
text conditions match their configured patterns. Trigger actions can resume,
switch, or stop the paused script when complete.

All game commands, including player, navigation, automation, and automatic
`stats`/`skills` requests, share a paced queue: commands are sent at least one
second apart. The queue holds only one pending command; a newer command
replaces the pending command while the client waits for the one-second interval.
To insert a command into the currently active automation, use `/i command`
(resume after the standard busy message) or `/insert command #5` (resume after
five seconds). `/i` and `/insert` are equivalent. Both sidebars can be
collapsed to give the main output more room and expanded again with their arrow
controls.

After entering the world from the lobby, the client automatically requests
`stats` on the second centered `*** Login successful` banner. It waits one
second after that banner because the game may reject `stats` while the
world-entry transition is still completing. After the stats response
completes, it automatically queues `skills`. The shared queue ensures at least
one second between these and all other game commands. Both responses are
captured by the parser like manually issued commands.
Numeric ranks are parsed from the skills table and shown in Character State.
Action history records the rank for the specific action in `skillRanks`, rather
than copying the character's full skill table.

## Action history and outcomes (Phase 4)

The **Tools → Audit / action history → Actions** view separates combat
offensive, combat defense, and non-combat actions. Unclassified actions appear
in the matching combat or non-combat tab. Action history files in the app's
local data folder include `combat-offensive.jsonl` for offensive combat,
`combat-defensive.jsonl` for defensive combat, and `noncombat.jsonl` for
records typed `noncombat.*`; `action.unclassified` records use
`action-history.jsonl`. Action records include the character, sent command and
ID, classified action type, target when applicable,
parsed success/roll and combat flags, flattened pre-action character fields
(including wielded items), the latest tracked target captured when the action
completes, post-action fatigue, related parser events, and busy timing: the busy
period starts at the `[Success: N, Roll: N]` line (the game's "you are now busy")
and ends at `You are no longer busy.` ("You will be busy for…" only appears when
you act while already busy, so it is ignored for timing). The `target` field contains the character's tracked
target. The Actions window displays timestamps in the computer's local time.
A no-longer-busy response also completes an action when the latest
parsed character state already says the character is not busy. The `action`
outcome field stores the cleaned server result text for combat, defense, and
non-combat actions. Combat records also retain any parsed
damage descriptions with locations, or an absorption message when no wound
description is present. Bone breaks are detected only from the combat text's crack
and shattering messages; a fracture damage description is not a bone break. Combat records also
retain the specific action's rank.
Room-wide damage messages are not copied into action history. Wound condition
is tracked separately from the character's `cond` response. Unclassified
combat actions use `combat.unclassified`; unclassified non-combat actions use
`action.unclassified`.

The Actions window shows 300 records at a time (use **Show more** for the next page); filters and sorting apply to the full history, which is loaded in full (up to the newest 100,000 records).
The expanded Filter panel allows multiple numbered filters. Each filter applies to
the preceding filter's matches and shows its count and percentage of that input;
when the input is empty, the percentage is 0%. Filters can be removed.
History is read on a background thread and transferred to the window in batches.
Live action updates received during loading are merged into the loaded history.
For offensive and defensive combat, a hit means the roll is greater than
success; equal or lower rolls are misses, regardless of the result text.
Saved combat history is recalculated from those numbers when loaded, so a log
replay is not required. Records missing either number have an unknown hit.

**Tools → Skill Statistics** shows combat outcomes by classified action type.
Choose a character (or **Any**) and a skill set, and optionally restrict
success using the same comparison as Action History. Count shows the number of
matching attempts for each skill, including misses. Percentages use matching
attempts as their denominator, except that Hits excludes attempts with an
unknown hit. A dash means there are no applicable attempts or the skill is
disabled. Trips use the recorded knockdown
outcome. Column checkboxes control visibility, and unchecked skills move to the
bottom. The current character is selected initially. Skill sets without
classified actions will not have outcome statistics until parsing support is
added; known character skill names beginning with the set name can still appear.
The window uses the same latest 100,000 actions as Action History and updates
as actions are recorded or history is rebuilt.

Action history files are append-only while playing (a record is written when it starts, gets its result, and completes), and the latest line per action wins. At app startup and after a log replay, the files are compacted to one line per action. Unreadable lines (for example a torn last line after a crash) are skipped instead of blocking the load.

**Developer → Parse logs to action history:** after changing action-history
parsing code, use **Tools → Developer → Parse logs to action history** (it asks
for confirmation) to clear the four action history files and rebuild them from
the raw logs in the configured raw log folder (default
`Documents\Iridine Client\Logs\Raw`). The tool replays raw logs through the live
parser code: received entries go through the same receive path as live play and
`Send` entries drive the same sent-command tracking, with the entry's log
timestamp used as the clock, so recorded times and busy durations match the
original session. Log header lines and blank entry separators are never fed to
the parser. Logs written without timestamps (bare `Receive` / `Send` header lines)
also replay: entries are ordered by position, starting at the session time in the
file name (`Iridine_RawLog_YYYY-MM-DD_HH-MM-SS.log`) plus 1 ms per entry, so
action dates are right but busy durations are not meaningful. Each log file is replayed with a fresh parser (one file is one app
run); learned offensive colors carry across files, and `offensive-colors.json`
is not modified. It is refused while connected to the game (use **Connection →
Disconnect** first). Progress and a
summary (files, lines, actions by category, errors, time) are shown in the
menu, and the Actions window reloads when it finishes. Damaged (interleaved)
log entries are skipped and counted rather than parsed.

**Action creation rule:** an action is created ONLY when the server stream
contains the pattern `\[Success: \d+, Roll: \d+\]`. A command sent by the
player never creates an action, and neither do busy/no-longer-busy messages.
Commands and busy messages only attach to an action that a success line has
already created.

For combat, the parser learns the offensive text color from a colored success
result that begins with `You`, saves it by character in
`offensive-colors.json`, and restores it to that character's parser state when
identified. A later colored success result that begins with `You` updates the
saved color for that character, so changes to the game's offensive color are
picked up during play. A result using the saved offensive color is classified
as that character's combat action even when its message does not begin with
`You`; differently colored defensive responses are classified separately.
"Defensive"
action records describe enemy attacks made against the player, as seen in the
player's output; they are not actions initiated by the player. Non-combat
skill actions are detected from untagged `[Success:` results at the beginning
of a raw output line. A combat result is detected from the learned offensive
color, while differently colored results are classified as defense. Unknown
combat maneuvers remain `combat.unclassified` but are still shown in the
offensive combat tab. Dual Axes action types are assigned only from distinctive
server attack text, following the
[Dual Axes wiki](https://tec-wiki.com/dual-axes/); sent command names and
aliases are never used to infer an action type. Attacks without a confirmed
output pattern remain unclassified rather than guessed. In particular,
Frenzied Hack and Flank Hew remain unclassified until their server output
patterns are known. The sent command is retained in action history as record
metadata, but action type is detected from server output, never command input.
Distinctive miss
messages are also used to classify moves when their successful-hit wording is
different; detection uses the maneuver wording and does not depend on which
axes are equipped.
Defensive records use `hit` to indicate whether the enemy's attack connected.
The player's stunned state is captured from the player's stun and recovery
messages; `causedStun` is set when the red “You are no longer stunned.” message
immediately precedes a defensive result. Defensive records omit target,
fatigue-after, skill-rank, momentum, bleeding, and Cunning Opportunist fields.
Action-type filter choices and category-specific filters are scoped to the
selected history tab; Combat Defense omits the bleeding and Cunning Opportunist
filters.
Room data is not collected yet; when added, its history will use `rooms.jsonl`.

State is tracked separately for each character identified by a `stats`
character sheet. Until then, self-referential output is assigned to a
provisional “Current character (unidentified)” entry and adopted when a
character name is confirmed. A target inferred from a player attack result is
labeled inferred; room stays unknown until the feed provides a reliable room label.
The latest `stats`, `condition` (also `cond`), `skills`, `iw`, and `ih`
responses are captured as raw lines so their full contents can be inspected
even before every field is modeled. Unknown values stay unknown; qualitative condition
messages are not converted into numeric values. Parser state and recent
events are currently in memory for the running client; raw received text is
available through the optional Raw Text Logging.
Parsed state is updated from incoming server output whether it follows a
command or arrives as an unsolicited status change; it does not require the
client to have sent a command immediately beforehand.

Action History opens in its own resizable window and updates as new action
records arrive. Use the character dropdown beside **Filters** to view one
character's actions. It initially selects the current character when that
character has recorded actions. Records without an identified character appear under
**Unknown character**. Tab counts and the first filter's percentage use only
the selected character's actions in that tab. Later filters use the preceding
filter's matching actions as their denominator. Errors remain in a separate in-client display; refreshing it
loads only error entries.
Internal `SKOOT 8` and `SKOOT 9` status lines are hidden from the main output
while their values remain available to the status strip and parser.
Minimap room and exit data from `SKOOT 6` and `SKOOT 10` replaces the previous
raw payload of its type. The client retains only the latest room and exit
payloads. When an unprefixed line matches the room or exit record pattern, it
is appended to the corresponding latest payload and reparsed for the minimap;
invalid records are skipped, and the malformed line is hidden from the main
output.

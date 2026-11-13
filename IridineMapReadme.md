# Iridine Map: project ideas and research

This is a design notebook, not a description of an implemented mapping system.
Its purpose is to guide a persistent map that is built from normal play, inspired
by Parthia's mapper but adapted to the Iridine Client.

## Guiding rule: passive collection

**Do not send game commands to collect map data.** Observe commands the player
or existing automation already sends, and the server messages that follow.
Never issue `look`, movement, `walk to`, or other probe commands on the mapper's
own initiative. If a desired observation is unavailable, leave it unknown
until the player naturally supplies it. Do not change existing automation to
collect mapping data either.

The immediate goal is recording and identifying places, not automatically
moving the character. Any future route display should be separate from
command execution; whether to support active navigation is a separate decision
and must not weaken the passive-collection rule.

## Assessment

The proposed approach is meaningful: movement output, room descriptions, and
the game's local map complement each other, and a known `walk to` destination
can provide a valuable landmark. The important limitation is that no single
signal should be treated as a universal room ID. Similar rooms, missing text,
changing exits, containers that trigger map refreshes, and missed movement can
all make a plausible-looking map wrong.

Build a graph of observed rooms and transitions first. Treat descriptions,
SKOOT data, and coordinates as evidence about that graph, not as the identity
of a room by themselves. Preserve ambiguity and allow corrections instead of
silently joining rooms or resetting coordinates on a guess.

## What to collect

### Movement and arrival

- Observe already-sent movement commands, including compass buttons and
  automation, without intercepting or changing them. A submitted direction is
  an **attempt**, not proof of movement: it may fail, be interrupted, or be
  followed by unrelated output.
- An arrival beginning `You arrive at` is a certain signal that a room was
  entered. Do not depend on the preceding movement verb: walking, running,
  swimming, climbing, and other actions can differ. The arrival text gives the
  room's short description and often facing and neighboring exit descriptions.
  Occupant sentences can occur between the short description and facing.
- Record the previous and current room candidates, the observed direction or
  special exit if known, and the server evidence. Only create a confirmed
  transition when the evidence supports it. Repeated directions during
  continuous walking and `walk to` can lead to many arrivals from one command.
- A new `SKOOT 6` alone is **not movement**. For example, opening a chest can
  cause `SKOOT 6` and `SKOOT 10` even when the character stays in the room.
  Refresh that room's map observation; do not add a room or advance position.
- Arrival text may be unavailable in darkness or other conditions. A missing
  arrival does not prove that no movement occurred. Keep the location uncertain
  when the evidence is insufficient, and investigate additional confirmed
  server messages rather than guessing.
- A room can have multiple exits in the same direction, one-way paths, vertical
  movement, special commands, and nested locations such as counters or stalls.
  Do not assume that the opposite direction always exists or that each
  directional move advances one uniform grid square.

### The game's local map

Record the observed SKOOT messages with their room and time/session context:

| Message | Observed use | Mapping notes |
| --- | --- | --- |
| `SKOOT 6` | Nearby room rectangles: `x,y,size,color,scale` | Local map coordinates, not established world coordinates; the red rectangle marks the current room in the existing client. Preserve original values and a parsed version. |
| `SKOOT 7` | Compass direction and visibility pairs | Useful exit evidence, not proof of a traversable edge or movement. Availability may change. |
| `SKOOT 10` | Nearby exit positions, orientations, and open/closed state | May be absent; associate exits with room boundaries carefully, including corners and multiple exits per side. |

These are snapshots, not a permanent room identifier. Visibility, lighting,
doors, and moving transports may change the observed map. Keep the original
SKOOT observation as well as a normalized comparison form; for example,
Parthia removes the changing final lighting value from saved `SKOOT 6` data.
Do not discard room geometry or assume a missing rectangle or exit proves it
does not exist. Test normalization against real examples before relying on it.

The current minimap buffers split `SKOOT 6`/`10` records and retains an arrival
description for later map refreshes. It is a display of the latest local
snapshot, **not** a persistent world map. A future mapper should handle
fragmented messages, multiple events in one receive, missing `SKOOT 10`, and
delayed or repeated refreshes without attaching data to the wrong arrival.
Do not finalize an observation solely because a short timer expired; late
fragments should be handled explicitly.

### Looking at rooms

When the player naturally looks at their current location, capture its
environmental description as an additional room observation. The current-room
description starts with `You are at`; a directional look starts with `You see`.
In raw output these may be preceded by indentation and HTML font tags. Parse
the message context and normalized text, not an exact font color or indentation.

A directional look describes the **target**, not the current room. Its later
`You are facing ... You see ...` exit list can also describe that target, so
do not use it to replace the current room's arrival or exit data. If a
directional observation can be linked to a known neighboring candidate, retain
it as tentative evidence for that candidate; otherwise leave it unassigned.
`You see` also appears inside ordinary descriptions and other game output, so
it is not a sufficient standalone trigger. Use the player's observed command,
response boundaries, and context when available.

Exclude loose objects and other transient occupants from the saved room
description. The raw logs show that object text can appear **inside the same
paragraph** as terrain and fixed features, not only on a separate line; simple
line trimming is not enough. Plants, lighting, furnishings, and other details
may also change, so do not assume every environmental sentence is permanent.
Proposed approach:

1. Segment the look response using server formatting and response boundaries,
   retaining only high-confidence environmental or fixed-feature text.
2. Keep uncertain sentences out of the persistent stable description until
   they can be classified; do not silently label an item as architecture.
3. Store observed variations and timestamps for accepted features rather than
   overwriting a single supposedly permanent description.
4. Compare repeated observations to learn which features are stable; repeated
   appearance is evidence, not absolute proof.

Do not persist the unfiltered look response in map records if it includes
objects or occupants. Existing optional raw logs are separate and already have
their own retention and privacy implications.

## `walk to` landmarks

The following protocol messages, supplied by the user, suggest a passive
state machine:

1. `You head towards <destination>.` starts a walk-to journey and identifies
   the destination as reported by the server.
2. `You come to a stop before having reached your destination.` ends it as
   interrupted; **do not** anchor to the destination.
3. `You stop walking, having reached your destination.` completes an active
   journey. The room at completion is a candidate landmark for the recorded
   destination. Continue recording the intermediate arrivals as normal.

The recent raw log contains a start message, intermediate movement and a
completion, consistent with this sequence. A journey may span many receives
and minutes; correlate by ordered events, not a short timeout. A completion
without a known active start, overlapping/replaced journeys, disconnects,
reconnects, missing events, or movement around completion must leave the
landmark uncertain. Keep journey state per character and session.

Players can create custom destinations. Only the following names, provided by
the user as always available, are candidates for shared built-in landmarks:

- Blackvine
- Bronze Lane
- Emerald Square
- Forum Gaeldine
- Junk Dealer
- North Side Carcass Buyers
- Riverside Baths
- Seld Square
- Seneda's Bank
- The Colosseum
- The Constables' Headquarters
- The Hospice of the Morning Light
- The Library of Iridine
- The Stone Toga Inn
- The Temple of the Morning
- The Well of the Comitia
- Vetallun Crossroads
- Vetallun Road

This list direct from server.
Players can create custom entries so matching name provided here is required.
On arriving, use room's description to verify the correct landmark was reached.

## Identifying rooms and recovering location

Some rooms may be distinctive from their short description and exits alone,
before SKOOT arrives. Use that as a **candidate** fingerprint:

- Normalize markup, whitespace, and known wording variants without throwing
  away the original accepted fields. Separate the room name, exit descriptions,
  and exit directions; omit facing and transient people.
- Compare against known rooms using a combination of name, described exits,
  previously observed neighbors, and the known path.
  Missing observations are unknown, not mismatches.
- Repeated room names and exit patterns are common. Uniqueness means unique
  among observations in the current dataset, not proven unique in the game.
  Prefer a list of candidates or an unresolved position to a forced match.
- Track evidence, confidence, conflicting variants, and whether a match was
  confirmed by the player. A later observation may invalidate an earlier
  apparent unique match. Do not automatically merge records based on a single
  text or geometry match.
- Doors, boats, wagons, and other dynamic features can change exits. Model
  variants and observed open/closed states separately from lasting topology.
  Do not equate an exit that was hidden or absent in one snapshot with a
  permanently removed exit.
- On loss of position, reconnect, conflicting movement, or uncertain special
  travel, stop claiming a precise location. Offer candidate landmarks and an
  explicit manual correction. A saved character location from a previous
  session is a starting hypothesis, not proof of the current location.
- Do not attempt to automatically find "identifying rooms". A button in the
  mapping tool should be pressed to do a matching room search. Those rooms
  can then be marked as an identifying room.

## Coordinate and graph ideas

- Give every discovered room an internal ID. Model transitions as directed
  edges with direction/command description, observation history, and
  confirmation state. Add a reverse edge only when independently observed or
  explicitly mark it as inferred.
- Keep each local `SKOOT 6` snapshot in its own coordinate frame. Its x/y
  positions are relative to the displayed map; do not save them as world
  coordinates without a justified transform. Room sizes can differ.
- For a confirmed transition, compare the old and new snapshots and use
  matched room rectangles/exit positions to propose their relative transform.
  Confirm overlap and alignment before placing a new room in a shared frame.
  Record units, orientation, and transform provenance. Unconnected areas can
  start in separate frames.
- Maintain z/floor separately. Up/down, stairs, slopes, ships, teleports, and
  special exits may not map cleanly to planar adjacency. A graphical position
  is a useful layout, not proof of identity.
- When a route closes a loop or reaches a verified landmark, compare the
  predicted location with the existing graph. Surface drift and conflicts;
  never silently move previously confirmed rooms or rewrite history.
- Route suggestions, if added later, should use only suitable confirmed
  directed edges and clearly identify uncertain, blocked, or special exits.

## Parthia mapper research

Reviewed the local Mudlet profile's `settings/TEC Client Scripts.xml`,
`settings/TEC Client Triggers.xml`, and `settings/TEC Client Aliases.xml`.
The following are observations about that code, not claims that Iridine
already implements them:

1. **Separate tracking and map creation.** `parthiaMap.setEnabled` enables the
   mapper; `setMapping` separately toggles creation of new rooms while walking.
   The mapper stores the current room and a copied previous-room record
   (`config`, `resetRoom`, `trackPreviousRoom`, around scripts lines 13459-13589).
2. **Combine input and server output.** Movement aliases record direction or
   special-command intent (`Aliases.xml`, around line 1996). Triggers collect
   movement and arrival text; busy/failure triggers clear a pending direction
   (`Triggers.xml`, around lines 2000 and 2169-2300). A command alone is not
   sufficient evidence of a successful transition.
3. **Collect the server map.** The `SKOOT 7` trigger copies the prior room and
   starts new room data. `SKOOT 6` draws and collects rectangles; `SKOOT 10`
   draws exits and calls `Move`. A 0.25-second fallback calls `Move` when no
   exit message arrives (`Triggers.xml`, around lines 50-240;
   `Scripts.xml`, `delayMove`, around line 15392). Its fragment/error catches
   can stop room creation when data is malformed. A new Iridine design should
   not assume that every SKOOT refresh means movement or copy the timer as a
   correctness guarantee.
4. **Relate map geometry to exits.** Parthia converts local x/y and sizes to
   its own scale, finds adjacent rectangles and exit positions, and associates
   exits with room boundaries. It accounts for multiple exits in a direction
   and special exit descriptions (`trackTECMapRooms`, `findRoomExits`,
   `findSpecialExits`, `sortRoomExits`, `sortAdjacentRooms`, around scripts
   lines 15428-15943). This is valuable prior art, but the assumptions must
   be tested with actual game snapshots.
5. **Follow known graph edges first.** `Move` uses a previous room's known
   exit or special exit to find the next room. If that is unavailable, it
   calculates a position from local geometry and room sizes, looks for a room
   at those coordinates, and optionally creates one (`Scripts.xml`, around
   lines 15110-15365). It also includes fallbacks and manual correction for
   difficult stairs and geometry; those fallbacks are not proof of identity.
6. **Create and connect rooms.** `addRoom` creates a Mudlet room ID, area,
   name, exit stubs and door markers; saves `SKOOT 6`, `SKOOT 7`, entrance and
   exit text as room user data; and connects observed transitions.
   `connectRooms` also handles named and numbered special exits
   (`Scripts.xml`, around lines 13951-14227). Iridine should preserve
   directionality instead of assuming every reverse path is valid.
7. **Remember player locations.** `setCharacterLocation` updates Mudlet's
   map view and saves per-character room ID, area, and coordinates;
   `checkCharacter` restores these (`Scripts.xml`, around lines 13820-13927).
   Iridine should revalidate restored state before treating it as confirmed.
8. **Uniqueness and changing-room ideas are incomplete.** Parthia's notes
   propose comparing room names, exit text, compass and local geometry while
   allowing changing transport exits. It builds a local verification structure,
   but `newRoomUniqueCheck`, `changingRoom`, and `playerLost` are empty, and
   key parts of `makeRoomUnique` are commented out (`Scripts.xml`, around
   lines 14400-15045). Treat these as design ideas, not a working automatic
   lost-player recovery system.

## Suggested data and implementation phases

Potential persisted entities, with format and storage engine still to be
decided:

- **Room:** internal ID, area/frame, short name, confirmed and tentative
  identity, stable-feature observations, first/last seen.
- **Observation:** session and sequence, room candidate, arrival/look/SKOOT
  type, parsed fields, completeness and confidence, and provenance. Store raw
  SKOOT where appropriate; do not store unfiltered look descriptions containing
  objects or occupants as map data.
- **Transition:** from/to room candidates, direction or special-exit
  description, success evidence, directed status and observations.
- **Landmark:** allowlisted destination, associated room, confirmation and
  supporting evidence; no invented coordinates.
- **Character position:** character and session, candidate room/frame,
  confidence, last confirmed observation and active walk-to journey.

Proposed order:

1. **Collect and replay:** define ordered observation events and a passive
   parser; replay existing raw logs without sending commands. Preserve partial
   and ambiguous events rather than creating a confident map from them.
2. **Track a session:** associate arrival, movement and SKOOT refreshes; record
   a directed graph and a separate per-character position. No automatic merges.
3. **Add look observations:** classify current versus directional looks and
   exclude transient objects; validate on varied real logs.
4. **Add landmarks and recovery:** track walk-to completion, verify the
   built-in list and ambiguity rules, and add manual correction.
5. **Visualize and reconcile:** align local map snapshots where justified,
   present uncertainty and conflicts, then consider route suggestions.

The existing action-history log replay is a useful structural reference:
it processes ordered receive/send entries and timestamps, including logs
without timestamps, but its destructive action-history rebuild is **not**
a map-import implementation. Any mapping replay should have its own explicit
storage and non-destructive import behavior.

## Validation questions and example scenarios

- A successful arrival and its SKOOT messages create one transition and one
  room observation; opening a container afterward updates the same room.
- Failed or busy movement creates no confirmed transition. A single
  continuous-walk command can produce several independently recorded moves.
- Current-room and directional looks are attributed differently, even when
  both include `You see` and `You are facing` later in the response.
- A look with loose objects embedded in the environmental paragraph does not
  save those objects as stable room description.
- Split arrival text and split SKOOT records produce the same result as intact
  messages. Late, missing, duplicated, and out-of-order data does not silently
  create a different room.
- Successful built-in `walk to` is associated with its observed final room;
  an interrupted walk, unknown/custom destination, ambiguous label, or orphaned
  completion does not create a shared anchor.
- Repeated similar rooms remain distinct until evidence supports merging;
  a changed door or docked ship is treated as a possible variant.
- Test large/small neighboring rooms, multiple exits on one side, diagonals,
  one-way and special exits, stairs and vertical moves, darkness, reconnects,
  and changes of character. Verify that no mapping path sends a game command.

Open questions include exact message boundaries for all look types, how to
reliably exclude dynamic objects, server behavior for custom destination name
collisions, and which movement events are available when the character cannot
see. Resolve these with observed logs and focused tests before relying on
automatic identification.

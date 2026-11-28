# Refactor: a modular base for more than one UI

Supersedes `todo2.md` ("check rfc2812 / check irc v3 correctness / focus on a
refactoring … modular … reliability and stability … cross-platform
readiness"). This records what was done, what was found, and what is left.

## Where the layers are now

```
irc-proto  ->  oxchat-core  ->  oxchat-egui
```

`irc-proto` has no dependencies, no sockets, no filesystem, no threads and no
clock. `oxchat-core` has no GUI dependency. Both properties are checked by
CI (`proto-pure`, `core-standalone`) rather than left to discipline, and both
crates are compiled for `aarch64-apple-ios` on every push (`ios-target`), so
the claim that a native mobile frontend could link them stays true.

Transcripts hold structured `Message`s — kind, source, body, unix timestamp —
rather than pre-rendered lines. This is the change that makes a second
frontend possible: a proportional-font UI has no use for a padded monospace
string, and rendering is now a pure function of stored structure
(`format::style_message`) that any toolkit can drive.

## Defects found and fixed

Each of these was found by reading the code during the refactor, not from a
bug report.

1. **IRCv3 message tags were not parsed at all.** A line beginning with
   `@time=…;msgid=…` was read with the whole tag blob as its command, so on a
   network that sends tags every message was silently unroutable.
2. **`parse_names` read one status prefix and stopped.** With `multi-prefix`
   negotiated, `@+alice` became a member named `+alice` — a phantom entry no
   later PART, KICK or MODE would match, with incomplete modes feeding the
   moderation menu's enable/disable decisions.
3. **Capability negotiation could deadlock registration.** The CAP exchange
   has no timeout of its own: until the client sends `CAP END` the server
   holds registration, and until the server answers a `CAP REQ` the client
   has nothing to act on. A server that ignores a request it does not
   understand leaves both sides waiting on a connection that looks alive.
   Bounded at 10s now.
4. **Closing a DCC chat re-pointed the open tab at a different peer.**
   Removing a chat shifts every later one down by one; channels and DMs
   carried the fixup, DCC chats did not.
5. **Timestamps were UTC for everyone.** The engine has no timezone database
   and the comment said so. It still doesn't — the frontend resolves the
   offset once at startup and passes it in.
6. **A message whose text began with `***`, `[` or `-` rendered as a server
   event, a status line or a notice**, because the renderer re-derived a
   line's kind from its own text.

## Where the time went (speed and memory)

Measured in allocations on paths that ran every frame, not in micro-tuning:

- `ui_channel_tab` deep-cloned the entire transcript (up to 5000 `String`s)
  and the entire member list (two allocations each) **per frame**. Both are
  borrowed now. This dwarfed everything else.
- The nick list was not virtualized, and cloned its whole sorted cache every
  frame. It uses `ScrollArea::show_rows`, and the cache holds `u32` indices.
- The XDCC browser derived its network dropdown by cloning a `String` per
  pack, per frame. Maintained incrementally now.
- XDCC sorts lowercased both sides of every comparison — O(n log n)
  allocations per click. `sort_by_cached_key`, and an allocation-free filter.
- `Pack`'s repeated fields (server, network, channel, bot, size) are interned
  `Arc<str>`; the upsert index shares those allocations instead of
  duplicating three of them per pack.
- Re-announcing an unchanged pack — the common case on a live XDCC channel —
  no longer builds a replacement `Pack`; it refreshes in place.
- Transcript entries dropped their alignment padding and baked timestamps,
  bodies are `Box<str>`, and nicks are interned per transcript.

## Work kept conditional

- Additional IRCv3 capabilities belong with features that consume their state.
- A readiness-driven transport remains conditional on native idle/battery
  profiling. The current IRC read poll is **20 ms**, not the historical
  120 ms. This refactor bounds queue growth, writes and TLS handshakes while
  retaining the existing threading model.
- Cosmetic splits of theme glyphs and preference tabs remain separate from
  runtime stability work.

## Stable IDs and a real view-model boundary (this pass)

The two structural items above were the largest entries left in this
section, and both landed:

- **Stable session/channel/tab IDs** (`crate::ids`: `SessionId`, `ChannelId`,
  `DmId`, `DccChatId`). `Tab`/`TabContext` now carry ids instead of `Vec`
  positions, extending the pattern `DccChat`'s own id already used for
  thread events to every other axis. This deleted `fix_active_after_
  session_removal` and the two per-removal index-shift blocks in
  `session/connection.rs` outright — an id either still resolves or it
  doesn't, so there is no "wrong thing slid into this slot" case left to
  fix up — and closed a live instance of exactly that bug: `DccChat`/
  `DccTransfer`/`DccOffer`'s `si: usize` was never fixed up on session
  removal, so closing an earlier network could misfile a later network's
  DCC chat (wrong nav-column group, wrong echoed nick). Storage stays
  `Vec` — only addressing changed — so the ~600 positional `sessions[si]`
  accesses in tests were untouched; `IrcApp::session_tab`/`channel_tab`/
  `private_tab`/`dcc_chat_tab` (and the `TabContext` equivalents) resolve a
  position to the matching id for the ~140 test call sites and the nav
  shells' own tree-walk.
- **A real view-model boundary.** The 12 `UiState` fields with zero readers
  or writers anywhere under `crates/core/src` (the palette's open/query/
  index, the XDCC Browser's filter/sort/view cache, the channel browser's
  view cache, the registered bold-font name) moved to `ui-egui`'s own
  `view::ViewState`, following the precedent `command_palette.rs`'s own
  `PaletteCache`/`CatalogGen` already set. `bold_font` specifically lives in
  `ctx.data()` next to `theme_preference_id`/`font_key_id` rather than as a
  `ViewState` field — it's read from nine tab-body call sites that touch no
  other view state, so threading it through every one of those signatures
  would have cost more than the field itself.
- Along the way: the two nav shells' copy-pasted tree-walk (five row kinds,
  identical but for indentation) collapsed into shared `channel_list_and_
  motd_rows`/`channel_rows`/`dm_and_dcc_rows`, which also fixed five
  behavioral drifts between them (Modern's network tiles had no middle-
  click-close; Classic's collapsed rail showed no unread indicator; Classic
  listed every network's DCC chats in one flat group instead of nesting them
  under their own network; the two shells' server-unread badges disagreed on
  dot-vs-count; the macOS native menu couldn't reach Identity/Networks/a
  saved server/the Window list). `ThemeMode`/`DarkTheme`/`AccentMode`/
  `TranscriptDensity`/`NavStyle` each gained a `label()`/`ALL` so their
  display strings have one source instead of three. `UiState` now derives
  `Default`, `xdcc::now_secs`/`humanize_age` merged into the single clock
  (`transcript::now_secs`) and duration-formatter module (`dcc_pure`) their
  DCC-side twins already lived in, and `ui-egui`'s `theme::Palette` struct
  and its conversion out of `oxchat_core::palette::Palette` are now
  generated from one field list instead of kept in sync by hand.

## Stability and performance implementation (September 2026)

The three-crate boundary and on-disk JSON schemas are preserved. Changes were
made in independently tested commits:

- History deadlines are anchored to the first dirty capture; continuous
  traffic cannot postpone writes indefinitely. Failed writes retry after
  five seconds and schedule an idle wakeup.
- A single lazy background writer serializes and atomically writes settings,
  channel history and download history. Each file has one replaceable pending
  snapshot and one completion slot; acknowledgements carry revisions. Shared
  immutable history buffers keep snapshots cheap. Shutdown has a bounded
  flush barrier and logs an unsuccessful flush.
- Atomic writes use exclusively created, uniquely named, owner-only temporary
  files, clean up failed writes and sync the parent directory on Unix.
- IRC event queues are capped at 4,096 entries per connection. Saturation
  closes the connection and reports the reason. DCC has a 4,096-entry ordered
  queue and coalesces progress by transfer. Chat overload closes that chat
  with an explanation; lifecycle events wait with cancellation checks.
- IRC drains rotate across sessions, with up to 384 events and a soft 3 ms
  slice per tick (at most 64 events per session). DCC uses up to 128 events
  and a soft 1 ms slice. Work remaining schedules another frame. The time
  limits apply between events, not inside an individual expensive operation.
- IRC and DCC retain worker handles for shutdown. IRC writes have a one-second
  timeout; TLS applies the remaining total handshake/connection deadline on
  every underlying I/O operation. DCC connect attempts are limited to four
  seconds, transfer socket operations recheck at 250 ms, and inactive
  receivers fail after 30 seconds. DCC admits at most 64 chat/active-transfer
  rows, 128 live workers (including canceled connects), and 256 pending offers.
  Auto-accept stops when admission cannot advance; existing chat handshakes
  remain eligible and are matched to their originating session.
- Nonblocking DCC chat writes retain partially written bytes. Each inbound
  chat socket has its own framing buffer. Incomplete downloads are cleaned
  up on cancellation or failure; exclusive creation prevents overwriting a
  file created after destination selection. Completed receives sync before
  reporting success. Late events cannot revive canceled transfers.
- Channel membership owns its nickname index and honors server CASEMAPPING.
  JOIN/NAMES/rename/removal update storage and index together. Sorting is
  performed only by the existing presentation cache.
- XDCC row-order generations distinguish timestamp/count changes from
  changes affecting every sort. Discovery metadata is capped at 4,096
  channels per run; unused interned strings are periodically reclaimed.
  Eviction selects indices and repairs only displaced entries. Network
  dropdown names remain present while any pack still uses them.
- App persistence, input, tab/context operations and transfer actions have
  dedicated modules. Both transcript layouts share scroll setup and layout
  cache-key construction. Command-only test fixtures use shared wiring.

See [PERFORMANCE.md](PERFORMANCE.md) for reproduction commands, measured
results, validation coverage and the limits of these measurements.

# Changelog

## Unreleased

### Added

- Passive (reverse) DCC SEND, as XDCC bots and clients behind a firewall
  send it (port 0 and a token): 0xchat listens, answers with its address
  and the token, and the sender connects in. Resuming a passive download
  works too. Auto-accept takes passive offers from any address, since
  accepting one connects nowhere.
- The command palette (Ctrl/⌘+K) lists Transfers and the XDCC Browser
  whether or not they are open.
- On macOS, a server or DCC peer on the local network that the app may not
  reach says where to allow it (Privacy & Security > Local Network), and
  the system prompt explains why 0xchat asks.

- The XDCC Browser's catalogue is saved between sessions
  (`xdcc-packs.json`), so packs seen earlier are listed straight after
  launch. Packs no bot has announced again within 7 days are removed
  automatically. Both are on by default, and Settings > Files can turn
  them off or set the window in hours or days. Double-clicking a pack from
  a channel you aren't in (or on a server that isn't connected) asks
  whether to join it, connecting to the server first if needed.
- More IRCv3: `away-notify`, `account-notify`, `extended-join`,
  `chghost`, `invite-notify` and `batch` are requested when the server
  offers them. Away members are dimmed in the nick list, and its tooltip
  names their account. An open DM says when its peer goes away or comes
  back. A host change is one line instead of a quit and a rejoin. A
  netsplit or netjoin is one summary line per channel instead of a line
  per member. Invites to a channel you are in show in that channel.
  Capabilities the server offers later (`CAP NEW`) are requested on the
  spot, and the server log lists the ones enabled. `FAIL`/`WARN`/`NOTE`
  replies are readable, and `TAGMSG` (typing notifications) no longer
  shows up as raw lines. SASL is skipped when the server doesn't offer
  `PLAIN`, and long logins are sent in 400-byte pieces.
- A native macOS frontend in Swift (`swift/`), built on the same engine
  through a small C ABI (`crates/ffi`). It reproduces the egui interface
  with SwiftUI and AppKit: the three navigation layouts, the Light, Dark
  and Darcula themes, Modern and Classic transcripts, Transfers, the XDCC
  Browser, the channel list, the command palette and every dialog. It
  reads and writes the same `config.json` as the egui build. Build it with
  `tools/build-swift.sh`.
- On macOS, `run.sh` and `deploy.sh` build both frontends side by side:
  `0xchat.app` (egui) and `0xchat-swift.app` (Swift). The macOS release
  package carries both. `run.sh --egui` launches the egui app. Both
  need macOS 13 or later.
- Interrupted DCC and XDCC downloads resume. A download is written to
  `<file>.part` until it completes; a failed transfer, or one cut off by
  quitting, keeps that file. When the same file is offered again,
  accepting it asks the sender to continue from where it stopped
  (`DCC RESUME`). A sender that doesn't answer within 20 seconds sends
  the whole file instead. Cancel still deletes the partial file.
- Peers can resume files you send them: a `DCC RESUME` of one of your
  offers is answered with `DCC ACCEPT` and sending starts there.
- A button left of Add in the Networks dialog offers to add
  XDCC networks (Abandoned IRC, Abjects, CoreIRC, Rizon, SceneP2P,
  TerraChat EU/US, Undernet) with their XDCC channels set to auto-join.
  Servers already saved are skipped.
- A failed or canceled XDCC download has a Retry button in Transfers.
  It sends the bot the same `xdcc send #<pack>` request again, and the
  new transfer replaces the failed row. After a failure it picks up from
  the partial file.

### Changed

- Ban, invite-mask and exception lists are no longer shown as a panel
  above the channel. A ban someone sets is only its mode line in the
  chat, and a list asked for with `/mode #chan +b` (or `+I`, `+e`) is
  printed there one line per mask.
- The SASL login line names the account instead of your hostmask.
- Server lines shown as they arrived no longer start with their IRCv3
  tags (`@time=…;msgid=…`).
- A channel that can't be joined (banned, full, invite-only, wrong key,
  registered nick or TLS needed, ...) says why in its own tab instead of
  the server log.
- Darcula is the default dark palette. Configs that already chose
  "Default Dark" keep it.
- Built on egui 0.36 (was 0.29). The window is now drawn with wgpu —
  Metal on macOS, Direct3D 12 or Vulkan on Windows, Vulkan or OpenGL ES
  on Linux — instead of OpenGL 2, and text is rendered with hinting and
  more even kerning.
- On Windows and Linux, Ctrl+Q quits, like File → Exit.
- A full channel in the Modern layout no longer rebuilds and re-measures
  its whole transcript for every new message, so the scroll position
  stays put. One person's long run of messages now shows their nick
  every 32 to 63 lines instead of every 64.
- The XDCC Browser re-sorts at most twice a second while bots
  re-announce packs; the command palette ignores download counts. The
  channel list re-sorts at most four times a second while a `/list`
  streams in. Filter and sort changes still apply at once.
- Channel history is saved compact and at most every 5 seconds (was 1).
  Files from 0.1.0 still load. A normal exit still saves at once; a
  killed process can lose up to 5 seconds of history.
- Startup no longer scans the system fonts unless a chosen font needs
  it, and installs the fonts once instead of up to three times.
- The WHO result table keeps the first 5,000 replies; its title says
  how many more there were. It and a channel's ban, invite and
  exception lists now draw only the rows in view. Their columns have
  fixed starting widths and can be resized by dragging.
- The Transfers view draws only the rows in view, and keeps at most
  1,000 finished transfers: starting a new one drops the oldest
  finished one past that.

### Fixed

- A WHOIS card above a channel or DM no longer pushes the newest lines
  below the input bar.
- The command palette's results grow back after a query that matched
  nothing, instead of staying two rows tall.
- The channel list's column headers line up with their columns.
- A DCC chat says "connected" once, not once per connection.
- A server that accepts the connection but never answers is given up on
  after 60 seconds instead of five minutes, so auto-reconnect can retry.
- The Linux packages no longer carry macOS metadata files (`._*`).
- Choosing the download folder in Settings no longer freezes the app
  while the folder picker is open. Busy connections could be dropped
  as overloaded in that time.
- DCC offers sent to a channel or as a notice are ignored. One line to a
  channel used to offer a file to every member, and auto-accept took it.
- A DCC chat shows the peer's lines under their nick. They used to show
  as bare lines, so a peer could fake status lines such as
  `*** DCC chat closed`. `/me` from the peer now shows as an action.
- A CTCP shown in a private chat starts with `[CTCP]` and the sender's
  nick, so its text can't pass for one of the client's own `[error]`
  lines.
- One nick can have at most 8 DCC offers waiting at once, so a single
  peer can no longer fill the 256 offer slots and block everyone else's.
- A waiting DCC offer shows the address accepting would connect to, and
  a warning when it points at this computer or the local network.
- "Clear finished" in Transfers no longer crashes the app.
- Left and Right in the message input move the cursor. They used to move
  keyboard focus to the buttons beside the input.
- The backtrace in `crash.log` names each function. Windows release
  packages used to ship without symbols, so every frame read `<unknown>`.

## 0.1.0 — first release

A minimal mIRC-style IRC client for macOS, Windows and Linux: RFC 2812 +
IRCv3 (CAP, SASL, message tags), TLS via rustls, multiple servers, channel
list browser, DCC chat and file transfer, an XDCC pack browser, three
layouts (Modern, Classic, Studio) and light, dark and Darcula themes.

### Added before release

- DCC works from behind a home router. When your own address is a
  local-network one, the app asks the server for your public address at
  login. Settings → Files has a manual "DCC address" and a "DCC ports"
  range to forward on the router. Passive/reverse DCC is not supported.
- DCC sends run ahead of the receiver's acknowledgements instead of
  waiting for each one (up to 256 KiB in flight). Transfers over a real
  network are many times faster.
- A saved server can require a valid TLS certificate. Servers added from
  now on start with this on. Servers saved before, and quick connects,
  still fall back to an unverified connection.
- An optional SASL account name, for the global identity and for each
  saved server. Empty logs in as the nick, as before.
- IPv6 literal hosts (`[2001:db8::1]` or bare `2001:db8::1`) connect,
  including over TLS.

### Changed before release

- Portable mode needs a `portable.txt` or an existing `config.json` next
  to the executable. Before, any writable program folder was used, such
  as `~/.cargo/bin`. The Windows zip ships a `portable.txt` and stays
  portable.
- A settings file with a bad field resets only the settings it can't
  read. A copy of the original is kept, and the app says once what was
  reset and where the copy is. Before, the whole file was reset.

### Fixed before release

- Long messages are split into complete `PRIVMSG`/`NOTICE` lines. Before,
  every chunk after the first lost its header, so its first word could run
  as a command.
- Pasting multi-line text sends one message per line. Before, the text after
  a newline went to the server as raw commands.
- CTCP queries are answered only when they arrive as `PRIVMSG`, never as a
  `NOTICE` reply. Before, two 0xchat users could trap each other in an
  endless reply loop. Replies are also rate-limited, and answering follows
  nick changes.
- A config or history file that exists but can't be read is never replaced
  with defaults.
- Windows release builds no longer open a console window. If the window
  can't be created (no OpenGL 2), an error dialog explains why.
- Auto-reconnect:
  - it resets its backoff after a successful registration;
  - Disconnect cancels a pending reconnect;
  - it stops after a ban or a bad password;
  - it retries your configured nick instead of the last fallback.
- `432`/`437` during registration fall back to another nick. `/join #chan
  key` no longer opens a tab named `#chan key`.
- DCC auto-accept only takes file offers of at most 64 GB from public
  addresses. Unanswered offers expire, and bidi control characters are
  stripped from received filenames.
- MODE arguments follow the server's `CHANMODES`. Ban, invite and exception
  lists are replaced on each listing, and pending invites are deduplicated
  and capped.
- Transcript context menus and text selection no longer shift to the
  neighbouring line in busy channels. Clicking a collapsed join/part run
  expands it immediately.
- `crash.log` now includes a backtrace.
- A failed connect with auto-reconnect off no longer shows
  "connecting…" forever.
- `+b`/`-b`, `+e`/`-e` and `+I`/`-I` keep the stored lists current, so
  Unban works on a ban set after the last listing.
- Commands typed while connecting, like `/join`, are held and sent once
  the server welcomes you. Before, they were dropped.
- A nick change onto a nick you already have a DM with merges the two
  tabs.
- Deleting every saved server no longer brings one back on restart.
- Channels with `[]\~` in their names keep their history across a
  reconnect.
- Formatting and protocol edge cases:
  - CTCP without a closing `\x01` is still treated as CTCP;
  - doubled spaces no longer create empty parameters;
  - `\x04` hex colours, `\x11` and `\x1e` no longer show as text;
  - a bouncer's replay of your own private messages goes to the
    recipient's DM instead of the Server tab;
  - an oversized line is dropped whole, and its tail isn't read as a new
    line.
- Incoming messages open at most 50 DM tabs. Past that, messages from new
  senders go to the Server tab.
- `/quit <reason>` sends the reason instead of "Leaving".
- DCC:
  - offers give the address as a number, the form mIRC and HexChat
    read. Before, they were sent a dotted address and dialled the wrong
    host;
  - two same-named files accepted at once no longer fail with "File
    exists";
  - senders that use small blocks no longer stall.
- UI:
  - the window keeps its size across launches instead of growing by its
    title bar each time;
  - a window saved on a monitor that is gone opens back on screen;
  - the window hides while quitting instead of freezing for up to 15 s;
  - timestamps follow daylight-saving changes in a long session;
  - XDCC browser rows fit their text at large UI sizes;
  - "Open Download Location" no longer leaves a zombie process on
    macOS and Linux;
  - on macOS, ⌘K also closes the command palette;
  - a failed font scan no longer redraws Settings → Appearance on
    every frame.

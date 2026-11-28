<p align="center">
  <img src="assets/icon.png" alt="0xchat logo" width="128">
</p>

<h1 align="center">0xchat</h1>

A minimal mIRC-style IRC client for macOS, Windows, and Linux, built in Rust
with [egui/eframe](https://github.com/emilk/egui).

![0xchat in a channel, dark theme](assets/screenshots/dark-theme.png)

## Features

- **RFC 2812 + IRCv3** — CAP negotiation, SASL, message tags, plain TCP or TLS
- **Multi-server** — connect to several networks at once, each in its own tab
- **Channels, tabs & user list** — topic bar, nick list, mIRC text formatting and colors
- **Clickable everything** — right-click a nick or `#channel` mentioned in chat to WHOIS, message, or join
- **WHOIS / WHO / WHOWAS** — right-click a nick, or type the command
- **Channel moderation** — op/voice/kick/ban and the rest of mode management
- **Channel list browser** — filterable, sortable list of every channel on the network
- **XDCC Browser** — a live, sortable/filterable table of packs announced by XDCC bots across joined channels, with duplicate- and already-downloaded detection
- **DCC chat & file transfer** — no separate client needed, with a dedicated transfers view,
  resume of interrupted downloads, and passive (reverse) DCC for senders behind a firewall
- **Auto-reconnect** — with automatic rejoin of the channels you were in
- **Light, dark, and Darcula themes** — plus a compact "simple view" layout
- **Three GUI layouts** — Modern network rail, Classic mIRC-style sidebar, and Studio's top server and conversation tabs

## Screenshots

<table>
<tr>
<td><img src="assets/screenshots/studio-layout.png" alt="Studio layout with the Darcula theme and the Modern transcript"></td>
<td><img src="assets/screenshots/light-theme.png" alt="Classic layout with the light theme"></td>
</tr>
<tr>
<td align="center"><sub>Studio layout, Darcula theme, Modern transcript</sub></td>
<td align="center"><sub>Classic layout, light theme</sub></td>
</tr>
<tr>
<td><img src="assets/screenshots/darcula-theme.png" alt="Modern layout with the Darcula theme"></td>
<td><img src="assets/screenshots/welcome.png" alt="Welcome screen"></td>
</tr>
<tr>
<td align="center"><sub>Modern layout, Darcula theme</sub></td>
<td align="center"><sub>Welcome screen</sub></td>
</tr>
<tr>
<td><img src="assets/screenshots/xdcc-browser.png" alt="XDCC Browser"></td>
<td><img src="assets/screenshots/transfers.png" alt="Transfers view"></td>
</tr>
<tr>
<td align="center"><sub>XDCC Browser</sub></td>
<td align="center"><sub>Transfers</sub></td>
</tr>
<tr>
<td><img src="assets/screenshots/channel-list.png" alt="Channel list browser"></td>
<td></td>
</tr>
<tr>
<td align="center"><sub>Channel list browser</sub></td>
<td></td>
</tr>
</table>

## Run

```bash
./run.sh              # build and run (the native Swift app on macOS; egui via Podman/Docker on Linux)
./run.sh --release    # build and run the optimised binary
```

or, on Windows:

```powershell
.\run.ps1            # build (debug) and run
.\run.ps1 -Release   # build the optimised binary and run
```

Compiler output stays out of the checkout, so it can sit in a synced folder
(OneDrive, Dropbox, iCloud): it goes to `~/Library/Caches/0xchat-build`
(macOS), `~/.cache/0xchat-build` (Linux) or `%LOCALAPPDATA%\0xchat-build`
(Windows); set `OXCHAT_BUILD_DIR` to move it. Only the finished binaries land
in the checkout: the run scripts copy what they built into `bin/` and launch
it from there, and the deploy scripts write their packages to `dist/`.
On Linux and Windows the Rust toolchain runs in the Podman (or Docker) image
from `Containerfile`; macOS needs a native Rust install, since only Apple's
SDK can link a Mac app. For plain `cargo` commands (including `cargo clean`),
`source tools/build-env.sh` first so they use that build dir too.

`run.sh` starts each build from an empty target dir; pass `--no-clean` for
an incremental build instead. The deploy scripts build incrementally; pass
`--clean` (`-Clean` on Windows) to start fresh. `deploy_all.sh` builds macOS
alongside the three container targets and runs the test suite once, on
macOS. On Windows, `run.ps1` also builds incrementally by default (`-Clean`
starts fresh), and cargo's target dir lives in the `0xchat-cargo-target`
container volume rather than under `%LOCALAPPDATA%`, which only receives the
built exe. Writing the target dir across the WSL-to-Windows filesystem
bridge made builds about four times slower.

## Native macOS app (Swift)

`swift/` is a second frontend for macOS: the same interface drawn with
SwiftUI and AppKit instead of egui, driving the same Rust engine through
the C ABI in `crates/ffi` (one JSON-in/JSON-out call, plus a state
snapshot the UI renders from).

```bash
tools/build-swift.sh            # debug build -> $OXCHAT_BUILD_DIR/swift/0xchat-swift.app
tools/build-swift.sh --release  # optimised
```

On macOS, `run.sh` and `deploy.sh` (and so `deploy_all.sh`) build both
frontends: `0xchat.app` is the egui build (`tools/build-egui-app.sh`) and
`0xchat-swift.app` the Swift one. `run.sh` launches the Swift app;
`run.sh --egui` launches the egui app instead.

It shares `config.json` and the data directory with the egui build, so
set `OXCHAT_DATA_DIR` to try it against a scratch profile first.

## Architecture

Three layers, each depending only on the one below it — nothing above
`irc-proto` needs a socket, nothing above `core` needs a GUI:

- **`irc-proto`** — message grammar, modes, CTCP, numerics, mIRC colors. Pure
  Rust, no dependencies, no I/O.
- **`core`** (`oxchat-core`) — the engine: connection threads, sessions,
  transcripts, DCC, XDCC pack discovery, config. No GUI dependencies.
- **`ui-egui`** (`oxchat-egui`) — the eframe/egui desktop frontend, built as
  `0xchat.exe`.

## Test

```bash
cargo test --workspace                              # engine + frontend unit tests
cargo test -p oxchat-core --no-default-features     # engine tests with DCC compiled out
cargo test -p oxchat-core --test live_network -- --ignored
                                                    # public IRC live-connect tests
```

Offline release workloads and interpretation are documented in
[docs/PERFORMANCE.md](docs/PERFORMANCE.md). Normal tests leave these timing
workloads and public-network tests ignored.

## Deploy

```powershell
.\deploy.ps1     # Windows: test gate, release build, DLL bundling, dist zip
```

```bash
./deploy.sh      # macOS/Linux equivalent
```

## Notes

- TLS is pure-Rust `rustls` — no OpenSSL, no CMake/NASM toolchain needed.
- `config.json` lives in the platform config dir, or next to the exe when a
  `portable.txt` sits there (the Windows package ships one) or a
  `config.json` already does. A setting that can't be read is reset on its
  own, and the original file is kept beside it.
- DCC is a default-on `dcc` cargo feature; build with `--no-default-features`
  to drop it entirely.
- Channel scrollback is kept in `channel-history.json`, bounded to 1000
  messages per channel and 200 channels.
- XDCC packs are discovered live from bot announcements in joined channels
  and kept in `xdcc-packs.json` between launches (Settings > Files, on by
  default). Packs no bot has announced again within a week are dropped;
  the window is configurable in hours or days, or can be turned off.
- TLS connections first try a fully verified handshake. A saved server
  with "certificate: must be valid" checked (the default for servers you
  add) refuses a certificate that doesn't verify. Otherwise, as for older
  saved servers and quick connects, 0xchat connects without verification
  like mIRC (common on networks whose certificate names a provider host
  rather than the address you typed) and says so in the server tab. The
  server password and SASL login are never sent over such a connection.
- Behind a router, DCC offers advertise the address the IRC server sees
  (asked with `USERHOST` at registration) instead of the LAN one. Settings →
  Files can fix the address and the listening ports; forward those ports to
  your computer so peers can connect.
- DCC auto-accept (off by default) only takes file offers of at most 64 GB
  that don't make 0xchat connect into your own network: active offers from
  loopback or local-network addresses, and chat offers, always wait for you.
  Passive offers connect nowhere (the sender dials in), so they qualify
  from any address.
- Passive (reverse) DCC SEND — `DCC SEND <file> <ip> 0 <size> <token>`, as
  bots and clients behind NAT send — is received by opening a listener and
  answering with its address and the token; the sender then connects in.
  That needs this computer to be reachable on the DCC ports (forward them
  on a router, and allow 0xchat through the Windows firewall when asked).
  Resuming works the same way, with the token in place of the port.

## License

0xchat is free software: you can redistribute it and/or modify it under the
terms of the GNU General Public License as published by the Free Software
Foundation, either version 3 of the License, or (at your option) any later
version. See [LICENSE](LICENSE).

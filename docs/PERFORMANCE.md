# Stability and performance validation

## Reproduce

Run timed workloads serially after builds finish, without another compiler
or benchmark consuming CPU:

```sh
cargo test -p oxchat-core --release --test performance -- --ignored --nocapture --test-threads=1
cargo test -p oxchat-egui --release performance_ -- --ignored --nocapture --test-threads=1
cargo test -p oxchat-core --release --lib performance_ -- --ignored --nocapture --test-threads=1
```

The egui workloads are headless frames: the transcript at its cap with
arrivals, the XDCC Browser over 200,000 packs with a bot re-announcing,
and a 50,000-channel `/list` streaming in.

The engine integration workloads include a 60-second sustained-memory soak.
Sample its test process RSS (for example with `ps`) during execution; the
assertions check collection bounds, not allocator residency. The library
workloads measure 100 durable 6.6 MB replacements and eight simultaneous
8 MiB DCC transfers, verifying every received byte. Run on an otherwise idle
host; loopback throughput is not a WAN throughput measurement.

These workloads use synthetic data, not public IRC servers or the user's
saved configuration. The normal connection/transfer regression tests use
local sockets and need loopback access.

## Observations

Local macOS/aarch64, Rust 1.98.0, workspace release profile. Before measurements
come from the initial baseline commit `1026a73`; after measurements were
collected during the refactor with the same workload. These are individual
observations, not statistical guarantees or cross-platform comparisons.

| Workload | Before | After |
| --- | ---: | ---: |
| NAMES: 10,000 members in 500 replies | 427.7 ms | 3.0–3.6 ms |
| Route 100,000 messages at transcript cap | 37.5 ms | 38.9 ms |
| Insert 200,000 XDCC packs | 114.6 ms | 107.2 ms |
| Filter and filename-sort 200,000 packs | 10.6 ms | 10.7 ms |
| Evict at XDCC catalogue cap | 26.4 ms | 12.5 ms |

Additional measurements, without a pre-refactor comparison:

| Workload | Observation |
| --- | ---: |
| Eight servers, 4,096 queued messages each | 86 ticks; p95 0.097 ms, p99 0.412 ms |
| Idle engine tick, mean of 10,000 | 0.57 µs |
| Clone history snapshot: 200 channels × 1,000 messages | 5.3 µs mean |
| Classic transcript with arrivals at 5,000-message cap | CPU frame p95 0.057 ms, p99 0.095 ms |
| Modern transcript with arrivals at 5,000-message cap | CPU frame p95 2.09 ms, p99 2.15 ms |

The membership improvement is substantial; unchanged routing and one-off
sorting paths remain broadly similar. XDCC timestamp/count-only refreshes
now leave unrelated row-order caches valid, as verified by deterministic
clock-driven tests. Snapshot cloning measures handoff cost, not serialization
or disk latency; those run on the background writer.

## Regression checks

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy -p oxchat-core --no-default-features --all-targets -- -D warnings
cargo test --workspace
cargo test -p oxchat-core --no-default-features
```

New tests cover continuous-traffic save deadlines, idle retries, stale save
acknowledgements, immutable snapshots, coalescing behind a blocked writer,
write failure recovery, concurrent atomic replacement, fair flood draining,
queue saturation, progress coalescing, incomplete download cleanup,
exclusive destination creation, graceful IRC worker shutdown, total TLS
handshake deadlines, membership indexing/case mapping, sort-specific XDCC
invalidation, discovery bounds, and eviction index repair. Existing renderer
and protocol regressions remain in place.

CI retains the Windows/macOS/Linux matrix, DCC-disabled tests, crate-boundary
checks and iOS compilation. A separate Linux job runs the offline release
engine workloads and uploads their output. It asserts workload correctness;
it does not fail on noisy shared-runner timing thresholds.

For comparable local measurements, investigate NAMES above 10 ms, history
snapshot handoff above 1 ms, event-burst p95 above 4 ms, or headless transcript
p95 above 16 ms. These are investigation budgets, not hard runtime promises.
Use several quiet runs and a profile before changing an implementation.

## Observations after the post-0.1 performance work

Local macOS/aarch64, Rust 1.98.0, release profile, on AC power. Before
is `main` at `84b0caf`; after is each change's own commit. New
workloads were added and run on the unchanged code first. Individual
observations, as above.

| Workload | Before | After |
| --- | ---: | ---: |
| Modern transcript with arrivals at 5,000-message cap, CPU frame p95 | 2.17 ms | 0.10–0.11 ms |
| Classic transcript, same workload, CPU frame p95 (unchanged path) | 0.052 ms | 0.052–0.056 ms |
| XDCC Browser open, 200,000 packs, 50 re-announcements a frame, CPU frame p95 | 4.70 ms | 0.29–0.31 ms |
| Channel list open, 50,000 `322` lines streamed, 100 between frames: total UI time | 1.31–1.41 s | 42–44 ms |
| `channel-history.json`, 200 channels × 1,000 lines | 38.8 MB (pretty) | 28.0 MB (compact) |
| Channel history rewrites under steady traffic, at most | 60 a minute | 12 a minute |
| Default-font startup: font installs / system font scan | 3 / yes | 1 / no |
| Default-font startup: RSS 10 s after launch (three launches) | 186.5–188.0 MiB | 169.4–174.8 MiB |

Notes:

- The Modern gain comes from patching only the front of the row list
  when the cap drops a message. A long run of one author's messages now
  splits into groups at absolute message indices (every 32), so a flood
  no longer shifts every group boundary on each drop.
- The XDCC Browser and channel list recompute from store changes at most
  every 500 ms and 250 ms. The frames that do recompute still cost about
  the old per-frame time. The workloads' sampled frames all fall within
  one window, so no after figure includes a recompute. A real `/list`
  arrives over seconds and re-sorts four times a second.
- History rewrites follow the save debounce (now 5 s): the deadline is
  not postponed by traffic. Each rewrite is still the whole file. For
  the per-write cost of a durable replacement, see
  `performance_durable_replacement` above (6.6 MB, p50 about 14 ms).
- Startup time to the end of the first frame was 295–325 ms before and
  270–306 ms after, which is within noise. The third install (and the
  scan) used to land about 100 ms after the first frame.

### Tables and lists (September 24, 2026)

Linux/x86_64 in the `Containerfile` builder image under Podman on a
Windows 11 host, Rust 1.98.0, release profile. Not comparable with the
macOS figures above. Before is `ecc5e1e` with the new workloads added;
after is this work. Individual observations.

| Workload | Before | After |
| --- | ---: | ---: |
| WHO table, 20,000 `352` replies, Server tab, CPU frame p95 | 73.6 ms (20,000 rows kept) | 0.11 ms (5,000 kept) |
| Ban list, 2,000 masks, channel tab, CPU frame p95 | 2.88 ms | 0.08 ms |
| Transfers view, 5,000 rows, CPU frame p95 | 7.87 ms | 0.09 ms |

Notes:

- The WHO table keeps the first 5,000 replies and counts the rest. It
  and the mask lists are `egui_extras` tables that build only the rows
  in view; the Transfers view skips the rows out of view as blank space
  of the same height. Finished transfers are capped at 1,000.
- The app icon is decoded once. The first-run checklist's texture was
  a second decode of the 1024×1024 PNG; it now uploads the pixels the
  window icon already holds. Not measured. The texture's pixels go to
  the renderer and are freed after upload, so this mostly saves a PNG
  decode on the first frame that shows the checklist; the window
  icon's 4 MB `IconData` stays resident as before.
- XDCC text sorts were measured and left alone (`xdcc_text_sorts`,
  200,000 packs, median of 11). With cached lowercase keys: Filename
  41.3 ms, Server 22.8 ms, Channel 24.2 ms, Bot 27.9 ms. Comparing in
  place with the channel list's `cmp_fold`: 167.5, 15.9, 20.1 and
  32.5 ms. Catalogue filenames share long prefixes, and comparing them
  a character at a time costs far more than the key allocations saved.

### egui 0.36 and wgpu (October 2, 2026)

Local macOS/aarch64, Rust 1.98.0, release profile. Before is egui 0.29
on glow (`6f231e9`); after is egui 0.36 on wgpu. Before is one run;
after spans three runs (one for the two transcripts).

| Workload | Before | After |
| --- | ---: | ---: |
| Classic transcript with arrivals, CPU frame p95 | 0.060 ms | 0.055 ms |
| Modern transcript with arrivals, CPU frame p95 | 0.109 ms | 0.110 ms |
| XDCC Browser, 200,000 packs, CPU frame p95 | 0.33 ms | 0.33–0.40 ms |
| Channel list, 50,000 `322` lines: total UI time | 45 ms | 46–50 ms |
| WHO table, 20,000 replies, CPU frame p95 | 0.081 ms | 0.091–0.093 ms |
| Ban list, 2,000 masks, CPU frame p95 | 0.067 ms | 0.061–0.063 ms |
| Transfers view, 5,000 rows, CPU frame p95 | 0.042 ms | 0.044 ms (one 0.12 ms) |
| `0xchat` release executable | 9.5 MiB | 16.3 MiB |

Notes:

- Text now goes through `skrifa` and `harfrust` instead of `ab_glyph`;
  the table views lay out about 10% slower, the transcripts not
  measurably.
- An isolated release executable (fresh portable configuration, no
  connections) stayed at 0.0% CPU in all twelve `ps` samples over 60
  seconds after a 10-second warmup, with cumulative CPU flat at 0.37 s
  and RSS 142–145 MiB.
- The cross-built release executables are 20.1 MiB (`x86_64-pc-windows-gnu`),
  26.2 MiB (`x86_64-unknown-linux-gnu`) and 25.0 MiB
  (`aarch64-unknown-linux-gnu`); there are no before figures for them.

## Measurement and runtime limits

- Headless frame timings cover egui CPU layout, not GPU presentation,
  operating-system interaction, or end-to-end input latency. Idle tick time
  is not a measurement of whole-application idle CPU or battery use.
- Connected native idle CPU/battery use, overnight RSS, cloud-synced filesystem
  latency, and WAN transfer throughput still need profiling on target hardware.
  The short local probes below do not establish long-session behavior. Bounded
  queues and caches do not imply a fixed total process RSS.
- Native GUI validation was on macOS. iOS compilation and public-network
  tests subsequently passed as recorded below; Windows runtime validation
  remains outstanding. No iOS simulator or physical-device execution was done.
- The socket architecture still polls at 20 ms. A readiness-based transport
  is deferred until native idle/battery measurements justify its complexity.
- Event time slices are cooperative: one expensive event can exceed its
  slice. Catalogue eviction remains synchronous but now avoids a full index
  rebuild.
- OS DNS resolution and filesystem operations cannot be forcibly interrupted
  by standard-library thread cancellation. Shutdown waits are bounded and
  report unfinished work; they do not guarantee an OS call has stopped.
- A completed download is queued for persistence immediately, but a process
  killed before the background writer finishes can still lose that last
  record. Ordinary shutdown waits for queued persistence.

## Extended validation (September 17, 2026)

- All four public-network tests passed: Libera plaintext registration, Libera
  TLS registration, PureIRC TLS fallback with registration, and disconnect.
  Command: `cargo test -p oxchat-core --test live_network -- --ignored --nocapture --test-threads=1`.
- Installed `aarch64-apple-ios` and passed both CI-equivalent `cargo check`
  commands for `irc-proto` and `oxchat-core --no-default-features`.
- An isolated release desktop executable, with fresh configuration and no
  connections, remained alive through a 10-second warmup and 60 seconds of
  sampling. Twelve `ps` samples showed 0.0–2.0% CPU (ten were 0.0%); cumulative
  CPU increased from 0.67 to 0.69 seconds across the sampled interval. RSS
  declined from 199.5 MiB to 162.5 MiB. The test instance was terminated after
  sampling. This was idle native-window validation, not graceful-exit testing.
  The machine was on AC power with a charged battery, so battery drain was
  not measured.
- Eight simultaneous 8 MiB loopback transfers completed in 0.767 seconds
  (83.4 MiB/s aggregate); all eight destination files matched byte-for-byte.
- One hundred durable replacements of a 6,600,001-byte synthetic JSON file
  in the system temporary directory measured p50 14.12 ms, p95 16.58 ms,
  p99 17.38 ms. This includes file and parent-directory synchronization, but
  excludes serialization and does not characterize cloud-synced storage.
- A 60-second release soak processed 35,520,000 messages and distinct pack
  announcements. The transcript stayed at 5,000 entries and the catalogue
  stayed at or below 200,000 entries through repeated eviction. Five-second
  RSS samples peaked at 106.3 MiB and ended at 77.3 MiB, with no upward trend
  after warmup. Sampling can miss transient peaks; this is accelerated
  bounded-state stress, not an overnight memory-leak test.
- macOS and an isolated Linux/aarch64 container both passed all 674 regular
  workspace tests, plus 468 DCC-disabled core/integration tests. Workspace
  Clippy passed with warnings denied on both platforms; DCC-disabled Clippy
  and formatting also passed on macOS. Linux used the pinned Rust 1.98.0
  toolchain and a source snapshot including the new workloads. No native
  Linux desktop window was launched; GUI tests were headless.
- Windows execution could not be completed locally: the installed Parallels
  service was unavailable. The existing Windows CI job still needs to run on
  these commits. No remote CI execution or Windows success is claimed.
- Follow-up: the persistence-writer fixes made after this record added four
  tests, so the counts above are now 678 workspace and 472 DCC-disabled. Those
  commits were re-verified on macOS only (fmt, both Clippy configurations, both
  test configurations). The Linux container run was not repeated, and the
  measurements above were not re-taken.

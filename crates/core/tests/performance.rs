//! Repeatable, offline release-mode workloads. Timings are observations, not
//! CI assertions: `cargo test -p oxchat-core --release --test performance
//! -- --ignored --nocapture --test-threads=1`.
use std::hint::black_box;
use std::time::Instant;

use oxchat_core::app::IrcApp;
use oxchat_core::xdcc::{compute_view, PackSort, PackStore};

#[test]
#[ignore = "offline performance workload; run in release mode"]
fn large_channel_names() {
    let mut app = IrcApp::for_test();
    app.ensure_channel("#bench", "tester");
    let start = Instant::now();
    for chunk in 0..500 {
        let names = (chunk * 20..(chunk + 1) * 20)
            .map(|i| format!("user{i:05}"))
            .collect::<Vec<_>>()
            .join(" ");
        app.route_line(&format!(":server 353 tester = #bench :{names}"));
    }
    assert_eq!(app.sessions[0].channels[0].users.len(), 10_001);
    eprintln!("NAMES 10,000 members: {:?}", start.elapsed());
    black_box(app);
}

#[test]
#[ignore = "offline performance workload; run in release mode"]
fn xdcc_catalogue_at_capacity() {
    let mut store = PackStore::default();
    let start = Instant::now();
    for i in 0..200_000 {
        store.observe(
            "srv",
            "Network",
            "#packs",
            "bot",
            &format!("#{i} 1x [1G] file{i:06}.bin"),
        );
    }
    eprintln!("XDCC insert 200,000: {:?}", start.elapsed());
    let start = Instant::now();
    let rows = compute_view(&store.packs, "file", None, PackSort::Filename, true);
    assert_eq!(rows.len(), 200_000);
    eprintln!("XDCC filter + filename sort: {:?}", start.elapsed());
    let start = Instant::now();
    store.observe(
        "srv",
        "Network",
        "#packs",
        "bot",
        "#200000 1x [1G] extra.bin",
    );
    eprintln!("XDCC cap eviction: {:?}", start.elapsed());
    assert!(store.packs.len() <= 200_000);
    black_box(store);
}

/// The saved catalogue at capacity: the UI-thread copy a debounced save
/// takes, the write the persistence thread does, the startup load, and a
/// cleanup pass that drops half of it.
#[test]
#[ignore = "offline performance workload; run in release mode"]
fn xdcc_catalogue_save_and_load_at_capacity() {
    let now = oxchat_core::transcript::now_secs() as u64;
    let mut store = PackStore::default();
    for i in 0..200_000u32 {
        // realistic release names over 40 bots in 8 channels on 4 networks;
        // half last seen a fortnight ago
        let net = i % 4;
        store.observe_at(
            &format!("irc.net{net}.example:6697"),
            &format!("Network {net}"),
            &format!("#packs-{}", i % 8),
            &format!("[XD]-Bot-{:02}", i % 40),
            &format!("#{i} {}x [{}.{}G] Some.Release.Name.S0{}E{:02}.German.DL.1080p.WEB.h264-GRP{i}.mkv", i % 50, i % 9 + 1, i % 10, i % 9, i % 24),
            if i % 2 == 0 { now } else { now - 14 * 86_400 },
        );
    }
    assert_eq!(store.packs.len(), 200_000);

    let start = Instant::now();
    let snapshot = store.snapshot();
    eprintln!("XDCC snapshot copy (UI thread): {:?}", start.elapsed());
    let start = Instant::now();
    snapshot.save().expect("catalogue saved");
    let bytes = std::fs::metadata(PackStore::path()).unwrap().len();
    eprintln!(
        "XDCC save 200,000 (persistence thread): {:?}, {:.1} MB",
        start.elapsed(),
        bytes as f64 / 1e6
    );

    let start = Instant::now();
    let mut loaded = PackStore::load(true, None);
    eprintln!("XDCC load 200,000 (startup): {:?}", start.elapsed());
    assert_eq!(loaded.packs.len(), 200_000);
    assert!(!loaded.is_dirty());

    let start = Instant::now();
    let dropped = loaded.expire_older_than(now - 7 * 86_400);
    eprintln!("XDCC expire 100,000 of 200,000: {:?}", start.elapsed());
    assert_eq!(dropped, 100_000);
    let start = Instant::now();
    assert_eq!(loaded.expire_older_than(now - 7 * 86_400), 0);
    eprintln!("XDCC expiry check, nothing to drop: {:?}", start.elapsed());

    // the store is reloaded as saved, field for field
    let expected: std::collections::HashMap<_, _> = store
        .packs
        .iter()
        .map(|p| {
            (
                (p.server.clone(), p.channel.clone(), p.bot.clone(), p.pack),
                p.clone(),
            )
        })
        .collect();
    let reloaded = PackStore::load(true, None);
    for p in &reloaded.packs {
        let key = (p.server.clone(), p.channel.clone(), p.bot.clone(), p.pack);
        assert_eq!(expected.get(&key), Some(p));
    }
    let _ = std::fs::remove_file(PackStore::path());
    black_box(loaded);
}

/// Each text sort of the XDCC Browser on its own. Kept as the record of
/// why they still sort on cached lowercase keys: comparing in place, as
/// the channel list does, was four times slower for filenames.
#[test]
#[ignore = "offline performance workload; run in release mode"]
fn xdcc_text_sorts() {
    let mut store = PackStore::default();
    for i in 0..200_000u32 {
        // mixed case, and names that share long prefixes, as real
        // catalogues do; 40 bots over 8 channels on 4 networks
        store.observe(
            &format!("srv{}", i % 4),
            &format!("Network{}", i % 4),
            &format!("#Packs{}", i % 8),
            &format!("Bot|{:02}", i % 40),
            &format!(
                "#{i} 1x [1G] Some.Show.S{:02}E{:04}.1080p.WEB.x264-GRP.mkv",
                (i * 7919) % 20,
                (i * 104_729) % 10_000
            ),
        );
    }
    for sort in [
        PackSort::Filename,
        PackSort::Server,
        PackSort::Channel,
        PackSort::Bot,
    ] {
        let mut runs = Vec::new();
        for _ in 0..11 {
            let start = Instant::now();
            black_box(compute_view(&store.packs, "", None, sort, true));
            runs.push(start.elapsed());
        }
        runs.sort();
        eprintln!(
            "XDCC {sort:?} sort, 200,000 packs: median {:?} (min {:?})",
            runs[5], runs[0]
        );
    }
}

#[test]
#[ignore = "offline performance workload; run in release mode"]
fn sustained_transcript_traffic() {
    let mut app = IrcApp::for_test();
    app.ensure_channel("#bench", "tester");
    let start = Instant::now();
    for _ in 0..100_000 {
        app.route_line(":peer!u@h PRIVMSG #bench :hello benchmark");
    }
    assert_eq!(app.sessions[0].channels[0].transcript.len(), 5000);
    eprintln!(
        "Route 100,000 messages with capped transcript: {:?}",
        start.elapsed()
    );
    black_box(app);
}

#[test]
#[ignore = "offline performance workload; run in release mode"]
fn history_snapshot_at_capacity() {
    use oxchat_core::{channel_history::ChannelHistoryStore, transcript::Transcript};
    let mut transcript = Transcript::default();
    for i in 0..1000 {
        transcript.chat(i, "peer", "a representative stored message");
    }
    let mut store = ChannelHistoryStore::default();
    for i in 0..200 {
        store.capture("server", &format!("#channel{i}"), &transcript, 1000);
    }
    let start = Instant::now();
    for _ in 0..1000 {
        black_box(store.clone());
    }
    eprintln!(
        "Snapshot 200 x 1,000 messages, mean of 1,000: {:?}",
        start.elapsed() / 1000
    );
}

#[test]
#[ignore = "offline performance workload; run in release mode"]
fn eight_server_event_burst() {
    use oxchat_core::{
        conn::{Connection, Event, Identity},
        session::ServerSession,
    };
    use std::sync::mpsc::channel;
    let mut app = IrcApp::for_test();
    app.ui.save_channel_history = false;
    for i in 1..8 {
        let id = app.alloc_session_id();
        app.sessions.push(ServerSession::new(
            id,
            format!("server{i}"),
            "local".into(),
            "6667".into(),
            false,
            Identity::default(),
            false,
        ));
    }
    let mut producers = Vec::new();
    for session in &mut app.sessions {
        let (tx, rx) = channel();
        let (cmd_tx, _) = channel();
        session.conn = Some(Connection::from_channels(rx, cmd_tx));
        for _ in 0..4096 {
            tx.send(Event::Line {
                raw: "benchmark event".into(),
                message: None,
            })
            .unwrap();
        }
        producers.push(tx);
    }
    let mut frames = Vec::new();
    for _ in 0..2000 {
        let start = Instant::now();
        let hints = app.tick();
        frames.push(start.elapsed());
        if hints.repaint_after.is_none() {
            break;
        }
    }
    assert!(app.sessions.iter().all(|s| s.log.len() == 4096));
    frames.sort();
    eprintln!(
        "8 x 4,096 events: {} ticks, p95 {:?}, p99 {:?}",
        frames.len(),
        frames[frames.len() * 95 / 100],
        frames[frames.len() * 99 / 100]
    );
    let start = Instant::now();
    for _ in 0..10_000 {
        assert!(app.tick().repaint_after.is_none());
    }
    eprintln!(
        "Idle engine tick, mean of 10,000: {:?}",
        start.elapsed() / 10_000
    );
}

#[test]
#[ignore = "60-second memory soak; run in release mode and sample process RSS"]
fn sustained_memory_soak() {
    use std::time::Duration;
    let mut app = IrcApp::for_test();
    app.ui.save_channel_history = false;
    app.ensure_channel("#bench", "tester");
    let mut store = PackStore::default();
    let start = Instant::now();
    let mut batch = 0u64;
    while start.elapsed() < Duration::from_secs(60) {
        for i in 0..10_000 {
            let sequence = batch * 10_000 + i;
            app.route_line(&format!(":peer!u@h PRIVMSG #bench :message {sequence}"));
            store.observe(
                "srv",
                "Network",
                "#packs",
                "bot",
                &format!("#{sequence} 1x [1G] file{sequence}.bin"),
            );
        }
        assert_eq!(app.sessions[0].channels[0].transcript.len(), 5000);
        assert!(store.packs.len() <= 200_000);
        batch += 1;
        if batch.is_multiple_of(100) {
            eprintln!(
                "soak: {:?}, {} messages/packs, {} retained packs",
                start.elapsed(),
                batch * 10_000,
                store.packs.len()
            );
        }
    }
    eprintln!(
        "soak complete: {} messages and pack announcements",
        batch * 10_000
    );
    black_box((app, store));
}

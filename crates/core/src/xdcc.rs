//! XDCC pack discovery: parsing pack-announce lines from iroffer-style bots
//! and an upsert-based store of every pack seen — powers the XDCC Browser
//! tab. With Settings > Files "Save collected packs between sessions" on
//! (the default) the store is written to `xdcc-packs.json` and restored on
//! the next launch; packs no bot has announced again within the cleanup
//! window ([`PackStore::expire_older_than`]) are dropped, so a pack a bot
//! stopped offering doesn't linger.
//!
//! iroffer-family bots continuously re-announce their catalogue as ordinary
//! `PRIVMSG` lines shaped:
//!
//! ```text
//! #<pack>  <gets>x  [<size>]  <filename>
//! ```
//!
//! e.g. (after [`crate::format::strip_mirc_codes`]):
//!
//! ```text
//! #412 10x [4.2G] Criminal.Minds.S19E03.GERMAN.DL.HDR.2160p.WEB.h265-SAUERKRAUT.mkv
//! #4    0x [131K] Aleksandr.Solzenicyn...tar
//! ```
//!
//! No channel is configured as an XDCC source up front —
//! [`PackStore::observe`] promotes a channel to a source once it has seen
//! [`PROMOTE_THRESHOLD`] matching lines, then upserts every match from then
//! on, live and across restarts.

use crate::format::contains_fold;
use crate::transcript::now_secs;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

/// A channel is promoted to a recognised XDCC source once this many lines
/// have matched [`parse_pack_announce`]. Below threshold, matches are
/// buffered (not lost); a channel that never crosses it never pollutes the
/// store with coincidental matches from ordinary chat.
const PROMOTE_THRESHOLD: usize = 3;

/// Hard cap on stored packs — oldest (`last_seen`) dropped first.
const MAX_PACKS: usize = 200_000;
/// Packs dropped per prune, batched so the sort/index-rebuild cost is paid
/// once per this many inserts rather than every insert.
const PRUNE_BATCH: usize = MAX_PACKS / 10;
/// Bound discovery metadata even if many channels never reach promotion.
const MAX_DISCOVERY_CHANNELS: usize = 4096;
const INTERN_SWEEP_INTERVAL: usize = 4096;

/// A parsed `#<pack> <gets>x [<size>] <filename>` announcement, borrowing
/// from the input line.
#[derive(Debug, Clone, PartialEq)]
pub struct PackAnnounce<'a> {
    pub pack: u32,
    pub gets: u32,
    pub size: &'a str,
    pub filename: &'a str,
}

/// Parse an already [`crate::format::strip_mirc_codes`]-stripped channel
/// line as a pack announcement. `None` unless the *whole* shape matches —
/// `#<digits>`, `<digits>x`, a bracketed size [`parse_size_bytes`] accepts,
/// then a non-empty filename — since that conjunction (not just a leading
/// `#`) is what keeps ordinary chat ("#168 is a great channel") out.
///
/// Real announcements pad fields unpredictably (mIRC bold codes often land
/// mid-token), so every gap is whitespace-tolerant.
pub fn parse_pack_announce(text: &str) -> Option<PackAnnounce<'_>> {
    let rest = text.trim_start().strip_prefix('#')?;
    let pack_end = rest.find(|c: char| !c.is_ascii_digit())?;
    if pack_end == 0 {
        return None;
    }
    let pack: u32 = rest[..pack_end].parse().ok()?;
    let rest = rest[pack_end..].trim_start();

    let gets_end = rest.find(|c: char| !c.is_ascii_digit())?;
    if gets_end == 0 {
        return None;
    }
    let gets: u32 = rest[..gets_end].parse().ok()?;
    let rest = rest[gets_end..].strip_prefix('x')?.trim_start();

    let rest = rest.strip_prefix('[')?;
    let close = rest.find(']')?;
    let size = rest[..close].trim();
    parse_size_bytes(size)?;
    let filename = rest[close + 1..].trim_start();
    if filename.is_empty() {
        return None;
    }
    Some(PackAnnounce {
        pack,
        gets,
        size,
        filename,
    })
}

/// Parse a human pack size (`"4.2G"`, `" 40G"`, `"131K"`, `"986M"`) into
/// bytes. Requires a K/M/G/T(+B) unit — a bare number never matches, which
/// lets [`parse_pack_announce`] use this as a false-positive guard.
pub fn parse_size_bytes(s: &str) -> Option<u64> {
    let s = s.trim();
    let unit_start = s.find(|c: char| !c.is_ascii_digit() && c != '.')?;
    let (num, unit) = s.split_at(unit_start);
    if num.is_empty() {
        return None;
    }
    let value: f64 = num.parse().ok()?;
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    // compared case-insensitively (not uppercased) since this runs on every
    // line that looks like an announce, including ordinary channel traffic
    let unit = unit.trim();
    const K: f64 = 1024.0;
    let mult = if unit.eq_ignore_ascii_case("B") {
        1.0
    } else if unit.eq_ignore_ascii_case("K") || unit.eq_ignore_ascii_case("KB") {
        K
    } else if unit.eq_ignore_ascii_case("M") || unit.eq_ignore_ascii_case("MB") {
        K * K
    } else if unit.eq_ignore_ascii_case("G") || unit.eq_ignore_ascii_case("GB") {
        K * K * K
    } else if unit.eq_ignore_ascii_case("T") || unit.eq_ignore_ascii_case("TB") {
        K * K * K * K
    } else {
        return None;
    };
    Some((value * mult).round() as u64)
}

// kept next to format_eta/format_rate/format_size in dcc::pure (see its own doc)
pub use crate::dcc::pure::humanize_age;

/// Interned text shared by every pack that repeats it.
///
/// A large network's catalogue is hundreds of thousands of packs drawn from
/// a handful of servers, channels, bots and size labels; an owned `String`
/// per pack meant one allocation each, repeated per row, duplicated again in
/// the upsert index's key. An `Arc<str>` shares one allocation across every
/// pack naming the same thing, and derefs to `str` so call sites read
/// unchanged.
pub type Sym = Arc<str>;

/// The pool that makes a [`Sym`] shared rather than merely reference-counted:
/// interning the same text twice hands back the same allocation.
#[derive(Debug, Default)]
struct Interner(HashSet<Sym>);

impl Interner {
    /// The shared [`Sym`] for `s`, allocating only the first time it is seen.
    fn intern(&mut self, s: &str) -> Sym {
        // Arc<str>: Borrow<str> allows lookup by &str without allocating on
        // the (overwhelmingly common) hit path
        if let Some(existing) = self.0.get(s) {
            return existing.clone();
        }
        let sym: Sym = Arc::from(s);
        self.0.insert(sym.clone());
        sym
    }
}

/// One XDCC pack, as last announced.
#[derive(Debug, Clone, PartialEq)]
pub struct Pack {
    /// `server_key(host, port, tls)` — identifies the network.
    pub server: Sym,
    /// Friendly network name (the saved server's name, else its host).
    pub network: Sym,
    pub channel: Sym,
    /// The bot's nick at the time of the most recent announcement.
    pub bot: Sym,
    pub pack: u32,
    pub filename: String,
    /// The size exactly as announced (e.g. `"4.2G"`), for display.
    pub size: Sym,
    /// The same size in bytes, for sorting.
    pub size_bytes: u64,
    pub gets: u32,
    /// Unix seconds this pack was first seen (survives re-announcements).
    pub first_seen: u64,
    /// Unix seconds this pack was last (re-)announced.
    pub last_seen: u64,
}

/// Sort column for the XDCC Browser table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackSort {
    Filename,
    Pack,
    Size,
    Gets,
    Age,
    LastSeen,
    Server,
    Channel,
    Bot,
}

/// The upsert-based store of every XDCC pack seen across joined channels:
/// what `observe` sees this session, on top of the catalogue
/// [`PackStore::load`] restored from the last one.
#[derive(Debug, Default)]
pub struct PackStore {
    pub packs: Vec<Pack>,
    /// `(server, channel, bot, pack)` -> index into `packs`, for O(1)
    /// upserts. Rebuilt from `packs` after prune.
    index: HashMap<(Sym, Sym, Sym, u32), usize>,
    /// Channels promoted past [`PROMOTE_THRESHOLD`] — any further match in
    /// one of these upserts immediately. Restored with the saved catalogue
    /// (every channel it holds packs for had already proved itself).
    pub sources: HashSet<(Sym, Sym)>,
    /// Pending matches for channels not yet promoted, keyed by
    /// `(server, channel)`. Flushed into `packs` the moment the channel is
    /// promoted.
    candidates: HashMap<(Sym, Sym), Vec<Pack>>,
    /// Bumped on every insert/update — lets the UI cache its filtered/
    /// sorted view instead of recomputing it every frame.
    pub revision: u64,
    /// Bumped when a pack is added or evicted, or changes filename or size:
    /// what the command palette lists. Not on a download count or
    /// last-seen refresh, which a busy bot sends for every pack, all the
    /// time.
    pub catalogue_revision: u64,
    /// Bumped when eviction moves packs to new positions in `packs`: an
    /// index into it taken before then may name another pack or none.
    pub eviction_revision: u64,
    order_revision: u64,
    gets_revision: u64,
    seen_revision: u64,
    observations: usize,
    /// The pool behind every [`Sym`] in `packs`, `index` and `sources`.
    syms: Interner,
    /// Distinct network names currently present, maintained incrementally —
    /// the Browser's dropdown reads this directly rather than scanning
    /// `packs` (a clone per pack) every frame it's open.
    networks: BTreeSet<Sym>,
    /// `revision` as of the last snapshot written to disk (or restored from
    /// it): anything newer is unsaved.
    persisted_revision: u64,
}

impl PackStore {
    /// Generation of filtered row order for this sort. Other changing cells
    /// are read directly from packs and don't require rebuilding row indices.
    pub fn view_revision(&self, sort: PackSort) -> u64 {
        self.order_revision.max(match sort {
            PackSort::Gets => self.gets_revision,
            PackSort::LastSeen => self.seen_revision,
            _ => 0,
        })
    }

    /// Handle one already-stripped channel line: parse as a pack
    /// announcement and, if it matches, upsert it — immediately when
    /// `channel` is a recognised XDCC source, otherwise buffered until the
    /// channel proves itself (see [`PROMOTE_THRESHOLD`]).
    pub fn observe(&mut self, server: &str, network: &str, channel: &str, bot: &str, text: &str) {
        self.observe_at(server, network, channel, bot, text, now_secs() as u64);
    }

    /// Explicit wall-clock input keeps catalogue refresh tests deterministic.
    pub fn observe_at(
        &mut self,
        server: &str,
        network: &str,
        channel: &str,
        bot: &str,
        text: &str,
        now: u64,
    ) {
        let Some(ann) = parse_pack_announce(text) else {
            return;
        };
        self.observations = self.observations.wrapping_add(1);
        if self.observations.is_multiple_of(INTERN_SWEEP_INTERVAL) {
            self.syms.0.retain(|symbol| Arc::strong_count(symbol) > 1);
        }
        // intern first: after a channel's first announcement these are all
        // hits (hash + refcount bump, no allocation) — matters since a busy
        // XDCC channel re-announces its whole catalogue continuously
        let server = self.syms.intern(server);
        let network = self.syms.intern(network);
        let channel = self.syms.intern(channel);
        let bot = self.syms.intern(bot);

        let src_key = (server.clone(), channel.clone());
        if self.sources.contains(&src_key) {
            self.upsert_announce(&server, &network, &channel, &bot, &ann, now);
            return;
        }
        if !self.candidates.contains_key(&src_key)
            && self.sources.len() + self.candidates.len() >= MAX_DISCOVERY_CHANNELS
        {
            return;
        }
        let pack = self.make_pack(&server, &network, &channel, &bot, &ann, now);
        let buf = self.candidates.entry(src_key.clone()).or_default();
        buf.push(pack);
        if buf.len() >= PROMOTE_THRESHOLD {
            let buffered = self.candidates.remove(&src_key).unwrap_or_default();
            self.sources.insert(src_key);
            for p in buffered {
                self.upsert(p);
            }
        }
    }

    /// Build a fresh [`Pack`] from an announcement. Only the filename is
    /// genuinely per-pack; everything else is interned.
    fn make_pack(
        &mut self,
        server: &Sym,
        network: &Sym,
        channel: &Sym,
        bot: &Sym,
        ann: &PackAnnounce,
        now: u64,
    ) -> Pack {
        Pack {
            server: server.clone(),
            network: network.clone(),
            channel: channel.clone(),
            bot: bot.clone(),
            pack: ann.pack,
            filename: ann.filename.to_string(),
            size: self.syms.intern(ann.size),
            size_bytes: parse_size_bytes(ann.size).unwrap_or(0),
            gets: ann.gets,
            first_seen: now,
            last_seen: now,
        }
    }

    /// Insert or refresh the pack an announcement describes.
    ///
    /// The common case on a live channel is a bot re-announcing a pack
    /// that's already stored and unchanged apart from its download count;
    /// handled in place here, touching the heap only when the filename or
    /// size actually changed, rather than allocating a whole replacement
    /// `Pack` per line of a continuous catalogue dump.
    fn upsert_announce(
        &mut self,
        server: &Sym,
        network: &Sym,
        channel: &Sym,
        bot: &Sym,
        ann: &PackAnnounce,
        now: u64,
    ) {
        let key = (server.clone(), channel.clone(), bot.clone(), ann.pack);
        let Some(&i) = self.index.get(&key) else {
            let pack = self.make_pack(server, network, channel, bot, ann, now);
            self.insert_new(key, pack);
            return;
        };
        // interned before taking the &mut borrow of `packs` below
        let size = if &*self.packs[i].size == ann.size {
            None
        } else {
            Some((
                self.syms.intern(ann.size),
                parse_size_bytes(ann.size).unwrap_or(0),
            ))
        };
        let network = if self.packs[i].network == *network {
            None
        } else {
            Some(network.clone())
        };
        // `revision` gates the Browser's view cache, so it must move only
        // when something the view can show has changed — a bot dumping its
        // catalogue re-announces constantly, and last_seen has 1s
        // resolution, so a same-second burst changes nothing and costs
        // nothing
        let p = &mut self.packs[i];
        let gets_changed = p.gets != ann.gets;
        let seen_changed = p.last_seen != now;
        let catalogue_changed = p.filename != ann.filename || size.is_some();
        let order_changed = catalogue_changed || network.is_some();
        let mut changed = false;
        if p.gets != ann.gets {
            p.gets = ann.gets;
            changed = true;
        }
        if p.last_seen != now {
            p.last_seen = now;
            changed = true;
        }
        if p.filename != ann.filename {
            p.filename.clear();
            p.filename.push_str(ann.filename);
            changed = true;
        }
        if let Some((sym, bytes)) = size {
            p.size = sym;
            p.size_bytes = bytes;
            changed = true;
        }
        // friendly network name follows the saved server; keep packs in step
        let old_network = network.as_ref().map(|_| p.network.clone());
        if let Some(n) = network {
            p.network = n.clone();
            self.networks.insert(n);
            changed = true;
        }
        if let Some(old) = old_network {
            if !self.packs.iter().any(|p| p.network == old) {
                self.networks.remove(&old);
            }
        }
        if changed {
            self.revision += 1;
            if order_changed {
                self.order_revision = self.revision;
            }
            if catalogue_changed {
                self.catalogue_revision = self.revision;
            }
            if gets_changed {
                self.gets_revision = self.revision;
            }
            if seen_changed {
                self.seen_revision = self.revision;
            }
        }
    }

    /// Insert a new pack or refresh an existing one (same server/channel/
    /// bot/pack#): `filename`/`size`/`gets`/`last_seen` are replaced,
    /// `first_seen` is kept from the original insert.
    fn upsert(&mut self, mut pack: Pack) {
        let key = (
            pack.server.clone(),
            pack.channel.clone(),
            pack.bot.clone(),
            pack.pack,
        );
        match self.index.get(&key) {
            Some(&i) => {
                pack.first_seen = self.packs[i].first_seen;
                self.networks.insert(pack.network.clone());
                self.packs[i] = pack;
                self.revision += 1;
                self.order_revision = self.revision;
                self.catalogue_revision = self.revision;
                self.prune();
            }
            None => self.insert_new(key, pack),
        }
    }

    fn insert_new(&mut self, key: (Sym, Sym, Sym, u32), pack: Pack) {
        self.index.insert(key, self.packs.len());
        self.networks.insert(pack.network.clone());
        self.packs.push(pack);
        self.revision += 1;
        self.order_revision = self.revision;
        self.catalogue_revision = self.revision;
        self.prune();
    }

    /// Distinct network names currently present, sorted; maintained
    /// incrementally so the Browser's dropdown costs nothing per frame.
    pub fn networks(&self) -> &BTreeSet<Sym> {
        &self.networks
    }

    /// Keep `packs` under [`MAX_PACKS`] by dropping the oldest (`last_seen`)
    /// entries. No-op below the cap.
    fn prune(&mut self) {
        self.prune_to(MAX_PACKS, PRUNE_BATCH);
    }

    fn prune_to(&mut self, limit: usize, batch: usize) {
        if self.packs.len() <= limit {
            return;
        }
        let excess = (self.packs.len() - limit).max(batch).min(self.packs.len());
        self.revision += 1;
        self.order_revision = self.revision;
        self.catalogue_revision = self.revision;
        self.eviction_revision = self.revision;
        // select lightweight indices rather than moving every Pack, then
        // repair only the index entries eviction disturbs. Descending
        // positions stay valid because swap_remove fills each hole from the
        // tail, and any tail entry at a higher position is already evicted
        // by the time we reach a lower one
        let mut oldest: Vec<usize> = (0..self.packs.len()).collect();
        oldest.select_nth_unstable_by_key(excess - 1, |&i| self.packs[i].last_seen);
        oldest.truncate(excess);
        oldest.sort_unstable_by(|a, b| b.cmp(a));
        for i in oldest {
            let removed = self.packs.swap_remove(i);
            self.index
                .remove(&(removed.server, removed.channel, removed.bot, removed.pack));
            if let Some(moved) = self.packs.get(i) {
                self.index.insert(
                    (
                        moved.server.clone(),
                        moved.channel.clone(),
                        moved.bot.clone(),
                        moved.pack,
                    ),
                    i,
                );
            }
        }
        // `networks` still recomputed in full: knowing whether an evicted
        // pack was the last of its network needs a per-network count this
        // store doesn't keep, and batching already amortises the pass
        self.networks = self.packs.iter().map(|p| p.network.clone()).collect();
        self.syms.0.retain(|symbol| Arc::strong_count(symbol) > 1);
    }

    /// Rebuild `index` and `networks` from `packs` unconditionally: after
    /// [`Self::expire_older_than`] removed packs from anywhere in the list,
    /// and the reference the eviction tests check incremental repair
    /// against.
    fn rebuild_index(&mut self) {
        self.index.clear();
        self.networks.clear();
        for (i, p) in self.packs.iter().enumerate() {
            self.index.insert(
                (p.server.clone(), p.channel.clone(), p.bot.clone(), p.pack),
                i,
            );
            self.networks.insert(p.network.clone());
        }
    }
}

/// Version of the saved catalogue's format.
const FORMAT_VERSION: u8 = 1;

/// One pack as saved: `(pack, gets, size, filename, first_seen, last_seen)`.
/// A tuple serializes as a JSON array, not an object repeating six key
/// names per pack — at 200,000 packs that's most of the file.
type SavedPack = (u32, u32, String, String, u64, u64);
type SavedPackRef<'a> = (u32, u32, &'a str, &'a str, u64, u64);

/// The saved catalogue: packs grouped by the bot (on its server and
/// channel) announcing them, so the strings every one of a bot's packs
/// shares are written once rather than per pack.
#[derive(Default, Deserialize)]
struct SavedCatalogue {
    #[serde(default)]
    version: u8,
    #[serde(default)]
    bots: Vec<SavedBot>,
}

#[derive(Deserialize)]
struct SavedBot {
    server: String,
    network: String,
    channel: String,
    bot: String,
    #[serde(default)]
    packs: Vec<SavedPack>,
}

/// The write-only form borrows the snapshot rather than copying it again.
#[derive(Serialize)]
struct SavedCatalogueRef<'a> {
    version: u8,
    bots: Vec<SavedBotRef<'a>>,
}

#[derive(Serialize)]
struct SavedBotRef<'a> {
    server: &'a str,
    network: &'a str,
    channel: &'a str,
    bot: &'a str,
    packs: Vec<SavedPackRef<'a>>,
}

/// How long a pack may go unannounced before the cleanup drops it, in
/// seconds; `None` when the cleanup is off. A zero amount means off too,
/// rather than "drop everything".
pub fn retention_secs(
    enabled: bool,
    amount: u32,
    unit: crate::config::RetentionUnit,
) -> Option<u64> {
    (enabled && amount > 0).then(|| u64::from(amount) * unit.secs())
}

/// A copy of the catalogue taken for the persistence thread, which groups
/// and serializes it there rather than on the caller.
pub struct PackSnapshot {
    packs: Vec<Pack>,
}

impl PackSnapshot {
    /// Write the snapshot to [`PackStore::path`] atomically. Compact, not
    /// pretty-printed: nobody reads this file by hand, and indentation
    /// would roughly double a file that can run to tens of megabytes.
    pub fn save(self) -> std::io::Result<()> {
        crate::persistence::jsonfile::write_atomically(&PackStore::path(), &self.to_json()?)
    }

    fn to_json(&self) -> std::io::Result<Vec<u8>> {
        let mut groups: BTreeMap<(&str, &str, &str, &str), Vec<SavedPackRef>> = BTreeMap::new();
        for p in &self.packs {
            groups
                .entry((&p.server, &p.network, &p.channel, &p.bot))
                .or_default()
                .push((
                    p.pack,
                    p.gets,
                    &p.size,
                    &p.filename,
                    p.first_seen,
                    p.last_seen,
                ));
        }
        let bots = groups
            .into_iter()
            .map(|((server, network, channel, bot), packs)| SavedBotRef {
                server,
                network,
                channel,
                bot,
                packs,
            })
            .collect();
        serde_json::to_vec(&SavedCatalogueRef {
            version: FORMAT_VERSION,
            bots,
        })
        .map_err(std::io::Error::other)
    }
}

impl PackStore {
    /// Restore the saved catalogue, or start empty when saving is off. Not
    /// reading the file at all when disabled means turning the setting on
    /// later in the same run starts from this session's packs, like a fresh
    /// install. Packs already past `max_age` (seconds since last seen) are
    /// dropped on the way in, and that leaves the store unsaved so the file
    /// shrinks to match.
    pub fn load(enabled: bool, max_age: Option<u64>) -> Self {
        let mut store = Self::default();
        if !enabled {
            return store;
        }
        let path = Self::path();
        let Some(text) = crate::persistence::jsonfile::read_for_load(&path) else {
            return store;
        };
        match serde_json::from_str::<SavedCatalogue>(&text) {
            Ok(saved) if saved.version == FORMAT_VERSION => store.restore(saved),
            // e.g. written by a newer version: keep it for that version
            Ok(saved) => {
                let why = format!("unsupported format version {}", saved.version);
                crate::persistence::jsonfile::quarantine_corrupt(&path, &why);
            }
            Err(error) => {
                crate::persistence::jsonfile::quarantine_corrupt(&path, &error.to_string());
            }
        }
        store.persisted_revision = store.revision;
        if let Some(age) = max_age {
            store.expire_older_than((now_secs() as u64).saturating_sub(age));
        }
        store
    }

    pub fn path() -> PathBuf {
        crate::paths::in_data_dir("xdcc-packs.json")
    }

    fn restore(&mut self, saved: SavedCatalogue) {
        for group in saved.bots {
            if group.packs.is_empty() {
                continue;
            }
            let server = self.syms.intern(&group.server);
            let network = self.syms.intern(&group.network);
            let channel = self.syms.intern(&group.channel);
            let bot = self.syms.intern(&group.bot);
            for (pack, gets, size, filename, first_seen, last_seen) in group.packs {
                let key = (server.clone(), channel.clone(), bot.clone(), pack);
                // a hand-edited or merged file can repeat a pack: the first wins
                if self.index.contains_key(&key) {
                    continue;
                }
                self.index.insert(key, self.packs.len());
                self.packs.push(Pack {
                    server: server.clone(),
                    network: network.clone(),
                    channel: channel.clone(),
                    bot: bot.clone(),
                    pack,
                    size_bytes: parse_size_bytes(&size).unwrap_or(0),
                    size: self.syms.intern(&size),
                    filename,
                    gets,
                    first_seen,
                    last_seen,
                });
            }
            self.networks.insert(network);
            self.sources.insert((server, channel));
        }
        if !self.packs.is_empty() {
            self.revision += 1;
            self.order_revision = self.revision;
            self.catalogue_revision = self.revision;
        }
        self.prune();
    }

    /// Whether something changed since the last snapshot reached disk.
    pub fn is_dirty(&self) -> bool {
        self.revision != self.persisted_revision
    }

    /// A snapshot taken at `revision` was written. A newer change made
    /// meanwhile keeps the store dirty.
    pub(crate) fn acknowledge(&mut self, revision: u64) {
        self.persisted_revision = self.persisted_revision.max(revision);
    }

    pub fn snapshot(&self) -> PackSnapshot {
        PackSnapshot {
            packs: self.packs.clone(),
        }
    }

    /// Drop every pack last announced before `cutoff` (Unix seconds), and
    /// forget a source channel once none of its packs remain — it proves
    /// itself again if its bot comes back. Returns how many were dropped.
    pub fn expire_older_than(&mut self, cutoff: u64) -> usize {
        let before = self.packs.len();
        self.packs.retain(|p| p.last_seen >= cutoff);
        let dropped = before - self.packs.len();
        if dropped == 0 {
            return 0;
        }
        self.revision += 1;
        self.order_revision = self.revision;
        self.catalogue_revision = self.revision;
        self.eviction_revision = self.revision;
        self.rebuild_index();
        let live: HashSet<(&Sym, &Sym)> =
            self.packs.iter().map(|p| (&p.server, &p.channel)).collect();
        self.sources.retain(|(s, c)| live.contains(&(s, c)));
        self.syms.0.retain(|symbol| Arc::strong_count(symbol) > 1);
        dropped
    }
}

/// Compute the filtered + sorted view over `packs` for the XDCC Browser
/// table: indices into `packs`, in display order. A free function so it's
/// covered by plain unit tests without a live store, and cacheable by the
/// UI keyed on `(revision, filter, network, sort, asc)`.
pub fn compute_view(
    packs: &[Pack],
    filter: &str,
    network: Option<&str>,
    sort: PackSort,
    asc: bool,
) -> Vec<usize> {
    let filter = filter.trim().to_lowercase();
    let mut view: Vec<usize> = packs
        .iter()
        .enumerate()
        .filter(|(_, p)| {
            let net_ok = match network {
                Some(n) => &*p.network == n,
                None => true,
            };
            net_ok
                && (filter.is_empty()
                    || contains_fold(&p.filename, &filter)
                    || contains_fold(&p.bot, &filter)
                    || contains_fold(&p.channel, &filter)
                    || contains_fold(&p.network, &filter))
        })
        .map(|(i, _)| i)
        .collect();
    // text sorts use sort_by_cached_key: lowercase each row once, not both
    // sides of every comparison
    match sort {
        PackSort::Filename => view.sort_by_cached_key(|&i| packs[i].filename.to_lowercase()),
        PackSort::Pack => view.sort_by_key(|&i| packs[i].pack),
        PackSort::Size => view.sort_by_key(|&i| packs[i].size_bytes),
        PackSort::Gets => view.sort_by_key(|&i| packs[i].gets),
        PackSort::Age => view.sort_by_key(|&i| packs[i].first_seen),
        PackSort::LastSeen => view.sort_by_key(|&i| packs[i].last_seen),
        PackSort::Server => view.sort_by_cached_key(|&i| packs[i].network.to_lowercase()),
        PackSort::Channel => view.sort_by_cached_key(|&i| packs[i].channel.to_lowercase()),
        PackSort::Bot => view.sort_by_cached_key(|&i| packs[i].bot.to_lowercase()),
    }
    if !asc {
        view.reverse();
    }
    view
}

/// Distinct network names present in `packs`, sorted. Prefer
/// [`PackStore::networks`] (maintained incrementally); this free function
/// is for computing the set with no store behind it (tests only).
#[cfg(test)]
pub fn networks_in(packs: &[Pack]) -> BTreeSet<Sym> {
    packs.iter().map(|p| p.network.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    // captured live from irc.abjects.net, irc.scenep2p.net, eu.terrachat.cl
    // after strip_mirc_codes

    #[test]
    fn parses_abjects_beast_line() {
        let ann = parse_pack_announce(
            "#412 10x [4.2G] Criminal.Minds.S19E03.GERMAN.DL.HDR.2160p.WEB.h265-SAUERKRAUT.mkv",
        )
        .unwrap();
        assert_eq!(ann.pack, 412);
        assert_eq!(ann.gets, 10);
        assert_eq!(ann.size, "4.2G");
        assert_eq!(
            ann.filename,
            "Criminal.Minds.S19E03.GERMAN.DL.HDR.2160p.WEB.h265-SAUERKRAUT.mkv"
        );
    }

    #[test]
    fn parses_moviegods_line() {
        let ann = parse_pack_announce(
            "#2102   3x [6.3G] Humans.S01.German.AC3.DL.1080p.BluRay.x265-FuN.tar",
        )
        .unwrap();
        assert_eq!(ann.pack, 2102);
        assert_eq!(ann.gets, 3);
        assert_eq!(ann.size, "6.3G");
    }

    #[test]
    fn parses_padded_size_bracket() {
        let ann = parse_pack_announce(
            "#194 14x [ 40G] Cars.2006.German.DTSD.DL.2160p.UHD.BluRay.HDR.HEVC.Remux-NIMA4K.mkv",
        )
        .unwrap();
        assert_eq!(ann.size, "40G");
        assert_eq!(ann.gets, 14);
    }

    #[test]
    fn parses_inner_space_pack_token() {
        // bold-close code lands after a space in raw "#414 \x02": once
        // stripped, two spaces precede the gets count
        let ann = parse_pack_announce(
            "#414  10x [986M] The.Accountant.2.2025.German.BDRip.x264-DETAiLS.tar",
        )
        .unwrap();
        assert_eq!(ann.pack, 414);
        assert_eq!(ann.gets, 10);
        assert_eq!(ann.size, "986M");
    }

    #[test]
    fn parses_0day_mp3s_line_with_leftover_color_wrap() {
        let ann =
            parse_pack_announce("#546  0x [78M] [Rock]_Saint_Pe-Fixed_Focus-2017-404.tar").unwrap();
        assert_eq!(ann.pack, 546);
        assert_eq!(ann.gets, 0);
        assert_eq!(ann.size, "78M");
        assert_eq!(ann.filename, "[Rock]_Saint_Pe-Fixed_Focus-2017-404.tar");
    }

    #[test]
    fn parses_terrachat_date_prefixed_filename() {
        let ann =
            parse_pack_announce("#51 1x [538M] 2025-04-01 20:32 Book.Pack-Mixed-2025-051.tar")
                .unwrap();
        assert_eq!(ann.pack, 51);
        assert_eq!(
            ann.filename,
            "2025-04-01 20:32 Book.Pack-Mixed-2025-051.tar"
        );
    }

    #[test]
    fn parses_epub_bot_narrow_pack_and_tiny_size() {
        let ann = parse_pack_announce(
            "#4    0x [131K] Aleksandr.Solzenicyn.L.Arresto.Vivere.E.Morire.Ai.Tempi.Dei.Gulag-(epub)-DECiPHER.tar",
        )
        .unwrap();
        assert_eq!(ann.pack, 4);
        assert_eq!(ann.size, "131K");
    }

    #[test]
    fn rejects_plain_chat() {
        assert!(parse_pack_announce("hey how's it going").is_none());
        assert!(parse_pack_announce("#linux is a good channel").is_none());
        assert!(parse_pack_announce("3x [stuff] here").is_none());
        assert!(parse_pack_announce("").is_none());
    }

    #[test]
    fn rejects_missing_unit_size() {
        assert!(parse_pack_announce("#12 3x [12345] file.tar").is_none());
    }

    #[test]
    fn rejects_empty_filename() {
        assert!(parse_pack_announce("#12 3x [1.0G]").is_none());
        assert!(parse_pack_announce("#12 3x [1.0G] ").is_none());
    }

    #[test]
    fn parse_size_bytes_across_units() {
        assert_eq!(parse_size_bytes("131K"), Some(131 * 1024));
        assert_eq!(
            parse_size_bytes("986M"),
            Some((986.0 * 1024.0 * 1024.0) as u64)
        );
        assert_eq!(parse_size_bytes(" 40G"), Some(40 * 1024 * 1024 * 1024));
        let expected_4_2g: f64 = 4.2 * 1024.0 * 1024.0 * 1024.0;
        assert_eq!(parse_size_bytes("4.2G"), Some(expected_4_2g.round() as u64));
        assert_eq!(parse_size_bytes("1T"), Some(1024u64 * 1024 * 1024 * 1024));
        assert!(parse_size_bytes("banana").is_none());
        assert!(parse_size_bytes("123").is_none());
        assert!(parse_size_bytes("").is_none());
    }

    #[test]
    fn size_bytes_orders_correctly_across_units() {
        // naive string sort: "40G" < "986M" < "4.2G"; real magnitude: 986M < 4.2G < 40G
        let m = parse_size_bytes("986M").unwrap();
        let g4 = parse_size_bytes("4.2G").unwrap();
        let g40 = parse_size_bytes(" 40G").unwrap();
        assert!(m < g4);
        assert!(g4 < g40);
    }

    fn line(pack: u32, gets: u32, size: &str, filename: &str) -> String {
        format!("#{pack} {gets}x [{size}] {filename}")
    }

    #[test]
    fn upsert_dedupes_and_refreshes() {
        let mut store = PackStore::default();
        store.sources.insert(("srv".into(), "#chan".into()));
        store.observe("srv", "Net", "#chan", "bot", &line(1, 5, "1.0G", "a.mkv"));
        assert_eq!(store.packs.len(), 1);
        let first_seen = store.packs[0].first_seen;

        store.observe("srv", "Net", "#chan", "bot", &line(1, 6, "1.0G", "a.mkv"));
        assert_eq!(store.packs.len(), 1);
        assert_eq!(store.packs[0].gets, 6);
        assert_eq!(store.packs[0].first_seen, first_seen);
        assert_eq!(store.revision, 2);
    }

    #[test]
    fn repeated_fields_share_one_allocation_across_packs() {
        let mut store = PackStore::default();
        store.sources.insert(("srv".into(), "#chan".into()));
        for i in 1..50u32 {
            store.observe("srv", "Net", "#chan", "bot", &line(i, 0, "1.0G", "f.mkv"));
        }
        assert_eq!(store.packs.len(), 49);
        let first = &store.packs[0];
        for p in &store.packs[1..] {
            assert!(Arc::ptr_eq(&first.server, &p.server), "server not shared");
            assert!(
                Arc::ptr_eq(&first.network, &p.network),
                "network not shared"
            );
            assert!(
                Arc::ptr_eq(&first.channel, &p.channel),
                "channel not shared"
            );
            assert!(Arc::ptr_eq(&first.bot, &p.bot), "bot not shared");
            assert!(Arc::ptr_eq(&first.size, &p.size), "size not shared");
        }
    }

    #[test]
    fn the_index_shares_the_packs_own_symbols() {
        let mut store = PackStore::default();
        store.sources.insert(("srv".into(), "#chan".into()));
        store.observe("srv", "Net", "#chan", "bot", &line(1, 0, "1.0G", "a.mkv"));
        let p = &store.packs[0];
        let (k, _) = store.index.iter().next().expect("one indexed pack");
        assert!(Arc::ptr_eq(&k.0, &p.server));
        assert!(Arc::ptr_eq(&k.1, &p.channel));
        assert!(Arc::ptr_eq(&k.2, &p.bot));
    }

    #[test]
    fn re_announcing_an_unchanged_pack_reuses_the_stored_filename() {
        let mut store = PackStore::default();
        store.sources.insert(("srv".into(), "#chan".into()));
        store.observe("srv", "Net", "#chan", "bot", &line(7, 1, "1.0G", "a.mkv"));
        let before = store.packs[0].filename.as_ptr();
        let first_seen = store.packs[0].first_seen;

        store.observe("srv", "Net", "#chan", "bot", &line(7, 9, "1.0G", "a.mkv"));
        assert_eq!(store.packs.len(), 1, "still one row");
        assert_eq!(store.packs[0].gets, 9, "download count refreshed");
        assert_eq!(store.packs[0].first_seen, first_seen, "first_seen survives");
        assert_eq!(
            store.packs[0].filename.as_ptr(),
            before,
            "unchanged filename was reallocated"
        );
    }

    #[test]
    fn a_renamed_file_or_size_is_still_picked_up() {
        let mut store = PackStore::default();
        store.sources.insert(("srv".into(), "#chan".into()));
        store.observe("srv", "Net", "#chan", "bot", &line(7, 0, "1.0G", "old.mkv"));
        store.observe("srv", "Net", "#chan", "bot", &line(7, 0, "2.5G", "new.mkv"));
        assert_eq!(store.packs.len(), 1);
        assert_eq!(store.packs[0].filename, "new.mkv");
        assert_eq!(&*store.packs[0].size, "2.5G");
        assert_eq!(store.packs[0].size_bytes, parse_size_bytes("2.5G").unwrap());
    }

    #[test]
    fn networks_is_maintained_as_packs_arrive() {
        let mut store = PackStore::default();
        store.sources.insert(("s1".into(), "#a".into()));
        store.sources.insert(("s2".into(), "#b".into()));
        assert!(store.networks().is_empty());

        store.observe("s1", "Alpha", "#a", "bot", &line(1, 0, "1.0G", "x.mkv"));
        store.observe("s2", "Beta", "#b", "bot", &line(1, 0, "1.0G", "y.mkv"));
        store.observe("s1", "Alpha", "#a", "bot", &line(2, 0, "1.0G", "z.mkv"));

        let names: Vec<&str> = store.networks().iter().map(|n| &**n).collect();
        assert_eq!(names, vec!["Alpha", "Beta"]);
        assert_eq!(*store.networks(), networks_in(&store.packs));
    }

    #[test]
    fn renaming_a_network_replaces_it_in_the_set() {
        let mut store = PackStore::default();
        store.sources.insert(("s1".into(), "#a".into()));
        store.observe("s1", "Old Name", "#a", "bot", &line(1, 0, "1.0G", "x.mkv"));
        store.observe("s1", "New Name", "#a", "bot", &line(1, 0, "1.0G", "x.mkv"));

        let names: Vec<&str> = store.networks().iter().map(|n| &**n).collect();
        assert_eq!(names, vec!["New Name"]);
        assert_eq!(*store.networks(), networks_in(&store.packs));
    }

    #[test]
    fn eviction_repairs_swapped_indices_and_removes_oldest_packs() {
        let mut store = PackStore::default();
        store.sources.insert(("srv".into(), "#chan".into()));
        for i in 0..10 {
            store.observe_at(
                "srv",
                "Net",
                "#chan",
                "bot",
                &line(i, 0, "1G", "file"),
                i as u64,
            );
        }
        store.prune_to(8, 4);
        assert_eq!(store.packs.len(), 6);
        assert!(store.packs.iter().all(|p| p.pack >= 4));
        for i in 4..10 {
            store.observe_at(
                "srv",
                "Net",
                "#chan",
                "bot",
                &line(i, 5, "1G", "updated"),
                100,
            );
        }
        assert_eq!(store.packs.len(), 6);
        assert!(store
            .packs
            .iter()
            .all(|p| p.gets == 5 && p.filename == "updated"));
        assert_eq!(store.index.len(), store.packs.len());
    }

    #[test]
    fn refresh_invalidates_only_sorts_whose_keys_changed() {
        let mut store = PackStore::default();
        store.sources.insert(("srv".into(), "#chan".into()));
        let announcement = line(1, 1, "1G", "file.bin");
        store.observe_at("srv", "Net", "#chan", "bot", &announcement, 10);
        let filename = store.view_revision(PackSort::Filename);
        let gets = store.view_revision(PackSort::Gets);
        let seen = store.view_revision(PackSort::LastSeen);
        store.observe_at("srv", "Net", "#chan", "bot", &announcement, 11);
        assert_eq!(store.view_revision(PackSort::Filename), filename);
        assert_eq!(store.view_revision(PackSort::Gets), gets);
        assert!(store.view_revision(PackSort::LastSeen) > seen);
        let seen = store.view_revision(PackSort::LastSeen);
        store.observe_at(
            "srv",
            "Net",
            "#chan",
            "bot",
            &line(1, 2, "1G", "file.bin"),
            11,
        );
        assert_eq!(store.view_revision(PackSort::Filename), filename);
        assert_eq!(store.view_revision(PackSort::LastSeen), seen);
        assert!(store.view_revision(PackSort::Gets) > gets);
        store.observe_at(
            "srv",
            "Net",
            "#chan",
            "bot",
            &line(1, 2, "1G", "renamed.bin"),
            11,
        );
        assert!(store.view_revision(PackSort::Filename) > filename);
    }

    #[test]
    fn the_catalogue_revision_moves_only_when_the_listed_catalogue_changes() {
        let mut store = PackStore::default();
        store.sources.insert(("srv".into(), "#chan".into()));
        store.observe_at("srv", "Net", "#chan", "bot", &line(1, 1, "1G", "a.bin"), 10);
        let inserted = store.catalogue_revision;
        assert!(inserted > 0, "an insert bumps it");

        // a later last-seen, then more gets: the Browser cares, the palette doesn't
        store.observe_at("srv", "Net", "#chan", "bot", &line(1, 1, "1G", "a.bin"), 11);
        store.observe_at("srv", "Net", "#chan", "bot", &line(1, 7, "1G", "a.bin"), 12);
        assert!(store.revision > inserted);
        assert_eq!(store.catalogue_revision, inserted);
        // a network rename reorders the Browser but isn't listed either
        store.observe_at(
            "srv",
            "Renamed",
            "#chan",
            "bot",
            &line(1, 7, "1G", "a.bin"),
            12,
        );
        assert_eq!(store.catalogue_revision, inserted);

        store.observe_at("srv", "Net", "#chan", "bot", &line(1, 7, "1G", "b.bin"), 12);
        let renamed = store.catalogue_revision;
        assert!(renamed > inserted, "a new filename bumps it");
        store.observe_at("srv", "Net", "#chan", "bot", &line(1, 7, "2G", "b.bin"), 12);
        let resized = store.catalogue_revision;
        assert!(resized > renamed, "a new size bumps it");
        store.observe_at("srv", "Net", "#chan", "bot", &line(2, 0, "1G", "c.bin"), 13);
        assert!(store.catalogue_revision > resized, "another pack bumps it");
    }

    #[test]
    fn eviction_bumps_the_revisions_that_guard_pack_indices() {
        let mut store = PackStore::default();
        store.sources.insert(("srv".into(), "#chan".into()));
        for i in 0..10 {
            store.observe_at(
                "srv",
                "Net",
                "#chan",
                "bot",
                &line(i, 0, "1G", "file"),
                i as u64,
            );
        }
        let (catalogue, evicted) = (store.catalogue_revision, store.eviction_revision);
        assert_eq!(evicted, 0, "nothing evicted yet");
        store.prune_to(8, 4);
        assert!(store.catalogue_revision > catalogue);
        assert!(store.eviction_revision > evicted);
        assert!(store.view_revision(PackSort::Filename) >= store.eviction_revision);
    }

    #[test]
    fn network_dropdown_keeps_names_still_used_by_other_packs() {
        let mut store = PackStore::default();
        store.sources.insert(("srv".into(), "#chan".into()));
        for i in 0..2 {
            store.observe("srv", "Old", "#chan", "bot", &line(i, 0, "1G", "file"));
        }
        store.observe("srv", "New", "#chan", "bot", &line(0, 0, "1G", "file"));
        assert_eq!(*store.networks(), networks_in(&store.packs));
        assert_eq!(store.networks().len(), 2);
    }

    #[test]
    fn discovery_and_interning_stay_bounded_under_channel_churn() {
        let mut store = PackStore::default();
        for i in 0..MAX_DISCOVERY_CHANNELS * 4 {
            store.observe(
                "srv",
                "Net",
                &format!("#channel{i}"),
                "bot",
                &line(1, 0, "1G", "file"),
            );
        }
        assert_eq!(store.candidates.len(), MAX_DISCOVERY_CHANNELS);
        assert!(store.syms.0.len() < MAX_DISCOVERY_CHANNELS + INTERN_SWEEP_INTERVAL + 10);
    }

    /// The Browser's view cache keys on `revision`, so a re-announcement
    /// that changes nothing must not move it.
    #[test]
    fn an_unchanged_reannouncement_does_not_bump_the_revision() {
        let mut store = PackStore::default();
        store.sources.insert(("srv".into(), "#chan".into()));
        let l = line(1, 5, "1.0G", "a.mkv");
        store.observe_at("srv", "Net", "#chan", "bot", &l, 100);
        let after_insert = store.revision;

        for _ in 0..50 {
            store.observe_at("srv", "Net", "#chan", "bot", &l, 100);
        }
        assert_eq!(
            store.revision, after_insert,
            "identical re-announcements must not invalidate the view"
        );
        assert_eq!(store.packs.len(), 1);
    }

    #[test]
    fn a_changed_reannouncement_bumps_the_revision() {
        let mut store = PackStore::default();
        store.sources.insert(("srv".into(), "#chan".into()));
        store.observe("srv", "Net", "#chan", "bot", &line(1, 5, "1.0G", "a.mkv"));

        let before = store.revision;
        store.observe(
            "srv",
            "Net",
            "#chan",
            "bot",
            &line(1, 5, "1.0G", "renamed.mkv"),
        );
        assert!(
            store.revision > before,
            "a changed filename must invalidate"
        );

        let before = store.revision;
        store.observe(
            "srv",
            "Net",
            "#chan",
            "bot",
            &line(1, 9, "1.0G", "renamed.mkv"),
        );
        assert!(store.revision > before, "changed gets must invalidate");

        let before = store.revision;
        store.observe(
            "srv",
            "Net",
            "#chan",
            "bot",
            &line(1, 9, "2.0G", "renamed.mkv"),
        );
        assert!(store.revision > before, "a changed size must invalidate");
    }

    #[test]
    fn contains_fold_matches_case_insensitively() {
        assert!(contains_fold("Criminal.Minds.MKV", "minds"));
        assert!(contains_fold("BEAST-X-GSTAR", "gstar"));
        assert!(!contains_fold("Criminal.Minds.mkv", "humans"));
        assert!(contains_fold("anything", ""));
        assert!(!contains_fold("ab", "abc"));
    }

    #[test]
    fn contains_fold_falls_back_for_non_ascii() {
        assert!(contains_fold("Björk.Live.mkv", "björk"));
        assert!(contains_fold("ÄÖÜ.tar", "äöü"));
        assert!(!contains_fold("Björk.mkv", "bjork"));
    }

    #[test]
    fn contains_fold_agrees_with_the_allocating_form() {
        for hay in ["Criminal.Minds.mkv", "BEAST-X", "Björk", "", "ÄÖÜ"] {
            for needle in ["minds", "beast", "björk", "", "zzz", "ä"] {
                assert_eq!(
                    contains_fold(hay, needle),
                    hay.to_lowercase().contains(needle),
                    "disagreed on {hay:?} / {needle:?}"
                );
            }
        }
    }

    #[test]
    fn different_pack_numbers_are_distinct_rows() {
        let mut store = PackStore::default();
        store.sources.insert(("srv".into(), "#chan".into()));
        store.observe("srv", "Net", "#chan", "bot", &line(1, 0, "1.0G", "a.mkv"));
        store.observe("srv", "Net", "#chan", "bot", &line(2, 0, "2.0G", "b.mkv"));
        assert_eq!(store.packs.len(), 2);
    }

    #[test]
    fn unrecognised_channel_buffers_until_promoted() {
        let mut store = PackStore::default();
        store.observe("srv", "Net", "#chan", "bot", &line(1, 0, "1.0G", "a.mkv"));
        store.observe("srv", "Net", "#chan", "bot", &line(2, 0, "1.0G", "b.mkv"));
        assert!(store.packs.is_empty());
        assert!(!store
            .sources
            .contains(&(Sym::from("srv"), Sym::from("#chan"))));

        store.observe("srv", "Net", "#chan", "bot", &line(3, 0, "1.0G", "c.mkv"));
        assert_eq!(store.packs.len(), 3);
        assert!(store
            .sources
            .contains(&(Sym::from("srv"), Sym::from("#chan"))));

        store.observe("srv", "Net", "#chan", "bot", &line(4, 0, "1.0G", "d.mkv"));
        assert_eq!(store.packs.len(), 4);
    }

    #[test]
    fn non_matching_lines_never_count_toward_promotion() {
        let mut store = PackStore::default();
        for _ in 0..10 {
            store.observe(
                "srv",
                "Net",
                "#chan",
                "bot",
                "just chatting, nothing to see here",
            );
        }
        assert!(store.packs.is_empty());
        assert!(!store
            .sources
            .contains(&(Sym::from("srv"), Sym::from("#chan"))));
    }

    #[test]
    fn prune_drops_oldest_and_keeps_index_consistent() {
        let mut store = PackStore::default();
        store.sources.insert(("srv".into(), "#chan".into()));
        for i in 0..5u32 {
            store.observe(
                "srv",
                "Net",
                "#chan",
                "bot",
                &line(i, 0, "1.0G", &format!("f{i}.mkv")),
            );
            let idx = store.packs.iter().position(|p| p.pack == i).unwrap();
            store.packs[idx].last_seen = i as u64;
            store.packs[idx].first_seen = i as u64;
        }
        // `prune` is private; exercise the same drop-oldest-then-rebuild
        // steps (MAX_PACKS is far larger than 5, so it never fires on its own)
        store.packs.sort_by_key(|p| p.last_seen);
        store.packs.drain(..2); // drop packs 0 and 1 (oldest)
        store.rebuild_index();

        assert_eq!(store.packs.len(), 3);
        assert!(store.packs.iter().all(|p| p.pack >= 2));
        for (i, p) in store.packs.iter().enumerate() {
            let key = (p.server.clone(), p.channel.clone(), p.bot.clone(), p.pack);
            assert_eq!(store.index.get(&key), Some(&i));
        }
    }

    fn sample_packs() -> Vec<Pack> {
        vec![
            Pack {
                server: "s1".into(),
                network: "abjects".into(),
                channel: "#beast-xdcc".into(),
                bot: "BEAST-X-GSTAR".into(),
                pack: 412,
                filename: "Criminal.Minds.mkv".into(),
                size: "4.2G".into(),
                size_bytes: parse_size_bytes("4.2G").unwrap(),
                gets: 10,
                first_seen: 100,
                last_seen: 300,
            },
            Pack {
                server: "s1".into(),
                network: "abjects".into(),
                channel: "#moviegods".into(),
                bot: "[MG]-FUN".into(),
                pack: 2102,
                filename: "Humans.S01.tar".into(),
                size: "6.3G".into(),
                size_bytes: parse_size_bytes("6.3G").unwrap(),
                gets: 3,
                first_seen: 200,
                last_seen: 200,
            },
            Pack {
                server: "s2".into(),
                network: "terrachat-eu".into(),
                channel: "#TRAFFIC".into(),
                bot: "[TF]-Packs-25".into(),
                pack: 51,
                filename: "Book.Pack.tar".into(),
                size: "538M".into(),
                size_bytes: parse_size_bytes("538M").unwrap(),
                gets: 1,
                first_seen: 50,
                last_seen: 400,
            },
        ]
    }

    #[test]
    fn compute_view_filters_by_text_across_fields() {
        let packs = sample_packs();
        let view = compute_view(&packs, "beast", None, PackSort::Filename, true);
        assert_eq!(view, vec![0]);
        let view = compute_view(&packs, "packs-25", None, PackSort::Filename, true);
        assert_eq!(view, vec![2]);
        let view = compute_view(&packs, "nomatch", None, PackSort::Filename, true);
        assert!(view.is_empty());
    }

    #[test]
    fn compute_view_filters_by_network() {
        let packs = sample_packs();
        let view = compute_view(&packs, "", Some("abjects"), PackSort::Filename, true);
        assert_eq!(view.len(), 2);
        assert!(view.iter().all(|&i| &*packs[i].network == "abjects"));
    }

    #[test]
    fn compute_view_sorts_size_by_magnitude_not_string() {
        let packs = sample_packs();
        // 538M < 4.2G < 6.3G by real magnitude
        let view = compute_view(&packs, "", None, PackSort::Size, true);
        assert_eq!(view, vec![2, 0, 1]);
        let view = compute_view(&packs, "", None, PackSort::Size, false);
        assert_eq!(view, vec![1, 0, 2]);
    }

    /// The store as the file would bring it back: `snapshot` serialized,
    /// then parsed and restored the way `load` does.
    fn reloaded(store: &PackStore) -> PackStore {
        let json = store.snapshot().to_json().unwrap();
        let saved: SavedCatalogue = serde_json::from_slice(&json).unwrap();
        assert_eq!(saved.version, FORMAT_VERSION);
        let mut restored = PackStore::default();
        restored.restore(saved);
        restored.persisted_revision = restored.revision;
        restored
    }

    #[test]
    fn a_saved_catalogue_restores_every_pack_and_its_sources() {
        let mut store = PackStore::default();
        store.sources.insert(("s1".into(), "#a".into()));
        store.sources.insert(("s2".into(), "#b".into()));
        store.observe_at(
            "s1",
            "Alpha",
            "#a",
            "bot1",
            &line(1, 4, "1.5G", "x.mkv"),
            100,
        );
        store.observe_at(
            "s1",
            "Alpha",
            "#a",
            "bot1",
            &line(2, 0, "700M", "y.mkv"),
            150,
        );
        store.observe_at(
            "s2",
            "Beta",
            "#b",
            "bot2",
            &line(9, 1, "3G", "z [1].tar"),
            200,
        );
        store.observe_at(
            "s1",
            "Alpha",
            "#a",
            "bot1",
            &line(1, 5, "1.5G", "x.mkv"),
            300,
        );

        let restored = reloaded(&store);
        assert_eq!(restored.packs.len(), 3);
        for p in &store.packs {
            let q = restored
                .packs
                .iter()
                .find(|q| q.server == p.server && q.bot == p.bot && q.pack == p.pack)
                .expect("pack restored");
            assert_eq!(q, p);
        }
        assert_eq!(restored.index.len(), 3);
        assert_eq!(*restored.networks(), networks_in(&restored.packs));
        // its channels upsert at once, without proving themselves again
        assert!(restored
            .sources
            .contains(&(Sym::from("s2"), Sym::from("#b"))));
        assert!(
            !restored.is_dirty(),
            "a freshly loaded store has nothing to save"
        );
    }

    #[test]
    fn a_restored_pack_keeps_first_seen_when_re_announced() {
        let mut store = PackStore::default();
        store.sources.insert(("srv".into(), "#chan".into()));
        store.observe_at(
            "srv",
            "Net",
            "#chan",
            "bot",
            &line(1, 0, "1G", "a.mkv"),
            100,
        );
        let mut restored = reloaded(&store);
        restored.observe_at(
            "srv",
            "Net",
            "#chan",
            "bot",
            &line(1, 3, "1G", "a.mkv"),
            500,
        );
        assert_eq!(restored.packs.len(), 1);
        assert_eq!(restored.packs[0].first_seen, 100);
        assert_eq!(restored.packs[0].last_seen, 500);
        assert_eq!(restored.packs[0].gets, 3);
        assert!(restored.is_dirty());
    }

    #[test]
    fn a_repeated_pack_in_the_file_is_restored_once() {
        let saved: SavedCatalogue = serde_json::from_str(
            r##"{"version":1,"bots":[
                {"server":"s","network":"N","channel":"#c","bot":"b",
                 "packs":[[1,0,"1G","a",1,2],[1,0,"1G","dup",1,2],[2,0,"2G","b",1,2]]}]}"##,
        )
        .unwrap();
        let mut store = PackStore::default();
        store.restore(saved);
        assert_eq!(store.packs.len(), 2);
        assert_eq!(store.packs[0].filename, "a");
        assert_eq!(store.index.len(), 2);
    }

    #[test]
    fn acknowledging_an_older_snapshot_keeps_newer_changes_unsaved() {
        let mut store = PackStore::default();
        store.sources.insert(("srv".into(), "#chan".into()));
        assert!(!store.is_dirty());
        store.observe_at("srv", "Net", "#chan", "bot", &line(1, 0, "1G", "a"), 10);
        assert!(store.is_dirty());
        let saved_at = store.revision;
        store.observe_at("srv", "Net", "#chan", "bot", &line(2, 0, "1G", "b"), 11);
        store.acknowledge(saved_at);
        assert!(store.is_dirty());
        store.acknowledge(store.revision);
        assert!(!store.is_dirty());
    }

    #[test]
    fn expiry_drops_only_packs_not_seen_since_the_cutoff() {
        let mut store = PackStore::default();
        store.sources.insert(("s1".into(), "#old".into()));
        store.sources.insert(("s1".into(), "#live".into()));
        store.observe_at("s1", "Gone", "#old", "bot", &line(1, 0, "1G", "a"), 100);
        store.observe_at("s1", "Net", "#live", "bot", &line(1, 0, "1G", "b"), 100);
        store.observe_at("s1", "Net", "#live", "bot", &line(2, 0, "1G", "c"), 900);
        store.observe_at("s1", "Net", "#live", "bot", &line(1, 0, "1G", "b"), 1000);
        let (revision, evictions) = (store.revision, store.eviction_revision);

        assert_eq!(store.expire_older_than(500), 1);
        let mut left: Vec<&str> = store.packs.iter().map(|p| p.filename.as_str()).collect();
        left.sort_unstable();
        assert_eq!(left, ["b", "c"]);
        assert!(store.revision > revision);
        assert!(store.eviction_revision > evictions, "row indices moved");
        assert_eq!(store.index.len(), 2);
        assert_eq!(*store.networks(), networks_in(&store.packs));
        // a channel with nothing left has to prove itself again
        assert!(!store
            .sources
            .contains(&(Sym::from("s1"), Sym::from("#old"))));
        assert!(store
            .sources
            .contains(&(Sym::from("s1"), Sym::from("#live"))));

        let revision = store.revision;
        assert_eq!(store.expire_older_than(500), 0);
        assert_eq!(
            store.revision, revision,
            "nothing dropped, nothing to redraw"
        );
    }

    #[test]
    fn retention_is_off_when_disabled_or_zero() {
        use crate::config::RetentionUnit;
        assert_eq!(
            retention_secs(true, 7, RetentionUnit::Days),
            Some(7 * 86_400)
        );
        assert_eq!(
            retention_secs(true, 12, RetentionUnit::Hours),
            Some(12 * 3600)
        );
        assert_eq!(retention_secs(false, 7, RetentionUnit::Days), None);
        assert_eq!(retention_secs(true, 0, RetentionUnit::Days), None);
    }

    #[test]
    fn compute_view_sorts_last_seen() {
        let packs = sample_packs();
        let view = compute_view(&packs, "", None, PackSort::LastSeen, true);
        assert_eq!(view, vec![1, 0, 2]); // last_seen 200, 300, 400
    }
}

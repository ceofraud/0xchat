//! The ⌘K/Ctrl+K command palette: a floating, filtered overlay for jumping
//! to a channel/DM/server, running a slash command, connecting a saved
//! network, reaching a Settings shortcut, or requesting an XDCC pack —
//! without leaving the keyboard.
//!
//! Kept entirely frontend-local, unlike slash-command completion (which
//! `core` owns because the input bar needs it too): the palette has no
//! other consumer, so both its ephemeral state (`UiState::command_
//! palette_*`) and its scoring live only here. Rendered as a floating
//! `egui::Area`, not an OS window via `crate::windows::dialog_window` —
//! that machinery is for persistent, titled, user-moveable dialogs
//! (Settings, Networks); this is ephemeral and keyboard-driven, closer in
//! spirit to `bars/input_bar.rs`'s own `ui_command_popup`/`ui_history_popup`,
//! which it visually mirrors (a `theme::card`, no dim backdrop).

use std::sync::{Arc, Mutex};

use eframe::egui;
use oxchat_core::app::IrcApp;
use oxchat_core::format::{contains_fold, SLASH_COMMANDS};
use oxchat_core::model::Tab;

use crate::dialogs::SettingsTab;
use crate::helpers::cached_id;
use crate::theme;

/// What selecting a palette entry does. `Copy`: the catalogue is cached
/// (see [`PaletteCache`]) and a chosen entry's action is read out of it by
/// value rather than by consuming — cloning the owned catalogue on every
/// selection would be the exact per-frame cost the cache exists to avoid.
#[derive(Clone, Copy)]
enum PaletteAction {
    Activate(Tab),
    RunCommand(&'static str),
    ConnectServer(usize),
    OpenIdentity,
    OpenNetworks,
    OpenSettings(SettingsTab),
    OpenAbout,
    RequestXdccPack(usize),
}

struct PaletteEntry {
    label: String,
    hint: String,
    action: PaletteAction,
}

/// A shared handle to the palette's catalogue — see [`PaletteCache`] for why
/// this is `Arc<Mutex<_>>` rather than the cache stored by value, the same
/// reasoning `render::transcript::SharedLayoutCache` documents.
type SharedPaletteCache = Arc<Mutex<PaletteCache>>;

/// The palette's full, unfiltered catalogue, rebuilt only when
/// [`CatalogGen::current`] says something it's built from actually changed
/// — not on every frame the palette happens to be open. An unconditional
/// rebuild costs one `PaletteEntry` (two heap allocations each) per XDCC
/// pack, and `MAX_PACKS` is 200,000, so a well-stocked catalogue would make
/// that the single largest allocation the app makes while the palette is
/// simply sitting open.
///
/// The best matches for the query are cached with it, for the same reason:
/// scoring runs over the whole catalogue, and the palette repaints while it
/// sits open (the cursor blinks) without the query changing.
#[derive(Default)]
struct PaletteCache {
    gen: Option<CatalogGen>,
    entries: Vec<PaletteEntry>,
    /// The query `scored` was computed for, or `None` after `entries`
    /// was rebuilt.
    scored_for: Option<String>,
    /// `(score, index into entries)`, best first, at most `MAX_RESULTS`.
    scored: Vec<(u8, usize)>,
    /// How many times `scored` was computed.
    #[cfg(test)]
    score_runs: usize,
}

/// A cheap fingerprint of everything [`all_entries`] reads, compared by
/// value each frame instead of by rebuilding the catalogue to check.
/// Counts and revision numbers, not full content: a renamed session/
/// channel/server between two matching fingerprints shows its old label
/// for a frame or two at most, in a keyboard-driven overlay opened rarely
/// and never depended on for a stable, moment-to-moment view of that
/// state — the same tradeoff `xdcc_view_gen`/`channel_list_view_gen`
/// already make for their own view caches.
#[derive(Clone, PartialEq)]
struct CatalogGen {
    sessions: usize,
    channels_and_dms: usize,
    servers: usize,
    dcc_chats: usize,
    xdcc_catalogue: u64,
    dcc_open: bool,
    xdcc_open: bool,
}

impl CatalogGen {
    fn current(app: &IrcApp) -> Self {
        Self {
            sessions: app.sessions.len(),
            channels_and_dms: app
                .sessions
                .iter()
                .map(|s| s.channels.len() + s.dms.len())
                .sum(),
            servers: app.servers.len(),
            dcc_chats: app.dcc.chats.len(),
            // not `revision`, which moves on every download count or
            // last-seen refresh: nothing here shows those. Eviction bumps
            // it too, which keeps `RequestXdccPack`'s index pointing at the
            // pack its entry was built from.
            xdcc_catalogue: app.xdcc.catalogue_revision,
            dcc_open: app.ui.dcc_open,
            xdcc_open: app.ui.xdcc_open,
        }
    }
}

cached_id! {
    fn palette_cache_id() => "0xchat_command_palette_cache";
}

/// Every entry the palette can show, unfiltered. Called only on a
/// [`CatalogGen`] miss — see [`PaletteCache`].
fn all_entries(app: &IrcApp) -> Vec<PaletteEntry> {
    let mut entries = Vec::new();
    for (tab, label) in app.tab_entries() {
        // the empty-state fallback is not a real destination; the two
        // views pinned in the sidebar footer are listed below, open or not
        if matches!(tab, Tab::Connect | Tab::Dcc | Tab::XdccBrowser) {
            continue;
        }
        entries.push(PaletteEntry {
            label,
            hint: "Go to".into(),
            action: PaletteAction::Activate(tab),
        });
    }
    // activating either opens it, as its sidebar button does
    for (tab, label) in [(Tab::Dcc, "Transfers"), (Tab::XdccBrowser, "XDCC Browser")] {
        entries.push(PaletteEntry {
            label: label.into(),
            hint: "Go to".into(),
            action: PaletteAction::Activate(tab),
        });
    }
    for cmd in SLASH_COMMANDS {
        entries.push(PaletteEntry {
            label: format!("/{} {}", cmd.name, cmd.usage),
            hint: cmd.help.into(),
            action: PaletteAction::RunCommand(cmd.name),
        });
    }
    for (i, srv) in app.servers.iter().enumerate() {
        entries.push(PaletteEntry {
            label: oxchat_core::app::helpers::saved_server_label(srv),
            hint: "Connect".into(),
            action: PaletteAction::ConnectServer(i),
        });
    }
    entries.push(PaletteEntry {
        label: "Identity…".into(),
        hint: "Settings".into(),
        action: PaletteAction::OpenIdentity,
    });
    entries.push(PaletteEntry {
        label: "Networks…".into(),
        hint: "Settings".into(),
        action: PaletteAction::OpenNetworks,
    });
    for (tab, label) in [
        (SettingsTab::Appearance, "Settings: Appearance"),
        (SettingsTab::Chat, "Settings: Chat"),
        (SettingsTab::Files, "Settings: Files"),
    ] {
        entries.push(PaletteEntry {
            label: label.into(),
            hint: "Settings".into(),
            action: PaletteAction::OpenSettings(tab),
        });
    }
    entries.push(PaletteEntry {
        label: "About 0xchat".into(),
        hint: "".into(),
        action: PaletteAction::OpenAbout,
    });
    for (i, pack) in app.xdcc.packs.iter().enumerate() {
        entries.push(PaletteEntry {
            label: pack.filename.clone(),
            hint: format!("{} · {} · {}", pack.bot, pack.channel, pack.size),
            action: PaletteAction::RequestXdccPack(i),
        });
    }
    entries
}

/// Case-insensitive `starts_with` — `score`'s prefix-boost check, alongside
/// `contains_fold` (which its own doc explains exists for exactly this: a
/// filter run over an XDCC-sized catalogue every keystroke can't afford
/// `to_lowercase()`-ing both sides of every comparison). `needle` must
/// already be lowercased by the caller, same contract as `contains_fold`.
fn starts_with_fold(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    if !haystack.is_ascii() || !needle.is_ascii() {
        return haystack.to_lowercase().starts_with(needle);
    }
    let (h, n) = (haystack.as_bytes(), needle.as_bytes());
    n.len() <= h.len() && h[..n.len()].eq_ignore_ascii_case(n)
}

/// A small prefix-boosted score, lower is better: a match at the very
/// start of the label ranks first, an internal match on the label second,
/// a match on the hint only (e.g. a pack's bot/channel) last. `None` when
/// `query_lower` doesn't match at all. `query_lower` is folded once by the
/// caller rather than per entry — see `ui_command_palette`.
fn score(entry: &PaletteEntry, query_lower: &str) -> Option<u8> {
    if query_lower.is_empty() {
        return Some(2);
    }
    if starts_with_fold(&entry.label, query_lower) {
        Some(0)
    } else if contains_fold(&entry.label, query_lower) {
        Some(1)
    } else if contains_fold(&entry.hint, query_lower) {
        Some(2)
    } else {
        None
    }
}

const MAX_RESULTS: usize = 20;

/// The best `MAX_RESULTS` entries for `query`, as `(score, index)`, best
/// first.
fn best_matches(entries: &[PaletteEntry], query: &str) -> Vec<(u8, usize)> {
    // Folded once per query, not once per entry (`score`'s
    // `contains_fold`/`starts_with_fold` both take an already-lowercased
    // needle for exactly this reason).
    let query_lower = query.to_lowercase();
    let mut scored: Vec<(u8, usize)> = entries
        .iter()
        .enumerate()
        .filter_map(|(i, e)| score(e, &query_lower).map(|s| (s, i)))
        .collect();
    // Only the best MAX_RESULTS survive `truncate` below, so partition
    // around the boundary (O(n)) instead of fully sorting every match
    // (O(n log n)) — the difference between an XDCC-sized catalogue and a
    // 20-row list is thousands of comparisons the sort never needed to
    // make.
    //
    // Keyed on `(s, i)`, not `s` alone: with an empty query every entry
    // scores the same `2`, so on a catalogue with thousands of tied XDCC
    // packs `_unstable`'s tie-break is arbitrary — it could reshuffle which
    // packs land in the kept front partition (and so which ones this
    // frame's top rows show) on every cache rebuild, i.e. every time a new
    // pack streams in from a bot. `i` is already unique and already
    // reflects the intended priority (`all_entries` appends tabs/commands/
    // utility rows before any XDCC pack), so keying on the pair makes the
    // partition fully deterministic — ties always resolve in insertion
    // order — for the same O(n) cost.
    if scored.len() > MAX_RESULTS {
        scored.select_nth_unstable_by_key(MAX_RESULTS - 1, |&(s, i)| (s, i));
        scored.truncate(MAX_RESULTS);
    }
    scored.sort_by_key(|&(s, i)| (s, i));
    scored
}

/// Toggle and render the command palette. Called once per frame from
/// `ui_impl`, after every other overlay.
pub fn ui_command_palette(
    app: &mut IrcApp,
    view: &mut crate::view::PaletteView,
    settings_tab: &mut SettingsTab,
    ctx: &egui::Context,
) {
    let toggled = ctx.input_mut(|i| {
        i.consume_shortcut(&egui::KeyboardShortcut::new(
            egui::Modifiers::COMMAND,
            egui::Key::K,
        ))
    });
    if toggled {
        view.toggle();
    }
    if !view.open {
        return;
    }

    // Cloning the handle, not the catalogue -- see `SharedPaletteCache`.
    let shared: SharedPaletteCache = ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<SharedPaletteCache>(palette_cache_id())
            .clone()
    });
    let Ok(mut cache) = shared.lock() else {
        // A previous frame panicked while holding the lock; the catalogue
        // is only a cache, so showing nothing here beats propagating the
        // panic (same reasoning as the transcript caches' own poison guard).
        return;
    };
    let gen = CatalogGen::current(app);
    if cache.gen.as_ref() != Some(&gen) {
        cache.entries = all_entries(app);
        cache.gen = Some(gen);
        cache.scored_for = None;
    }
    if cache.scored_for.as_deref() != Some(view.query.as_str()) {
        cache.scored = best_matches(&cache.entries, &view.query);
        cache.scored_for = Some(view.query.clone());
        #[cfg(test)]
        {
            cache.score_runs += 1;
        }
    }
    let entries = &cache.entries;
    let scored = &cache.scored;
    if !scored.is_empty() {
        view.index = view.index.min(scored.len() - 1);
    }

    let mut close = false;
    let mut chosen: Option<usize> = None;
    ctx.input_mut(|i| {
        if i.consume_key(egui::Modifiers::NONE, egui::Key::Escape) {
            close = true;
        } else if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) {
            // Wraps at either end, like the input bar's own command-
            // completion popup (`IrcApp::move_command_selection`).
            view.index = oxchat_core::model::wrapping_step(view.index, scored.len(), false);
        } else if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) {
            view.index = oxchat_core::model::wrapping_step(view.index, scored.len(), true);
        } else if i.consume_key(egui::Modifiers::NONE, egui::Key::Enter) {
            if let Some(&(_, idx)) = scored.get(view.index) {
                chosen = Some(idx);
            }
        }
    });

    let mut clicked_outside = false;
    egui::Area::new(egui::Id::unique("command_palette"))
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 90.0))
        .show(ctx, |ui| {
            ui.set_width(480.0);
            let pal = theme::pal(ui);
            theme::card(ui).fill(pal.raised).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut view.query)
                        .hint_text("Search channels, commands, networks…")
                        .desired_width(f32::INFINITY),
                );
                // Typing is the whole interaction, so the search field takes
                // the keyboard the moment the palette appears and holds it
                // for as long as it is open — nothing else in the overlay is
                // focusable, and the input bar behind it now stands down
                // while `command_palette_open` is set (see the
                // `!self.ui.command_palette_open` guard in
                // `InputBar::ui_input_bar`), so this is a claim rather than a
                // race.
                if !resp.has_focus() {
                    resp.request_focus();
                }
                ui.add_space(6.0);
                theme::hairline(ui, pal);
                ui.add_space(2.0);
                // the list's own height, up to the cap: a scroll area left
                // to size itself keeps whatever height it had last (the
                // short "No matches" one) once the query widens again
                let row_height = ui.text_style_height(&egui::TextStyle::Body)
                    + 12.0
                    + ui.spacing().item_spacing.y;
                let list_height = (scored.len() as f32 * row_height).min(320.0);
                egui::ScrollArea::vertical()
                    .max_height(320.0)
                    .min_scrolled_height(list_height)
                    .show(ui, |ui| {
                        if scored.is_empty() {
                            ui.add_space(8.0);
                            ui.weak("No matches");
                            ui.add_space(8.0);
                        }
                        for (row, &(_, idx)) in scored.iter().enumerate() {
                            let entry = &entries[idx];
                            let selected = row == view.index;
                            let frame = egui::Frame::new()
                                .fill(if selected {
                                    pal.sel
                                } else {
                                    egui::Color32::TRANSPARENT
                                })
                                .inner_margin(egui::Margin::symmetric(8, 6))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        ui.label(&entry.label);
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                ui.weak(&entry.hint);
                                            },
                                        );
                                    });
                                });
                            let row_resp = ui.interact(
                                frame.response.rect,
                                ui.scope_id().with(("palette_row", idx)),
                                egui::Sense::click(),
                            );
                            if selected {
                                row_resp.scroll_to_me(None);
                            }
                            if row_resp.clicked() {
                                chosen = Some(idx);
                            }
                        }
                    });
            });
        });
    // A click anywhere outside the card dismisses the palette — opening it
    // is a keyboard shortcut, never a click, so there is no "same click
    // that opened it" case to guard against here.
    if ctx.input(|i| i.pointer.primary_clicked()) {
        let area_rect = ctx
            .memory(|m| m.area_rect(egui::Id::unique("command_palette")))
            .unwrap_or(egui::Rect::NOTHING);
        if let Some(pos) = ctx.input(|i| i.pointer.interact_pos()) {
            if !area_rect.contains(pos) {
                clicked_outside = true;
            }
        }
    }

    if let Some(idx) = chosen {
        // Copied out, not moved: `entries` is borrowed from the cache (see
        // `PaletteAction`'s own doc for why the action type is `Copy`).
        let action = entries.get(idx).map(|e| e.action);
        close = true;
        drop(cache); // release the lock before apply_action may reopen the palette
        if let Some(action) = action {
            apply_action(app, settings_tab, action);
        }
    } else if clicked_outside {
        close = true;
    }
    if close {
        view.open = false;
    }
}

fn apply_action(app: &mut IrcApp, settings_tab: &mut SettingsTab, action: PaletteAction) {
    match action {
        PaletteAction::Activate(tab) => app.activate_tab(tab),
        PaletteAction::RunCommand(name) => app.prefill_command(&format!("/{name} ")),
        PaletteAction::ConnectServer(i) => app.connect_to_server(i),
        PaletteAction::OpenIdentity => app.open_identity_modal(),
        PaletteAction::OpenNetworks => app.open_networks_modal(),
        PaletteAction::OpenSettings(tab) => {
            *settings_tab = tab;
            app.ui.prefs_open = true;
        }
        PaletteAction::OpenAbout => app.ui.show_about = true,
        PaletteAction::RequestXdccPack(i) => app.request_xdcc_pack(i),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::helpers::TestFrame as _;
    use oxchat_core::app::IrcApp;

    /// Regression guard for the `(s, i)` keying above: the front partition
    /// must always be exactly the lowest `MAX_RESULTS` indices, no matter
    /// how many tied-score entries (thousands of XDCC packs all scoring
    /// `2`) are appended after — see the comment on the `select_nth_
    /// unstable_by_key` call this guards.
    #[test]
    fn tied_scores_are_immune_to_new_entries_appended_at_the_tail() {
        let select = |n: usize| -> Vec<usize> {
            let mut scored: Vec<(u8, usize)> = (0..n).map(|i| (2u8, i)).collect();
            if scored.len() > MAX_RESULTS {
                scored.select_nth_unstable_by_key(MAX_RESULTS - 1, |&(s, i)| (s, i));
                scored.truncate(MAX_RESULTS);
            }
            scored.sort_by_key(|&(s, i)| (s, i));
            scored.into_iter().map(|(_, i)| i).collect()
        };

        let base = select(5_000);
        assert_eq!(base, (0..MAX_RESULTS).collect::<Vec<_>>());

        // Simulates the catalogue rebuilding as more tied-score XDCC packs
        // stream in — the kept front rows must not depend on how many.
        for extra in [1, 100, 50_000] {
            assert_eq!(
                select(5_000 + extra),
                base,
                "appending {extra} tied entries changed the kept front rows"
            );
        }
    }

    /// `all_entries` is rebuilt only on a [`CatalogGen`] miss, not on every
    /// frame the palette happens to be open. Regression guard against
    /// reintroducing an unconditional rebuild: with nothing the catalogue
    /// depends on changed between two frames, the cached `Vec`'s backing
    /// allocation must be the exact same one both times — a rebuild
    /// produces a fresh `Vec` and therefore a different `as_ptr()`, even
    /// when the content would come out equal.
    #[test]
    fn catalogue_is_not_rebuilt_across_unchanged_frames() {
        let mut app = IrcApp::for_test();
        let mut view = crate::view::PaletteView {
            open: true,
            ..Default::default()
        };
        let mut settings_tab = SettingsTab::default();
        let ctx = test_ctx();

        let run = |app: &mut IrcApp,
                   view: &mut crate::view::PaletteView,
                   settings_tab: &mut SettingsTab| {
            let _ = ctx.test_frame(screen_input(800.0, 600.0), |ui| {
                ui_command_palette(app, view, settings_tab, ui)
            });
        };

        run(&mut app, &mut view, &mut settings_tab);
        let shared: SharedPaletteCache = ctx
            .data(|d| d.get_temp::<SharedPaletteCache>(palette_cache_id()))
            .expect("cache parked after the first frame");
        let ptr_after_first = shared.lock().unwrap().entries.as_ptr();

        run(&mut app, &mut view, &mut settings_tab);
        let ptr_after_second = shared.lock().unwrap().entries.as_ptr();

        assert_eq!(
            ptr_after_first, ptr_after_second,
            "the catalogue was rebuilt even though nothing it depends on changed"
        );
    }

    fn palette_frame(
        app: &mut IrcApp,
        view: &mut crate::view::PaletteView,
        ctx: &eframe::egui::Context,
    ) -> SharedPaletteCache {
        let mut settings_tab = SettingsTab::default();
        let _ = ctx.test_frame(screen_input(800.0, 600.0), |ui| {
            ui_command_palette(app, view, &mut settings_tab, ui)
        });
        ctx.data(|d| d.get_temp::<SharedPaletteCache>(palette_cache_id()))
            .expect("cache parked after a frame")
    }

    /// Narrowing to "No matches" and widening the query again must grow
    /// the list back: the overlay once kept the short "No matches" height,
    /// showing more results only a row or two at a time through a scroll.
    #[test]
    fn the_result_list_grows_back_after_no_matches() {
        let mut app = IrcApp::for_test();
        for i in 0..6 {
            app.ensure_channel(&format!("#test{i}"), "tester");
        }
        let ctx = test_ctx();
        let mut view = crate::view::PaletteView {
            open: true,
            query: "test".into(),
            ..Default::default()
        };
        let height = |ctx: &eframe::egui::Context| {
            ctx.memory(|m| m.area_rect(egui::Id::unique("command_palette")))
                .unwrap()
                .height()
        };
        for _ in 0..3 {
            palette_frame(&mut app, &mut view, &ctx);
        }
        let full = height(&ctx);
        view.query = "zzzz".into();
        for _ in 0..3 {
            palette_frame(&mut app, &mut view, &ctx);
        }
        assert!(height(&ctx) < full);
        view.query = "test".into();
        for _ in 0..3 {
            palette_frame(&mut app, &mut view, &ctx);
        }
        assert_eq!(height(&ctx), full);
    }

    fn announce(app: &mut IrcApp, pack: u32, gets: u32, now: u64) {
        app.xdcc.sources.insert(("srv".into(), "#chan".into()));
        let line = format!("#{pack} {gets}x [1G] file{pack}.bin");
        app.xdcc
            .observe_at("srv", "Net", "#chan", "bot", &line, now);
    }

    /// A busy bot moves `xdcc.revision` with every re-announcement, and
    /// nothing the palette lists changes: neither the catalogue nor the
    /// scored matches may be recomputed for it. A new query rescores.
    #[test]
    fn a_download_count_refresh_neither_rebuilds_nor_rescores() {
        let mut app = IrcApp::for_test();
        announce(&mut app, 1, 0, 10);
        let ctx = test_ctx();
        let mut view = crate::view::PaletteView {
            open: true,
            query: "file".into(),
            ..Default::default()
        };
        let shared = palette_frame(&mut app, &mut view, &ctx);
        let (entries, runs) = {
            let cache = shared.lock().unwrap();
            (cache.entries.as_ptr(), cache.score_runs)
        };

        let revision = app.xdcc.revision;
        announce(&mut app, 1, 5, 11);
        assert!(app.xdcc.revision > revision);
        palette_frame(&mut app, &mut view, &ctx);
        palette_frame(&mut app, &mut view, &ctx);
        {
            let cache = shared.lock().unwrap();
            assert_eq!(cache.entries.as_ptr(), entries, "catalogue rebuilt");
            assert_eq!(cache.score_runs, runs, "rescored an unchanged query");
        }

        view.query = "file1".into();
        palette_frame(&mut app, &mut view, &ctx);
        assert_eq!(shared.lock().unwrap().score_runs, runs + 1);
    }

    /// `RequestXdccPack` holds an index into `xdcc.packs`, which eviction
    /// reorders (`swap_remove`) and bumps `catalogue_revision` for, so
    /// every pack entry must still name the pack at its index afterwards.
    #[test]
    fn pack_entries_follow_their_packs_through_an_eviction() {
        let mut app = IrcApp::for_test();
        for pack in 0..5 {
            announce(&mut app, pack, 0, 10 + pack as u64);
        }
        let ctx = test_ctx();
        let mut view = crate::view::PaletteView {
            open: true,
            ..Default::default()
        };
        palette_frame(&mut app, &mut view, &ctx);

        // what `PackStore::prune_to` does to the vector and its revisions
        app.xdcc.packs.swap_remove(1);
        app.xdcc.revision += 1;
        app.xdcc.catalogue_revision = app.xdcc.revision;
        app.xdcc.eviction_revision = app.xdcc.revision;
        let shared = palette_frame(&mut app, &mut view, &ctx);

        let cache = shared.lock().unwrap();
        let mut packs = 0;
        for entry in &cache.entries {
            if let PaletteAction::RequestXdccPack(i) = entry.action {
                assert_eq!(entry.label, app.xdcc.packs[i].filename);
                packs += 1;
            }
        }
        assert_eq!(packs, 4);
    }

    /// The inverse: joining a channel changes `CatalogGen` (`channels_and_
    /// dms`), so the next frame must rebuild rather than keep serving the
    /// stale catalogue.
    #[test]
    fn catalogue_rebuilds_when_a_channel_is_joined() {
        let mut app = IrcApp::for_test();
        let mut view = crate::view::PaletteView {
            open: true,
            ..Default::default()
        };
        let mut settings_tab = SettingsTab::default();
        let ctx = test_ctx();

        let run = |app: &mut IrcApp,
                   view: &mut crate::view::PaletteView,
                   settings_tab: &mut SettingsTab| {
            let _ = ctx.test_frame(screen_input(800.0, 600.0), |ui| {
                ui_command_palette(app, view, settings_tab, ui)
            });
        };

        run(&mut app, &mut view, &mut settings_tab);
        let shared: SharedPaletteCache = ctx
            .data(|d| d.get_temp::<SharedPaletteCache>(palette_cache_id()))
            .expect("cache parked after the first frame");
        let len_before = shared.lock().unwrap().entries.len();

        app.ensure_channel("#test", "tester");
        run(&mut app, &mut view, &mut settings_tab);
        let len_after = shared.lock().unwrap().entries.len();

        assert!(
            len_after > len_before,
            "joining a channel should add an entry to the rebuilt catalogue"
        );
    }

    use crate::test_support::*;

    /// A key press+release event, for shortcuts and navigation keys the
    /// palette consumes via `ctx.input_mut`.
    fn key_press(
        key: eframe::egui::Key,
        modifiers: eframe::egui::Modifiers,
    ) -> eframe::egui::Event {
        eframe::egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    /// Drive one frame of just the command palette over a bare `CentralPanel`
    /// (the palette positions itself via `Area::anchor`, so it needs no
    /// specific panel to render over).
    fn palette_frame_with_events(
        app: &mut IrcApp,
        view: &mut crate::view::PaletteView,
        settings_tab: &mut SettingsTab,
        ctx: &eframe::egui::Context,
        events: Vec<eframe::egui::Event>,
    ) {
        let _ = ctx.test_frame(
            eframe::egui::RawInput {
                events,
                ..screen_input(800.0, 600.0)
            },
            |ui| {
                eframe::egui::CentralPanel::default().show(ui, |_ui| {});
                crate::command_palette::ui_command_palette(app, view, settings_tab, ui);
            },
        );
    }

    #[test]
    fn ctrl_k_opens_the_palette_and_escape_closes_it() {
        let mut app = IrcApp::for_test();
        let mut view = crate::view::PaletteView::default();
        let mut settings_tab = SettingsTab::default();
        let ctx = test_ctx();
        assert!(!view.open);

        palette_frame_with_events(
            &mut app,
            &mut view,
            &mut settings_tab,
            &ctx,
            vec![key_press(
                eframe::egui::Key::K,
                eframe::egui::Modifiers::COMMAND,
            )],
        );
        assert!(view.open, "Ctrl/Cmd+K should open the palette");

        palette_frame_with_events(
            &mut app,
            &mut view,
            &mut settings_tab,
            &ctx,
            vec![key_press(
                eframe::egui::Key::Escape,
                eframe::egui::Modifiers::NONE,
            )],
        );
        assert!(!view.open, "Escape should close the palette");
    }

    #[test]
    fn typing_and_enter_activates_the_matching_channel() {
        let mut app = IrcApp::for_test();
        app.ensure_channel("#rust", "tester");
        app.ensure_channel("#golang", "tester");
        app.ui.active = app.session_tab(0); // start away from either channel
        let mut view = crate::view::PaletteView::default();
        let mut settings_tab = SettingsTab::default();
        let ctx = test_ctx();

        palette_frame_with_events(
            &mut app,
            &mut view,
            &mut settings_tab,
            &ctx,
            vec![key_press(
                eframe::egui::Key::K,
                eframe::egui::Modifiers::COMMAND,
            )],
        );
        assert!(view.open);

        // One frame so the palette sees the fully-updated query before Enter.
        palette_frame_with_events(
            &mut app,
            &mut view,
            &mut settings_tab,
            &ctx,
            vec![eframe::egui::Event::Text("golang".to_string())],
        );
        assert_eq!(view.query, "golang");

        palette_frame_with_events(
            &mut app,
            &mut view,
            &mut settings_tab,
            &ctx,
            vec![key_press(
                eframe::egui::Key::Enter,
                eframe::egui::Modifiers::NONE,
            )],
        );
        assert!(
            matches!(app.ui.active, Tab::Channel(sid, cid)
            if sid == app.sessions[0].id
            && app.sessions[0].channel_by_id(cid).is_some_and(|c| c.name == "#golang")),
            "Enter should activate the filtered #golang channel"
        );
        assert!(!view.open, "selecting an entry should close the palette");
    }

    /// The palette's search field must hold the keyboard against the input bar,
    /// which re-requests focus every frame it renders while a conversation tab
    /// is active — both live in the same viewport, so `ui_input_bar` must stand
    /// down while `command_palette_open` is set, regardless of paint order.
    ///
    /// Rendered here with the input bar drawn AFTER the palette — the reverse of
    /// the real frame — so a regression relying on paint order fails this
    /// rather than passing by luck.
    #[test]
    fn the_palette_search_field_outranks_the_input_bars_refocus() {
        let mut app = IrcApp::for_test();
        app.ensure_channel("#rust", "tester");
        app.ui.active = app.channel_tab(0, 0); // a conversation tab: the input bar refocuses
        let mut settings_tab = SettingsTab::default();
        let mut view = crate::view::ViewState::default();
        let ctx = test_ctx();

        let mut frame = |app: &mut IrcApp,
                         view: &mut crate::view::ViewState,
                         events: Vec<eframe::egui::Event>| {
            let _ = ctx.test_frame(
                eframe::egui::RawInput {
                    events,
                    ..screen_input(800.0, 600.0)
                },
                |ui| {
                    crate::command_palette::ui_command_palette(
                        app,
                        &mut view.palette,
                        &mut settings_tab,
                        ui,
                    );
                    eframe::egui::Panel::bottom("input_bar").show(ui, |ui| {
                        app.ui_input_bar(view, ui);
                    });
                },
            );
        };

        frame(
            &mut app,
            &mut view,
            vec![key_press(
                eframe::egui::Key::K,
                eframe::egui::Modifiers::COMMAND,
            )],
        );
        assert!(view.palette.open);
        // Two more frames: `request_focus` takes effect on the following pass.
        frame(&mut app, &mut view, Vec::new());
        frame(
            &mut app,
            &mut view,
            vec![eframe::egui::Event::Text("rust".to_string())],
        );

        assert_eq!(
            view.palette.query, "rust",
            "typing went somewhere other than the palette's search field"
        );
        assert!(
            app.ui.input.is_empty(),
            "the input bar swallowed the palette's keystrokes: {:?}",
            app.ui.input
        );
    }

    #[test]
    fn the_palette_toggle_closes_what_it_opened() {
        let mut palette = crate::view::PaletteView {
            query: "stale".into(),
            index: 3,
            ..Default::default()
        };
        palette.toggle();
        assert!(palette.open);
        assert!(palette.query.is_empty());
        assert_eq!(palette.index, 0);
        palette.toggle();
        assert!(!palette.open);
    }
}

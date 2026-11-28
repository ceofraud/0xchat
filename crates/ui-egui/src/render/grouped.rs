//! The "modern" (grouped) transcript renderer: author headers, continuation
//! lines, day/unread dividers, and collapsed event runs — see
//! [`oxchat_core::transcript::rows`] for the pure row model this draws.
//!
//! Deliberately a sibling of [`crate::render::transcript`], not a rewrite of
//! it: `Classic` density keeps rendering through that module's existing,
//! already-tested [`TranscriptLayoutCache`]/`transcript_scroll` completely
//! unchanged — so "Classic reproduces today's output exactly" is a fact
//! about which code path runs, not just about what a shared path happens to
//! produce under one of its settings. The two share every row-agnostic
//! piece that's safe to share: [`JobGen`](crate::render::transcript) (what a
//! job depends on), `append_run` (`StyledRun` → egui `TextFormat`),
//! `bold_font_for`/`base_colors_for`, and the nick click-region hit test
//! (`nick_hit_test`) live in `transcript.rs` and are reused here; the
//! height/prefix-sum/job-retention machinery itself is
//! [`HeightTable`](crate::render::transcript::HeightTable), also shared —
//! only `prepare`/`job` stay separate, since rebuilding the row count
//! itself (`RowModel::drift`, below) has nothing in common with a plain
//! message-count comparison.
//!
//! What's still genuinely duplicated, deliberately: the two `_scroll`
//! functions' viewport loops. They call `HeightTable` the same way and
//! differ only in the cache-id salt and the row-height estimate on the
//! surface, but the item each iterates (a `Message` here vs. a `Row`
//! needing its own `abs`/expansion-toggle plumbing there) and the render
//! call's shape differ enough that forcing one generic loop over both was
//! judged a bigger risk to the two highest-traffic render paths in the app
//! than a second small, focused implementation.

use std::collections::HashSet;

use eframe::egui;
use oxchat_core::format::{
    body_start_chars, head_prefix_chars, nick_span_for, style_body, style_head, NickSlot,
    RenderPrefs,
};
use oxchat_core::transcript::rows::{summarize_events, Drift, GroupOpts, Row, RowModel};
use oxchat_core::transcript::{now_secs, rows::local_day, Transcript};

use super::transcript::{
    append_run, base_colors_for, bold_font_for, channel_hit_test,
    copy_selection_on_secondary_click, job_seg, nick_hit_test, scroll_area,
    stable_selectable_label, transcript_job, AnchorKey, HeightTable, JobGen, MentionSpans,
};
use crate::theme;

type SharedGroupedCache = std::sync::Arc<std::sync::Mutex<GroupedLayoutCache>>;

/// Per-row-kind height estimate for an unmeasured row, so the initial
/// scroll/`stick_to_bottom` behavior on a long grouped transcript doesn't
/// jitter the way one flat scalar estimate would (a `Head` row is roughly
/// two lines — nick+time, then its own first body line — a divider about
/// one, a collapsed run exactly one).
/// `PartialEq` is hand-written, not derived: this gates a full height/job
/// cache wipe in `GroupedLayoutCache::prepare` (a mismatch means "the font
/// or line height changed, every measured row is stale"), and `head`/
/// `divider` are computed from `line` by simple multiplication rather than
/// derived independently, so bitwise-exact derived equality would treat
/// sub-pixel float jitter in `line` (from `ui.spacing().item_spacing.y`,
/// which nothing here controls) as "the font changed" and wipe the whole
/// transcript's layout over a difference too small to matter.
#[derive(Clone, Copy)]
pub(super) struct RowMetrics {
    line: f32,
    head: f32,
    divider: f32,
}

impl PartialEq for RowMetrics {
    fn eq(&self, other: &Self) -> bool {
        // Well under a pixel: layout differences below this are not worth
        // a cache wipe, and a `line_height` recomputed from the exact same
        // font/spacing inputs a frame apart never drifts by anywhere near
        // this much on purpose — only float noise does.
        const EPSILON: f32 = 0.01;
        (self.line - other.line).abs() < EPSILON
    }
}

impl RowMetrics {
    pub(super) fn estimate(line_height: f32) -> Self {
        Self {
            line: line_height,
            head: line_height * 2.0,
            // Whole points, like `line_height` itself: see `line_estimate`.
            divider: (line_height * 1.4).round(),
        }
    }

    fn for_row(self, row: Row) -> f32 {
        match row {
            Row::Head { .. } => self.head,
            Row::Cont { .. } | Row::Flat { .. } | Row::EventRun { .. } => self.line,
            Row::DayDivider { .. } | Row::UnreadDivider { .. } => self.divider,
        }
    }
}

/// Row-indexed twin of `transcript::TranscriptLayoutCache`, built on the
/// same shared [`HeightTable`] — see the module doc comment for exactly
/// what's shared and what (`prepare`/`job`) isn't.
#[derive(Default)]
pub(super) struct GroupedLayoutCache {
    rows: RowModel,
    /// Absolute (`RowModel::abs`) indices of expanded `Row::EventRun`s —
    /// absolute so an expansion survives a scrollback-cap drop shifting
    /// every relative index. Pruned whenever a rebuild's `first_abs`
    /// advances past an entry.
    expanded: HashSet<u64>,
    /// Bumped on every `expanded` mutation. `RowModel::drift` has no way to
    /// know the expanded set changed — it isn't one of `GroupOpts`'s fields
    /// — so this is compared alongside it.
    expanded_rev: u64,
    built_expanded_rev: Option<u64>,
    metrics: Option<RowMetrics>,
    /// `Transcript::total_ever()` when this was last prepared, purely to
    /// notice a *different* transcript rendering under the same id (a
    /// closed tab's slot reused) — `RowModel::drift` folds that case into
    /// the same `Rebuild` as an options change or a front-drop it couldn't
    /// patch, and the scroll anchor has to tell them apart: the others keep
    /// the reader's place, this one names a message in a channel that is
    /// no longer on screen.
    total_ever: u64,
    table: HeightTable,
}

/// Which of a message's rows a [`Row`] is, for [`AnchorKey::kind`]: one
/// message's divider, head and continuation all share its index, so the
/// variant is what separates them.
fn row_kind(row: Row) -> u8 {
    match row {
        Row::Head { .. } => 0,
        Row::Cont { .. } => 1,
        Row::Flat { .. } => 2,
        Row::DayDivider { .. } => 3,
        Row::UnreadDivider { .. } => 4,
        Row::EventRun { .. } => 5,
    }
}

impl GroupedLayoutCache {
    fn toggle_expanded(&mut self, abs: u64) {
        if !self.expanded.remove(&abs) {
            self.expanded.insert(abs);
        }
        self.expanded_rev = self.expanded_rev.wrapping_add(1);
    }

    fn rows(&self) -> &[Row] {
        self.rows.rows()
    }

    fn abs(&self, row: Row) -> u64 {
        self.rows.abs(row)
    }

    /// Rebuild or extend the row model, then reconcile the height table
    /// against whatever the row COUNT is now — mirrors
    /// `TranscriptLayoutCache::prepare`, just driven by `RowModel::drift`
    /// instead of a raw `total_ever`/`dropped` comparison, and with an
    /// extra reset trigger (`expanded` changing) that has nothing to do
    /// with the transcript at all.
    pub(super) fn prepare(
        &mut self,
        t: &Transcript,
        opts: &GroupOpts,
        width: f32,
        metrics: RowMetrics,
        font: &egui::FontId,
    ) {
        // A different transcript under the same id — see `total_ever`.
        // Everything else that rebuilds the rows (an options change, a
        // front-drop `drop_front` couldn't patch) is the same
        // conversation, still worth holding the reader's place in.
        if self.total_ever > t.total_ever() {
            self.table.clear_anchor();
        }
        self.total_ever = t.total_ever();
        let width_or_font_changed = self.table.width == 0.0
            || (self.table.width - width).abs() > 1.0
            || self.table.font.as_ref() != Some(font)
            || self.metrics != Some(metrics);
        let expanded_changed = self.built_expanded_rev != Some(self.expanded_rev);

        let mut reset = width_or_font_changed;
        // Prune expansions the front-drop already scrolled past — exactly
        // identifiable (nothing needs an arbitrary cap).
        let first_abs = t.dropped();
        self.expanded.retain(|&a| a >= first_abs);
        // an expansion toggled in a quiet channel still needs a rebuild
        let patched = !expanded_changed
            && match self.rows.drift(t, opts) {
                Drift::None => true,
                Drift::Appended => {
                    self.append_rows(t, opts);
                    true
                }
                // At the scrollback cap, every arrival: rebuilding would
                // re-estimate every row's height and make the scroll
                // position jump, so only the front is patched.
                Drift::FrontDropped => match self.rows.drop_front(t, opts, &self.expanded) {
                    Some(patch) => {
                        let fresh: Vec<f32> = self.rows.rows()[..patch.reinserted]
                            .iter()
                            .map(|&row| metrics.for_row(row))
                            .collect();
                        self.table.replace_front(patch.removed, &fresh);
                        if self.rows.drift(t, opts) == Drift::Appended {
                            self.append_rows(t, opts);
                        }
                        true
                    }
                    None => false,
                },
                Drift::Rebuild => false,
            };
        if !patched {
            self.rows.rebuild(t, opts, &self.expanded);
            reset = true;
        }
        self.built_expanded_rev = Some(self.expanded_rev);

        if reset {
            self.table.heights.clear();
            self.table.jobs.clear();
            self.table.mentions.clear();
        }
        let len = self.rows.rows().len();
        let before = self.table.heights.len();
        self.table.heights.resize(len, 0.0);
        for (i, h) in self.table.heights.iter_mut().enumerate().skip(before) {
            *h = metrics.for_row(self.rows.rows()[i]);
        }
        self.table.width = width;
        self.metrics = Some(metrics);
        self.table.font = Some(font.clone());
        if reset || before != len {
            self.table.prefix_dirty = true;
        }
    }

    /// `RowModel::append`, then drop the cached heights and jobs of every
    /// row it rewrote.
    fn append_rows(&mut self, t: &Transcript, opts: &GroupOpts) {
        let rewritten = self.rows.append(t, opts, &self.expanded);
        self.table
            .heights
            .truncate(rewritten.min(self.table.heights.len()));
        self.table.jobs.retain(|&i, _| i < rewritten);
        self.table.mentions.retain(|&i, _| i < rewritten);
    }

    pub(super) fn sync(&mut self) {
        self.table.sync();
    }

    pub(super) fn set_height(&mut self, index: usize, height: f32) {
        self.table.set_height(index, height);
    }

    /// How far the anchored row has moved since the frame that recorded
    /// it — the `Modern` twin of `TranscriptLayoutCache::anchor_shift`,
    /// differing only in that a row here has to be found again rather than
    /// subtracted for: a rebuild re-derives the whole row list, and the
    /// rows in front of the anchor are not necessarily the same rows (or
    /// the same number of them) they were.
    fn anchor_shift(&self, stick_to_bottom: bool) -> Option<f32> {
        let anchor = self.table.anchor()?;
        if anchor.at_end && stick_to_bottom {
            return None;
        }
        Some(self.table.anchor_shift(self.row_of(anchor.key)))
    }

    /// Where the anchored row ended up in the current row model.
    ///
    /// Rows are built in message order, so a row's absolute message index
    /// never decreases across the list and the search for it is a binary
    /// one; the short walk past that settles which of one message's rows
    /// was anchored. Falls back to the first row of that message when the
    /// exact one is gone (an expanded run collapsed under it, say), which
    /// is the closest thing left to where the reader was.
    fn row_of(&self, key: AnchorKey) -> usize {
        let rows = self.rows();
        let start = rows.partition_point(|&row| self.abs(row) < key.abs);
        rows[start..]
            .iter()
            .take_while(|&&row| self.abs(row) == key.abs)
            .position(|&row| row_kind(row) == key.kind)
            .map_or(start, |offset| start + offset)
    }

    /// Pin the row at the top of `viewport`, before this frame measures
    /// anything — see `HeightTable::set_anchor`.
    fn set_anchor(&mut self, viewport: egui::Rect) {
        let index = self.table.index_at(viewport.top());
        let Some(&row) = self.rows().get(index) else {
            return;
        };
        let key = AnchorKey {
            abs: self.abs(row),
            kind: row_kind(row),
        };
        let at_end = viewport.bottom() >= self.table.total_height() - 1.0;
        self.table.set_anchor(key, index, at_end);
    }

    fn sync_jobs(&mut self, gen: &JobGen) {
        self.table.sync_jobs(gen);
    }

    /// The layout job for row `index`, building it only on a miss. `None`
    /// for a pure divider (its label is a couple of words, cheap enough to
    /// build fresh every frame with no caching at all) or a row naming a
    /// message the transcript no longer holds (shouldn't happen in
    /// practice — `RowModel`'s coverage invariant — but a stale cache
    /// racing a rebuild is cheaper to no-op than to unwrap).
    fn job(
        &mut self,
        index: usize,
        row: Row,
        t: &Transcript,
        gen: &JobGen,
    ) -> Option<egui::text::LayoutJob> {
        if let Some(job) = self.table.jobs.get(&index) {
            return Some(job.clone());
        }
        let built = match row {
            Row::Head { msg, .. } => t.get(msg as usize).map(|m| build_head_job(m, gen)),
            Row::Cont { msg, .. } => t.get(msg as usize).map(|m| build_body_job(m, gen)),
            Row::Flat { msg, .. } => t.get(msg as usize).map(|m| {
                transcript_job(
                    m,
                    &gen.font_id,
                    gen.bold_family.as_ref(),
                    gen.default,
                    gen.weak,
                    &gen.prefs,
                )
            }),
            Row::EventRun { msg, len } => Some(build_run_job(t, msg as usize, len as usize, gen)),
            Row::DayDivider { .. } | Row::UnreadDivider { .. } => None,
        };
        if let Some(job) = &built {
            self.table.jobs.insert(index, job.clone());
        }
        built
    }

    fn retain_jobs(&mut self, first: usize, last: usize) {
        self.table.retain_jobs(first, last);
    }

    fn mentions(&mut self, index: usize, body: &str) -> &MentionSpans {
        self.table.mentions(index, body)
    }

    pub(super) fn total_height(&self) -> f32 {
        self.table.total_height()
    }

    pub(super) fn offset_before(&self, index: usize) -> f32 {
        self.table.offset_before(index)
    }

    pub(super) fn index_at(&self, offset: f32) -> usize {
        self.table.index_at(offset)
    }
}

fn build_head_job(msg: &oxchat_core::transcript::Message, gen: &JobGen) -> egui::text::LayoutJob {
    let base = base_colors_for(gen.default, gen.weak);
    let bold_font = bold_font_for(&gen.font_id, gen.bold_family.as_ref());
    let mut job = egui::text::LayoutJob::default();
    for run in style_head(msg, &base, &gen.prefs) {
        append_run(&mut job, &run, &gen.font_id, &bold_font);
    }
    job_seg(&mut job, "\n", &gen.font_id, gen.default, false);
    for run in style_body(msg, &base, &gen.prefs) {
        append_run(&mut job, &run, &gen.font_id, &bold_font);
    }
    job
}

fn build_body_job(msg: &oxchat_core::transcript::Message, gen: &JobGen) -> egui::text::LayoutJob {
    let base = base_colors_for(gen.default, gen.weak);
    let bold_font = bold_font_for(&gen.font_id, gen.bold_family.as_ref());
    let mut job = egui::text::LayoutJob::default();
    for run in style_body(msg, &base, &gen.prefs) {
        append_run(&mut job, &run, &gen.font_id, &bold_font);
    }
    job
}

fn build_run_job(t: &Transcript, start: usize, len: usize, gen: &JobGen) -> egui::text::LayoutJob {
    let bodies = (start..start + len)
        .filter_map(|i| t.get(i))
        .map(|m| &*m.body);
    let summary = summarize_events(bodies);
    let mut job = egui::text::LayoutJob::default();
    job_seg(&mut job, &summary, &gen.font_id, gen.weak, false);
    job
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// A day divider's label: "Today"/"Yesterday" relative to the viewer's own
/// local day, else "Mon D, YYYY".
/// `today`, not `utc_offset_secs`, is the caller's job to compute — a
/// `SystemTime::now()` syscall plus a `local_day` call, once per frame
/// regardless of how many day dividers are visible, rather than once per
/// divider per frame (the current day cannot change mid-frame). Only the
/// "Mon D, YYYY" fallback allocates; "Today"/"Yesterday" don't need to.
fn day_label(day: i64, today: i64) -> std::borrow::Cow<'static, str> {
    if day == today {
        "Today".into()
    } else if day == today - 1 {
        "Yesterday".into()
    } else {
        let (y, m, d) = oxchat_core::format::civil_from_days(day);
        format!("{} {d}, {y}", MONTHS[(m.clamp(1, 12) - 1) as usize]).into()
    }
}

/// Render a grouped (author-header + continuation + dividers + collapsed
/// event runs) transcript — the `Modern`-density counterpart of
/// [`super::transcript::transcript_scroll`]. See that function's doc
/// comment for the shared virtualization approach; this differs only in
/// what one "row" is.
#[allow(clippy::too_many_arguments)] // scroll geometry + content, all independent
pub fn grouped_transcript_scroll(
    ui: &mut egui::Ui,
    id_salt: &str,
    transcript: &Transcript,
    bold_family: Option<&egui::FontFamily>,
    stick_to_bottom: bool,
    prefs: &RenderPrefs,
    opts: &GroupOpts,
    mut on_nick_click: impl FnMut(&str),
    mut on_nick_menu: impl FnMut(&mut egui::Ui, &str),
    mut on_channel_click: impl FnMut(&str),
    mut on_channel_menu: impl FnMut(&mut egui::Ui, &str),
) {
    let pal = theme::pal(ui);
    // Computed once per frame rather than once per visible day divider —
    // the current day cannot change mid-frame — and threaded down to
    // `day_label` instead of it calling `now_secs()` (a syscall) itself
    // every time it's asked to build a divider's text.
    let today = local_day(now_secs(), opts.utc_offset_secs);
    let cache_id = ui.scope_id().with(id_salt).with("grouped_layout_cache");
    let font_id = crate::fonts::chat_font(ui.style());
    let metrics = RowMetrics::estimate(super::transcript::line_estimate(ui, &font_id));
    let width = ui.available_width();
    let shared: SharedGroupedCache = ui.data_mut(|data| {
        data.get_temp_mut_or_default::<SharedGroupedCache>(cache_id)
            .clone()
    });
    let Ok(mut cache) = shared.lock() else {
        return;
    };
    cache.prepare(transcript, opts, width, metrics, &font_id);
    cache.sync();
    let gen = JobGen::from_ui(ui, prefs, font_id, bold_family);
    cache.sync_jobs(&gen);

    let mut toggle: Option<u64> = None;
    let area = scroll_area(
        ui,
        id_salt,
        stick_to_bottom,
        cache.anchor_shift(stick_to_bottom),
    );
    area.show_viewport(ui, |ui, viewport| {
        cache.set_anchor(viewport);
        let row_count = cache.rows().len();
        let first = cache.index_at((viewport.top() - metrics.head * 2.0).max(0.0));
        let last = cache
            .index_at(viewport.bottom() + metrics.head * 2.0)
            .saturating_add(1)
            .min(row_count);
        let top = cache.offset_before(first);
        ui.add_space(top);
        cache.retain_jobs(first, last);
        let mut rendered_end = top;
        for i in first..last {
            // Copied out of the slice (`Row` is `Copy`), not held as a
            // borrow: `cache.job` right below needs `&mut cache`, which
            // a live borrow of `cache.rows()` itself would forbid.
            let row = cache.rows()[i];
            let job = cache.job(i, row, transcript, &gen);
            let abs = cache.abs(row);
            let mentions = transcript
                .get(row.msg())
                .map_or(&[][..], |msg| cache.mentions(i, &msg.body));
            let height = grouped_transcript_row(
                ui,
                pal,
                row,
                abs,
                transcript,
                job,
                mentions,
                opts,
                prefs,
                today,
                &mut on_nick_click,
                &mut on_nick_menu,
                &mut on_channel_click,
                &mut on_channel_menu,
                &mut toggle,
            );
            let height = height + ui.spacing().item_spacing.y;
            cache.set_height(i, height);
            rendered_end += height;
        }
        ui.add_space((cache.total_height() - rendered_end).max(0.0));
    });
    if let Some(abs) = toggle {
        cache.toggle_expanded(abs);
    }
}

/// One row of a grouped transcript. Mirrors
/// [`super::transcript::transcript_row`]'s nick-hit-testing technique
/// (lay out the galley manually so its cursor positions are available,
/// *then* add it as a `Label`) generalized over [`NickSlot`] — a `Head`
/// row's nick sits at the very start of its own job (`NickSlot::Header`); a
/// `Flat` row's sits where it always has (`NickSlot::Inline`); a `Cont` row
/// draws no nick of its own at all, so it gets a row-wide fallback menu
/// instead — without one, right-clicking the non-first line of a group
/// would open nothing.
#[allow(clippy::too_many_arguments)]
fn grouped_transcript_row(
    ui: &mut egui::Ui,
    pal: theme::Palette,
    row: Row,
    abs: u64,
    transcript: &Transcript,
    job: Option<egui::text::LayoutJob>,
    mentions: &[(usize, usize, String)],
    opts: &GroupOpts,
    prefs: &RenderPrefs,
    today: i64,
    on_nick_click: &mut impl FnMut(&str),
    on_nick_menu: &mut impl FnMut(&mut egui::Ui, &str),
    on_channel_click: &mut impl FnMut(&str),
    on_channel_menu: &mut impl FnMut(&mut egui::Ui, &str),
    toggle: &mut Option<u64>,
) -> f32 {
    match row {
        Row::DayDivider { msg } => {
            let day = transcript
                .get(msg as usize)
                .map_or(0, |m| local_day(m.at, opts.utc_offset_secs));
            day_divider_row(ui, pal, &day_label(day, today))
        }
        Row::UnreadDivider { .. } => unread_divider_row(ui, pal),
        Row::EventRun { .. } => {
            let Some(job) = job else { return 0.0 };
            let resp = ui
                .add(egui::Label::new(job).sense(egui::Sense::click()))
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text("Click to show individually");
            if resp.clicked() {
                *toggle = Some(abs);
            }
            resp.rect.height()
        }
        Row::Head { .. } | Row::Cont { .. } | Row::Flat { .. } => {
            let Some(mut laid) = job else { return 0.0 };
            let msg = transcript.get(row.msg());
            laid.wrap.max_width = ui.available_width();
            laid.halign = egui::Align::LEFT;
            laid.justify = false;
            let galley = ui.fonts_mut(|f| f.layout_job(laid));

            if row.mention() {
                let rect = egui::Rect::from_min_size(ui.cursor().min, galley.size());
                ui.painter().rect_filled(
                    egui::Rect::from_min_size(rect.min, egui::vec2(2.0, rect.height())),
                    0.0,
                    pal.accent,
                );
            }

            // `stable_selectable_label`, not a plain
            // `ui.add(Label::new(galley))`: see its doc comment in
            // `render::transcript` for why a marking on this virtualized,
            // constantly-appending view needs a widget id tied to the
            // message's own stable transcript index rather than egui's
            // (still-positional-underneath) default. The absolute index,
            // like the nick menu's below: `row.msg()` shifts on every
            // front-drop at the scrollback cap.
            let resp = stable_selectable_label(ui, abs as usize, galley.clone());
            copy_selection_on_secondary_click(&resp);

            // Row-wide fallback: a `Cont` row draws no nick of its own, so
            // its whole body opens the same menu a `Head`/`Flat` row's
            // narrow nick rect does.
            if let Some(nick) = msg.and_then(|m| m.source.as_deref()) {
                // `context_menu` takes `&self`, not `self` — no need to
                // clone `resp` (used again below) just to attach it.
                resp.context_menu(|ui| on_nick_menu(ui, nick));
            }

            let slot = match row {
                Row::Head { .. } => Some(NickSlot::Header),
                Row::Flat { .. } => Some(NickSlot::Inline),
                // `Cont` draws no nick of its own; the other variants can't
                // actually reach this arm (the outer match already narrowed
                // to Head/Cont/Flat), so they harmlessly fold into the same
                // "no narrow nick rect" case as `Cont`.
                _ => None,
            };
            if let (Some(slot), Some(m)) = (slot, msg) {
                if let Some((start_chars, nick_len, nick)) = nick_span_for(m, prefs, slot) {
                    // Keyed by the message's own ABSOLUTE index (not the
                    // relative `row.msg()`, which shifts on a front-drop,
                    // and not the ephemeral row index `i`, which shifts
                    // whenever a divider appears/disappears or a run
                    // expands) — a right-click during a busy channel's
                    // scrollback churn must not retarget between opening
                    // the menu and clicking an item in it.
                    nick_hit_test(
                        ui,
                        &galley,
                        resp.rect.min,
                        start_chars,
                        nick_len,
                        abs,
                        nick,
                        on_nick_click,
                        on_nick_menu,
                    );
                }
            }
            if let Some(m) = msg {
                // Same body-relative offset math as Classic density
                // (`body_start_chars`), plus the two grouped-only cases: a
                // `Head` row's body follows its own nick/timestamp line and
                // a newline (`head_prefix_chars`), and a `Cont` row draws no
                // prefix of its own at all.
                let body_start = match row {
                    Row::Head { .. } => head_prefix_chars(m, prefs),
                    Row::Flat { .. } => body_start_chars(m, prefs),
                    _ => 0,
                };
                for (span_index, (start, len, name)) in mentions.iter().enumerate() {
                    channel_hit_test(
                        ui,
                        &galley,
                        resp.rect.min,
                        body_start + *start,
                        *len,
                        (abs, span_index),
                        name,
                        on_channel_click,
                        on_channel_menu,
                    );
                }
            }
            resp.rect.height()
        }
    }
}

/// A muted, left-aligned caption above a hairline — "Today", "Yesterday", a
/// date.
fn day_divider_row(ui: &mut egui::Ui, pal: theme::Palette, label: &str) -> f32 {
    let start = ui.cursor().top();
    ui.add_space(6.0);
    theme::caption(ui, pal, label);
    theme::hairline(ui, pal);
    ui.cursor().top() - start
}

/// An accent-colored twin of [`day_divider_row`] marking where unread
/// content begins.
fn unread_divider_row(ui: &mut egui::Ui, pal: theme::Palette) -> f32 {
    let start = ui.cursor().top();
    ui.add_space(6.0);
    ui.label(
        egui::RichText::new("NEW MESSAGES")
            .small()
            .strong()
            .color(pal.accent),
    );
    let rect = ui.available_rect_before_wrap();
    ui.painter().hline(
        rect.x_range(),
        rect.top(),
        egui::Stroke::new(1.0_f32, pal.accent),
    );
    ui.add_space(1.0);
    ui.cursor().top() - start
}

#[cfg(test)]
mod tests {
    use super::{GroupedLayoutCache, RowMetrics};
    use eframe::egui;
    use oxchat_core::config::TranscriptDensity;
    use oxchat_core::transcript::rows::{GroupOpts, Row};
    use oxchat_core::transcript::{Transcript, MAX_TRANSCRIPT_LINES};

    #[test]
    fn toggling_an_event_run_rebuilds_without_new_traffic() {
        let mut t = Transcript::default();
        t.event(0, "alice has joined #test");
        t.event(1, "bob has joined #test");
        t.event(2, "carol has joined #test");
        let opts = GroupOpts {
            density: TranscriptDensity::Modern,
            utc_offset_secs: 0,
            group_window_secs: 300,
            me_folded: String::new(),
            casemapping: 0,
            unread_mark: None,
        };
        let font = egui::FontId::monospace(12.0);
        let metrics = RowMetrics::estimate(10.0);
        let mut cache = GroupedLayoutCache::default();
        cache.prepare(&t, &opts, 400.0, metrics, &font);
        assert_eq!(cache.rows(), &[Row::EventRun { msg: 0, len: 3 }]);

        // The click, then the next frame: nothing new arrived.
        let abs = cache.abs(cache.rows()[0]);
        cache.toggle_expanded(abs);
        cache.prepare(&t, &opts, 400.0, metrics, &font);
        assert_eq!(cache.rows().len(), 3, "the run should be expanded");

        cache.toggle_expanded(abs);
        cache.prepare(&t, &opts, 400.0, metrics, &font);
        assert_eq!(cache.rows(), &[Row::EventRun { msg: 0, len: 3 }]);
    }

    #[test]
    fn a_front_drop_keeps_the_measured_heights_of_surviving_rows() {
        use std::collections::HashMap;
        let opts = GroupOpts {
            density: TranscriptDensity::Modern,
            utc_offset_secs: 0,
            group_window_secs: 300,
            me_folded: String::new(),
            casemapping: 0,
            unread_mark: None,
        };
        let font = egui::FontId::monospace(12.0);
        let metrics = RowMetrics::estimate(10.0);
        let mut t = Transcript::default();
        let push = |t: &mut Transcript, i: i64| {
            let nick = if (i / 3) % 2 == 0 { "alice" } else { "bob" };
            t.chat(i, nick, "hi");
        };
        for i in 0..MAX_TRANSCRIPT_LINES as i64 {
            push(&mut t, i);
        }
        let mut cache = GroupedLayoutCache::default();
        cache.prepare(&t, &opts, 400.0, metrics, &font);
        // "measure" every row: a height no estimate produces, keyed by what
        // the row draws rather than where it is
        let mut measured = HashMap::new();
        for i in 0..cache.rows().len() {
            let row = cache.rows()[i];
            let height = 1000.0 + i as f32;
            cache.set_height(i, height);
            measured.insert((cache.abs(row), super::row_kind(row)), height);
        }

        push(&mut t, MAX_TRANSCRIPT_LINES as i64);
        assert_eq!(t.dropped(), 1);
        cache.prepare(&t, &opts, 400.0, metrics, &font);

        assert_eq!(cache.table.heights.len(), cache.rows().len());
        let mut estimated = 0;
        for (i, &row) in cache.rows().iter().enumerate() {
            match measured.get(&(cache.abs(row), super::row_kind(row))) {
                Some(&height) if cache.table.heights[i] == height => {}
                _ => estimated += 1,
            }
        }
        // the two rows left of the group the drop cut into, and the last
        // group's three, which the new message joined
        assert_eq!(estimated, 5, "rows that lost their measured height");
    }
}

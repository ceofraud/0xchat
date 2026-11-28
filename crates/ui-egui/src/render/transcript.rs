//! egui rendering of mIRC-formatted text: turns
//! `oxchat_core::format`'s framework-agnostic [`StyledRun`]s into egui
//! `LayoutJob`s, plus a variable-height virtualized transcript scroll view.
//!
//! [`StyledRun`]: oxchat_core::format::StyledRun

use eframe::egui;
use oxchat_core::format::{
    body_start_chars, channel_mentions, nick_span, runs_from_mirc, style_message, BaseColors,
    RenderPrefs, StyledRun,
};
use oxchat_core::transcript::{Message, Transcript};

use std::collections::HashMap;

use crate::theme::{c32, rgb_of};

/// Channel-link hit-test spans in rendered-character coordinates. The owned
/// channel name is deliberately retained with the layout cache: constructing
/// it requires stripping mIRC control codes and scanning the message body.
pub(super) type MentionSpans = Vec<(usize, usize, String)>;

/// How many rows either side of the viewport keep their cached layout job,
/// so a small scroll does not rebuild the rows it just left. `pub(super)`:
/// `render::grouped`'s cache uses the exact same slack for the exact same
/// reason, so it shares this constant rather than a second copy of it.
pub(super) const JOB_CACHE_SLACK: usize = 32;

/// A shared handle to one transcript's [`TranscriptLayoutCache`].
///
/// Held in egui's temp data behind an `Arc<Mutex<_>>` rather than by value:
/// `Memory::data`'s `get_temp` hands back a *clone*, so storing the cache
/// directly meant copying the whole height table -- up to
/// `MAX_TRANSCRIPT_LINES` floats -- out of the map and moving it back in on
/// every frame, for every visible transcript. Sharing the handle makes that
/// a refcount bump. The lock is only ever taken by the frame currently
/// drawing this transcript, so it is never contended.
type SharedLayoutCache = std::sync::Arc<std::sync::Mutex<TranscriptLayoutCache>>;

/// The height/prefix-sum/job-cache machinery shared by both transcript
/// renderers: this module's own [`TranscriptLayoutCache`] and
/// `render::grouped`'s `GroupedLayoutCache`. Row-index-keyed generically —
/// a message index here, a row-model index there — so both renderers can
/// hold one of these instead of a hand-duplicated twin. What differs
/// between them (how a row's *content* is built, and when the row count
/// itself must be recomputed) stays on each renderer's own `prepare`/`job`;
/// this only owns the incremental prefix sum and the bounded job cache.
#[derive(Default)]
pub(super) struct HeightTable {
    pub(super) width: f32,
    pub(super) heights: Vec<f32>,
    /// Running sum of `heights`, maintained incrementally so the bottom
    /// spacer costs nothing to compute.
    total: f32,
    /// `prefix[i] == heights[..i].sum()`, so `prefix.len() == heights.len() + 1`.
    /// Turns "where does row `i` start" and "which row is at `y`" into an
    /// index and a binary search; they used to be linear scans over the
    /// whole transcript, run four times per frame.
    prefix: Vec<f32>,
    /// `prefix` no longer matches `heights` and must be rebuilt before use.
    pub(super) prefix_dirty: bool,
    /// Built layout jobs, keyed by row index. A `Message` never changes
    /// once pushed, so re-deriving styled runs every frame is pure waste
    /// (~11 allocations per visible row, 60x/sec, for identical text).
    /// Only rows in (or just outside) the viewport are kept; see
    /// [`HeightTable::retain_jobs`].
    pub(super) jobs: HashMap<usize, egui::text::LayoutJob>,
    /// Channel-link hit-test spans, keyed by the same row index as `jobs`.
    /// Unlike a layout job they do not depend on theme or font inputs, but
    /// they do move with a front-drop and must stay bounded with the jobs.
    pub(super) mentions: HashMap<usize, MentionSpans>,
    /// Everything a built job depends on besides the message itself. When
    /// this changes — a theme switch, a font size, timestamps toggled — every
    /// cached job is stale and the map is dropped.
    job_gen: Option<JobGen>,
    /// The chat font last used to measure `heights`. A change (the Settings
    /// dialog's chat font/size picker) invalidates every measured height the
    /// same way a width change does — the old heights were measured in a
    /// font with different metrics and no longer mean anything.
    pub(super) font: Option<egui::FontId>,
    /// The row the scroll position is pinned to between frames, and where
    /// it sat last frame — see [`anchored_offset`].
    anchor: Option<ScrollAnchor>,
}

/// Which row of a transcript a scroll position is pinned to, in
/// coordinates that survive the scrollback cap.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct AnchorKey {
    /// `Transcript::dropped() + relative index`: the message's absolute,
    /// never-reused position. A plain relative index would name a
    /// different message the moment the cap drops one off the front, which
    /// is the exact event this whole mechanism exists to survive.
    pub(super) abs: u64,
    /// Which of that message's rows, for a renderer that draws more than
    /// one of them: Modern's day/unread dividers carry the index of the
    /// message they sit above, so a message and its divider share an
    /// `abs`. Always 0 in Classic, where a message is exactly one row.
    pub(super) kind: u8,
}

/// Where the row at the top of the viewport sat the last time this
/// transcript was laid out.
#[derive(Clone, Copy)]
pub(super) struct ScrollAnchor {
    pub(super) key: AnchorKey,
    /// That row's start offset, in the content coordinates of the frame
    /// that recorded it.
    pub(super) pos: f32,
    /// The viewport was against the bottom of the content. egui's own
    /// `stick_to_bottom` owns the offset in that state — it re-pins it
    /// after the content has been laid out — so a correction has to stay
    /// out of its way rather than tug the newest line below the fold for
    /// the frame it arrives on. See `TranscriptLayoutCache::anchor_shift`.
    pub(super) at_end: bool,
}

impl HeightTable {
    /// Recompute `prefix` and `total` if a height changed since the last
    /// rebuild. In the steady state -- no new messages, no resize, no
    /// newly measured rows -- this does nothing at all.
    pub(super) fn sync(&mut self) {
        if !self.prefix_dirty {
            return;
        }
        self.prefix.clear();
        self.prefix.reserve(self.heights.len() + 1);
        let mut acc = 0.0;
        self.prefix.push(acc);
        for h in &self.heights {
            acc += h;
            self.prefix.push(acc);
        }
        self.total = acc;
        self.prefix_dirty = false;
    }

    /// Record a row's measured height. Keeps `total` exact so the bottom
    /// spacer stays correct within the same frame the row was measured,
    /// and only invalidates `prefix` when the value actually moved.
    pub(super) fn set_height(&mut self, index: usize, height: f32) {
        let Some(slot) = self.heights.get_mut(index) else {
            return;
        };
        if (*slot - height).abs() <= f32::EPSILON {
            return;
        }
        self.total += height - *slot;
        *slot = height;
        self.prefix_dirty = true;
    }

    /// Drop every cached job if any of their shared inputs changed.
    pub(super) fn sync_jobs(&mut self, gen: &JobGen) {
        if self.job_gen.as_ref() != Some(gen) {
            self.jobs.clear();
            self.job_gen = Some(gen.clone());
        }
    }

    /// Keep only the rows still near the viewport.
    ///
    /// Keyed by row index, the map would otherwise accumulate an entry for
    /// every row the user has ever scrolled past — the whole
    /// `MAX_TRANSCRIPT_LINES` scrollback, each holding its own text.
    pub(super) fn retain_jobs(&mut self, first: usize, last: usize) {
        if self.jobs.len() <= last.saturating_sub(first) + JOB_CACHE_SLACK * 2 {
            return;
        }
        let lo = first.saturating_sub(JOB_CACHE_SLACK);
        let hi = last.saturating_add(JOB_CACHE_SLACK);
        self.jobs.retain(|&i, _| i >= lo && i <= hi);
        self.mentions.retain(|&i, _| i >= lo && i <= hi);
    }

    /// Re-index the table after `n` rows fell off the front: row `i` now
    /// holds what row `i + n` used to.
    ///
    /// The heights and jobs that survive are still exactly right — they
    /// only moved — so they move with it rather than being thrown away and
    /// re-estimated. That matters for more than the wasted remeasuring:
    /// past [`MAX_TRANSCRIPT_LINES`] a busy channel drops an entry for
    /// every message it gains, so re-estimating on a drop meant the whole
    /// content column collapsing to one-line rows and springing back
    /// several times a minute, dragging the scroll position with it.
    ///
    /// [`MAX_TRANSCRIPT_LINES`]: oxchat_core::transcript::MAX_TRANSCRIPT_LINES
    pub(super) fn shift_front(&mut self, n: usize) {
        self.replace_front(n, &[]);
    }

    /// [`HeightTable::shift_front`] by `removed` rows, then put new rows,
    /// with the unmeasured heights in `fresh`, in front: what a `Modern`
    /// transcript needs when a front-drop also rebuilt the rows the drop
    /// cut into.
    pub(super) fn replace_front(&mut self, removed: usize, fresh: &[f32]) {
        if removed >= self.heights.len() {
            self.heights.clear();
            self.jobs.clear();
            self.mentions.clear();
        } else {
            self.heights.drain(..removed);
            // Rebuilt rather than mutated in place: the keys all move at
            // once, and a `HashMap` has no way to re-key without one.
            // Bounded by [`HeightTable::retain_jobs`] to the viewport plus
            // its slack, not by the transcript length.
            let rekey = |i: usize| Some(i.checked_sub(removed)? + fresh.len());
            self.jobs = std::mem::take(&mut self.jobs)
                .into_iter()
                .filter_map(|(i, job)| Some((rekey(i)?, job)))
                .collect();
            self.mentions = std::mem::take(&mut self.mentions)
                .into_iter()
                .filter_map(|(i, spans)| Some((rekey(i)?, spans)))
                .collect();
        }
        self.heights.splice(..0, fresh.iter().copied());
        self.prefix_dirty = true;
    }

    /// Channel mentions are immutable for a message, just like its layout
    /// job. Cache them with the visible row instead of stripping and scanning
    /// the same body on every unchanged frame.
    pub(super) fn mentions(&mut self, index: usize, body: &str) -> &MentionSpans {
        self.mentions
            .entry(index)
            .or_insert_with(|| channel_mentions(body))
    }

    /// Pin `index` — the row at the top of the viewport — where it sits in
    /// the geometry the current frame is being laid out with, so the next
    /// frame can put it back under the same pixel. Requires the `prefix`
    /// the frame was laid out with, i.e. before a [`HeightTable::sync`]
    /// folds in the heights that frame is about to measure.
    pub(super) fn set_anchor(&mut self, key: AnchorKey, index: usize, at_end: bool) {
        let pos = self.offset_before(index);
        self.anchor = Some(ScrollAnchor { key, pos, at_end });
    }

    pub(super) fn anchor(&self) -> Option<ScrollAnchor> {
        self.anchor
    }

    /// Forget the anchor: it names a message in a transcript this table no
    /// longer describes.
    pub(super) fn clear_anchor(&mut self) {
        self.anchor = None;
    }

    /// How far the anchored row has moved, now that it is row `index`.
    /// Requires a [`HeightTable::sync`].
    pub(super) fn anchor_shift(&self, index: usize) -> f32 {
        self.anchor
            .map_or(0.0, |anchor| self.offset_before(index) - anchor.pos)
    }

    pub(super) fn total_height(&self) -> f32 {
        self.total
    }

    /// Where row `index` starts. Requires a [`HeightTable::sync`].
    pub(super) fn offset_before(&self, index: usize) -> f32 {
        self.prefix
            .get(index.min(self.heights.len()))
            .copied()
            .unwrap_or(0.0)
    }

    /// The first row whose bottom edge reaches `offset`, or `heights.len()`
    /// when `offset` is past the end. Requires a [`HeightTable::sync`].
    pub(super) fn index_at(&self, offset: f32) -> usize {
        self.prefix
            .partition_point(|&y| y < offset)
            .saturating_sub(1)
    }
}

/// The estimated height of a one-line transcript row: the chat font's row
/// height plus item spacing, rounded to whole physical pixels. egui snaps
/// a scroll area's content to the pixel grid, so a content column built
/// from fractional estimates (font row heights are fractional since egui
/// 0.33) makes text under a held scroll position step by a fraction of a
/// pixel every time the scrollback cap drops a row.
///
/// `pub(super)`: `render::grouped` derives its own row estimates from it.
pub(super) fn line_estimate(ui: &egui::Ui, font_id: &egui::FontId) -> f32 {
    use egui::emath::GuiRounding as _;
    (ui.fonts_mut(|f| f.row_height(font_id)) + ui.spacing().item_spacing.y)
        .round_to_pixels(ui.pixels_per_point())
}

/// The scroll offset that keeps a transcript's visible text where it is,
/// given how far the row at the top of the viewport moved (`shift`) since
/// the frame that anchored it. `None` when nothing needs correcting.
///
/// Both renderers virtualize into a content column whose coordinates start
/// at the *first message the transcript still holds*, and egui's scroll
/// offset is in those same coordinates — so anything that changes the
/// height of content above the viewport slides text under the reader
/// without egui noticing. Two things do this constantly, exactly when a
/// reader has likely scrolled up on purpose (a busy channel): the
/// scrollback cap dropping a row off the front, and an estimated row
/// height being measured for real as it scrolls into range. Adding the
/// shift back keeps the anchored row under the same pixel it was on last frame.
pub(super) fn anchored_offset(ui: &egui::Ui, id_salt: &str, shift: f32) -> Option<f32> {
    // below half a pixel there's nothing to see, and forcing the offset
    // would fight egui's own scrolling (scroll_to_me, a kinetic fling)
    if shift.abs() < 0.5 {
        return None;
    }
    // same id ScrollArea::begin derives from this salt; read before the
    // area runs and from state (not last frame's viewport) to include
    // whatever the user's own wheel/drag did
    let id = ui.make_persistent_id(egui::IdSalt::new(id_salt));
    let offset = egui::scroll_area::State::load(ui.ctx(), id)?
        .clamped_offset()
        .y;
    Some((offset + shift).max(0.0))
}

/// Per-tab row-height estimates used to keep wrapped transcripts virtualized.
///
/// The estimates live in egui's temporary data map (rather than the core
/// transcript) because wrapping is a frontend concern. Rows that enter the
/// viewport are measured precisely; unseen rows use the current monospace
/// line height until they are visited.
#[derive(Default)]
pub(super) struct TranscriptLayoutCache {
    total_ever: u64,
    dropped: u64,
    table: HeightTable,
}

/// The inputs, other than the message, that decide what a row's layout job
/// looks like. Compared as a whole rather than tracked individually: a job is
/// either still valid for all of them or must be rebuilt.
///
/// `pub(super)`: `render::grouped`'s own layout cache keys its jobs by the
/// exact same inputs (a theme switch or a timestamp toggle invalidates a
/// grouped transcript's cached jobs for the same reason it invalidates a
/// Classic one's), so it builds and compares this type directly rather than
/// a hand-duplicated twin that could drift out of sync with it.
#[derive(Clone, PartialEq)]
pub(super) struct JobGen {
    pub(super) prefs: RenderPrefs,
    pub(super) font_id: egui::FontId,
    pub(super) bold_family: Option<egui::FontFamily>,
    pub(super) default: egui::Color32,
    pub(super) weak: egui::Color32,
}

impl JobGen {
    pub(super) fn from_ui(
        ui: &egui::Ui,
        prefs: &RenderPrefs,
        font_id: egui::FontId,
        bold_family: Option<&egui::FontFamily>,
    ) -> Self {
        Self {
            prefs: *prefs,
            font_id,
            bold_family: bold_family.cloned(),
            default: ui.visuals().text_color(),
            weak: ui.visuals().weak_text_color(),
        }
    }
}

/// Both layouts use the same scroll anchoring and stick-to-bottom policy.
pub(super) fn scroll_area(
    ui: &egui::Ui,
    id_salt: &str,
    stick_to_bottom: bool,
    shift: Option<f32>,
) -> egui::ScrollArea {
    let mut area = egui::ScrollArea::vertical()
        .id_salt(id_salt)
        .auto_shrink([false, false])
        .stick_to_bottom(stick_to_bottom);
    if let Some(offset) = shift.and_then(|shift| anchored_offset(ui, id_salt, shift)) {
        area = area.vertical_scroll_offset(offset);
    }
    area
}

impl TranscriptLayoutCache {
    pub(super) fn prepare(
        &mut self,
        transcript: &Transcript,
        width: f32,
        estimate: f32,
        font: &egui::FontId,
    ) {
        let len = transcript.len();
        // A different transcript now rendering under this id (a tab closed
        // and its slot got reused): `total_ever` only grows for any one
        // transcript, so a smaller one is a different one, and nothing
        // cached here — the scroll anchor included — describes it.
        let different = self.total_ever > transcript.total_ever();
        let reset = self.table.width == 0.0
            || (self.table.width - width).abs() > 1.0
            || different
            // A different font (or size) gives every row a different
            // measured height, chat-font/size change in Settings.
            || self.table.font.as_ref() != Some(font);
        // Measured before anything below touches `heights`, so a drain that
        // happens to land on exactly `len` still counts as a change.
        let before = self.table.heights.len();
        if reset {
            self.table.heights.clear();
            self.table.jobs.clear();
            self.table.mentions.clear();
        } else if transcript.dropped() > self.dropped {
            // The scrollback cap dropped entries off the front, so every
            // row index now names a message that many places earlier. The
            // heights and jobs themselves are still good, they just belong
            // to lower indices now: shift them rather than re-estimating
            // the whole transcript, which is what this used to do and what
            // made a full channel's scroll position collapse toward the
            // bottom on every single incoming message.
            let dropped = (transcript.dropped() - self.dropped) as usize;
            self.table.shift_front(dropped);
        }
        if different {
            self.table.clear_anchor();
        }
        if self.table.heights.len() > len {
            let remove = self.table.heights.len() - len;
            self.table.heights.drain(..remove);
        }
        self.table.heights.resize(len, estimate);
        self.total_ever = transcript.total_ever();
        self.dropped = transcript.dropped();
        self.table.width = width;
        self.table.font = Some(font.clone());
        if reset || before != len {
            self.table.prefix_dirty = true;
        }
    }

    /// How far the anchored row has moved since the frame that recorded it
    /// — what [`anchored_offset`] corrects for. `None` when there is
    /// nothing to correct: no anchor yet, or the viewport was against the
    /// bottom of a `stick_to_bottom` area, where egui pins the offset
    /// itself and a correction would only fight it for a frame.
    fn anchor_shift(&self, transcript: &Transcript, stick_to_bottom: bool) -> Option<f32> {
        let anchor = self.table.anchor()?;
        if anchor.at_end && stick_to_bottom {
            return None;
        }
        // Absolute index back to a row index. Saturating: a drop can
        // swallow the anchored message itself, and then the oldest message
        // the transcript still holds is the closest thing left to it.
        let index = (anchor.key.abs.saturating_sub(transcript.dropped()) as usize)
            .min(self.table.heights.len());
        Some(self.table.anchor_shift(index))
    }

    /// Pin the row at the top of `viewport` — see
    /// [`HeightTable::set_anchor`], which this must be called before this
    /// frame measures anything.
    fn set_anchor(&mut self, transcript: &Transcript, viewport: egui::Rect) {
        let index = self.table.index_at(viewport.top());
        let key = AnchorKey {
            abs: transcript.dropped() + index as u64,
            kind: 0,
        };
        // Within a pixel of the bottom counts as "at the bottom": that is
        // the state egui's own `stick_to_bottom` is in, and the content is
        // a spacer plus rows whose total is `total_height` by construction.
        let at_end = viewport.bottom() >= self.table.total_height() - 1.0;
        self.table.set_anchor(key, index, at_end);
    }

    pub(super) fn sync(&mut self) {
        self.table.sync();
    }

    pub(super) fn set_height(&mut self, index: usize, height: f32) {
        self.table.set_height(index, height);
    }

    fn sync_jobs(&mut self, gen: &JobGen) {
        self.table.sync_jobs(gen);
    }

    /// The layout job for row `index`, building it only on a miss.
    fn job(&mut self, index: usize, msg: &Message, gen: &JobGen) -> &egui::text::LayoutJob {
        self.table.jobs.entry(index).or_insert_with(|| {
            transcript_job(
                msg,
                &gen.font_id,
                gen.bold_family.as_ref(),
                gen.default,
                gen.weak,
                &gen.prefs,
            )
        })
    }

    fn retain_jobs(&mut self, first: usize, last: usize) {
        self.table.retain_jobs(first, last);
    }

    fn mentions(&mut self, index: usize, msg: &Message) -> &MentionSpans {
        self.table.mentions(index, &msg.body)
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

/// The bold twin of `font_id` at the same size, if a bold family is
/// registered. `pub(super)`: `render::grouped`'s author-header/body/run
/// jobs derive their bold font the exact same way, so it shares this
/// rather than a second copy.
pub(super) fn bold_font_for(
    font_id: &egui::FontId,
    bold_family: Option<&egui::FontFamily>,
) -> Option<egui::FontId> {
    bold_family.map(|f| egui::FontId::new(font_id.size, f.clone()))
}

/// [`BaseColors`] built from the resolved default/weak text colors.
/// `pub(super)`: `render::grouped`'s author-header/body jobs derive it the
/// exact same way, so it shares this rather than a second copy.
pub(super) fn base_colors_for(default: egui::Color32, weak: egui::Color32) -> BaseColors {
    BaseColors {
        default: rgb_of(default),
        weak: rgb_of(weak),
    }
}

/// Append `text` to `job`, honoring mIRC formatting codes: bold (via the
/// bold font family when available), colors from the mIRC palette,
/// underline and italic. `base` is the color codes reset to / start from.
pub fn append_mirc_formatted(
    job: &mut egui::text::LayoutJob,
    text: &str,
    font_id: &egui::FontId,
    bold_family: Option<&egui::FontFamily>,
    base: egui::Color32,
    dark: bool,
    base_italics: bool,
) {
    let bold_font = bold_font_for(font_id, bold_family);
    for run in runs_from_mirc(text, rgb_of(base), dark, base_italics) {
        append_run(job, &run, font_id, &bold_font);
    }
}

/// Append one colored monospace segment to a transcript layout job.
pub fn job_seg(
    job: &mut egui::text::LayoutJob,
    text: &str,
    font_id: &egui::FontId,
    color: egui::Color32,
    italics: bool,
) {
    job.append(
        text,
        0.0,
        egui::TextFormat {
            font_id: font_id.clone(),
            color,
            italics,
            ..Default::default()
        },
    );
}

/// `pub(super)`, not private: `render::grouped`'s author-header/body jobs
/// build on the exact same run-to-`TextFormat` mapping as this module's own
/// `transcript_job`, so a mIRC color/bold/underline rendering fix can never
/// apply to one density and not the other.
pub(super) fn append_run(
    job: &mut egui::text::LayoutJob,
    run: &StyledRun,
    font_id: &egui::FontId,
    bold_font: &Option<egui::FontId>,
) {
    let f = match bold_font {
        Some(bf) if run.bold => bf,
        _ => font_id,
    };
    let color = c32(run.color);
    job.append(
        &run.text,
        0.0,
        egui::TextFormat {
            font_id: f.clone(),
            color,
            background: run.bg.map_or(egui::Color32::TRANSPARENT, c32),
            italics: run.italic,
            underline: if run.underline {
                egui::Stroke::new(1.0_f32, color)
            } else {
                egui::Stroke::NONE
            },
            ..Default::default()
        },
    );
}

/// Build the mIRC-style layout job for one transcript message.
///
/// The styling decision itself lives in `oxchat_core::format::style_message`
/// so every frontend renders a message the same way; this only maps the
/// resulting [`StyledRun`]s onto egui's text layout.
pub fn transcript_job(
    msg: &Message,
    font_id: &egui::FontId,
    bold_family: Option<&egui::FontFamily>,
    default: egui::Color32,
    weak: egui::Color32,
    prefs: &RenderPrefs,
) -> egui::text::LayoutJob {
    let base = base_colors_for(default, weak);
    let bold_font = bold_font_for(font_id, bold_family);
    let mut job = egui::text::LayoutJob::default();
    for run in style_message(msg, &base, prefs) {
        append_run(&mut job, &run, font_id, &bold_font);
    }
    job
}

/// Render one line of plain mIRC-formatted text that is not a transcript
/// message — the MOTD, which the server sends as a block of decorated text
/// rather than as conversation.
pub fn mirc_text_line(ui: &mut egui::Ui, text: &str, bold_family: Option<&egui::FontFamily>) {
    let font_id = crate::fonts::chat_font(ui.style());
    let dark = ui.visuals().dark_mode;
    let base = ui.visuals().text_color();
    let mut job = egui::text::LayoutJob::default();
    append_mirc_formatted(&mut job, text, &font_id, bold_family, base, dark, false);
    ui.label(job);
}

/// Render a wrapping transcript. Entries carry a structured layout job, so
/// egui can wrap at word boundaries without losing mIRC styling or nickname
/// hit targets. A transcript is capped at 5,000 entries by the core layer.
#[allow(clippy::too_many_arguments)] // scroll geometry + content, all independent
pub fn transcript_scroll(
    ui: &mut egui::Ui,
    id_salt: &str,
    transcript: &Transcript,
    bold_family: Option<&egui::FontFamily>,
    stick_to_bottom: bool,
    prefs: &RenderPrefs,
    mut on_nick_click: impl FnMut(&str),
    mut on_nick_menu: impl FnMut(&mut egui::Ui, &str),
    mut on_channel_click: impl FnMut(&str),
    mut on_channel_menu: impl FnMut(&mut egui::Ui, &str),
) {
    let cache_id = ui.scope_id().with(id_salt).with("transcript_layout_cache");
    let font_id = crate::fonts::chat_font(ui.style());
    let row_estimate = line_estimate(ui, &font_id);
    let width = ui.available_width();
    // Cloning the handle, not the table -- see [`SharedLayoutCache`]. The
    // entry is created on this transcript's first frame and reused after.
    let shared: SharedLayoutCache = ui.data_mut(|data| {
        data.get_temp_mut_or_default::<SharedLayoutCache>(cache_id)
            .clone()
    });
    let Ok(mut cache) = shared.lock() else {
        // A previous frame panicked while holding the lock. The heights are
        // only a scroll optimisation, so drawing nothing here would be worse
        // than the poisoned data; bail out rather than propagate the panic.
        return;
    };
    cache.prepare(transcript, width, row_estimate, &font_id);
    cache.sync();
    let gen = JobGen::from_ui(ui, prefs, font_id, bold_family);
    cache.sync_jobs(&gen);

    let area = scroll_area(
        ui,
        id_salt,
        stick_to_bottom,
        cache.anchor_shift(transcript, stick_to_bottom),
    );
    area.show_viewport(ui, |ui, viewport| {
        // Before a single row below it is measured, so the anchor
        // describes the geometry this frame is actually laid out with.
        cache.set_anchor(transcript, viewport);
        // A small buffer above and below avoids visibly popping rows
        // while the user scrolls into text whose first measurement wraps.
        let first = cache.index_at((viewport.top() - row_estimate * 2.0).max(0.0));
        let last = cache
            .index_at(viewport.bottom() + row_estimate * 2.0)
            .saturating_add(1)
            .min(transcript.len());
        let top = cache.offset_before(first);
        ui.add_space(top);
        cache.retain_jobs(first, last);
        // Accumulated from the heights measured just below rather than
        // read back out of `prefix`: the rows being drawn are exactly
        // the ones whose heights change, so this stays correct within
        // the frame without rebuilding the prefix sums mid-render.
        let mut rendered_end = top;
        // Widget ids and markings are keyed by the message's ABSOLUTE
        // index: at the scrollback cap every arrival drops one from the
        // front, and a relative `i` would then point an open context menu
        // (or a marked range) at the neighbouring message.
        let first_abs = transcript.dropped() as usize;
        for (i, msg) in transcript
            .iter()
            .enumerate()
            .skip(first)
            .take(last.saturating_sub(first))
        {
            // Cloned, not rebuilt: `Label` consumes the job, and a
            // clone of the finished layout is two allocations against
            // the eleven that deriving it from scratch costs.
            let job = cache.job(i, msg, &gen).clone();
            let mentions = cache.mentions(i, msg);
            let height = transcript_row(
                ui,
                first_abs + i,
                msg,
                job,
                mentions,
                prefs,
                &mut on_nick_click,
                &mut on_nick_menu,
                &mut on_channel_click,
                &mut on_channel_menu,
            );
            let height = height + ui.spacing().item_spacing.y;
            cache.set_height(i, height);
            rendered_end += height;
        }
        ui.add_space((cache.total_height() - rendered_end).max(0.0));
    });
}

/// One wrapping transcript entry. The nickname's click region is derived
/// from the laid-out galley's own cursor positions
/// (`Galley::pos_from_ccursor`) rather than a fixed character advance width,
/// so this is correct for a proportional chat font too — not just a
/// monospaced one — and also handles a nick pushed onto a wrapped second
/// visual line, which a fixed-advance calculation could never get right.
#[allow(clippy::too_many_arguments)] // one nick callback pair, one channel callback
fn transcript_row(
    ui: &mut egui::Ui,
    row_index: usize,
    msg: &Message,
    mut job: egui::text::LayoutJob,
    mentions: &[(usize, usize, String)],
    prefs: &RenderPrefs,
    on_nick_click: &mut impl FnMut(&str),
    on_nick_menu: &mut impl FnMut(&mut egui::Ui, &str),
    on_channel_click: &mut impl FnMut(&str),
    on_channel_menu: &mut impl FnMut(&mut egui::Ui, &str),
) -> f32 {
    // Replicates what `Label::new(job).wrap()` would set up internally
    // (`egui::widgets::label::Label::layout_in_ui`, the non-wrapping-layout
    // branch, which this plain top-down `Ui` always takes) — laying the job
    // out here rather than leaving it to `Label` means the resulting galley
    // is available for the nick-click math below, at no extra shaping cost:
    // `Fonts::layout_job` memoizes by content, so `Label::new(galley)` below
    // reuses this exact result instead of laying the job out a second time.
    job.wrap.max_width = ui.available_width();
    job.halign = egui::Align::LEFT;
    job.justify = false;
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    // `Label::new` accepts the galley directly (`impl From<Arc<Galley>> for
    // WidgetText`); passing it a pre-built galley skips layout but keeps
    // every other `Label` behavior (text selection, elision-hover, widget
    // info) exactly as it was for the plain-`LayoutJob` form this replaces.
    //
    // `stable_selectable_label`, not a plain `ui.add(Label::new(galley))`:
    // see its own doc comment for why this row's marking-and-copy behavior
    // depends on a widget id tied to `row_index` rather than egui's own
    // default (which turns out to still be positional even behind
    // `push_id` — see that comment for the full story).
    let resp = stable_selectable_label(ui, row_index, galley.clone());
    copy_selection_on_secondary_click(&resp);
    if let Some((start_chars, nick_len, nick)) = nick_span(msg, prefs) {
        nick_hit_test(
            ui,
            &galley,
            resp.rect.min,
            start_chars,
            nick_len,
            row_index,
            nick,
            on_nick_click,
            on_nick_menu,
        );
    }
    let body_start = body_start_chars(msg, prefs);
    for (span_index, (start, len, name)) in mentions.iter().enumerate() {
        channel_hit_test(
            ui,
            &galley,
            resp.rect.min,
            body_start + *start,
            *len,
            (row_index, span_index),
            name,
            on_channel_click,
            on_channel_menu,
        );
    }
    resp.rect.height()
}

/// A selectable text label, like `ui.add(Label::new(galley))`, except it
/// fixes two things a plain `Label` gets wrong here: its widget id, and a
/// record of what's marked.
///
/// **The id.** `ui.make_persistent_id(row_index)` via [`egui::Ui::interact`],
/// not egui's default auto-id — this transcript is virtualized (only the
/// visible slice is ever added to the `Ui`) and egui's auto-ids are
/// *positional*, so as the window slides one id would mean a different
/// message. [`egui::Ui::push_id`] does **not** fix this either:
/// `Ui::new_child` still folds in the positional auto-id salt, so a
/// `push_id`'d row id drifts every pass too. `Ui::interact` is the one
/// entry point that skips that counter, hence this hand-reimplements the
/// relevant slice of `Label::ui` rather than bolting an id onto `Label`.
///
/// **The marking.** [`track_marking`] keeps its own record of what's
/// marked (anchor/head as row+char-index pairs) rather than reading
/// egui's `LabelSelectionState`: that state collapses to a bare caret on
/// *any* pointer press (not just left-click) before caller-side click
/// handling runs, so a right-click's "copy" would grab the whole line
/// (egui treats an empty range as "copy everything"). Suppressing the
/// collapse from outside doesn't work (`is_pointer_button_down_on` is
/// already true by begin_pass), so tracking the marking ourselves
/// sidesteps it — egui still paints the highlight, just doesn't own the
/// selection state we read from.
///
/// `pub(super)`: shared with `render::grouped`'s row renderer.
pub(super) fn stable_selectable_label(
    ui: &mut egui::Ui,
    row_index: usize,
    galley: std::sync::Arc<egui::Galley>,
) -> egui::Response {
    let id = ui.make_persistent_id(row_index);
    let rect = egui::Rect::from_min_size(ui.cursor().min, galley.size());
    ui.advance_cursor_after_rect(rect);
    let resp = ui.interact(rect, id, egui::Sense::click_and_drag());
    track_marking(ui, &resp, row_index, &galley, rect.min);
    // Mirrors the non-interactive, unfocused case of `Label::ui`'s own
    // `response_color`/`underline` — the only case a transcript row's
    // `Label::new(galley)` (no explicit `.sense(...)`, so never
    // `interactive`) ever actually hit.
    let color = ui.style().visuals.text_color();
    let underline = if resp.has_focus() || resp.highlighted() {
        egui::Stroke::new(1.0_f32, color)
    } else {
        egui::Stroke::NONE
    };
    egui::text_selection::LabelSelectionState::label_text_selection(
        ui, &resp, rect.min, galley, color, underline,
    );
    resp
}

/// One end of a marking: which transcript row, and how many characters into
/// that row's rendered text. Ordered the way a reader would read them.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct MarkEnd {
    row: usize,
    chars: usize,
}

/// A marking in progress or already made, in this crate's own terms — see
/// [`stable_selectable_label`] for why egui's own copy of this can't be
/// used. `owner` is the id of the `Ui` the rows were built in, so a marking
/// made in one transcript is never resolved against another's rows (each
/// scroll area has its own, and row indices only mean anything within one).
#[derive(Clone, Copy)]
struct Marking {
    owner: egui::Id,
    anchor: MarkEnd,
    head: MarkEnd,
}

impl Marking {
    /// The two ends in reading order, or `None` when they coincide — a bare
    /// caret from a plain click, which marks nothing.
    fn span(&self) -> Option<(MarkEnd, MarkEnd)> {
        (self.anchor != self.head).then(|| {
            if self.anchor <= self.head {
                (self.anchor, self.head)
            } else {
                (self.head, self.anchor)
            }
        })
    }
}

/// Follow the primary button to keep [`Marking`] current, and contribute
/// this row's share of the marked text to the scratch buffer that
/// [`register_marking_passes`]'s end-of-pass hook commits.
///
/// Rebuilding the text every pass (rather than resolving it once when the
/// drag ends) is what keeps it honest as the transcript scrolls: a row that
/// is no longer rendered contributes nothing, so a marking whose rows have
/// scrolled away resolves to the empty string and a right-click then
/// copies nothing, rather than copying something stale.
fn track_marking(
    ui: &egui::Ui,
    resp: &egui::Response,
    row_index: usize,
    galley: &egui::Galley,
    galley_pos: egui::Pos2,
) {
    let ctx = ui.ctx();
    let owner = ui.scope_id();
    register_marking_passes(ctx);

    let (primary_pressed, primary_down, pointer) = ctx.input(|i| {
        (
            i.pointer.button_pressed(egui::PointerButton::Primary),
            i.pointer.button_down(egui::PointerButton::Primary),
            i.pointer.interact_pos(),
        )
    });

    // A press starts a new (empty) marking where it landed; holding and
    // moving extends it to wherever the pointer is now, which may be a
    // different row than it started on.
    if let Some(pos) = pointer.filter(|p| resp.rect.contains(*p)) {
        if primary_pressed || primary_down {
            let end = MarkEnd {
                row: row_index,
                chars: galley.cursor_from_pos(pos - galley_pos).index.into(),
            };
            let existing = ctx.data(|d| d.get_temp::<Marking>(marking_id()));
            let next = match existing {
                Some(mut m) if !primary_pressed && m.owner == owner => {
                    m.head = end;
                    m
                }
                _ => Marking {
                    owner,
                    anchor: end,
                    head: end,
                },
            };
            ctx.data_mut(|d| d.insert_temp(marking_id(), next));
        }
    }

    // This row's contribution to the marked text, if it falls inside it.
    let Some(marking) = ctx.data(|d| d.get_temp::<Marking>(marking_id())) else {
        return;
    };
    if marking.owner != owner {
        return;
    }
    let Some((from, to)) = marking.span() else {
        return;
    };
    if row_index < from.row || row_index > to.row {
        return;
    }
    let text = galley.text();
    let start = if row_index == from.row { from.chars } else { 0 };
    let end = if row_index == to.row {
        to.chars
    } else {
        text.chars().count()
    };
    let slice: String = text
        .chars()
        .skip(start)
        .take(end.saturating_sub(start))
        .collect();
    ctx.data_mut(|d| {
        let scratch = d.get_temp_mut_or_default::<String>(marked_scratch_id());
        if !scratch.is_empty() {
            scratch.push('\n');
        }
        scratch.push_str(&slice);
    });
}

/// Right-clicking a transcript row while text is marked copies that text
/// to the clipboard, the same as Ctrl+C/Cmd+C — no separate "Copy" menu
/// entry needed.
///
/// Reads the marking [`track_marking`] resolved on the previous pass, which
/// is precisely "what was marked immediately before this click" — the thing
/// the user is pointing at when they right-click, and no longer available
/// from egui by this point (see [`stable_selectable_label`]). Copying is a
/// plain [`egui::Context::copy_text`], the same call egui's own Ctrl+C path
/// ends in, so it lands in this pass's output with no deferral or input
/// event round-trip.
///
/// Triggered by the secondary *press* rather than a click, so it fires the
/// instant the button goes down, and never depends on a press and its
/// release landing in the same pass.
///
/// `pub(crate)`: shared with `render::grouped`'s row renderer, which calls
/// it the same way for its own row response.
pub(crate) fn copy_selection_on_secondary_click(resp: &egui::Response) {
    let ctx = &resp.ctx;
    let pressed_here = ctx.input(|i| {
        i.pointer.button_pressed(egui::PointerButton::Secondary)
            && i.pointer
                .interact_pos()
                .is_some_and(|pos| resp.rect.contains(pos))
    });
    if !pressed_here {
        return;
    }
    let marked = ctx
        .data(|d| d.get_temp::<String>(marked_text_id()))
        .unwrap_or_default();
    if !marked.is_empty() {
        ctx.copy_text(marked);
    }
}

fn marking_id() -> egui::Id {
    egui::Id::unique("transcript_marking")
}

fn marked_scratch_id() -> egui::Id {
    egui::Id::unique("transcript_marked_scratch")
}

fn marked_text_id() -> egui::Id {
    egui::Id::unique("transcript_marked_text")
}

/// Installs the per-pass bookkeeping [`track_marking`] needs, exactly once
/// per `Context` — `on_begin_pass`/`on_end_pass` have no dedup by name,
/// they just append, so calling this per row per pass would stack a new
/// copy every frame. Begin: drop a just-ended marking (primary press
/// starts a new one, Escape clears it) and reset the scratch buffer rows
/// are about to refill. End: commit that buffer as the marked text a
/// right-click will copy.
fn register_marking_passes(ctx: &egui::Context) {
    let registered_id = egui::Id::unique("transcript_marking_hooks_registered");
    if ctx
        .data(|d| d.get_temp::<bool>(registered_id))
        .unwrap_or(false)
    {
        return;
    }
    ctx.data_mut(|d| d.insert_temp(registered_id, true));

    ctx.on_begin_pass(
        "transcript_marking_begin",
        std::sync::Arc::new(|ui: &mut egui::Ui| {
            let ctx = ui.ctx();
            let ended = ctx.input(|i| {
                i.pointer.button_pressed(egui::PointerButton::Primary)
                    || i.key_pressed(egui::Key::Escape)
            });
            ctx.data_mut(|d| {
                if ended {
                    d.remove::<Marking>(marking_id());
                }
                d.insert_temp(marked_scratch_id(), String::new());
            });
        }),
    );
    ctx.on_end_pass(
        "transcript_marking_end",
        std::sync::Arc::new(|ui: &mut egui::Ui| {
            let ctx = ui.ctx();
            let scratch = ctx
                .data(|d| d.get_temp::<String>(marked_scratch_id()))
                .unwrap_or_default();
            ctx.data_mut(|d| d.insert_temp(marked_text_id(), scratch));
        }),
    );
}

/// Hit-test and wire up a nick span within an already-laid-out `galley`:
/// derive its click rect from the galley's own cursor positions
/// (`Galley::pos_from_ccursor`) rather than a fixed character-advance
/// width, so this is correct for a proportional chat font too — not just a
/// monospaced one — and also handles a nick pushed onto a wrapped second
/// visual line, which a fixed-advance calculation could never get right.
///
/// `pub(super)`: `render::grouped`'s equivalent row rendering hit-tests its
/// own nick span the exact same way; only the span source
/// (`nick_span`/`nick_span_for`) and `id_salt` (a row index there, a
/// message's absolute index here — see that call site for why) differ.
#[allow(clippy::too_many_arguments)] // one argument per independent axis of the hit test
pub(super) fn nick_hit_test(
    ui: &mut egui::Ui,
    galley: &std::sync::Arc<egui::Galley>,
    resp_rect_min: egui::Pos2,
    start_chars: usize,
    nick_len: usize,
    id_salt: impl egui::AsIdSalt,
    nick: &str,
    on_nick_click: &mut impl FnMut(&str),
    on_nick_menu: &mut impl FnMut(&mut egui::Ui, &str),
) {
    let a = galley.pos_from_cursor(egui::text::CCursor::new(start_chars));
    let b = galley.pos_from_cursor(egui::text::CCursor::new(start_chars + nick_len));
    let nick_rect = a.union(b).translate(resp_rect_min.to_vec2());
    let nick_resp = ui
        .interact(
            nick_rect,
            ui.scope_id().with("transcript_nick").with(id_salt),
            egui::Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if nick_resp.clicked() {
        on_nick_click(nick);
    }
    nick_resp.context_menu(|ui| on_nick_menu(ui, nick));
}

/// [`nick_hit_test`]'s counterpart for a `#`/`&`-channel mention found
/// anywhere in a message body (see
/// [`oxchat_core::format::channel_mentions`]): the same galley-cursor hit
/// rect. Right-click opens the "Join" menu; a plain double-click joins
/// directly, the same shortcut a channel row in the sidebar doesn't need
/// (it's already joined) but a mention in running text does.
///
/// `pub(crate)`: shared with `render::grouped`'s row renderer the same way
/// `nick_hit_test` is, and with the channel-tab topic header
/// (`tabs::channel`), which detects the exact same mentions in the topic
/// text and wants the exact same click semantics.
#[allow(clippy::too_many_arguments)] // one argument per independent axis of the hit test
pub(crate) fn channel_hit_test(
    ui: &mut egui::Ui,
    galley: &std::sync::Arc<egui::Galley>,
    resp_rect_min: egui::Pos2,
    start_chars: usize,
    len_chars: usize,
    id_salt: impl egui::AsIdSalt,
    channel: &str,
    on_channel_click: &mut impl FnMut(&str),
    on_channel_menu: &mut impl FnMut(&mut egui::Ui, &str),
) {
    let a = galley.pos_from_cursor(egui::text::CCursor::new(start_chars));
    let b = galley.pos_from_cursor(egui::text::CCursor::new(start_chars + len_chars));
    let rect = a.union(b).translate(resp_rect_min.to_vec2());
    let resp = ui
        .interact(
            rect,
            ui.scope_id().with("transcript_channel").with(id_salt),
            egui::Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.double_clicked() {
        on_channel_click(channel);
    }
    resp.context_menu(|ui| on_channel_menu(ui, channel));
}

#[cfg(test)]
mod layout_cache_tests {
    use super::{transcript_job, HeightTable, TranscriptLayoutCache, JOB_CACHE_SLACK};
    use eframe::egui;
    use oxchat_core::format::RenderPrefs;
    use oxchat_core::transcript::{Transcript, MAX_TRANSCRIPT_LINES};

    /// A cache holding `heights`, synced and ready to query.
    fn cache_of(heights: &[f32]) -> TranscriptLayoutCache {
        let mut c = TranscriptLayoutCache {
            table: HeightTable {
                heights: heights.to_vec(),
                prefix_dirty: true,
                ..Default::default()
            },
            ..Default::default()
        };
        c.sync();
        c
    }

    /// What the pre-prefix-table implementation computed, kept here as the
    /// reference the fast versions must agree with.
    fn naive_index_at(heights: &[f32], offset: f32) -> usize {
        let mut y = 0.0;
        for (i, h) in heights.iter().enumerate() {
            y += h;
            if y >= offset {
                return i;
            }
        }
        heights.len()
    }

    #[test]
    fn index_at_matches_the_linear_scan_it_replaced() {
        let heights: Vec<f32> = (0..200).map(|i| 10.0 + (i % 7) as f32 * 3.0).collect();
        let c = cache_of(&heights);
        let total = c.total_height();
        // Every row boundary, either side of it, and past both ends.
        let mut probes = vec![-5.0, 0.0, total, total + 100.0];
        for i in 0..heights.len() {
            let at = c.offset_before(i);
            probes.extend([at - 0.5, at, at + 0.5]);
        }
        for offset in probes {
            assert_eq!(
                c.index_at(offset),
                naive_index_at(&heights, offset),
                "index_at disagreed at offset {offset}"
            );
        }
    }

    #[test]
    fn offsets_and_total_are_the_running_sums() {
        let heights = [12.0, 30.0, 8.0, 45.5];
        let c = cache_of(&heights);
        assert_eq!(c.offset_before(0), 0.0);
        assert_eq!(c.offset_before(1), 12.0);
        assert_eq!(c.offset_before(3), 50.0);
        assert_eq!(c.offset_before(4), 95.5);
        // Past the end clamps rather than panicking.
        assert_eq!(c.offset_before(99), 95.5);
        assert_eq!(c.total_height(), 95.5);
    }

    #[test]
    fn an_empty_transcript_has_no_height_and_no_rows() {
        let c = cache_of(&[]);
        assert_eq!(c.total_height(), 0.0);
        assert_eq!(c.offset_before(0), 0.0);
        assert_eq!(c.index_at(0.0), 0);
        assert_eq!(c.index_at(50.0), 0);
    }

    #[test]
    fn measuring_a_row_keeps_the_total_exact_before_the_next_sync() {
        // The bottom spacer is drawn from `total_height` in the same frame
        // the rows above it are measured, so the running total has to be
        // right without waiting for a prefix rebuild.
        let mut c = cache_of(&[10.0, 10.0, 10.0]);
        c.set_height(1, 25.0);
        assert_eq!(c.total_height(), 45.0);
        assert!(
            c.table.prefix_dirty,
            "a changed height must invalidate the prefix"
        );
        c.sync();
        assert_eq!(c.offset_before(2), 35.0);
        assert_eq!(c.total_height(), 45.0);
    }

    #[test]
    fn rewriting_a_row_with_the_same_height_leaves_the_prefix_valid() {
        // The steady state: nothing scrolls, nothing arrives, and the rows on
        // screen re-measure to what they already were. That must not trigger
        // a rebuild every frame — the whole point of the dirty flag.
        let mut c = cache_of(&[10.0, 20.0]);
        assert!(!c.table.prefix_dirty);
        c.set_height(0, 10.0);
        c.set_height(1, 20.0);
        assert!(!c.table.prefix_dirty);
        // Out-of-range writes are ignored rather than panicking.
        c.set_height(99, 5.0);
        assert_eq!(c.total_height(), 30.0);
    }

    #[test]
    fn prepare_invalidates_when_rows_are_added_or_the_width_changes() {
        let mut t = Transcript::default();
        for i in 0..4 {
            t.chat(0, "alice", &format!("line {i}"));
        }
        let mut c = TranscriptLayoutCache::default();
        c.prepare(&t, 300.0, 10.0, &test_font());
        c.sync();
        assert_eq!(c.total_height(), 40.0);

        // Same transcript, same width: nothing to rebuild.
        c.prepare(&t, 300.0, 10.0, &test_font());
        assert!(!c.table.prefix_dirty);

        // A new message grows the table.
        t.chat(0, "bob", "another");
        c.prepare(&t, 300.0, 10.0, &test_font());
        assert!(c.table.prefix_dirty);
        c.sync();
        assert_eq!(c.total_height(), 50.0);

        // A resize rewraps everything, so measured heights are discarded.
        c.set_height(0, 99.0);
        c.prepare(&t, 500.0, 10.0, &test_font());
        c.sync();
        assert_eq!(c.total_height(), 50.0, "resize must drop stale heights");
    }

    /// Row `i`'s measured height, read back out of a prepared+synced cache.
    fn height_of(c: &TranscriptLayoutCache, i: usize) -> f32 {
        c.offset_before(i + 1) - c.offset_before(i)
    }

    /// Once a transcript is at the scrollback cap, every arriving message
    /// drops one off the FRONT, so row `i` becomes what row `i + 1` was.
    /// Every height already measured is still exactly right — it just
    /// belongs to a lower index now — and this pins that they move rather
    /// than being thrown away, which is what `prepare` used to do: a busy
    /// channel re-estimated its entire content column several times a
    /// minute, collapsing it to one-line rows and springing back, which
    /// dragged the reader's scroll position down with it.
    /// [`anchored_offset`] then corrects the position itself; this is the
    /// half that keeps the geometry from lurching in the first place.
    #[test]
    fn a_scrollback_drop_shifts_measured_heights_instead_of_discarding_them() {
        const DROPS: usize = 3;
        const ESTIMATE: f32 = 10.0;
        let mut t = Transcript::default();
        for i in 0..MAX_TRANSCRIPT_LINES {
            t.chat(0, "alice", &format!("{i}"));
        }
        let mut c = TranscriptLayoutCache::default();
        c.prepare(&t, 300.0, ESTIMATE, &test_font());
        // A height per row that says which row it is, so a shifted table
        // is distinguishable from a re-estimated (or merely resized) one.
        for i in 0..t.len() {
            c.set_height(i, 20.0 + (i % 7) as f32);
        }
        c.sync();
        let measured: Vec<f32> = (0..t.len()).map(|i| height_of(&c, i)).collect();

        for i in 0..DROPS {
            t.chat(0, "bob", &format!("overflow {i}"));
        }
        assert_eq!(t.dropped(), DROPS as u64, "the cap should have bitten");
        c.prepare(&t, 300.0, ESTIMATE, &test_font());
        assert!(c.table.prefix_dirty);
        c.sync();

        for i in 0..t.len() - DROPS {
            assert_eq!(
                height_of(&c, i),
                measured[i + DROPS],
                "row {i} lost the height measured for the message now in it"
            );
        }
        for i in t.len() - DROPS..t.len() {
            assert_eq!(
                height_of(&c, i),
                ESTIMATE,
                "row {i} is a message that just arrived and has never been \
                 laid out, so it should be sitting at the estimate"
            );
        }
    }

    /// A drop bigger than the whole table has nothing left to shift — every
    /// row it described is gone — so it falls back to re-estimating.
    #[test]
    fn a_drop_that_swallows_the_whole_table_re_estimates_it() {
        let mut t = Transcript::default();
        for i in 0..MAX_TRANSCRIPT_LINES {
            t.chat(0, "alice", &format!("{i}"));
        }
        let mut c = TranscriptLayoutCache::default();
        c.prepare(&t, 300.0, 10.0, &test_font());
        c.set_height(0, 80.0);
        c.sync();

        for i in 0..MAX_TRANSCRIPT_LINES {
            t.chat(0, "bob", &format!("overflow {i}"));
        }
        assert_eq!(t.dropped(), MAX_TRANSCRIPT_LINES as u64);
        c.prepare(&t, 300.0, 10.0, &test_font());
        c.sync();
        assert_eq!(c.total_height(), MAX_TRANSCRIPT_LINES as f32 * 10.0);
    }

    fn test_font() -> egui::FontId {
        egui::FontId::monospace(12.0)
    }

    /// A chat-font (or size) change must drop measured heights the same way
    /// a resize does — otherwise rows keep another font's metrics until the
    /// user happens to also resize the window.
    #[test]
    fn prepare_invalidates_when_the_font_changes() {
        let mut t = Transcript::default();
        for i in 0..4 {
            t.chat(0, "alice", &format!("line {i}"));
        }
        let mut c = TranscriptLayoutCache::default();
        c.prepare(&t, 300.0, 10.0, &test_font());
        c.sync();
        assert_eq!(c.total_height(), 40.0);

        c.set_height(0, 99.0);
        c.prepare(&t, 300.0, 10.0, &egui::FontId::proportional(16.0));
        c.sync();
        assert_eq!(
            c.total_height(),
            40.0,
            "a font change must drop stale heights, same as a resize"
        );
    }

    fn gen_for(prefs: RenderPrefs) -> super::JobGen {
        super::JobGen {
            prefs,
            font_id: egui::FontId::monospace(12.0),
            bold_family: None,
            default: egui::Color32::WHITE,
            weak: egui::Color32::GRAY,
        }
    }

    fn msg(body: &str) -> oxchat_core::transcript::Message {
        let mut t = Transcript::default();
        t.chat(1_700_000_000, "alice", body);
        t.get(0).unwrap().clone()
    }

    /// A cache hit must produce exactly what building from scratch would.
    /// If it ever doesn't, the transcript renders differently depending on
    /// whether a row happened to be cached — the worst kind of bug to spot.
    #[test]
    fn a_cached_job_equals_a_freshly_built_one() {
        let prefs = RenderPrefs::default();
        let gen = gen_for(prefs);
        let m = msg("hello \u{3}4red\u{3} and \u{2}bold\u{2}");

        let fresh = transcript_job(
            &m,
            &gen.font_id,
            gen.bold_family.as_ref(),
            gen.default,
            gen.weak,
            &gen.prefs,
        );

        let mut c = TranscriptLayoutCache::default();
        c.sync_jobs(&gen);
        let cached = c.job(0, &m, &gen).clone();
        assert_eq!(cached.text, fresh.text);
        assert_eq!(cached.sections.len(), fresh.sections.len());
        // Second call is the actual cache hit, and must not differ either.
        let again = c.job(0, &m, &gen).clone();
        assert_eq!(again.text, fresh.text);
        assert_eq!(again.sections.len(), fresh.sections.len());
    }

    /// Changing anything a job depends on invalidates every cached job —
    /// otherwise a theme switch would leave the old colours on screen.
    #[test]
    fn changing_render_inputs_drops_the_cached_jobs() {
        let mut c = TranscriptLayoutCache::default();
        let m = msg("hi");
        let base = RenderPrefs::default();

        c.sync_jobs(&gen_for(base));
        c.job(0, &m, &gen_for(base));
        assert_eq!(c.table.jobs.len(), 1);

        // Timestamps toggled: the rendered text itself changes.
        let mut other = base;
        other.time_display = oxchat_core::config::TimeDisplay::Seconds;
        c.sync_jobs(&gen_for(other));
        assert!(c.table.jobs.is_empty(), "a prefs change must invalidate");

        c.job(0, &m, &gen_for(other));
        // A theme change alters the colours but not the text.
        let mut dark = gen_for(other);
        dark.default = egui::Color32::BLACK;
        c.sync_jobs(&dark);
        assert!(c.table.jobs.is_empty(), "a colour change must invalidate");

        // ...and an unchanged generation keeps them.
        c.job(0, &m, &dark);
        c.sync_jobs(&dark);
        assert_eq!(
            c.table.jobs.len(),
            1,
            "an unchanged generation must not clear"
        );
    }

    /// Scrolling a long transcript must not accumulate a job per row ever
    /// visited — that would hold the whole scrollback's text twice over.
    #[test]
    fn the_job_cache_stays_bounded_while_scrolling() {
        let mut c = TranscriptLayoutCache::default();
        let m = msg("a line");
        let gen = gen_for(RenderPrefs::default());
        c.sync_jobs(&gen);

        // Walk a 5,000-row transcript a viewport at a time.
        let viewport = 40;
        for top in (0..5000 - viewport).step_by(7) {
            c.retain_jobs(top, top + viewport);
            for i in top..top + viewport {
                c.job(i, &m, &gen);
            }
        }
        assert!(
            c.table.jobs.len() <= viewport + JOB_CACHE_SLACK * 2 + 8,
            "job cache grew to {} entries",
            c.table.jobs.len()
        );
    }

    /// A scrollback drop shifts every row index, so every row-indexed cache
    /// must move with the heights — otherwise rows borrow another message's
    /// rendered text or link hit targets.
    #[test]
    fn a_scrollback_drop_reindexes_cached_jobs() {
        let mut t = Transcript::default();
        for i in 0..MAX_TRANSCRIPT_LINES {
            t.chat(0, "alice", &format!("{i}"));
        }
        let mut c = TranscriptLayoutCache::default();
        c.prepare(&t, 300.0, 10.0, &test_font());
        let gen = gen_for(RenderPrefs::default());
        c.sync_jobs(&gen);
        // Two rows laid out: one the drop below takes with it, one that
        // survives it at a lower index.
        c.job(0, &msg("dropped"), &gen);
        c.job(5, &msg("survivor"), &gen);
        c.table.mentions.insert(0, vec![(0, 8, "#dropped".into())]);
        c.table.mentions.insert(5, vec![(0, 9, "#survivor".into())]);
        assert_eq!(c.table.jobs.len(), 2);
        assert_eq!(c.table.mentions.len(), 2);

        t.chat(0, "bob", "overflow");
        assert_eq!(t.dropped(), 1);
        c.prepare(&t, 300.0, 10.0, &test_font());
        assert_eq!(
            c.table.jobs.len(),
            1,
            "the job for the message that fell off the front must go with it"
        );
        let moved = c
            .table
            .jobs
            .get(&4)
            .expect("the surviving job should have moved from row 5 to row 4");
        assert!(
            moved.text.contains("survivor"),
            "row 4 now holds some other message's text: {:?}",
            moved.text
        );
        assert_eq!(
            c.table.mentions.get(&4),
            Some(&vec![(0, 9, "#survivor".into())]),
            "the surviving row's channel hit targets should move with it"
        );
        assert!(
            !c.table.mentions.contains_key(&0),
            "the dropped row's channel hit targets must be discarded"
        );
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::test_support::*;

    /// Whether any painted text containing `needle` lies inside its clip
    /// rect — i.e. is actually visible, not scrolled out of the viewport.
    pub(crate) fn text_visible(out: &eframe::egui::FullOutput, needle: &str) -> bool {
        out.shapes.iter().any(|c| match &c.shape {
            eframe::egui::Shape::Text(t) => {
                t.galley.text().contains(needle)
                    && c.clip_rect.contains(t.pos + eframe::egui::vec2(1.0, 1.0))
                    && c.clip_rect.bottom() >= t.pos.y + t.galley.size().y - 1.0
            }
            _ => false,
        })
    }

    /// A panel appearing above a transcript pinned to the bottom (a
    /// `/whois` card over a channel) shrinks its viewport; the newest line
    /// must stay in view rather than end up below the fold.
    #[test]
    fn a_shrinking_viewport_keeps_the_newest_line_in_view() {
        let mut t = Transcript::default();
        for i in 0..200 {
            t.chat(0, "alice", &format!("line {i}"));
        }
        t.chat(0, "alice", "the newest line");
        let prefs = RenderPrefs {
            time_display: oxchat_core::config::TimeDisplay::Off,
            utc_offset_secs: 0,
            dark: true,
        };
        let ctx = test_ctx();
        let frame = |top: f32| {
            ctx.test_frame(screen_input(600.0, 400.0), |ui| {
                eframe::egui::CentralPanel::default().show(ui, |ui| {
                    ui.add_space(top);
                    transcript_scroll(
                        ui,
                        "t",
                        &t,
                        None,
                        true,
                        &prefs,
                        |_| {},
                        |_, _| {},
                        |_| {},
                        |_, _| {},
                    );
                });
            })
        };
        for _ in 0..3 {
            frame(0.0);
        }
        assert!(text_visible(&frame(0.0), "the newest line"));
        for _ in 0..3 {
            frame(150.0);
        }
        assert!(text_visible(&frame(150.0), "the newest line"));
    }

    #[test]
    fn mixed_family_job_uses_bold_font_for_bold_section() {
        let ctx = eframe::egui::Context::default();
        let family_name = crate::fonts::install(&ctx, crate::fonts::FontPrefs::default())
            .expect("the bundled Hack Bold should load");
        let family = crate::fonts::bold_family(&family_name);
        let _ = ctx.test_frame(eframe::egui::RawInput::default(), |_| {});
        let mono = eframe::egui::FontId::monospace(14.0);
        let mut bold_job = eframe::egui::text::LayoutJob::default();
        append_mirc_formatted(
            &mut bold_job,
            "\u{2}x\u{2} x",
            &mono,
            Some(&family),
            eframe::egui::Color32::WHITE,
            true,
            false,
        );
        let g = ctx.fonts_mut(|f| f.layout_job(bold_job));
        let xs: Vec<_> = g.rows[0].glyphs.iter().filter(|x| x.chr == 'x').collect();
        assert_eq!(xs.len(), 2, "glyphs: {xs:?}");
        // Different font impls (Hack Bold vs Hack) give different atlas UV rects
        // — monospace advances are identical, so UV rect is the discriminator.
        eprintln!(
            "bold 'x' uv: {:?}, plain 'x' uv: {:?}",
            xs[0].uv_rect, xs[1].uv_rect
        );
        assert_ne!(
            xs[0].uv_rect, xs[1].uv_rect,
            "the bold section rendered with the regular font"
        );
    }

    #[test]
    fn mirc_color_maps_the_16_color_palette() {
        assert_eq!(
            c32(mirc_color(0, true)),
            eframe::egui::Color32::from_rgb(255, 255, 255)
        );
        assert_eq!(
            c32(mirc_color(1, true)),
            eframe::egui::Color32::from_rgb(0, 0, 0)
        );
        assert_eq!(
            c32(mirc_color(4, true)),
            eframe::egui::Color32::from_rgb(255, 0, 0)
        );
        // The light theme darkens the bright colors (white → dark gray).
        assert_ne!(c32(mirc_color(0, true)), c32(mirc_color(0, false)));
        assert_eq!(
            c32(mirc_color(0, false)),
            eframe::egui::Color32::from_rgb(40, 40, 40)
        );
        // Indexes 16–98 are mIRC's fixed extended colors, identical in both themes.
        assert_eq!(
            c32(mirc_color(16, true)),
            eframe::egui::Color32::from_rgb(0x47, 0x00, 0x00),
        );
        assert_eq!(c32(mirc_color(16, true)), c32(mirc_color(16, false)));
        assert_eq!(
            c32(mirc_color(98, false)),
            eframe::egui::Color32::from_rgb(255, 255, 255),
        );
        // Out-of-range indexes wrap around (mIRC behavior).
        assert_eq!(c32(mirc_color(255, false)), c32(mirc_color(15, false)));
    }

    #[test]
    fn mirc_color_codes_produce_colored_job_sections() {
        let font_id = eframe::egui::FontId::monospace(14.0);
        let mut job = eframe::egui::text::LayoutJob::default();
        append_mirc_formatted(
            &mut job,
            "\u{3}4red \u{3}3,5on-green",
            &font_id,
            None,
            eframe::egui::Color32::BLACK,
            true,
            false,
        );
        assert_eq!(job.sections.len(), 2, "sections: {:?}", job.sections);
        assert_eq!(
            job.sections[0].format.color,
            c32(mirc_color(4, true)),
            "foreground code 4 must map to its palette entry"
        );
        assert_eq!(
            job.sections[1].format.background,
            c32(mirc_color(5, true)),
            "background code 5 must map to its palette entry"
        );
    }

    #[test]
    fn server_events_render_gray_not_like_messages() {
        // `***` status lines (quits, joins, parts, kicks, …) render in the
        // theme's muted gray instead of event blue; real `<nick> …` messages
        // keep the default text color.
        let font_id = eframe::egui::FontId::monospace(14.0);
        for dark in [true, false] {
            let v = if dark {
                eframe::egui::Visuals::dark()
            } else {
                eframe::egui::Visuals::light()
            };
            let default = v.text_color();
            // Opaque, as `theme::apply` sets it: the transcript passes colors
            // through an alpha-less `Rgb`.
            let weak = eframe::egui::ecolor::tint_color_towards(default, v.panel_fill);
            assert_ne!(
                default, weak,
                "the muted gray must differ from the default text color"
            );

            let prefs = oxchat_core::format::RenderPrefs {
                time_display: oxchat_core::config::TimeDisplay::Off,
                utc_offset_secs: 0,
                dark,
            };
            let mut t = oxchat_core::transcript::Transcript::default();
            t.push_line("*** xdcc-engine quit (Ping timeout: 240 seconds)".into());
            let ev = transcript_job(t.last().unwrap(), &font_id, None, default, weak, &prefs);
            assert!(
                ev.sections.iter().all(|s| s.format.color == weak),
                "dark={dark}: a server event must render in muted gray"
            );

            let mut t = oxchat_core::transcript::Transcript::default();
            t.chat(0, "bob", "hello");
            let msg = transcript_job(t.last().unwrap(), &font_id, None, default, weak, &prefs);
            assert_eq!(msg.sections[0].format.color, c32(nick_color("bob", dark)));
            assert_eq!(
                msg.sections.last().unwrap().format.color,
                default,
                "dark={dark}: a real message must keep the default text color"
            );
        }
    }

    #[test]
    fn mirc_extended_color_keeps_hash_colored() {
        // `\x0316#BEHELIT`: extended color 16 must stay colored (dark red), not
        // wrap to palette index 0, which reads as the default text color.
        let segs = parse_mirc_codes("\u{3}16#BEHELIT \u{3}4Anime:");
        assert!(segs[0].text.starts_with("#BEHELIT"));
        assert_eq!(segs[0].color, Some(16));
        assert_eq!(
            c32(mirc_color(16, false)),
            eframe::egui::Color32::from_rgb(0x47, 0x00, 0x00),
        );
        assert_eq!(segs[1].color, Some(4));
    }

    #[test]
    fn nick_color_comes_from_the_palette() {
        let c = c32(nick_color("someNick123", true));
        assert!(
            NICK_COLORS_DARK
                .iter()
                .any(|&(r, g, b)| eframe::egui::Color32::from_rgb(r, g, b) == c),
            "dark-theme color must be a palette entry"
        );
        let c = c32(nick_color("someNick123", false));
        assert!(
            NICK_COLORS_LIGHT
                .iter()
                .any(|&(r, g, b)| eframe::egui::Color32::from_rgb(r, g, b) == c),
            "light-theme color must be a palette entry"
        );
    }
}

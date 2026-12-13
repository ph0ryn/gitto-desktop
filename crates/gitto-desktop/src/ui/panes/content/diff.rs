use crate::app::State;
use crate::ui::theme::{Palette, diff_kit, small, strong};
use rune::{Color, El, Live, ScrollPos, TextStyle, col, el, row, text};
use std::cell::RefCell;
use std::rc::Rc;

use super::{MIN_GUTTER_DIGITS, content_scroll_bar, decimal_digits};

/// The Kit diff of the whole comparison or the selected file.
pub(super) fn diff_panel(state: &State, p: &Palette) -> El {
    let kit = diff_kit(p);
    let base = kit.c.bg_base;
    let mut panel = col().key("diff-panel").w_full().grow(1.0).min_h(0.0);
    if let Some(header) = diff_header(state, p) {
        panel = panel.child(header);
    }
    let single = state.active_diff().only().is_some();
    let header_top = if single { 0. } else { 36. };
    // The diff's code face follows the text-size setting like the file
    // view does: the kit mono face at the setting's size and line-height
    // ratio. Without an override the kit default (13 pt on 20 pt lines)
    // would ignore the setting. The same style feeds `code_font` below
    // and the gutter lane measure (`diff_mono_advance`), so the measured
    // numbers and the drawn ones are the same face at any size.
    let diff_style = TextStyle {
        size: state.settings.font_size,
        line_height: state.settings.font_size * state.settings.line_height,
        ..kit.ty.mono
    };
    let diff_view = rune_kit::diff::DiffView::new(
        |s: &State| s.active_diff(),
        |s: &mut State| s.active_diff_mut(),
    )
    .header_height(header_top)
    .key("diff-view")
    .focusable(true)
    .code_font(diff_style)
    .on_visible_file(|s: &mut State, file| s.note_visible_file(file))
    .on_visible_rows(|s: &mut State, range| s.mark_visible_diff(range));
    // The diff's bars are mounted here, not by kit: `DiffView` takes a
    // single `ScrollBarStyle` and derives the horizontal bar from it
    // (`style.horizontal()`), so one track offset would have to serve both
    // axes — starting the horizontal track after the line-number gutter
    // pushed the vertical track down by the same amount, and vice versa.
    // Driving the bars from `on_scroll_offset` gives each axis its own
    // start: the vertical spans the whole viewport from its top inset, the
    // horizontal starts after the widest shown file's line-number gutter.
    // The vertical bar sits in a sibling lane beside (right of) the diff
    // root, with no decoration of its own, so no text can show through
    // behind it and the sticky file header, bounded by the root, cannot
    // cover it: the lane's ceiling is the bar's, so the track runs past the
    // sticky header's bottom to the pane's top edge. The horizontal bar's
    // room is still reserved by padding the diff root below while
    // unwrapped. Both tracks sit over the pane background outside the
    // scroll viewport and the bottom-right corner stays empty. Thumb
    // size and ink match the file view's shared style.
    let style = content_scroll_bar(p);
    let strip = style.strip();
    let wrap = state.settings.wrap;
    // The annotation gutter width in both wrap modes: the horizontal bar
    // starts after it while unwrapped, and a single file's gutter column
    // (below) is built to it in either mode. A single file's gutter is
    // widened to the five-digit measure (`diff_gutter_extra`): the fixed
    // column takes the widened width and the diff root is padded left by
    // the same extra, so the kit gutter's right edge lands on the column's.
    // The overview keeps the natural widths.
    let lanes = if state.active_diff().mode() == rune_kit::diff::DiffMode::Unified {
        2
    } else {
        1
    };
    let (gutter_w, gutter_shift) = {
        let diff = state.active_diff();
        let files = match diff.only() {
            Some(f) => f..f.saturating_add(1).min(diff.files().len()),
            None => 0..diff.files().len(),
        };
        let adv = diff_mono_advance(diff_style);
        let mut shift = 0.0;
        let w = files
            .map(|f| {
                let digits = decimal_digits(diff.files()[f].last_line() as usize).max(3);
                if single {
                    shift = diff_gutter_extra_for_digits(digits, adv, lanes);
                    diff_gutter_w(digits.max(MIN_GUTTER_DIGITS), adv, lanes)
                } else {
                    diff_gutter_w(digits, adv, lanes)
                }
            })
            .fold(0.0_f32, f32::max);
        (w, shift)
    };
    let bars = Rc::new(DiffBars::new(gutter_w, wrap, p));
    let on_scroll = Rc::clone(&bars);
    let diff = diff_view
        .scroll_bar(false)
        .on_scroll_offset(move |at| on_scroll.update(at))
        .build(state, &kit);
    // The root fill is the normal (context) row background: kit derives both
    // from `bg_base`, which is the opaque pane code colour set above, and a
    // context row paints exactly that. Stating it here keeps the reserved
    // bottom strip (and the corner) on the normal-row colour even where the
    // root fill is what paints the padding. (The glass shader below turns
    // those base pixels transparent over the pane, rows and strip alike.)
    let diff = diff.fill(base);
    let diff = if wrap {
        diff.pl(gutter_shift)
    } else {
        diff.pl(gutter_shift).pb(strip)
    };
    // The horizontal bar keeps its strip in the root's bottom padding; the
    // vertical bar lives in the lane below instead. Sized as a row child
    // that takes the width the lane leaves: its built `w_full` would claim
    // the row's whole width.
    let diff = diff.w(0.0).min_w(0.0).grow(1.0).h_full();
    let diff = if wrap {
        diff
    } else {
        diff.child(diff_bar_element(&bars, false))
    };
    let diff = if p.code.a == 1. {
        diff
    } else {
        diff.shader(diff_glass(base))
    };
    // The vertical bar's lane, a sibling of the diff root on the right.
    // It carries no fill or border of its own: the pane background shows
    // through, exactly as it does around the bar in the file view.
    let lane = el()
        .key("diff-v-bar-lane")
        .w(strip)
        .min_w(strip)
        .h_full()
        .child(diff_bar_element(&bars, true));
    let body = row()
        .key("diff-body")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(diff)
        .child(lane);
    if single {
        // A single file's diff is one continuous run of lines, like the file
        // view: keep its annotation gutter column as a fixed element behind
        // the rows (header tint over the pane, full panel height including
        // the bottom strip), so the column continues below the last row
        // instead of ending with the text. The glass shader turns the rows'
        // base pixels transparent over it, context rows included; added and
        // deleted row tints still paint over the column. The overview is
        // exempt: its files are separate sections, each ending at its own
        // last row, with no fixed column.
        panel
            .child(
                el().key("diff-gutter-column")
                    .absolute(0.0, 0.0)
                    .w(gutter_w)
                    .h_full()
                    .fill(p.header)
                    .inert()
                    .a11y_hidden(),
            )
            .child(body)
    } else {
        panel.child(body)
    }
}

/// The kit's diff gutter has no minimum-digits setter at the pinned kit
/// revision, so its lane width is replicated here, in this one place: one
/// line-number lane is `(digits * mono_advance + 16).ceil()` points (the
/// kit's `number_w`), the gutter is a 3 pt bar plus one lane per side
/// (two in unified mode, one per half in split), and a file's digits are
/// the decimal digits of its largest shown line number, at least three
/// (gitto attaches no full texts to the diff state, so the kit's
/// attached-text term never applies). If the kit's formula changes, this
/// replication and `annotation_gutter_w` stop agreeing and the single-file
/// column's right edge drifts from the row gutters' — the headless diff
/// gutter tests pin that alignment.
fn diff_number_lane(digits: usize, adv: f32) -> f32 {
    (digits as f32 * adv + 16.0).ceil()
}

/// How much wider than the kit's natural gutter a single file's gutter is
/// made, so every lane is at least [`MIN_GUTTER_DIGITS`] digits wide: zero
/// once the file's own numbers reach five digits (six and beyond widen the
/// kit gutter naturally, needing no shift).
fn diff_gutter_extra_for_digits(natural: usize, adv: f32, lanes: usize) -> f32 {
    let extra =
        diff_number_lane(natural.max(MIN_GUTTER_DIGITS), adv) - diff_number_lane(natural, adv);
    lanes as f32 * extra.max(0.0)
}

/// The kit's annotation gutter width for one file's digits, replicated
/// alongside [`diff_number_lane`] (`BAR + lanes * number_w`, the kit's
/// private `BAR` 3.0 at the pinned kit revision): the loop in `diff_panel`
/// measures the font's digit advance once (`diff_mono_advance`) and shares
/// it, instead of `annotation_gutter_w` re-running the ASCII metrics per
/// file on every frame. The kit derives a file's digits the same way
/// (`digits(f, None)` in the kit), so the widths agree exactly; the headless
/// diff gutter tests pin that alignment.
fn diff_gutter_w(digits: usize, adv: f32, lanes: usize) -> f32 {
    const BAR: f32 = 3.0;
    BAR + lanes as f32 * diff_number_lane(digits, adv)
}

/// The advance of one monospace digit in the diff's code font, measured
/// the way the kit measures it for its gutter widths: the widest digit
/// advance from the font's ASCII metrics, falling back to measuring `0`,
/// then to 0.6 of the size. The font is the very style handed to
/// `DiffView::code_font` above, so the measured lane matches the drawn
/// numbers at any text size.
fn diff_mono_advance(font: TextStyle) -> f32 {
    if let Some((advance, _, _)) = rune::text::ascii_metrics(font) {
        let digits = (b'0'..=b'9')
            .map(|b| advance[(b - 0x20) as usize])
            .fold(0.0_f32, f32::max);
        if digits.is_finite() && digits > 0.0 {
            return digits;
        }
    }
    let w = rune::text::measure("0", &[], font, None).0;
    if w.is_finite() && w > 0.0 {
        w
    } else {
        0.6 * font.size
    }
}

/// Diff scroll-bar geometry, in points, matching the shared style's
/// `webkit_parts(12, 2, 4)`: a 12pt strip with an 8pt thumb pill inset 2pt
/// from each side, tracks starting 4pt in from the ends, thumb at least
/// 32pt long including its 2pt clear border at each end.
const DIFF_BAR_STRIP: f32 = 12.0;
const DIFF_BAR_THUMB: f32 = 8.0;
const DIFF_BAR_EDGE: f32 = 2.0;
const DIFF_BAR_INSET: f32 = 4.0;
const DIFF_BAR_MIN_THUMB: f32 = 32.0;

/// One axis of a diff scroll bar: `(track start, track length, thumb length
/// including clear border)`, or `None` when the content fits on that axis.
/// `span` is the length the axis pages through and `start` the track's first
/// point: the vertical bar spans the whole viewport from `DIFF_BAR_INSET`
/// (the sticky header shares that height but cannot cover the lane), the
/// horizontal one starts after the line-number gutter. The thumb is sized to
/// the span the track pages through.
fn diff_bar_axis(span: f32, max_off: f32, start: f32) -> Option<(f32, f32, f32)> {
    let avail = span - 2.0 * DIFF_BAR_INSET;
    if max_off <= 0.0 || avail < DIFF_BAR_MIN_THUMB {
        return None;
    }
    let thumb = (avail * span / (span + max_off)).clamp(DIFF_BAR_MIN_THUMB, avail);
    Some((start, avail, thumb))
}

/// Live geometry for the diff's own scroll bars (see `diff_panel`), driven
/// by the diff view's `on_scroll_offset` notifications and dragged through
/// `Tx::scroll_bar_to` on the internal scroll viewport.
struct DiffBars {
    pos: RefCell<ScrollPos>,
    viewport_path: RefCell<String>,
    gutter_w: f32,
    wrap: bool,
    rest: Color,
    hover: Color,
    v_track: Live<[f32; 4]>,
    v_slot: Live<[f32; 4]>,
    v_thumb: Live<[f32; 4]>,
    h_track: Live<[f32; 4]>,
    h_slot: Live<[f32; 4]>,
    h_thumb: Live<[f32; 4]>,
    v_fill: Live<Color>,
    h_fill: Live<Color>,
}

impl DiffBars {
    fn new(gutter_w: f32, wrap: bool, p: &Palette) -> Self {
        // Same ink as `content_scroll_bar` (the file view's style), applied
        // to live fills so hover can deepen it without a view commit.
        let rest = p.muted.alpha(0.35);
        Self {
            pos: RefCell::new(ScrollPos::default()),
            viewport_path: RefCell::new(String::new()),
            gutter_w,
            wrap,
            rest,
            hover: p.muted.alpha(0.55),
            v_track: Live::new([0.0; 4]),
            v_slot: Live::new([0.0; 4]),
            v_thumb: Live::new([0.0; 4]),
            h_track: Live::new([0.0; 4]),
            h_slot: Live::new([0.0; 4]),
            h_thumb: Live::new([0.0; 4]),
            v_fill: Live::new(rest),
            h_fill: Live::new(rest),
        }
    }

    fn update(&self, at: ScrollPos) {
        *self.pos.borrow_mut() = at;
        let border = 2.0 * DIFF_BAR_EDGE;
        match diff_bar_axis(at.viewport[1], at.max[1], DIFF_BAR_INSET) {
            Some((start, avail, thumb_len)) => {
                let travel = avail - thumb_len;
                let frac = (at.offset[1] / at.max[1].max(f32::MIN_POSITIVE)).clamp(0.0, 1.0);
                // Lane-relative: the track fills the sibling lane's width,
                // so its x is 0 where it used to sit past the viewport's
                // right edge in root coordinates.
                self.v_track.set([0.0, start, DIFF_BAR_STRIP, avail]);
                self.v_slot.set([
                    DIFF_BAR_EDGE,
                    DIFF_BAR_EDGE + travel * frac,
                    DIFF_BAR_THUMB,
                    thumb_len - border,
                ]);
                self.v_thumb
                    .set([0.0, 0.0, DIFF_BAR_THUMB, thumb_len - border]);
            }
            None => {
                self.v_track.set([0.0, DIFF_BAR_INSET, DIFF_BAR_STRIP, 0.0]);
                self.v_slot
                    .set([DIFF_BAR_EDGE, DIFF_BAR_EDGE, DIFF_BAR_THUMB, 0.0]);
                self.v_thumb.set([0.0, 0.0, DIFF_BAR_THUMB, 0.0]);
            }
        }
        if self.wrap {
            return;
        }
        match diff_bar_axis(
            at.viewport[0] - self.gutter_w,
            at.max[0],
            self.gutter_w + DIFF_BAR_INSET,
        ) {
            Some((start, avail, thumb_len)) => {
                let travel = avail - thumb_len;
                let frac = (at.offset[0] / at.max[0].max(f32::MIN_POSITIVE)).clamp(0.0, 1.0);
                self.h_track
                    .set([start, at.viewport[1], avail, DIFF_BAR_STRIP]);
                self.h_slot.set([
                    DIFF_BAR_EDGE + travel * frac,
                    DIFF_BAR_EDGE,
                    thumb_len - border,
                    DIFF_BAR_THUMB,
                ]);
                self.h_thumb
                    .set([0.0, 0.0, thumb_len - border, DIFF_BAR_THUMB]);
            }
            None => {
                self.h_track.set([
                    self.gutter_w + DIFF_BAR_INSET,
                    at.viewport[1],
                    0.0,
                    DIFF_BAR_STRIP,
                ]);
                self.h_slot
                    .set([DIFF_BAR_EDGE, DIFF_BAR_EDGE, 0.0, DIFF_BAR_THUMB]);
                self.h_thumb.set([0.0, 0.0, 0.0, DIFF_BAR_THUMB]);
            }
        }
    }
}

/// One diff scroll bar element: the vertical track in the sibling lane
/// beside the diff root, the horizontal track in the root's reserved
/// bottom strip, each with its thumb pill. Both axes share the handler;
/// `vertical` picks the lives and the dragged axis.
fn diff_bar_element(bars: &Rc<DiffBars>, vertical: bool) -> El {
    let (track, slot, thumb, fill, key) = if vertical {
        (
            &bars.v_track,
            &bars.v_slot,
            &bars.v_thumb,
            &bars.v_fill,
            "scroll-bar",
        )
    } else {
        (
            &bars.h_track,
            &bars.h_slot,
            &bars.h_thumb,
            &bars.h_fill,
            "scroll-bar-x",
        )
    };
    let drag_bars = Rc::clone(bars);
    let hover_bars = Rc::clone(bars);
    let path_bars = Rc::clone(bars);
    el().key(key)
        .absolute(0.0, 0.0)
        .live_rect(track)
        .a11y_hidden()
        .bind_path(move |path, _patch| {
            // The internal scroll viewport is the root's `scroll` child.
            // The horizontal bar is the root's child, so its parent is the
            // root; the vertical bar sits in the lane beside the root, so
            // strip the lane segment too and step into the sibling root.
            let target = if vertical {
                path.rsplit_once('/')
                    .and_then(|(lane, _)| lane.rsplit_once('/'))
                    .map(|(body, _)| format!("{body}/diff-view/scroll"))
            } else {
                path.rsplit_once('/')
                    .map(|(parent, _)| format!("{parent}/scroll"))
            };
            if let Some(target) = target {
                *path_bars.viewport_path.borrow_mut() = target;
            }
        })
        .on_drag_any(move |d, tx| diff_bar_drag(&drag_bars, vertical, d, tx))
        .on_hover_change_any(move |inside, tx| {
            tx.live_only();
            let ink = if inside {
                hover_bars.hover
            } else {
                hover_bars.rest
            };
            if vertical {
                hover_bars.v_fill.set(ink);
            } else {
                hover_bars.h_fill.set(ink);
            }
        })
        .child(
            el().key("thumb-slot")
                .absolute(0.0, 0.0)
                .live_rect(slot)
                .child(
                    el().key("thumb")
                        .absolute(0.0, 0.0)
                        .live_rect(thumb)
                        .radius(DIFF_BAR_THUMB / 2.0)
                        .live_fill(fill),
                ),
        )
}

/// Dragging the thumb scrolls the diff; pressing the track outside the
/// thumb pages toward the press once (the held-repeat paging kit's own
/// bars do is not reproduced).
fn diff_bar_drag(bars: &DiffBars, vertical: bool, d: &mut rune::Drag, tx: &mut rune::Tx) {
    tx.live_only();
    let at = *bars.pos.borrow();
    let (max_off, off, span, start) = if vertical {
        (at.max[1], at.offset[1], at.viewport[1], DIFF_BAR_INSET)
    } else {
        (
            at.max[0],
            at.offset[0],
            at.viewport[0] - bars.gutter_w,
            bars.gutter_w + DIFF_BAR_INSET,
        )
    };
    let Some((_, avail, thumb_len)) = diff_bar_axis(span, max_off, start) else {
        return;
    };
    let target = bars.viewport_path.borrow().clone();
    if target.is_empty() {
        return;
    }
    let travel_max = avail - thumb_len;
    let frac = if max_off > 0.0 {
        (off / max_off).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let thumb_start = DIFF_BAR_EDGE + travel_max * frac;
    let drawn = thumb_len - 2.0 * DIFF_BAR_EDGE;
    let along = if vertical { d.y } else { d.x };
    let delta = if vertical { d.dy } else { d.dx };
    let scroll = |tx: &mut rune::Tx, to: f32| {
        if vertical {
            tx.scroll_bar_to(&target, at.offset[0], to);
        } else {
            tx.scroll_bar_to(&target, to, at.offset[1]);
        }
    };
    match d.phase {
        rune::Phase::Down => {
            if (thumb_start..=thumb_start + drawn).contains(&along) {
                d.data = thumb_start;
            } else {
                // Outside the thumb: page toward the press, then ignore
                // the rest of this gesture (data < 0 marks paging).
                d.data = -1.0;
                let dir = if along < thumb_start { -1.0 } else { 1.0 };
                let to = (off + dir * span * 0.9).clamp(0.0, max_off);
                scroll(tx, to);
            }
        }
        rune::Phase::Move => {
            if d.data < 0.0 {
                return;
            }
            let new_start = (d.data + delta).clamp(DIFF_BAR_EDGE, DIFF_BAR_EDGE + travel_max);
            let f = if travel_max > 0.0 {
                (new_start - DIFF_BAR_EDGE) / travel_max
            } else {
                0.0
            };
            scroll(tx, f * max_off);
        }
        _ => {}
    }
}

/// Rune paints opaque rows so sticky headers and gutters mask the scrolled
/// text. Remove that base after compositing, leaving the pane as the single
/// glass surface. High-contrast ink stays opaque; subtle tints keep their
/// colour difference from the base when drawn back over the pane.
fn diff_glass(base: Color) -> rune::ElementShader {
    static GLASS: std::sync::LazyLock<rune::ShaderSpec> = std::sync::LazyLock::new(|| {
        rune::ShaderSpec::new(
            r#"
            @fragment
            fn fs_main(input: RuneShaderIn) -> @location(0) vec4<f32> {
                let pixel = rune_sample_srgb(input.uv);
                let base = u_rune.params[0].rgb;
                let delta = pixel.rgb - base;
                let d = abs(delta);
                let coverage = min(1.0, max(d.r, max(d.g, d.b)) / 0.4);
                if (coverage < 0.01) { return vec4<f32>(0.0); }
                return rune_from_srgb(vec4<f32>(base + delta / coverage, pixel.a * coverage));
            }
        "#,
        )
    });
    rune::ElementShader::new(&*GLASS).uniform_vec4(base.premul_srgb(1.))
}

/// The subject, author, date and totals shown above a whole-comparison diff
/// (`ui.md`, "Content": コミット全体).
fn diff_header(state: &State, p: &Palette) -> Option<El> {
    let view = state.active_view()?;
    if view.file.is_some() {
        return None;
    }
    let (title, meta) = match &view.comparison.kind {
        gitto_core::ComparisonKind::Commit { commit } => {
            let oid = *commit;
            let info = state.commits().iter().find(|info| info.id == oid);
            match info {
                Some(info) => (
                    info.summary.clone(),
                    format!(
                        "{} · {} · +{} −{}",
                        info.author_name,
                        crate::app::format_time(info.authored_at),
                        view.changes.total_additions,
                        view.changes.total_deletions
                    ),
                ),
                None => (
                    oid.to_hex().chars().take(8).collect::<String>(),
                    format!(
                        "+{} −{}",
                        view.changes.total_additions, view.changes.total_deletions
                    ),
                ),
            }
        }
        _ => (
            state.comparison_label(),
            format!(
                "{} files · +{} −{}",
                view.changes.changes.len(),
                view.changes.total_additions,
                view.changes.total_deletions
            ),
        ),
    };
    Some(
        col()
            .key("diff-summary")
            .w_full()
            .px(12.0)
            .py(6.0)
            .gap(2.0)
            .fill(p.header)
            .border_sides([0.0, 0.0, 1.0, 0.0], p.border)
            .child(text(title).font(strong(state)).color(p.text).truncate())
            .child(text(meta).font(small(state)).color(p.muted).truncate()),
    )
}

#[cfg(test)]
mod gutter_tests {
    use super::*;

    #[test]
    fn the_diff_extra_widens_each_lane_to_five_digits_only() {
        let adv = 7.2;
        let lane = |digits: usize| diff_number_lane(digits, adv);
        // Unified (two lanes): a three-digit file shifts by two lanes'
        // worth of the two missing digits; split shifts by one lane.
        assert_eq!(
            diff_gutter_extra_for_digits(3, adv, 2),
            2.0 * (lane(5) - lane(3))
        );
        assert_eq!(diff_gutter_extra_for_digits(3, adv, 1), lane(5) - lane(3));
        assert!(diff_gutter_extra_for_digits(3, adv, 2) > 0.0);
        // Five digits or more need no shift: the kit gutter already agrees
        // with the five-digit-plus measure, at five and beyond.
        assert_eq!(
            diff_gutter_extra_for_digits(4, adv, 2),
            2.0 * (lane(5) - lane(4))
        );
        assert_eq!(diff_gutter_extra_for_digits(5, adv, 2), 0.0);
        assert_eq!(diff_gutter_extra_for_digits(6, adv, 2), 0.0);
        assert_eq!(diff_gutter_extra_for_digits(9, adv, 1), 0.0);
    }

    #[test]
    fn the_diff_digit_advance_follows_the_font_size() {
        // The lane measure uses the same style the diff draws with, so a
        // larger text size widens every lane (and the five-digit gutter
        // with it) instead of leaving the measure at the old size.
        let small = TextStyle::new(10.0, 400.0).mono().lh(15.0);
        let large = TextStyle::new(20.0, 400.0).mono().lh(30.0);
        assert!(diff_mono_advance(large) > diff_mono_advance(small));
        assert!(
            diff_number_lane(MIN_GUTTER_DIGITS, diff_mono_advance(large))
                > diff_number_lane(MIN_GUTTER_DIGITS, diff_mono_advance(small))
        );
    }
}

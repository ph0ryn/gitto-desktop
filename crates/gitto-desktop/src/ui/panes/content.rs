//! The Content pane: file text, diffs and image comparison.

use super::super::theme::{Palette, SUBROW, code_font, neutral_kit, small, strong, ui_font};
use super::super::widgets::{button, empty_hint, header_row, text_notice, tool};
use crate::app::State;
use crate::session::SourceMode;
use crate::settings::DiffLayout;
use gitto_core::DiffOutcome;
use rune::{Color, El, ScrollSpec, TextStyle, col, el, row, text};
use rune_kit::glyphs as g;
use rune_kit::{ScrollBar, ScrollBarStyle};

mod diff;
use diff::diff_panel;
mod image;
use image::image_panel;

/// Four arrows pointing inward: the collapse counterpart of the kit's
/// outward-corner `FIT` glyph, drawn in the same stroke style and on the
/// same 16-unit grid so the toggle swaps glyphs without changing size.
/// The kit has no inward-corner glyph, so this stays a local custom icon
/// like `PANEL_LEFT` in `ui/status.rs`.
static COLLAPSE: rune::Icon = rune::Icon {
    name: "gitto-collapse",
    view: 16.0,
    body: r#"<path d="M2.5 2.5L6 6M6 2.5V6H2.5M13.5 2.5L10 6M10 2.5V6H13.5M13.5 13.5L10 10M10 13.5V10H13.5M2.5 13.5L6 10M6 13.5V10H2.5" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub(in crate::ui) fn content_pane(state: &State, p: &Palette) -> El {
    let mut pane = col().key("content-pane").grow(1.0).h_full().fill(p.code);
    let tab = state.tabs.active_tab();
    let can_back = tab.map(|tab| tab.navigation.can_back()).unwrap_or(false);
    let can_forward = tab.map(|tab| tab.navigation.can_forward()).unwrap_or(false);
    let mode = tab.map(|tab| tab.point().mode).unwrap_or(SourceMode::File);
    let path = state
        .active_view()
        .and_then(|v| v.file.as_ref())
        .and_then(|file| {
            file.versions
                .new_path
                .as_ref()
                .or(file.versions.old_path.as_ref())
        });
    let mut header = header_row("content-header")
        .gap(6.)
        .px(12.)
        .fill(p.header)
        .child(navigation_button(
            tool("nav-back", "Back", &g::CHEVRON_LEFT, p),
            can_back,
            State::back,
        ))
        .child(navigation_button(
            tool("nav-forward", "Forward", &g::CHEVRON_RIGHT, p),
            can_forward,
            State::forward,
        ));
    let mut crumb = row().grow(1.).min_w(0.).center_y().px(8.);
    if let Some(path) = path {
        crumb = crumb.help(path.display());
        if let Some(parent) = path.parent() {
            crumb = crumb.child(
                text(format!("{parent}/"))
                    .font(ui_font(state))
                    .color(p.muted)
                    .truncate()
                    .shrink()
                    .min_w(0.),
            );
        }
        crumb = crumb.child(
            text(path.name_display())
                .font(strong(state))
                .color(p.text)
                .truncate()
                .shrink()
                .min_w(0.),
        );
    } else {
        crumb = crumb.child(text("Overview").font(strong(state)).color(p.text));
    }
    // One button, not a Diff/File switch: the File view is the default, so
    // the button only ever says "Diff" and is highlighted while the diff
    // shows (`docs/spec.md:57`).
    let diff_active = mode == SourceMode::Diff;
    let mode_button = mode_button(state, p, diff_active, |s| {
        let next = if s.tabs.active_tab().map(|tab| tab.point().mode) == Some(SourceMode::Diff) {
            SourceMode::File
        } else {
            SourceMode::Diff
        };
        s.set_mode(next);
    });
    // Icon-only in both states: the glyph and the accessible name swap
    // with Focus Mode, and the expanded state keeps the selection fill
    // the old text button carried.
    let expand = if state.layout.focus {
        tool("toggle-focus", "Collapse content", &COLLAPSE, p)
            .checked(true)
            .fill(p.selection)
            .on_press(|s: &mut State| s.toggle_focus())
    } else {
        tool("toggle-focus", "Expand content", &g::FIT, p)
            .on_press(|s: &mut State| s.toggle_focus())
    };
    header = header.child(crumb);
    // The Diff button switches the shown file between its text and its
    // diff (`docs/spec.md:57`, `SourceMode` in `session.rs`), so it draws
    // only while a file is open — exactly when the crumb above shows a
    // path instead of "Overview". In the overview there is no file to
    // switch, and the button is absent rather than resident.
    if path.is_some() {
        header = header.child(mode_button);
    }
    if state.viewer_layout().0.content >= 550. {
        // Highlighted like the Diff button while the find bar is open
        // (`mode_button` above): selection fill plus the checked state.
        let find_tool = tool("find-content", "Find in content", &g::SEARCH, p)
            .checked(state.find.open)
            .fill(if state.find.open {
                p.selection
            } else {
                p.control
            })
            .on_press(|s: &mut State| {
                if s.find.open {
                    s.close_find()
                } else {
                    s.open_find()
                }
            });
        header = header.child(find_tool);
    }
    header = header.child(expand);
    pane = pane.child(header);
    if state.find.open {
        pane = pane.child(find_bar(state, p));
    }
    pane = pane.child(content_body(state, p, mode));
    if let Some(tools) = diff_tools(state, p) {
        pane = pane.child(tools);
    }
    pane
}

fn navigation_button(tool: El, enabled: bool, action: fn(&mut State)) -> El {
    if enabled {
        tool.on_press(action)
    } else {
        tool.disabled(true).inert().opacity(0.35)
    }
}

/// The in-content search, inserted under the Content header (`ui.md`: FindBar).
fn find_bar(state: &State, p: &Palette) -> El {
    let count = if state.find.matches.is_empty() {
        "No matches".to_owned()
    } else {
        format!("{} of {}", state.find.current + 1, state.find.matches.len())
    };
    row()
        .key("find-bar")
        .w_full()
        .h(SUBROW)
        .px(8.0)
        .gap(6.0)
        .center_y()
        .fill(p.header)
        .border_sides([0.0, 1.0, 0.0, 0.0], p.border)
        .child(
            rune::text_input(&state.find.query, small(state))
                .key("find-query")
                .label("Find in the open content")
                .placeholder("Find in the open content", p.muted)
                // Centre the glyphs inside the fixed-height field, as the
                // pane filters do (`files.rs`, `commits.rs`): the row's
                // `center_y` centres the field box, but a text input draws
                // its text at the top of the box without top padding.
                .pt(7.)
                .color(p.text)
                // Grow to fill the row, like the pane filter inputs; without
                // a width or grow the input collapses and its placeholder
                // wraps word by word over the count and controls.
                .grow(1.)
                .min_w(0.)
                .h(SUBROW - 8.0)
                .px(6.0)
                .radius(12.)
                .fill(p.field)
                .border(1., p.border)
                .on_edit(|s: &mut State| &mut s.find.query)
                .on_submit(|s: &mut State, tx: &mut rune::Tx| s.find_next(true, tx)),
        )
        .child(
            text(count)
                .key("find-count")
                .font(small(state))
                .color(p.muted)
                .truncate(),
        )
        .child(
            tool("find-prev", "Previous match", &g::CHEVRON_LEFT, p)
                .on_press(|s: &mut State, tx: &mut rune::Tx| s.find_next(false, tx)),
        )
        .child(
            tool("find-next", "Next match", &g::CHEVRON_RIGHT, p)
                .on_press(|s: &mut State, tx: &mut rune::Tx| s.find_next(true, tx)),
        )
        .child(
            tool("find-close", "Close find", &g::CLOSE, p).on_press(|s: &mut State| s.close_find()),
        )
}

/// The header's Diff button: always labeled "Diff", highlighted only while
/// the diff shows; the File view is the unhighlighted default
/// (`docs/spec.md:57`).
fn mode_button(
    state: &State,
    p: &Palette,
    active: bool,
    on_press: impl Fn(&mut State) + 'static,
) -> El {
    let help = if active {
        "Switch to file"
    } else {
        "Switch to diff"
    };
    button("mode-diff", help, p)
        .h(28.)
        .px(12.)
        .help(help)
        .checked(active)
        .fill(if active { p.selection } else { p.control })
        .on_press(on_press)
        .child(
            text("Diff")
                .font(small(state))
                .color(if active { p.accent } else { p.text }),
        )
}

/// Whether the body is showing a text diff (a file's or the whole
/// comparison's), which is when the floating diff tools apply.
fn showing_diff(state: &State) -> bool {
    let Some(tab) = state.tabs.active_tab() else {
        return false;
    };
    if tab.point().mode != SourceMode::Diff {
        return false;
    }
    let Some(view) = state.active_view() else {
        return false;
    };
    match &view.file {
        None => !view.files.is_empty(),
        Some(file) => matches!(file.diff, DiffOutcome::Text(_)),
    }
}

/// The Unified/Split switch floating at the content's bottom-right while
/// a text diff shows: both layouts side by side, the active one
/// highlighted (`docs/spec.md:57`). Line wrapping lives in Settings. The
/// highlight is a single pill behind the active segment — the inactive
/// segment is plain text on the track — and the pill slides to the newly
/// active segment on the kit control spring, the same sliding indicator
/// `rune_kit::SegmentedControl` uses.
fn diff_tools(state: &State, p: &Palette) -> Option<El> {
    if !showing_diff(state) {
        return None;
    }
    let split = state.settings.diff_layout == DiffLayout::Split;
    // Track geometry shared by the segments and the indicator, so the
    // pill lands exactly on the active segment: segment widths are fixed
    // to their measured label widths (plus the segments' own x padding),
    // and the pill's x is the track padding plus every segment before the
    // active one, with the track gaps between them.
    const TRACK_PAD: f32 = 3.0;
    const TRACK_GAP: f32 = 2.0;
    const SEG_H: f32 = 24.0;
    const SEG_PAD_X: f32 = 8.0;
    let seg_w =
        |label: &str| rune::text::measure(label, &[], small(state), None).0 + 2.0 * SEG_PAD_X;
    let unified_w = seg_w("Unified");
    let split_w = seg_w("Split");
    let (indicator_x, indicator_w) = if split {
        (TRACK_PAD + unified_w + TRACK_GAP, split_w)
    } else {
        (TRACK_PAD, unified_w)
    };
    Some(
        row()
            .key("diff-tools")
            .pin(None, None, Some(12.0), Some(12.0))
            .gap(TRACK_GAP)
            .padding(TRACK_PAD)
            .radius(16.)
            .fill(p.menu)
            .backdrop_blur(12.0)
            // No presence fade: it would dilute the backdrop blur with the
            // sharp diff behind the tools (see `overlays::scrim`).
            .transition(rune::Transition::none())
            .border(1.0, p.border)
            .shadow(6.0, 12.0, Color::BLACK.alpha(0.20))
            .child(
                el().key("diff-tools-indicator")
                    .absolute(indicator_x, TRACK_PAD)
                    .w(indicator_w)
                    .h(SEG_H)
                    .radius(SEG_H / 2.0)
                    .fill(p.selection)
                    .token_motion(rune::tok::motion::SNAPPY)
                    .a11y_hidden(),
            )
            .child(layout_segment(
                state,
                p,
                "diff-tools-unified",
                "Unified",
                DiffLayout::Unified,
                !split,
                unified_w,
            ))
            .child(layout_segment(
                state,
                p,
                "diff-tools-split",
                "Split",
                DiffLayout::Split,
                split,
                split_w,
            )),
    )
}

/// One side of the floating Unified/Split switch: plain text on the
/// track (no pill of its own in either state); the switch's single
/// indicator pill shows behind the active side.
fn layout_segment(
    state: &State,
    p: &Palette,
    key: &str,
    label: &str,
    layout: DiffLayout,
    active: bool,
    width: f32,
) -> El {
    row()
        .key(key.to_owned())
        .w(width)
        .h(24.0)
        .px(8.0)
        .center_y()
        .radius(12.)
        .focusable(true)
        .role("button")
        .label(format!("Show {label} diff"))
        .checked(active)
        .cursor(rune::Cursor::Pointer)
        .on_press(move |s: &mut State| {
            s.settings.diff_layout = layout;
            s.save_settings();
        })
        .child(text(label.to_owned()).font(small(state)).color(if active {
            p.accent
        } else {
            p.text
        }))
}

fn content_body(state: &State, p: &Palette, mode: SourceMode) -> El {
    if state.active_view().is_none()
        && let Some(tab) = state.tabs.active_tab()
        && let Some(failure) = &tab.failure
    {
        return text_notice(
            state,
            p,
            &format!("This comparison cannot be shown: {failure}"),
        );
    }
    let Some(view) = state.active_view() else {
        return empty_hint(state, p, "Loading…", "Reading the repository");
    };
    // With no file selected the whole comparison shows as a diff in either
    // mode; the File default only governs which view a selected file opens in.
    if view.file.is_none() {
        if view.files.is_empty() {
            // Nothing is selected, so the title names the selection, never
            // the comparison's change count: "No changes" is the Changes
            // pane's own empty title (`changes.rs`), and borrowing it here
            // reads as if the Overview were that pane. A genuinely empty
            // comparison is scoped to itself in the subtitle instead; with
            // changes present but no file read, the missing preview is the
            // fact to state.
            let (title, body) = if view.changes.changes.is_empty() {
                (
                    "No file selected",
                    "This comparison has no changes. \
                     Select a file to read its contents.",
                )
            } else {
                (
                    "No preview available",
                    "Select a file to read its contents.",
                )
            };
            return empty_hint(state, p, title, body);
        }
        return diff_panel(state, p);
    }
    let Some(file) = &view.file else {
        return empty_hint(
            state,
            p,
            "No file selected",
            "Choose a change in Changes or a file in Files.",
        );
    };
    match (&file.diff, mode) {
        (DiffOutcome::Text(_), SourceMode::Diff) => diff_panel(state, p),
        (DiffOutcome::Text(_), SourceMode::File) => file_surface(state, p, file),
        (DiffOutcome::NotText { .. }, mode) => image_panel(state, p, mode == SourceMode::Diff),
        (DiffOutcome::Unavailable { failure, .. }, _) => {
            text_notice(state, p, &format!("The file could not be read: {failure}"))
        }
    }
}

/// Minimum width of the line-number gutter, in digits: the column is five
/// digits wide whatever the file, with the kit's symmetric 10 pt padding on
/// each side of the digit lane, and the numbers right-aligned inside it
/// (the kit draws them `Align::End` across the lane, so short numbers end
/// at the same right edge as long ones). Only a file whose numbers reach
/// six digits widens the column, by exactly the extra digit.
const MIN_GUTTER_DIGITS: usize = 5;

fn decimal_digits(n: usize) -> usize {
    (n.max(1).ilog10() as usize) + 1
}

/// The file view's gutter width for `line_count` lines: the kit measure for
/// at least [`MIN_GUTTER_DIGITS`] digits (the measured width of that many
/// `8` glyphs plus 2x10 pt of padding), wider only when the line count
/// itself needs more digits.
fn file_gutter_w(line_count: usize, style: TextStyle) -> f32 {
    rune_kit::code_editor::gutter_width_for_digits(
        decimal_digits(line_count).max(MIN_GUTTER_DIGITS),
        style,
    )
}

fn file_surface(state: &State, p: &Palette, file: &crate::load::LoadedFile) -> El {
    let side = if matches!(file.view.new.state, gitto_core::ContentState::Absent) {
        &file.view.old
    } else {
        &file.view.new
    };
    let Some(content) = crate::load::side_text(side) else {
        return text_notice(state, p, "This version is not text.");
    };
    if content.is_empty() {
        return text_notice(state, p, "Empty file.");
    }
    let path = side.version.path().display();
    let language = rune_kit::syntax::lang_for_path(&path).map(str::to_owned);
    let wrap = state.settings.wrap;
    // The pane supplies the reading surface. The kit gutter's own fill is
    // transparent: the gutter column behind the code (`file-gutter-column`
    // below) carries the header tint over the full height of the body, so
    // the column (tint and right border) continues below the last line
    // instead of ending with the text, and through the bottom scroll-bar
    // strip under the gutter. The kit gutter's right border is cleared too
    // (`border_muted` paints nothing else in a plain code view): the fixed
    // column draws the one border line at full height, so at the last line
    // the line is extended, not joined by a second element's overlapping
    // border at its joint.
    let mut kit = neutral_kit(p);
    kit.c.layer_01 = Color::TRANSPARENT;
    let gutter_border = kit.c.border_muted;
    kit.c.border_muted = Color::TRANSPARENT;
    let handle = state.code_layout.clone();
    let style = code_font(state);
    let active_line = state
        .find_current_line()
        .map(|line| line.saturating_sub(1) as usize);
    // One line-start scan per frame feeds every consumer: the gutter width's
    // line count below, the kit code view and the standalone gutter each
    // otherwise re-scan `content` for the same table.
    let line_starts = rune_kit::code_editor::source_line_starts(content);
    let line_count = line_starts.len();
    let view = rune_kit::CodeView::new(content)
        .plain()
        .line_starts(&line_starts)
        .language_opt(language)
        .wrap(wrap)
        .wrap_anywhere(wrap)
        .by_line(wrap)
        .style(style)
        .gutter_digits(MIN_GUTTER_DIGITS)
        .padding(16., 14.)
        .active_line(active_line)
        .layout_handle(&handle);
    // Unwrapped, the outer viewport below owns both axes (`internal_scroll` off): the
    // code view's own sideways scroller would otherwise absorb the horizontal overflow
    // and leave the outer (visible) viewport nothing to show a horizontal bar for. The
    // line-number gutter is then built standalone beside the code — CodeView's built-in
    // gutter is not sticky, so it would scroll away with the code — and pinned to the
    // left edge with `sticky_left`. Its width is the one the horizontal bar's track
    // starts after, so the bar never runs under the numbers.
    // The width of the line-number gutter in both modes, at least five
    // digits wide (`MIN_GUTTER_DIGITS`): the wrapped view's built-in gutter
    // is told the same minimum (`gutter_digits` above), and the standalone
    // gutter below it is built to this width when unwrapped. A file whose
    // numbers reach six digits widens both by the same measure.
    let gutter_w = file_gutter_w(line_count, style);
    let code = if wrap {
        view.build(&kit)
    } else {
        let code = view.line_numbers(false).internal_scroll(false).build(&kit);
        let gutter = rune_kit::LineNumberGutter::new(content)
            .style(style)
            .line_starts(&line_starts)
            .width(gutter_w)
            .pad_y(14.)
            .active_line(active_line)
            .build(&kit)
            .sticky_left(0.0);
        // The code root is `w_full`, so it takes the row's inner width; reserving the
        // gutter's width again on the right keeps gutter + code exactly filling the
        // row, so the code's right padding ends the scrollable width (not cut short).
        row()
            .key("file-code")
            .pr(gutter_w)
            .child(gutter)
            .child(code)
    };
    let mut body = col().key("file-body").w_full().grow(1.0).min_h(0.0);
    body = if wrap {
        body.scroll(ScrollSpec::default())
    } else {
        body.scroll_xy()
    };
    let body = body
        .child(code)
        .on_scroll_offset(move |pos| handle.set_scroll_offset(pos.offset));
    // Kit scroll bars in gutter mode: the vertical strip sits beside (right)
    // the viewport and the horizontal below (bottom) it, over the pane
    // background, never over the code. The vertical bar's room is the
    // sibling lane right of the wrapper (`file-v-bar-lane` below) rather
    // than padding on the viewport: in kit's gutter mode the track is
    // placed immediately beside the viewport, so it draws in the lane
    // while the wrapper takes the width the lane leaves. The horizontal
    // bar keeps its room in the viewport's bottom padding, and starts
    // `gutter_w` in — at the line-number gutter's right edge. The reserved
    // corner stays empty when both bars show. The wrapper keeps this
    // viewport's key and scroll handler, so anchor scrolling is unchanged.
    let vertical = content_scroll_bar(p);
    let strip = vertical.strip();
    let body = if wrap {
        body.scroll_bar_styled(vertical)
    } else {
        let horizontal = vertical.horizontal().track_offset(gutter_w, 0.0);
        body.scroll_bars_xy_styled(vertical, horizontal).pb(strip)
    };
    // Sized as a row child that takes the width the lane leaves: the kit
    // wrapper's built `w_full` would claim the row's whole width.
    let body = body.w(0.0).min_w(0.0).grow(1.0).h_full();
    // The gutter column as a fixed element behind the code: full body height
    // (including the reserved bottom strip), header tint over the pane, with
    // the gutter's right border. The kit gutter above it is transparent, so
    // the tint is laid once; the numbers still scroll and stick with the
    // code, only the column behind them stays. Over the rest of the strips
    // the pane's code background shows, matching the rows.
    col()
        .key("file-body-wrap")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(
            el().key("file-gutter-column")
                .absolute(0.0, 0.0)
                .w(gutter_w)
                .h_full()
                .fill(p.header)
                .border_sides([0.0, 1.0, 0.0, 0.0], gutter_border)
                .inert()
                .a11y_hidden(),
        )
        .child(
            row()
                .key("file-body-row")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .child(body)
                // The vertical bar's lane: a bare sibling strip with no
                // decoration of its own, reserving the kit track's room
                // beside the viewport. Inert, so the overflowing track
                // the kit draws over it (inside the wrapper to its left)
                // stays the hit target there.
                .child(
                    el().key("file-v-bar-lane")
                        .w(strip)
                        .min_w(strip)
                        .h_full()
                        .inert()
                        .a11y_hidden(),
                ),
        )
}

/// The one scroll bar style for the whole Content pane, file and diff alike:
/// a 12 pt gutter strip (room the caller reserves beside/below the viewport)
/// with an 8 pt thumb pill in palette `muted` at 35% alpha (55% hovered),
/// always shown while the content overflows. No trough is painted: the
/// strip stays the pane background. The transparent trough slot exists only
/// to keep the style off kit's certified pose-chrome lane (kit certifies
/// only trough-free vertical styles, `scroll_bar/pose_chrome.rs`), so the
/// vertical bar paints as an ordinary element in the reserved strip — the
/// same lane as the horizontal bar — instead of platform scroll chrome
/// drawn over the viewport's edge.
fn content_scroll_bar(p: &Palette) -> ScrollBarStyle {
    ScrollBarStyle::native(p.muted.alpha(0.35), p.muted.alpha(0.55))
        .webkit_parts(12.0, 2.0, 4.0)
        .always_visible()
        .track(Color::TRANSPARENT)
}

#[cfg(test)]
mod gutter_tests {
    use super::*;

    #[test]
    fn the_file_gutter_is_five_digits_wide_until_the_numbers_need_more() {
        // The style only sets the scale: equal digit counts measure equal,
        // and six digits measure wider than five, whatever the metrics are.
        let style = TextStyle::new(13.0, 400.0).mono();
        let five = file_gutter_w(28, style);
        assert_eq!(five, file_gutter_w(9_999, style));
        assert_eq!(five, file_gutter_w(99_999, style));
        let six = file_gutter_w(100_000, style);
        assert!(six > five, "six digits widen: {six} vs five {five}");
        assert_eq!(six, file_gutter_w(999_999, style));
        assert!(file_gutter_w(1_000_000, style) > six);
    }

    #[test]
    fn decimal_digit_counts_match_the_kit_measure() {
        assert_eq!(decimal_digits(0), 1);
        assert_eq!(decimal_digits(1), 1);
        assert_eq!(decimal_digits(9), 1);
        assert_eq!(decimal_digits(10), 2);
        assert_eq!(decimal_digits(99_999), 5);
        assert_eq!(decimal_digits(100_000), 6);
    }
}

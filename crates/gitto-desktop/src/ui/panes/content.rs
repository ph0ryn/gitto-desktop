//! The Content pane: file text, diffs and image comparison.

use std::cell::RefCell;
use std::rc::Rc;

use rune::{Color, El, Live, ScrollPos, ScrollSpec, TextStyle, col, el, row, text};
use rune_kit::glyphs as g;
use rune_kit::{ScrollBar, ScrollBarStyle};

use crate::app::{ImagePair, ImageState, State};
use crate::session::SourceMode;
use crate::settings::DiffLayout;
use gitto_core::DiffOutcome;

use super::super::theme::{Palette, SUBROW, code_font, neutral_kit, small, strong, ui_font};
use super::super::widgets::{button, empty_hint, header_row, text_notice, tool};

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
    let view = rune_kit::CodeView::new(content)
        .plain()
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
    let line_count = content.bytes().filter(|b| *b == b'\n').count() + 1;
    let gutter_w = file_gutter_w(line_count, style);
    let code = if wrap {
        view.build(&kit)
    } else {
        let code = view.line_numbers(false).internal_scroll(false).build(&kit);
        let gutter = rune_kit::LineNumberGutter::new(content)
            .style(style)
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
    // Kit scroll bars in gutter mode: the strips sit beside (right) and below (bottom)
    // the viewport in room reserved by the wrapper's padding, over the pane background,
    // never over the code. The reserved corner stays empty when both bars show. The
    // horizontal track starts `gutter_w` in — at the line-number gutter's right edge.
    // The wrapper keeps this viewport's key and scroll handler, so anchor scrolling is
    // unchanged.
    let vertical = content_scroll_bar(p);
    let strip = vertical.strip();
    let body = if wrap {
        body.scroll_bar_styled(vertical).pr(strip)
    } else {
        let horizontal = vertical.horizontal().track_offset(gutter_w, 0.0);
        body.scroll_bars_xy_styled(vertical, horizontal)
            .pr(strip)
            .pb(strip)
    };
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
        .child(body)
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

/// The Kit diff of the whole comparison or the selected file.
fn diff_panel(state: &State, p: &Palette) -> El {
    let mut kit = neutral_kit(p);
    let base = p.code.alpha(1.);
    kit.c.bg_base = base;
    kit.c.layer_01 = base.mix(p.text, if p.dark { 0.025 } else { 0.12 });
    kit.c.text_base = p.text;
    kit.c.text_muted = p.muted;
    kit.c.text_faint = p.muted;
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
    // start: the vertical hugs the viewport top (below the sticky file
    // header while a whole comparison shows), the horizontal starts after
    // the widest shown file's line-number gutter. The strips' room is
    // reserved by padding the diff root on the right (and below while
    // unwrapped), so both tracks sit over the pane background outside the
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
                let extra = if single {
                    let extra = diff_gutter_extra(&diff.files()[f], adv, lanes);
                    shift = extra;
                    extra
                } else {
                    0.0
                };
                diff_view.annotation_gutter_w(diff, f) + extra
            })
            .fold(0.0_f32, f32::max);
        (w, shift)
    };
    let bars = Rc::new(DiffBars::new(header_top, gutter_w, gutter_shift, wrap, p));
    let on_scroll = Rc::clone(&bars);
    let diff = diff_view
        .scroll_bar(false)
        .on_scroll_offset(move |at| on_scroll.update(at))
        .build(state, &kit);
    // The root fill is the normal (context) row background: kit derives both
    // from `bg_base`, which is the opaque pane code colour set above, and a
    // context row paints exactly that. Stating it here keeps the reserved
    // strips (and the corner) on the normal-row colour even where the root
    // fill is what paints the padding. (The glass shader below turns those
    // base pixels transparent over the pane, rows and strips alike.)
    let diff = diff.fill(base);
    let diff = if wrap {
        diff.pl(gutter_shift).pr(strip)
    } else {
        diff.pl(gutter_shift).pr(strip).pb(strip)
    };
    let diff = diff.child(diff_bar_element(&bars, true));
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
            .child(diff)
    } else {
        panel.child(diff)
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

fn diff_gutter_extra(file: &rune_kit::diff::FileDiff, adv: f32, lanes: usize) -> f32 {
    let natural = decimal_digits(file.last_line() as usize).max(3);
    diff_gutter_extra_for_digits(natural, adv, lanes)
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
/// The visible span excludes `top` — the sticky header height for the
/// vertical bar, the line-number gutter width for the horizontal one — so
/// the thumb is sized to the span the track actually pages through.
fn diff_bar_axis(viewport_len: f32, max_off: f32, top: f32) -> Option<(f32, f32, f32)> {
    let span = viewport_len - top;
    let avail = span - 2.0 * DIFF_BAR_INSET;
    if max_off <= 0.0 || avail < DIFF_BAR_MIN_THUMB {
        return None;
    }
    let thumb = (avail * span / (span + max_off)).clamp(DIFF_BAR_MIN_THUMB, avail);
    Some((top + DIFF_BAR_INSET, avail, thumb))
}

/// Live geometry for the diff's own scroll bars (see `diff_panel`), driven
/// by the diff view's `on_scroll_offset` notifications and dragged through
/// `Tx::scroll_bar_to` on the internal scroll viewport.
struct DiffBars {
    pos: RefCell<ScrollPos>,
    viewport_path: RefCell<String>,
    top: f32,
    gutter_w: f32,
    /// The single-file gutter's left shift: the diff root is padded left by
    /// this much, so the vertical bar's x (the scroll viewport's right edge
    /// in root coordinates) sits this far past the viewport width.
    shift: f32,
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
    fn new(top: f32, gutter_w: f32, shift: f32, wrap: bool, p: &Palette) -> Self {
        // Same ink as `content_scroll_bar` (the file view's style), applied
        // to live fills so hover can deepen it without a view commit.
        let rest = p.muted.alpha(0.35);
        Self {
            pos: RefCell::new(ScrollPos::default()),
            viewport_path: RefCell::new(String::new()),
            top,
            gutter_w,
            shift,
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
        match diff_bar_axis(at.viewport[1], at.max[1], self.top) {
            Some((start, avail, thumb_len)) => {
                let travel = avail - thumb_len;
                let frac = (at.offset[1] / at.max[1].max(f32::MIN_POSITIVE)).clamp(0.0, 1.0);
                self.v_track
                    .set([at.viewport[0] + self.shift, start, DIFF_BAR_STRIP, avail]);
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
                self.v_track.set([
                    at.viewport[0] + self.shift,
                    self.top + DIFF_BAR_INSET,
                    DIFF_BAR_STRIP,
                    0.0,
                ]);
                self.v_slot
                    .set([DIFF_BAR_EDGE, DIFF_BAR_EDGE, DIFF_BAR_THUMB, 0.0]);
                self.v_thumb.set([0.0, 0.0, DIFF_BAR_THUMB, 0.0]);
            }
        }
        if self.wrap {
            return;
        }
        match diff_bar_axis(at.viewport[0], at.max[0], self.gutter_w) {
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

/// One diff scroll bar element: a track in the reserved strip beside (or
/// below) the diff root with its thumb pill. Both axes share the handler;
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
            if let Some((parent, _)) = path.rsplit_once('/') {
                *path_bars.viewport_path.borrow_mut() = format!("{parent}/scroll");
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
    let (vp_len, max_off, off, top) = if vertical {
        (at.viewport[1], at.max[1], at.offset[1], bars.top)
    } else {
        (at.viewport[0], at.max[0], at.offset[0], bars.gutter_w)
    };
    let Some((_, avail, thumb_len)) = diff_bar_axis(vp_len, max_off, top) else {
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
                let to = (off + dir * (vp_len - top) * 0.9).clamp(0.0, max_off);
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
            let info = state.commits().into_iter().find(|info| info.id == oid);
            match info {
                Some(info) => (
                    info.summary,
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

/// Images before and after, side by side at the same magnification
/// (`docs/spec.md:59`, `ui.md`: 変更前後を同じ倍率で並べる).
fn image_panel(state: &State, p: &Palette, compare: bool) -> El {
    let Some(pair) = state.active_image_pair() else {
        return text_notice(state, p, "The binary content is not available.");
    };
    let (left, right) = if compare {
        (
            Some(("Before", &pair.old, pair.old_image.as_ref())),
            Some(("After", &pair.new, pair.new_image.as_ref())),
        )
    } else if pair.new_image.is_some() || matches!(pair.new, ImageState::Bytes(_)) {
        (None, Some(("After", &pair.new, pair.new_image.as_ref())))
    } else {
        (Some(("Before", &pair.old, pair.old_image.as_ref())), None)
    };
    let scale = image_scale(state, compare, pair);
    let mut row = row()
        .key("image-compare")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .padding(12.0)
        .gap(12.0)
        .center();
    for side in [left, right].into_iter().flatten() {
        row = row.child(image_side(state, p, side.0, side.1, side.2, scale));
    }
    row
}

/// One magnification for both sides, so their pixels stay comparable.
fn image_scale(state: &State, compare: bool, pair: &ImagePair) -> f32 {
    let sizes = [pair.old_image.as_ref(), pair.new_image.as_ref()]
        .into_iter()
        .flatten()
        .filter_map(|image| image.intrinsic_size())
        .collect::<Vec<_>>();
    let max_w = sizes
        .iter()
        .map(|size| size[0])
        .fold(0.0_f32, f32::max)
        .max(1.0);
    let max_h = sizes
        .iter()
        .map(|size| size[1])
        .fold(0.0_f32, f32::max)
        .max(1.0);
    let content = state.viewer_layout().0.content;
    let available = if compare {
        (content - 72.0) / 2.0
    } else {
        content - 48.0
    };
    (available.max(80.0) / max_w).min(420.0 / max_h).min(1.0)
}

fn image_side(
    state: &State,
    p: &Palette,
    label: &str,
    side: &ImageState,
    image: Option<&rune::Image>,
    scale: f32,
) -> El {
    let mut column = col().key(format!("image-side-{label}")).gap(6.0).center();
    column = column.child(text(label).font(strong(state)).color(p.text));
    if let ImageState::Bytes(_) = side {
        if let Some(image) = image {
            if let Some(error) = image.error() {
                column = column.child(
                    text(format!("The image could not be decoded: {}", error.0))
                        .font(small(state))
                        .color(p.deletion)
                        .wrap(),
                );
            } else if let Some(size) = image.intrinsic_size() {
                let [width, height] = size;
                column = column.child(
                    el().key(format!("image-{label}"))
                        .w(width * scale)
                        .h(height * scale)
                        .radius(14.)
                        .border(1., p.border)
                        .pixels(image.pixels()),
                );
            } else {
                column = column.child(
                    el().key(format!("image-{label}"))
                        .w(220.0)
                        .h(160.0)
                        .radius(14.)
                        .border(1., p.border)
                        .pixels_fit(image.pixels(), rune::SurfaceFit::Fit),
                );
            }
        } else {
            column = column.child(
                text("The image is still decoding.")
                    .font(small(state))
                    .color(p.muted),
            );
        }
    } else {
        let reason = crate::app::image_state_label(side)
            .unwrap_or_else(|| "This image is not shown.".to_owned());
        column = column.child(
            col()
                .key(format!("image-note-{label}"))
                .w(220.0)
                .h(120.0)
                .center()
                .padding(8.0)
                .radius(14.)
                .border(1., p.border)
                .fill(p.header)
                .child(text(reason).font(small(state)).color(p.muted).wrap()),
        );
    }
    column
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
    fn decimal_digit_counts_match_the_kit_measure() {
        assert_eq!(decimal_digits(0), 1);
        assert_eq!(decimal_digits(1), 1);
        assert_eq!(decimal_digits(9), 1);
        assert_eq!(decimal_digits(10), 2);
        assert_eq!(decimal_digits(99_999), 5);
        assert_eq!(decimal_digits(100_000), 6);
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

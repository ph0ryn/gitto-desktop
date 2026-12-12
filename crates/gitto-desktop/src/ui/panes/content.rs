//! The Content pane: file text, diffs and image comparison.

use rune::{Color, El, ScrollSpec, col, el, row, text};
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
            return empty_hint(
                state,
                p,
                if view.changes.changes.is_empty() {
                    "No changes"
                } else {
                    "No preview available"
                },
                "Select a file to read its contents.",
            );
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
    // The pane supplies the reading surface. Keep the gutter translucent too.
    let mut kit = neutral_kit(p);
    kit.c.layer_01 = p.header;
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
    let gutter_w = if wrap {
        0.0
    } else {
        let line_count = content.bytes().filter(|b| *b == b'\n').count() + 1;
        rune_kit::code_editor::gutter_width_for_lines(line_count, style)
    };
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
    if wrap {
        body.scroll_bar_styled(vertical).pr(strip)
    } else {
        let horizontal = vertical.horizontal().track_offset(gutter_w, 0.0);
        body.scroll_bars_xy_styled(vertical, horizontal)
            .pr(strip)
            .pb(strip)
    }
}

/// The one scroll bar style for the whole Content pane, file and diff alike:
/// a 14 pt gutter strip (room the caller reserves beside/below the viewport)
/// with a 10 pt thumb pill in palette `muted` at 55% alpha (85% hovered),
/// over a faint muted trough, always shown while the content overflows.
/// The trough fill matters beyond visibility: kit certifies only
/// trough-free vertical styles for its pose-chrome lane, so with a trough the
/// vertical bar paints as an ordinary element in the reserved strip — the
/// same lane as the horizontal bar — instead of platform scroll chrome
/// drawn over the viewport's edge.
fn content_scroll_bar(p: &Palette) -> ScrollBarStyle {
    ScrollBarStyle::native(p.muted.alpha(0.55), p.muted.alpha(0.85))
        .webkit_parts(14.0, 2.0, 4.0)
        .always_visible()
        .track(p.muted.alpha(0.14))
        .track_hover(p.muted.alpha(0.20))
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
    let diff_view = rune_kit::diff::DiffView::new(
        |s: &State| s.active_diff(),
        |s: &mut State| s.active_diff_mut(),
    )
    .header_height(if state.active_diff().only().is_some() {
        0.
    } else {
        36.
    })
    .key("diff-view")
    .focusable(true)
    .on_visible_file(|s: &mut State, file| s.note_visible_file(file))
    .on_visible_rows(|s: &mut State, range| s.mark_visible_diff(range));
    // The same gutter-mode bars as the file view, mounted by the diff view
    // itself — vertical only while wrapped, both axes while unwrapped. The
    // unwrapped horizontal track starts after the line-number gutter (the
    // widest file's, since one bar serves the whole viewport) instead of
    // running under the sticky numbers; kit gives the vertical track the
    // same track offset, which still clears the sticky file header. The
    // strips' room is reserved by padding the diff root on the right (and
    // below while unwrapped), so both tracks sit over the pane background
    // outside the scroll viewport and the bottom-right corner stays empty.
    let style = content_scroll_bar(p);
    let strip = style.strip();
    let wrap = state.settings.wrap;
    let style = if wrap {
        style
    } else {
        let diff = state.active_diff();
        let files = match diff.only() {
            Some(f) => f..f.saturating_add(1).min(diff.files().len()),
            None => 0..diff.files().len(),
        };
        let gutter_w = files
            .map(|f| diff_view.annotation_gutter_w(diff, f))
            .fold(0.0_f32, f32::max);
        style.track_offset(gutter_w, 0.0)
    };
    let diff = diff_view.scroll_bar_styled(style).build(state, &kit);
    let diff = if wrap {
        diff.pr(strip)
    } else {
        diff.pr(strip).pb(strip)
    };
    panel.child(if p.code.a == 1. {
        diff
    } else {
        diff.shader(diff_glass(base))
    })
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

//! The pane layout around the content area.

use rune::{AnimExt, El, Transition, col, el, row};
use rune_kit::shell::TabOrientation;

use crate::settings::Pane;

use super::chrome::tab_strip;
use super::panes::changes::changes_pane;
use super::panes::commits::commits_pane;
use super::panes::content::content_pane;
use super::panes::files::files_pane;
use super::theme::{Palette, neutral_kit};
use super::widgets::pane_toggle;
use crate::app::State;

pub(super) fn workspace(state: &State, p: &Palette) -> El {
    let (widths, stacked) = state.viewer_layout();
    let viewer = viewer(state, p, widths, stacked);
    let inner = if widths.rail > 0. {
        let rail = rail(state, p, widths.rail);
        let ratio = if widths.total() > 0.0 {
            widths.rail / widths.total()
        } else {
            0.2
        };
        rune_kit::shell::SplitPane::horizontal(ratio, rail, viewer)
            .key("split-rail")
            .min_sizes(widths.rail.min(120.0), 360.0)
            .divider_width(1.0)
            .divider_color(p.border)
            .handle_size(8.0)
            .on_change(|s: &mut State, ratio| s.set_rail_ratio(ratio))
            .on_double_press(|s: &mut State| s.reset_rail())
            .build(&neutral_kit(p))
    } else {
        viewer
    };
    el().key("workspace")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(inner)
}

fn rail(state: &State, p: &Palette, width: f32) -> El {
    let collapsed = width < crate::settings::RAIL_MIN;
    col()
        .key("rail")
        .w(width)
        .h_full()
        .py(6.0)
        .gap(3.0)
        .fill(p.titlebar)
        .border_sides([0., 0., 0., 1.], p.border)
        .child(
            col()
                .key("rail-tabs-box")
                .w_full()
                .grow(1.)
                .min_h(0.)
                .child(tab_strip(
                    state,
                    p,
                    "rail-tabs",
                    TabOrientation::Vertical,
                    collapsed,
                    None,
                )),
        )
}

/// One pane in its slot. The slot keeps its tree position in every state;
/// folding only retargets its width (to the folded strip, or 0 in Focus
/// Mode), so the slot's frame springs and the neighbours slide instead of
/// remounting at new paths and fading/sliding in from an offset. The body
/// keeps its full width, pinned to one edge and clipped by the slot (the
/// rune-kit dock pattern), so the pane compresses away instead of
/// squashing; the restore strip rides the slot's trailing edge over it.
fn dock(
    pane_el: El,
    host_key: &'static str,
    body_key: &'static str,
    body_w: f32,
    shown: bool,
    trailing: bool,
    strip: Option<El>,
) -> El {
    // The body's scroll rows can paint past the slot's clip in the real
    // presenter, so a folded body also fades out at the tail of the slide
    // (the rune-kit dock does the same): solid while it folds, gone once
    // closed. Opening fades in quickly as the slot springs back.
    let fade: rune::Anim = if shown {
        rune::Curve::tween(0.12, rune::Easing::EASE_OUT).into()
    } else {
        rune::Curve::tween(0.12, rune::Easing::EASE_IN).delay(0.22)
    };
    let mut body = el()
        .key(body_key)
        .w(body_w)
        .h_full()
        .pin(
            if trailing { None } else { Some(0.0) },
            Some(0.0),
            if trailing { Some(0.0) } else { None },
            Some(0.0),
        )
        .opacity(if shown { 1.0 } else { 0.0 })
        .opacity_motion(fade)
        .transition(Transition::none())
        .child(pane_el.w_full().h_full().min_w(0.0).min_h(0.0));
    if !shown {
        body = body.inert().a11y_hidden();
    }
    // clip_x, not clip_soft: a soft clip only fades edges and never crops,
    // so the full-width body would bleed past the folded slot over its
    // neighbours (the rune-kit dock also fades its body out and lets the
    // main pane paint over the overflow; ours stays opaque, so crop hard).
    let mut host = el().key(host_key).h_full().clip_x().child(body);
    if let Some(strip) = strip {
        host = host.child(strip.pin(None, Some(0.0), Some(0.0), Some(0.0)));
    }
    host
}

fn viewer(state: &State, p: &Palette, widths: crate::settings::PaneWidths, stacked: bool) -> El {
    let kit = neutral_kit(p);
    let shown = state.layout.shown();
    let focus = state.layout.focus;
    let strip = |pane: Pane, visible: bool| {
        if visible || focus {
            None
        } else {
            Some(pane_toggle(p, pane, true))
        }
    };
    let files = dock(
        files_pane(state, p),
        "files-dock",
        "files-body",
        if shown.files {
            widths.files
        } else {
            state.layout.files
        },
        shown.files,
        false,
        strip(Pane::Files, shown.files),
    );
    let right = if stacked {
        rune_kit::shell::SplitPane::vertical(
            state.stack_ratio,
            dock(
                changes_pane(state, p),
                "changes-dock",
                "changes-body",
                widths.changes,
                shown.changes,
                false,
                None,
            ),
            dock(
                commits_pane(state, p),
                "commits-dock",
                "commits-body",
                widths.changes,
                shown.commits,
                false,
                None,
            ),
        )
        .key("stack-right")
        .min_sizes(120., 148.)
        .divider_width(1.)
        .divider_color(p.border)
        .handle_size(8.)
        .on_change(|s: &mut State, ratio| s.stack_ratio = ratio)
        .on_double_press(|s: &mut State| s.stack_ratio = 0.5)
        .build(&kit)
    } else {
        rune_kit::shell::SplitPane::horizontal(
            widths.changes / (widths.changes + widths.commits).max(1.0),
            dock(
                changes_pane(state, p),
                "changes-dock",
                "changes-body",
                if shown.changes {
                    widths.changes
                } else {
                    state.layout.changes
                },
                shown.changes,
                false,
                strip(Pane::Changes, shown.changes),
            ),
            dock(
                commits_pane(state, p),
                "commits-dock",
                "commits-body",
                if shown.commits {
                    widths.commits
                } else {
                    state.layout.commits
                },
                shown.commits,
                true,
                strip(Pane::Commits, shown.commits),
            ),
        )
        .key("split-right")
        .min_sizes(
            if shown.changes { 190. } else { 0. },
            if shown.commits { 190. } else { 0. },
        )
        .divider_width(1.)
        .divider_color(p.border)
        .handle_size(8.)
        .on_change(|s: &mut State, ratio| s.set_changes_ratio(ratio))
        .on_double_press(|s: &mut State| s.reset_changes_width())
        .build(&kit)
    };
    let right_w = widths.changes + widths.commits;
    let inner = rune_kit::shell::SplitPane::horizontal(
        widths.content / (widths.content + right_w).max(1.0),
        content_pane(state, p),
        right,
    )
    .key("split-content-right")
    .min_sizes(
        360.0,
        if shown.changes && shown.commits && !stacked {
            380.
        } else if shown.changes || shown.commits {
            190.
        } else {
            0.
        },
    )
    .divider_width(1.0)
    .divider_color(p.border)
    .handle_size(8.0)
    .on_change(|s: &mut State, ratio| s.set_content_ratio(ratio))
    .on_double_press(|s: &mut State| s.reset_content_width())
    .build(&kit);
    let inner = rune_kit::shell::SplitPane::horizontal(
        widths.files / widths.total().max(1.0),
        files,
        inner,
    )
    .key("split-files")
    .min_sizes(if shown.files { 150.0 } else { 0. }, 360.0)
    .divider_width(1.0)
    .divider_color(p.border)
    .handle_size(8.0)
    .on_change(|s: &mut State, ratio| s.set_files_ratio(ratio))
    .on_double_press(|s: &mut State| s.reset_files_width())
    .build(&kit);
    let mut outer = el().key("viewer").w_full().h_full();
    if widths.scrolls {
        // Below the minimum widths the whole viewer scrolls rather than crushing
        // Content (`ui.md`).
        outer = outer.scroll_x().child(
            row()
                .key("viewer-wide")
                .h_full()
                .w(widths.total())
                .child(inner),
        );
    } else {
        outer = outer.child(inner);
    }
    outer
}

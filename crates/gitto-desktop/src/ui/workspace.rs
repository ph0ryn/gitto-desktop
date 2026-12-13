//! The pane layout around the content area.

use super::panes::changes::changes_pane;
use super::panes::commits::commits_pane;
use super::panes::content::content_pane;
use super::panes::files::files_pane;
use super::theme::{Palette, neutral_kit};
use crate::app::State;
use rune::{AnimExt, Color, El, Transition, el, row};

/// A hidden pane's lightweight stand-in: the pane's own key and background
/// across the full slot, so the fold slide keeps its geometry and the dock's
/// fade, but no rows, filters, fonts or lists are built while the pane is
/// not shown (`shown.files/changes/commits == false`, Focus Mode included).
fn hidden_pane(key: &'static str, fill: Color) -> El {
    el().key(key).w_full().h_full().fill(fill)
}

pub(super) fn workspace(state: &State, p: &Palette) -> El {
    let (widths, stacked) = state.viewer_layout();
    let viewer = viewer(state, p, widths, stacked);
    el().key("workspace")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(viewer)
}

/// One pane in its slot. The slot keeps its tree position in every state;
/// folding only retargets its width (to 0; the footer icons reopen it), so
/// the slot's frame springs and the neighbours slide instead of remounting
/// at new paths and fading/sliding in from an offset. The body keeps its
/// full width, pinned to one edge and clipped by the slot (the rune-kit
/// dock pattern), so the pane compresses away instead of squashing.
fn dock(
    pane_el: El,
    host_key: &'static str,
    body_key: &'static str,
    body_w: f32,
    shown: bool,
    trailing: bool,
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
        .child(pane_el);
    if !shown {
        body = body.inert().a11y_hidden();
    }
    // clip_x, not clip_soft: a soft clip only fades edges and never crops,
    // so the full-width body would bleed past the folded slot over its
    // neighbours (the rune-kit dock also fades its body out and lets the
    // main pane paint over the overflow; our panes are translucent).
    el().key(host_key).h_full().clip_x().child(body)
}

// Keep the split geometry intact. The insets on either side expose the
// shared glass underneath and leave the resize handle clear of the rows.
fn surface(pane: El, p: &Palette) -> El {
    const RADIUS: f32 = 18.;
    el().w_full().h_full().padding(5.).child(
        pane.w_full()
            .h_full()
            .min_w(0.)
            .min_h(0.)
            .radius(RADIUS)
            .continuous_corners()
            .gradient(
                rune::Color::WHITE.alpha(if p.dark { 0.045 } else { 0.32 }),
                rune::Color::TRANSPARENT,
            )
            .clip_rounded(RADIUS)
            .border_gradient(1., p.rim, p.border),
    )
}

fn viewer(state: &State, p: &Palette, widths: crate::settings::PaneWidths, stacked: bool) -> El {
    let kit = neutral_kit(p);
    let shown = state.layout.shown();
    let files = dock(
        surface(
            if shown.files {
                files_pane(state, p)
            } else {
                hidden_pane("files-pane", p.side)
            },
            p,
        ),
        "files-dock",
        "files-body",
        if shown.files {
            widths.files
        } else {
            state.layout.files
        },
        shown.files,
        false,
    );
    let right = if stacked {
        rune_kit::shell::SplitPane::vertical(
            state.stack_ratio,
            dock(
                surface(
                    if shown.changes {
                        changes_pane(state, p)
                    } else {
                        hidden_pane("changes-pane", p.changes)
                    },
                    p,
                ),
                "changes-dock",
                "changes-body",
                widths.changes,
                shown.changes,
                false,
            ),
            dock(
                surface(
                    if shown.commits {
                        commits_pane(state, p)
                    } else {
                        hidden_pane("commits-pane", p.side)
                    },
                    p,
                ),
                "commits-dock",
                "commits-body",
                widths.changes,
                shown.commits,
                false,
            ),
        )
        .key("stack-right")
        .min_sizes(120., 148.)
        .divider_width(1.)
        .divider_color(p.divider)
        .handle_size(8.)
        .on_change(|s: &mut State, ratio| s.stack_ratio = ratio)
        .on_double_press(|s: &mut State| s.stack_ratio = 0.5)
        .build(&kit)
    } else {
        rune_kit::shell::SplitPane::horizontal(
            widths.changes / (widths.changes + widths.commits).max(1.0),
            dock(
                surface(
                    if shown.changes {
                        changes_pane(state, p)
                    } else {
                        hidden_pane("changes-pane", p.changes)
                    },
                    p,
                ),
                "changes-dock",
                "changes-body",
                if shown.changes {
                    widths.changes
                } else {
                    state.layout.changes
                },
                shown.changes,
                false,
            ),
            dock(
                surface(
                    if shown.commits {
                        commits_pane(state, p)
                    } else {
                        hidden_pane("commits-pane", p.side)
                    },
                    p,
                ),
                "commits-dock",
                "commits-body",
                if shown.commits {
                    widths.commits
                } else {
                    state.layout.commits
                },
                shown.commits,
                true,
            ),
        )
        .key("split-right")
        .min_sizes(
            if shown.changes { 190. } else { 0. },
            if shown.commits { 190. } else { 0. },
        )
        .divider_width(1.)
        .divider_color(p.divider)
        .handle_size(8.)
        .on_change(|s: &mut State, ratio| s.set_changes_ratio(ratio))
        .on_double_press(|s: &mut State| s.reset_changes_width())
        .build(&kit)
    };
    let right_w = widths.changes + widths.commits;
    let inner = rune_kit::shell::SplitPane::horizontal(
        widths.content / (widths.content + right_w).max(1.0),
        surface(content_pane(state, p), p),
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
    .divider_color(p.divider)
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
    .divider_color(p.divider)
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

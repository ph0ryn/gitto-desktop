//! The pane layout around the content area.

use rune::{El, col, el, row};
use rune_kit::shell::TabOrientation;

use crate::app::State;
use crate::settings::Pane;

use super::chrome::tab_strip;
use super::panes::changes::changes_pane;
use super::panes::commits::commits_pane;
use super::panes::content::content_pane;
use super::panes::files::files_pane;
use super::theme::Palette;
use super::widgets::pane_toggle;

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
            .build(&rune_kit::Kit::neutral(p.dark))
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

fn viewer(state: &State, p: &Palette, widths: crate::settings::PaneWidths, stacked: bool) -> El {
    let kit = rune_kit::Kit::neutral(p.dark);
    let content = content_pane(state, p);
    let shown = state.layout.shown();
    if state.layout.focus {
        return content.w_full();
    }
    let right_panes = shown.changes || shown.commits;
    let side_panes = shown.files;

    let mut inner = content;
    if right_panes {
        let right = if stacked {
            rune_kit::shell::SplitPane::vertical(
                state.stack_ratio,
                changes_pane(state, p),
                commits_pane(state, p),
            )
            .key("stack-right")
            .min_sizes(120., 148.)
            .divider_width(1.)
            .divider_color(p.border)
            .handle_size(8.)
            .on_change(|s: &mut State, ratio| s.stack_ratio = ratio)
            .on_double_press(|s: &mut State| s.stack_ratio = 0.5)
            .build(&kit)
        } else if shown.changes && shown.commits {
            rune_kit::shell::SplitPane::horizontal(
                widths.changes / (widths.changes + widths.commits),
                changes_pane(state, p),
                commits_pane(state, p),
            )
            .key("split-right")
            .min_sizes(190., 190.)
            .divider_width(1.)
            .divider_color(p.border)
            .handle_size(8.)
            .on_change(|s: &mut State, ratio| s.set_changes_ratio(ratio))
            .on_double_press(|s: &mut State| s.reset_changes_width())
            .build(&kit)
        } else if shown.changes {
            row()
                .child(changes_pane(state, p).w(0.).grow(1.).min_w(0.))
                .child(pane_toggle(p, Pane::Commits, true))
        } else {
            row()
                .child(pane_toggle(p, Pane::Changes, true))
                .child(commits_pane(state, p).w(0.).grow(1.).min_w(0.))
        };
        let ratio = widths.content / (widths.content + widths.changes + widths.commits).max(1.0);
        inner = rune_kit::shell::SplitPane::horizontal(ratio, inner, right)
            .key("split-content-right")
            .min_sizes(
                360.0,
                if !stacked && shown.changes && shown.commits {
                    380.
                } else {
                    190.
                },
            )
            .divider_width(1.0)
            .divider_color(p.border)
            .handle_size(8.0)
            .on_change(|s: &mut State, ratio| s.set_content_ratio(ratio))
            .on_double_press(|s: &mut State| s.reset_content_width())
            .build(&kit);
    } else {
        inner = row()
            .w_full()
            .h_full()
            .child(inner)
            .child(pane_toggle(p, Pane::Changes, true))
            .child(pane_toggle(p, Pane::Commits, true));
    }
    if side_panes {
        let ratio = widths.files
            / (widths.files + widths.content + widths.changes + widths.commits).max(1.0);
        let files = files_pane(state, p).w(widths.files);
        inner = rune_kit::shell::SplitPane::horizontal(ratio, files, inner)
            .key("split-files")
            .min_sizes(150.0, 360.0)
            .divider_width(1.0)
            .divider_color(p.border)
            .handle_size(8.0)
            .on_change(|s: &mut State, ratio| s.set_files_ratio(ratio))
            .on_double_press(|s: &mut State| s.reset_files_width())
            .build(&kit);
    } else {
        inner = row()
            .w_full()
            .h_full()
            .child(pane_toggle(p, Pane::Files, true))
            .child(inner.w(0.).min_w(0.).grow(1.));
    }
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

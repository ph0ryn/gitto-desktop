//! The bottom status bar.

use rune::{El, icon, row, text};
use rune_kit::glyphs as g;

use crate::app::State;
use crate::session::SourceMode;
use crate::settings::DiffLayout;

use super::theme::{Palette, small};

pub(super) fn status_bar(state: &State, p: &Palette) -> El {
    let mut bar = row()
        .key("statusbar")
        .w_full()
        .h(STATUS)
        .px(10.0)
        .gap(10.0)
        .center_y()
        .fill(p.header)
        .border_sides([1.0, 0.0, 0.0, 0.0], p.border);
    let name = state
        .tabs
        .active_tab()
        .map(|tab| tab.worktree.display().to_string())
        .unwrap_or_else(|| "gitto".to_owned());
    bar = bar.child(
        text(name.clone())
            .help_when_truncated(name)
            .font(small(state))
            .color(p.muted)
            .truncate()
            .min_w(0.)
            .shrink()
            .grow(1.),
    );
    if let Some(failure) = &state.status.failure {
        bar = bar.child(
            text(failure.clone())
                .font(small(state))
                .color(p.deletion)
                .truncate()
                .max_w(360.0),
        );
    } else if state.status.rechecking {
        bar = bar.child(text("Checking…").font(small(state)).color(p.accent));
    } else if let Some(message) = &state.status.message {
        bar = bar.child(
            text(message.clone())
                .font(small(state))
                .color(p.muted)
                .truncate()
                .max_w(360.0),
        );
    }
    let Some(tab) = state.tabs.active_tab() else {
        return bar;
    };
    if tab.point().mode == SourceMode::Diff {
        let split = state.settings.diff_layout == DiffLayout::Split;
        bar = bar.child(
            row()
                .key("diff-layout")
                .h_full()
                .center_y()
                .px(6.)
                .gap(4.)
                .hover_fill(p.selection)
                .role("button")
                .focusable(true)
                .label("Switch diff layout")
                .help(if split {
                    "Switch to unified diff"
                } else {
                    "Switch to split diff"
                })
                .on_press(move |s: &mut State| {
                    s.settings.diff_layout = if split {
                        DiffLayout::Unified
                    } else {
                        DiffLayout::Split
                    };
                    s.save_settings();
                })
                .child(
                    text(if split { "Split" } else { "Unified" })
                        .font(small(state))
                        .color(p.text),
                )
                .child(icon(&g::CHEVRONS_RIGHT, 12.).color(p.muted)),
        );
    }
    bar = bar.child(
        row()
            .key("wrap-lines")
            .h_full()
            .center_y()
            .px(6.)
            .hover_fill(p.selection)
            .focusable(true)
            .role("button")
            .label("Wrap lines")
            .checked(state.settings.wrap)
            .help("Toggle line wrapping")
            .on_press(|s: &mut State| s.toggle_wrap())
            .child(
                text(if state.settings.wrap {
                    "Wrap on"
                } else {
                    "Wrap off"
                })
                .font(small(state))
                .color(if state.settings.wrap {
                    p.accent
                } else {
                    p.text
                }),
            ),
    );
    let line = state.active_view_line();
    bar = bar.child(text(format!("Ln {line}")).font(small(state)).color(p.muted));
    bar = bar.child(text("UTF-8").font(small(state)).color(p.muted));
    bar
}

// ----- overlays ----------------------------------------------------------------

const STATUS: f32 = 26.0;

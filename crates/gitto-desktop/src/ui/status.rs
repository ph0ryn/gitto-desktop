//! The bottom status bar.

use rune::{Color, El, Icon, icon, row, text};
use rune_kit::glyphs as g;

use crate::app::State;
use crate::session::SourceMode;
use crate::settings::{DiffLayout, Pane};

use super::theme::{Palette, small};

/// Panel-layout glyphs for the footer pane toggles (left panel, right panel
/// with change rows). Commits reuses the kit clock (history).
static PANEL_LEFT: Icon = Icon {
    name: "gitto-panel-left",
    view: 16.0,
    body: r#"<path d="M2.5 3.5h11v9h-11z" stroke="currentColor" stroke-linejoin="round"/><path d="M6 3.5v9" stroke="currentColor"/>"#,
};
static PANEL_RIGHT: Icon = Icon {
    name: "gitto-panel-right",
    view: 16.0,
    body: r#"<path d="M2.5 3.5h11v9h-11z" stroke="currentColor" stroke-linejoin="round"/><path d="M10 3.5v9" stroke="currentColor"/><path d="M4 6.2h3M4 8h3M4 9.8h2" stroke="currentColor" stroke-linecap="round"/>"#,
};

/// A footer pane toggle (Zed-style): highlighted while its pane is open,
/// muted while folded.
fn pane_button(p: &Palette, pane: Pane, title: &str, shown: bool, glyph: &'static Icon) -> El {
    let key = format!("status-toggle-{}", title.to_lowercase());
    let label = format!("Toggle {title} pane");
    row()
        .key(key)
        .size(24.0, 20.0)
        .center()
        .radius(4.0)
        .focusable(true)
        .role("button")
        .label(label.clone())
        .help(label)
        .checked(shown)
        .fill(if shown {
            p.selection
        } else {
            Color::TRANSPARENT
        })
        .hover_fill(p.selection)
        .on_press(move |s: &mut State, tx: &mut rune::Tx| s.toggle_pane_committed(pane, tx))
        .child(icon(glyph, 15.).color(if shown { p.accent } else { p.muted }))
}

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
    let shown = state.layout.shown();
    if state.tabs.active_tab().is_some() {
        bar = bar.child(pane_button(
            p,
            Pane::Files,
            "Files",
            shown.files,
            &PANEL_LEFT,
        ));
    }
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
    bar = bar
        .child(pane_button(
            p,
            Pane::Changes,
            "Changes",
            shown.changes,
            &PANEL_RIGHT,
        ))
        .child(pane_button(
            p,
            Pane::Commits,
            "Commits",
            shown.commits,
            &g::CLOCK,
        ));
    bar
}

// ----- overlays ----------------------------------------------------------------

const STATUS: f32 = 26.0;

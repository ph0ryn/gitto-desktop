//! The settings screen and its rows.

use rune::{Color, El, ScrollSpec, col, row, text};

use crate::app::State;
use crate::settings::{CodeColors, DiffLayout, TabPlacement, ThemeChoice};

use super::theme::{Palette, small, ui_font};
use super::widgets::wide_button;

pub(super) fn settings_panel(state: &State, p: &Palette) -> El {
    let categories = [
        "Appearance",
        "Text & Code",
        "Diff",
        "Launcher",
        "Repositories",
        "Shortcuts",
    ];
    let mut left = col().key("settings-categories").w(160.0).gap(2.0);
    for (index, category) in categories.iter().enumerate() {
        let selected = state.settings_category == index;
        let mut item = row()
            .key(format!("settings-category-{index}"))
            .w_full()
            .h(30.0)
            .px(8.0)
            .center_y()
            .radius(6.0)
            .fill(if selected {
                p.selection
            } else {
                Color::TRANSPARENT
            })
            .focusable(true)
            .role("button")
            .label(category.to_string())
            .on_press(move |s: &mut State| s.settings_category = index);
        item = item.child(
            text((*category).to_owned())
                .font(ui_font(state))
                .color(p.text),
        );
        left = left.child(item);
    }
    let mut right = col()
        .key("settings-items")
        .grow(1.0)
        .gap(10.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default());
    match state.settings_category {
        0 => {
            right = right
                .child(settings_row(
                    state,
                    p,
                    "Theme",
                    &["System", "Light", "Dark"],
                    theme_index(state.settings.theme),
                    |s, index| {
                        s.settings.theme =
                            [ThemeChoice::System, ThemeChoice::Light, ThemeChoice::Dark][index];
                        s.save_settings();
                    },
                ))
                .child(settings_row(
                    state,
                    p,
                    "Tabs",
                    &["Top", "Left"],
                    if state.settings.tab_placement == TabPlacement::Top {
                        0
                    } else {
                        1
                    },
                    |s, index| {
                        s.settings.tab_placement = if index == 0 {
                            TabPlacement::Top
                        } else {
                            TabPlacement::Left
                        };
                        s.save_settings();
                    },
                ))
                .child(toggle_row(
                    state,
                    p,
                    "Collapse vertical tabs",
                    state.settings.rail_collapsed,
                    |s| {
                        s.settings.rail_collapsed = !s.settings.rail_collapsed;
                        s.save_settings();
                    },
                ));
        }
        1 => {
            right = right
                .child(number_row(
                    state,
                    p,
                    "Font size",
                    state.settings.font_size,
                    1.0,
                    |s, by| {
                        s.settings.font_size = (s.settings.font_size + by).clamp(10.0, 20.0);
                        s.save_settings();
                    },
                ))
                .child(number_row(
                    state,
                    p,
                    "Line height",
                    state.settings.line_height,
                    0.1,
                    |s, by| {
                        s.settings.line_height = (s.settings.line_height + by).clamp(1.0, 2.4);
                        s.save_settings();
                    },
                ))
                .child(toggle_row(
                    state,
                    p,
                    "Wrap long lines",
                    state.settings.wrap,
                    |s| s.toggle_wrap(),
                ))
                .child(settings_row(
                    state,
                    p,
                    "Code colours",
                    &["Follow theme", "Light", "Dark"],
                    match state.settings.code_colors {
                        CodeColors::FollowTheme => 0,
                        CodeColors::Light => 1,
                        CodeColors::Dark => 2,
                    },
                    |s, index| {
                        s.settings.code_colors =
                            [CodeColors::FollowTheme, CodeColors::Light, CodeColors::Dark][index];
                        s.save_settings();
                    },
                ));
        }
        2 => {
            right = right.child(settings_row(
                state,
                p,
                "Diff layout",
                &["Unified", "Split"],
                match state.settings.diff_layout {
                    DiffLayout::Unified => 0,
                    DiffLayout::Split => 1,
                },
                |s, index| {
                    s.settings.diff_layout = if index == 0 {
                        DiffLayout::Unified
                    } else {
                        DiffLayout::Split
                    };
                    s.save_settings();
                },
            ));
        }
        3 => {
            right = right
                .child(
                    text("Adds ~/.local/bin/gitto pointing at the gitto launcher beside this app.")
                        .font(small(state))
                        .color(p.muted)
                        .wrap(),
                )
                .child(wide_button(state, p, "", "Install launcher", false, |s| {
                    s.install_launcher();
                }));
        }
        5 => {
            for binding in &state.shortcuts {
                let item = row()
                    .key(format!("shortcut-{}", binding.keys))
                    .w_full()
                    .h(28.0)
                    .gap(8.0)
                    .center_y()
                    .child(
                        text(binding.label)
                            .font(small(state))
                            .color(p.text)
                            .grow(1.0),
                    )
                    .child(
                        text(shortcut_label(binding.keys))
                            .font(small(state))
                            .color(p.muted)
                            .w(180.0),
                    )
                    .on_press(|_: &mut State| {});
                right = right.child(item);
            }
        }
        _ => {
            let entries: Vec<(u64, String, String, bool)> = state
                .registry
                .entries()
                .iter()
                .map(|entry| {
                    (
                        entry.id,
                        entry.name.clone(),
                        entry.worktree.display().to_string(),
                        entry.pinned,
                    )
                })
                .collect();
            if entries.is_empty() {
                right = right.child(text("No registrations.").font(small(state)).color(p.muted));
            }
            for (id, name, worktree, pinned) in entries {
                let mut item = row()
                    .key(format!("registration-{id}"))
                    .w_full()
                    .h(32.0)
                    .gap(8.0)
                    .center_y()
                    .child(text(name).font(ui_font(state)).color(p.text))
                    .child(
                        text(worktree)
                            .font(small(state))
                            .color(p.muted)
                            .truncate()
                            .grow(1.0),
                    )
                    .child(
                        text(if pinned { "Unpin" } else { "Pin" })
                            .font(small(state))
                            .color(p.accent)
                            .px(6.0)
                            .on_press(move |s: &mut State| s.toggle_pin(id)),
                    )
                    .child(
                        text("Remove")
                            .font(small(state))
                            .color(p.deletion)
                            .px(6.0)
                            .on_press(move |s: &mut State| s.unregister(id)),
                    );
                item = item.on_press(move |s: &mut State| s.open_registration(id));
                right = right.child(item);
            }
        }
    }
    col()
        .key("settings")
        .w(680.0)
        .h(346.0)
        .gap(12.0)
        .child(
            row()
                .key("settings-columns")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .gap(16.0)
                .child(left)
                .child(right),
        )
        .child(
            row().key("settings-footer").w_full().justify_end().child(
                text("Close")
                    .font(ui_font(state))
                    .color(p.accent)
                    .px(8.0)
                    .on_press(|s: &mut State| s.close_overlay()),
            ),
        )
}

fn theme_index(theme: ThemeChoice) -> usize {
    match theme {
        ThemeChoice::System => 0,
        ThemeChoice::Light => 1,
        ThemeChoice::Dark => 2,
    }
}

/// How Settings writes a chord for the user.
fn shortcut_label(keys: &str) -> String {
    if cfg!(target_os = "macos") {
        keys.replace("mod", "⌘")
            .replace("shift", "⇧")
            .replace("bracketleft", "[")
            .replace("bracketright", "]")
            .replace("comma", ",")
            .replace("down", "↓")
            .replace("up", "↑")
            .replace("escape", "Esc")
            .replace('+', "")
    } else {
        keys.replace("mod", "Ctrl")
            .replace("bracketleft", "[")
            .replace("bracketright", "]")
            .replace("comma", ",")
            .replace("down", "↓")
            .replace("up", "↑")
            .replace("escape", "Esc")
    }
}

fn settings_row(
    state: &State,
    p: &Palette,
    label: &str,
    options: &[&str],
    active: usize,
    on_change: impl Fn(&mut State, usize) + Clone + 'static,
) -> El {
    let state_label = label.to_owned();
    let mut row_el = row()
        .key(format!("setting-{label}"))
        .w_full()
        .h(34.0)
        .gap(8.0)
        .center_y()
        .child(
            text(state_label)
                .font(ui_font(state))
                .color(p.text)
                .w(160.0),
        );
    for (index, option) in options.iter().enumerate() {
        let selected = index == active;
        let on_change = on_change.clone();
        let mut option_el = row()
            .key(format!("setting-{label}-{index}"))
            .h(26.0)
            .px(9.0)
            .center_y()
            .radius(5.0)
            .fill(if selected {
                p.selection
            } else {
                Color::TRANSPARENT
            })
            .focusable(true)
            .role("button")
            .label((*option).to_owned())
            .checked(selected)
            .on_press(move |s: &mut State| {
                on_change(s, index);
            });
        option_el = option_el.child(
            text((*option).to_owned())
                .font(small(state))
                .color(if selected { p.text } else { p.muted }),
        );
        row_el = row_el.child(option_el);
    }
    row_el
}

fn toggle_row(
    state: &State,
    p: &Palette,
    label: &str,
    on: bool,
    on_press: impl Fn(&mut State) + 'static,
) -> El {
    let mut row_el = row()
        .key(format!("toggle-{label}"))
        .w_full()
        .h(34.0)
        .gap(8.0)
        .center_y()
        .focusable(true)
        .role("switch")
        .label(label.to_owned())
        .checked(on)
        .on_press(on_press)
        .child(
            text(label.to_owned())
                .font(ui_font(state))
                .color(p.text)
                .grow(1.0),
        );
    row_el = row_el.child(
        text(if on { "On" } else { "Off" })
            .font(small(state))
            .color(if on { p.accent } else { p.muted }),
    );
    row_el
}

fn number_row(
    state: &State,
    p: &Palette,
    label: &str,
    value: f32,
    step: f32,
    on_change: impl Fn(&mut State, f32) + Clone + 'static,
) -> El {
    let label_owned = label.to_owned();
    let minus = on_change.clone();
    let plus = on_change;
    row()
        .key(format!("number-{label}"))
        .w_full()
        .h(34.0)
        .gap(8.0)
        .center_y()
        .child(
            text(label_owned)
                .font(ui_font(state))
                .color(p.text)
                .w(160.0),
        )
        .child(
            text("−")
                .font(ui_font(state))
                .color(p.accent)
                .px(8.0)
                .on_press(move |s: &mut State| minus(s, -step)),
        )
        .child(
            text(format!("{value:.1}"))
                .font(small(state))
                .color(p.text)
                .w(40.0),
        )
        .child(
            text("+")
                .font(ui_font(state))
                .color(p.accent)
                .px(8.0)
                .on_press(move |s: &mut State| plus(s, step)),
        )
}

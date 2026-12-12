//! The settings screen and its rows.

use rune::{Color, El, ScrollSpec, col, row, text};

use crate::app::State;
use crate::settings::{CodeColors, DiffLayout, TabPlacement, ThemeChoice};

use super::theme::{Palette, small, strong, ui_font};
use super::widgets::{action_button, wide_button};

pub(super) fn settings_panel(state: &State, p: &Palette) -> El {
    let categories = [
        "Appearance",
        "Text & Code",
        "Diff",
        "Launcher",
        "Repositories",
        "Shortcuts",
    ];
    // The rail is its own navigation region: a filled, bordered column so its
    // entries never read as headings. Unselected entries stay muted and only
    // take the selection fill on hover; the selected one is filled and bold.
    let mut left = col()
        .key("settings-categories")
        .w(168.0)
        .h_full()
        .gap(2.0)
        .padding(6.0)
        .radius(8.0)
        .fill(p.muted.alpha(0.06))
        .border(1.0, p.border);
    for (index, category) in categories.iter().enumerate() {
        let selected = state.settings_category == index;
        let mut item = row()
            .key(format!("settings-category-{index}"))
            .w_full()
            .h(32.0)
            .px(10.0)
            .center_y()
            .radius(6.0)
            .fill(if selected {
                p.selection
            } else {
                Color::TRANSPARENT
            })
            .hover_fill(p.selection)
            .focusable(true)
            .role("button")
            .checked(selected)
            .label(category.to_string())
            .on_press(move |s: &mut State| s.settings_category = index);
        item = item.child(
            text((*category).to_owned())
                .font(if selected {
                    strong(state)
                } else {
                    ui_font(state)
                })
                .color(if selected { p.text } else { p.muted }),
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
                    .px(6.0)
                    .gap(8.0)
                    .center_y()
                    .radius(6.0)
                    .hover_fill(p.muted.alpha(0.07))
                    .child(
                        text(binding.label)
                            .font(ui_font(state))
                            .color(p.text)
                            .grow(1.0),
                    )
                    .child(
                        row()
                            .h(22.0)
                            .px(8.0)
                            .center_y()
                            .radius(5.0)
                            .fill(p.muted.alpha(0.09))
                            .border(1.0, p.border)
                            .child(
                                text(shortcut_label(binding.keys))
                                    .font(small(state))
                                    .color(p.text),
                            ),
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
                    .px(6.0)
                    .gap(8.0)
                    .center_y()
                    .radius(6.0)
                    .hover_fill(p.muted.alpha(0.07))
                    .child(text(name).font(strong(state)).color(p.text))
                    .child(
                        text(worktree)
                            .font(small(state))
                            .color(p.muted)
                            .truncate()
                            .grow(1.0),
                    )
                    .child(text_chip(
                        state,
                        p,
                        if pinned { "Unpin" } else { "Pin" },
                        p.accent,
                        move |s: &mut State| s.toggle_pin(id),
                    ))
                    .child(text_chip(
                        state,
                        p,
                        "Remove",
                        p.deletion,
                        move |s: &mut State| s.unregister(id),
                    ));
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
                action_button("settings-close", "Close", p, |s: &mut State| {
                    s.close_overlay()
                })
                .fill(field_fill(p))
                .border(1.0, p.border),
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
            .replace("left", "←")
            .replace("right", "→")
            .replace("escape", "Esc")
            .replace('+', "")
    } else {
        keys.replace("mod", "Ctrl")
            .replace("bracketleft", "[")
            .replace("bracketright", "]")
            .replace("comma", ",")
            .replace("down", "↓")
            .replace("up", "↑")
            .replace("left", "←")
            .replace("right", "→")
            .replace("escape", "Esc")
    }
}

/// A small bordered field surface, matching the text inputs in the other
/// dialogs (`p.code` at half alpha behind a `p.border` frame).
fn field_fill(p: &Palette) -> Color {
    p.code.alpha(0.5)
}

fn settings_row(
    state: &State,
    p: &Palette,
    label: &str,
    options: &[&str],
    active: usize,
    on_change: impl Fn(&mut State, usize) + Clone + 'static,
) -> El {
    // The options sit in one bordered track right after the fixed-width
    // label, so the control column starts at the same x on every row and
    // each value is visibly bound to its label. Only the chosen segment is
    // filled and bold; the rest stay muted inside the track.
    let mut track = row()
        .key(format!("setting-{label}-options"))
        .h(30.0)
        .px(3.0)
        .gap(2.0)
        .center_y()
        .radius(7.0)
        .fill(field_fill(p))
        .border(1.0, p.border);
    for (index, option) in options.iter().enumerate() {
        let selected = index == active;
        let on_change = on_change.clone();
        let mut option_el = row()
            .key(format!("setting-{label}-{index}"))
            .h(24.0)
            .px(9.0)
            .center_y()
            .radius(5.0)
            .fill(if selected {
                p.selection
            } else {
                Color::TRANSPARENT
            })
            .hover_fill(p.selection)
            .focusable(true)
            .role("button")
            .label((*option).to_owned())
            .checked(selected)
            .on_press(move |s: &mut State| {
                on_change(s, index);
            });
        option_el = option_el.child(
            text((*option).to_owned())
                .font(if selected {
                    strong(state)
                } else {
                    small(state)
                })
                .color(if selected { p.text } else { p.muted }),
        );
        track = track.child(option_el);
    }
    row()
        .key(format!("setting-{label}"))
        .w_full()
        .h(34.0)
        .gap(8.0)
        .center_y()
        .child(
            text(label.to_owned())
                .font(ui_font(state))
                .color(p.text)
                .w(160.0),
        )
        .child(track)
}

fn toggle_row(
    state: &State,
    p: &Palette,
    label: &str,
    on: bool,
    on_press: impl Fn(&mut State) + 'static,
) -> El {
    // Same fixed label column as `settings_row`, with the switch pill in the
    // shared control column instead of drifting to the pane's far edge.
    row()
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
                .w(160.0),
        )
        .child(
            row()
                .key(format!("toggle-{label}-switch"))
                .h(24.0)
                .min_w(52.0)
                .px(10.0)
                .center_y()
                .justify_center()
                .radius(12.0)
                .fill(if on { p.selection } else { field_fill(p) })
                .border(1.0, p.border)
                .child(
                    text(if on { "On" } else { "Off" })
                        .font(if on { strong(state) } else { small(state) })
                        .color(if on { p.text } else { p.muted }),
                ),
        )
}

/// A text action inside a bordered chip (Pin / Remove in Repositories).
fn text_chip(
    state: &State,
    p: &Palette,
    label: &str,
    color: Color,
    on_press: impl Fn(&mut State) + 'static,
) -> El {
    row()
        .h(24.0)
        .px(8.0)
        .center_y()
        .radius(5.0)
        .fill(field_fill(p))
        .border(1.0, p.border)
        .hover_fill(p.selection)
        .focusable(true)
        .role("button")
        .label(label.to_owned())
        .on_press(on_press)
        .child(text(label.to_owned()).font(small(state)).color(color))
}

/// A boxed −/+ stepper button for `number_row`.
fn step_button(
    state: &State,
    p: &Palette,
    key: String,
    label: String,
    glyph: &str,
    on_press: impl Fn(&mut State) + 'static,
) -> El {
    row()
        .key(key)
        .size(26.0, 26.0)
        .center()
        .radius(6.0)
        .fill(field_fill(p))
        .border(1.0, p.border)
        .hover_fill(p.selection)
        .focusable(true)
        .role("button")
        .label(label)
        .on_press(on_press)
        .child(text(glyph.to_owned()).font(ui_font(state)).color(p.text))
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
        .child(step_button(
            state,
            p,
            format!("number-{label}-decrease"),
            format!("Decrease {label}"),
            "−",
            move |s: &mut State| minus(s, -step),
        ))
        .child(
            row()
                .key(format!("number-{label}-value"))
                .min_w(44.0)
                .h(26.0)
                .center()
                .radius(6.0)
                .fill(field_fill(p))
                .border(1.0, p.border)
                .child(text(format!("{value:.1}")).font(small(state)).color(p.text)),
        )
        .child(step_button(
            state,
            p,
            format!("number-{label}-increase"),
            format!("Increase {label}"),
            "+",
            move |s: &mut State| plus(s, step),
        ))
}

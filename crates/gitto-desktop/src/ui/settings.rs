use rune::{Color, El, ScrollSpec, col, row, text};

use crate::app::State;
use crate::settings::{
    CodeColors, DiffLayout, FONT_SIZE_MAX, FONT_SIZE_MIN, LINE_HEIGHT_MAX, LINE_HEIGHT_MIN,
    ThemeChoice, Transparency,
};

use super::theme::{Palette, slider_kit, small, strong, ui_font};
use super::widgets::close_footer;
use rune_kit::headless::{Segmented, SegmentedItem, Switch};

pub(super) fn settings_panel(state: &State, p: &Palette) -> El {
    let categories = ["Appearance", "Code", "Diff", "Launcher", "Shortcuts"];
    let mut left = col()
        .key("settings-categories")
        .w(168.0)
        .h_full()
        .gap(2.0)
        .padding(6.0)
        .radius(14.)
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
            .radius(10.)
            .fill(if selected {
                p.selection
            } else {
                Color::TRANSPARENT
            })
            .cursor(rune::Cursor::Pointer)
            .hover(p.selection)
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
            right = right.child(choice_row(
                state,
                p,
                "Theme",
                &["System", "Light", "Dark"],
                theme_index(state.settings.appearance.theme),
                |s, index| {
                    s.settings.appearance.theme =
                        [ThemeChoice::System, ThemeChoice::Light, ThemeChoice::Dark][index];
                    s.save_settings();
                },
            ));
            right = right.child(
                text("Transparency")
                    .font(strong(state))
                    .color(p.text)
                    .pt(10.),
            );
            if p.reduced_transparency {
                right = right.child(
                    text("Reduce Transparency is enabled in system settings.")
                        .font(small(state))
                        .color(p.muted),
                );
            }
            right = right
                .child(transparency_slider(
                    state,
                    p,
                    "Light",
                    state.settings.appearance.light_transparency,
                    |s| &mut s.settings.appearance.light_transparency,
                ))
                .child(transparency_slider(
                    state,
                    p,
                    "Dark",
                    state.settings.appearance.dark_transparency,
                    |s| &mut s.settings.appearance.dark_transparency,
                ));
        }
        1 => {
            right = right
                .child(number_row(
                    state,
                    p,
                    "Font size",
                    state.settings.code.font_size,
                    1.0,
                    |s, by| {
                        s.settings.code.font_size =
                            (s.settings.code.font_size + by).clamp(FONT_SIZE_MIN, FONT_SIZE_MAX);
                        s.save_settings();
                    },
                ))
                .child(number_row(
                    state,
                    p,
                    "Line height",
                    state.settings.code.line_height,
                    0.1,
                    |s, by| {
                        s.settings.code.line_height = (s.settings.code.line_height + by)
                            .clamp(LINE_HEIGHT_MIN, LINE_HEIGHT_MAX);
                        s.save_settings();
                    },
                ))
                .child(toggle_row(
                    state,
                    p,
                    "Wrap long lines",
                    state.settings.code.wrap,
                    |s| s.toggle_wrap(),
                ))
                .child(choice_row(
                    state,
                    p,
                    "Colors",
                    &["Follow theme", "Light", "Dark"],
                    match state.settings.code.colors {
                        CodeColors::FollowTheme => 0,
                        CodeColors::Light => 1,
                        CodeColors::Dark => 2,
                    },
                    |s, index| {
                        s.settings.code.colors =
                            [CodeColors::FollowTheme, CodeColors::Light, CodeColors::Dark][index];
                        s.save_settings();
                    },
                ));
        }
        2 => {
            right = right.child(choice_row(
                state,
                p,
                "Layout",
                &["Unified", "Split"],
                match state.settings.diff.layout {
                    DiffLayout::Unified => 0,
                    DiffLayout::Split => 1,
                },
                |s, index| {
                    s.settings.diff.layout = [DiffLayout::Unified, DiffLayout::Split][index];
                    s.save_settings();
                },
            ));
        }
        3 => {
            let note = if cfg!(windows) {
                "Adds %USERPROFILE%\\.local\\bin\\gitto.cmd pointing at gitto.exe beside this app."
            } else {
                "Adds ~/.local/bin/gitto pointing at the gitto launcher beside this app."
            };
            right = right
                .child(text(note).font(small(state)).color(p.muted).wrap())
                .child(launcher_button(state, p));
        }
        _ => {
            for binding in &state.shortcuts {
                let item = row()
                    .key(format!("shortcut-{}", binding.keys))
                    .w_full()
                    .h(28.0)
                    .px(6.0)
                    .gap(8.0)
                    .center_y()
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
                            .radius(9.)
                            .fill(p.muted.alpha(0.09))
                            .border(1.0, p.border)
                            .child(
                                text(shortcut_label(binding.keys))
                                    .font(small(state))
                                    .color(p.text),
                            ),
                    );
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
        .child(close_footer("settings-close", p))
}

fn launcher_button(state: &State, p: &Palette) -> El {
    let label = "Install launcher";
    row()
        .key(format!("wide-{label}"))
        .size(190.0, 28.0)
        .px(8.0)
        .center_y()
        .radius(14.)
        .fill(p.field)
        .border(1.0, p.border)
        .cursor(rune::Cursor::Pointer)
        .focusable(true)
        .role("button")
        .label(label.to_owned())
        .hover(p.hover)
        .press(p.selection)
        .on_press(State::install_launcher)
        .child(text(label.to_owned()).font(small(state)).color(p.text))
}

fn transparency_slider(
    state: &State,
    p: &Palette,
    label: &str,
    preset: Transparency,
    edit: fn(&mut State) -> &mut Transparency,
) -> El {
    use Transparency::*;
    const LEVELS: [(Transparency, &str); 7] = [
        (Off, "none"),
        (Low, "low"),
        (Mid, "mid"),
        (High, "high"),
        (XHigh, "xhigh"),
        (Max, "max"),
        (Ultra, "ultra"),
    ];
    let index = preset as usize;
    let value = LEVELS[index].1;
    let kit = slider_kit(p);
    let slider = rune_kit::Slider::new(format!("transparency-{label}"), index as f32)
        .range(0.0..=(LEVELS.len() - 1) as f32)
        .step(1.)
        .width(196.)
        .label(format!("{label} transparency"))
        .hide_label()
        .value_text(value)
        .on_change(move |s: &mut State, position, done| {
            *edit(s) = LEVELS[position as usize].0;
            if done {
                s.save_settings();
            }
        })
        .build(&kit);
    setting_row(state, p, label)
        .child(slider)
        .child(text(value).font(small(state)).color(p.muted))
}

fn theme_index(theme: ThemeChoice) -> usize {
    match theme {
        ThemeChoice::System => 0,
        ThemeChoice::Light => 1,
        ThemeChoice::Dark => 2,
    }
}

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

fn setting_row(state: &State, p: &Palette, label: &str) -> El {
    row().w_full().h(34.).center_y().gap(8.).child(
        text(label.to_owned())
            .font(ui_font(state))
            .color(p.text)
            .w(160.),
    )
}

fn choice_row(
    state: &State,
    p: &Palette,
    label: &str,
    options: &[&str],
    active: usize,
    on_change: impl Fn(&mut State, usize) + 'static,
) -> El {
    let track = row()
        .h(30.0)
        .px(3.0)
        .gap(2.0)
        .center_y()
        .radius(12.)
        .fill(p.field)
        .border(1.0, p.border);
    let normal = small(state);
    let selected = strong(state);
    let colors = *p;
    let prefix = format!("setting-{label}");
    let segments = Segmented::new(format!("{prefix}-options"))
        .label(label)
        .container(track)
        .selected(active)
        .items(
            options
                .iter()
                .map(|option| SegmentedItem::new(*option, *option)),
        )
        .render_item(move |item| {
            row()
                .key(format!("{prefix}-{}", item.index))
                .h(24.)
                .px(9.)
                .center_y()
                .radius(9.)
                .fill(if item.selected {
                    colors.selection
                } else {
                    Color::TRANSPARENT
                })
                .cursor(rune::Cursor::Pointer)
                .hover(colors.selection)
                .child(
                    text(item.label.to_owned())
                        .font(if item.selected { selected } else { normal })
                        .color(if item.selected {
                            colors.text
                        } else {
                            colors.muted
                        }),
                )
        })
        .on_select(move |s: &mut State, index, _| on_change(s, index))
        .build();
    setting_row(state, p, label)
        .key(format!("setting-{label}"))
        .child(segments)
}

fn toggle_row(
    state: &State,
    p: &Palette,
    label: &str,
    on: bool,
    on_press: impl Fn(&mut State) + 'static,
) -> El {
    let content = setting_row(state, p, label)
        .key(format!("toggle-{label}"))
        .cursor(rune::Cursor::Pointer)
        .child(
            row()
                .key(format!("toggle-{label}-switch"))
                .h(24.0)
                .min_w(52.0)
                .px(10.0)
                .center_y()
                .justify_center()
                .radius(12.0)
                .fill(if on { p.selection } else { p.field })
                .border(1.0, p.border)
                .child(
                    text(if on { "On" } else { "Off" })
                        .font(if on { strong(state) } else { small(state) })
                        .color(if on { p.text } else { p.muted }),
                ),
        );
    Switch::new(on, content)
        .label(label)
        .press_on_return(false)
        .build()
        .on_press(on_press)
}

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
        .radius(10.)
        .fill(p.field)
        .border(1.0, p.border)
        .cursor(rune::Cursor::Pointer)
        .hover(p.selection)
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
    let minus = on_change.clone();
    let plus = on_change;
    setting_row(state, p, label)
        .key(format!("number-{label}"))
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
                .radius(10.)
                .fill(p.field)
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

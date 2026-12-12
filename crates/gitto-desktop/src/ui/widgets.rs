//! Small widgets shared by the window chrome, panes and overlays.

use rune::{Color, El, TextStyle, col, el, icon, row, text};
use rune_kit::glyphs as g;

use crate::app::{FOLDED_WIDTH, State};
use crate::settings::Pane;

use super::theme::{HEADER, Palette, badge_font, small, strong, ui_font};

pub(super) fn tool(key: &str, label: &str, glyph: &'static rune::Icon, p: &Palette) -> El {
    row()
        .key(key.to_owned())
        .size(28., 28.)
        .center()
        .radius(6.)
        .focusable(true)
        .role("button")
        .label(label.to_owned())
        .help(label.to_owned())
        .hover_fill(p.selection)
        .child(icon(glyph, 16.).color(p.text))
}

pub(super) fn text_button(key: impl Into<String>, label: &str, p: &Palette) -> El {
    let mut button = row()
        .key(key.into())
        .size(26.0, 26.0)
        .center()
        .radius(6.0)
        .focusable(true)
        .role("button")
        .label(label.to_owned())
        .hover_fill(p.selection);
    button = button.child(
        text(label.to_owned())
            .font(TextStyle::new(13.0, 500.0))
            .color(p.text),
    );
    button
}

/// A button that sizes to its label, for dialog actions.
pub(super) fn action_button(
    key: impl Into<String>,
    label: &str,
    p: &Palette,
    on_press: impl Fn(&mut State) + 'static,
) -> El {
    row()
        .key(key.into())
        .h(28.0)
        .min_w(72.0)
        .px(10.0)
        .center_y()
        .justify_center()
        .radius(6.0)
        .focusable(true)
        .role("button")
        .label(label.to_owned())
        .hover_fill(p.selection)
        .on_press(on_press)
        .child(
            text(label.to_owned())
                .font(TextStyle::new(12.5, 500.0))
                .color(p.text),
        )
}

// ----- panes -------------------------------------------------------------------

pub(super) fn header_row(key: &str, p: &Palette) -> El {
    row()
        .key(key.to_owned())
        .w_full()
        .h(HEADER)
        .px(12.)
        .gap(6.)
        .center_y()
        .fill(p.header)
        .border_sides([0., 0., 1., 0.], p.border)
}

pub(super) fn pane_toggle(p: &Palette, pane: Pane, folded: bool) -> El {
    let title = match pane {
        Pane::Files => "Files",
        Pane::Changes => "Changes",
        Pane::Commits => "Commits",
        Pane::Rail => "Tabs",
    };
    let hint = format!("{} {title}", if folded { "Show" } else { "Collapse" });
    let arrow = if (pane == Pane::Files) ^ folded {
        &g::CHEVRONS_LEFT
    } else {
        &g::CHEVRONS_RIGHT
    };
    // The folded strip is a different element from the header button it
    // replaces (both stay mounted while folding clips the pane), so it
    // needs a key of its own.
    let key = if folded {
        format!("show-{}", title.to_lowercase())
    } else {
        format!("toggle-{}", title.to_lowercase())
    };
    let button = if folded {
        col()
            .key(key)
            .w(FOLDED_WIDTH)
            .h_full()
            .pt(14.)
            .gap(9.)
            .center_y()
            // Above the clipped pane body (its scroll rows paint over
            // siblings regardless of paint order).
            .raise()
            .transition(rune::Transition::none())
            .focusable(true)
            .role("button")
            .label(hint.clone())
            .help(hint)
            .fill(p.side)
            .hover_fill(p.selection)
            .border_sides(
                if pane == Pane::Files {
                    [0., 1., 0., 0.]
                } else {
                    [0., 0., 0., 1.]
                },
                p.border,
            )
            .child(icon(arrow, 16.).color(p.muted))
            .child(
                el().size(FOLDED_WIDTH, 76.).center().child(
                    text(title)
                        .font(badge_font())
                        .color(p.muted)
                        .rotate(std::f32::consts::FRAC_PI_2),
                ),
            )
    } else {
        tool(&key, &hint, arrow, p)
    };
    button.on_press(move |s: &mut State, tx: &mut rune::Tx| {
        // Folding a right pane while stacked (or unfolding into stacked)
        // flips the right split's axis, remounting its subtree — a slide
        // there would crossfade. Land just that transition at once.
        let stacked_before = s.viewer_layout().1;
        s.toggle_pane(pane);
        if stacked_before != s.viewer_layout().1 {
            tx.instant();
        }
    })
}

pub(super) fn pane_header(state: &State, p: &Palette, title: &str, count: usize, pane: Pane) -> El {
    header_row(&format!("header-{}", title.to_lowercase()), p)
        .child(
            text(title.to_owned())
                .font(strong(state))
                .color(p.text)
                .grow(1.),
        )
        .child(
            row()
                .px(6.)
                .h(19.)
                .center_y()
                .radius(5.)
                .fill(p.muted.alpha(0.09))
                .child(text(count.to_string()).font(small(state)).color(p.muted)),
        )
        .child(pane_toggle(p, pane, false))
}

pub(super) fn empty_hint(state: &State, p: &Palette, title: &str, body: &str) -> El {
    col()
        .key("empty")
        .w_full()
        .h_full()
        .center()
        .gap(6.0)
        .child(text(title.to_owned()).font(strong(state)).color(p.text))
        .child(text(body.to_owned()).font(small(state)).color(p.muted))
}

pub(super) fn text_notice(state: &State, p: &Palette, message: &str) -> El {
    col().key("notice").w_full().h_full().padding(16.0).child(
        text(message.to_owned())
            .font(ui_font(state))
            .color(p.muted)
            .wrap(),
    )
}

pub(super) fn file_symbol(name: &str, p: &Palette) -> El {
    let color = match name.rsplit_once('.').map(|(_, ext)| ext) {
        Some("rs" | "toml" | "lock") => {
            if p.dark {
                0xF4AF76
            } else {
                0xB95819
            }
        }
        Some("md" | "txt" | "png" | "svg") => {
            if p.dark {
                0x61D5CB
            } else {
                0x087E83
            }
        }
        Some("ts" | "tsx" | "js" | "jsx" | "py" | "go" | "nix") => {
            if p.dark {
                0x89B5FF
            } else {
                0x3369D0
            }
        }
        _ => return icon(rune_kit::file_icon(name), 16.).color(p.muted),
    };
    icon(rune_kit::file_icon(name), 16.).color(Color::srgb(color))
}

pub(super) fn folder_symbol(open: bool, p: &Palette) -> El {
    row()
        .gap(3.)
        .center_y()
        .child(
            icon(
                if open {
                    &g::CHEVRON_DOWN
                } else {
                    &g::CHEVRON_RIGHT
                },
                12.,
            )
            .color(p.muted),
        )
        .child(icon(if open { &g::FOLDER_OPEN } else { &g::FOLDER }, 16.).color(p.muted))
}

pub(super) fn wide_button(
    state: &State,
    p: &Palette,
    _key: &str,
    label: &str,
    _checked: bool,
    on_press: impl Fn(&mut State) + 'static,
) -> El {
    row()
        .key(format!("wide-{label}"))
        .size(190.0, 28.0)
        .px(8.0)
        .center_y()
        .radius(6.0)
        .focusable(true)
        .role("button")
        .label(label.to_owned())
        .hover_fill(p.selection)
        .on_press(on_press)
        .child(text(label.to_owned()).font(small(state)).color(p.text))
}

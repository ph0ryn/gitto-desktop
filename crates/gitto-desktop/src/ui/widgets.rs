//! Small widgets shared by the window chrome, panes and overlays.

use rune::{Color, El, TextStyle, col, icon, row, text};
use rune_kit::glyphs as g;

use crate::app::State;

use super::theme::{HEADER, Palette, SUBROW, small, strong, ui_font};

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

// ----- pane filters ------------------------------------------------------------

/// The one filter-field design shared by the Files and Commits panes: a
/// boxed text input (the fill/radius/padding the find bar already uses),
/// sized to sit inside a `SUBROW` toolbar. Callers supply their own key,
/// label and edit lens so the two panes keep distinct fields and shortcuts
/// while looking and behaving identically.
pub(super) fn filter_input<F>(
    state: &State,
    p: &Palette,
    key: &str,
    label: &str,
    edit: &rune::TextEdit,
    on_edit: F,
) -> El
where
    F: for<'a> Fn(&'a mut State) -> &'a mut rune::TextEdit + 'static,
{
    rune::text_input(edit, small(state))
        .key(key.to_owned())
        .label(label.to_owned())
        .placeholder(label.to_owned(), p.muted)
        // Centre the glyphs inside the fixed-height field, as the find
        // query does (`content.rs`): the toolbar's `center_y` centres the
        // field box, but a text input draws its text at the top of the box
        // without top padding (measured 8.25pt above centre before this,
        // the residual being the glyph box's ascent gap).
        .pt(7.)
        .color(p.text)
        .grow(1.0)
        .min_w(0.)
        .h(SUBROW - 8.0)
        .radius(5.0)
        .px(6.0)
        .fill(p.code.alpha(0.35))
        .on_edit(on_edit)
}

/// The toolbar row a `filter_input` sits in: search glyph, the field, then
/// whatever trailing tool the caller adds (`.child(...)`).
pub(super) fn filter_toolbar(key: &str, p: &Palette, input: El) -> El {
    row()
        .key(key.to_owned())
        .w_full()
        .h(SUBROW)
        .px(8.0)
        .gap(6.0)
        .center_y()
        .child(icon(&g::SEARCH, 14.).color(p.muted))
        .child(input)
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

/// A pane's header row: title and item count. Panes open and close from
/// the footer icons, so the header carries no collapse button.
pub(super) fn pane_header(state: &State, p: &Palette, title: &str, count: usize) -> El {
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
        .fill(p.code.alpha(0.5))
        .border(1.0, p.border)
        .focusable(true)
        .role("button")
        .label(label.to_owned())
        .hover_fill(p.selection)
        .on_press(on_press)
        .child(text(label.to_owned()).font(small(state)).color(p.text))
}

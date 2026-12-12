//! Small widgets shared by the window chrome, panes and overlays.

use rune::{Color, El, TextStyle, col, el, icon, row, text};
use rune_kit::glyphs as g;

use crate::app::State;

use super::theme::{HEADER, Palette, SUBROW, heading, small, ui_font};

/// A lit upper edge distinguishes controls from flat labels and counts.
pub(super) fn button(key: impl Into<String>, label: &str, p: &Palette) -> El {
    row()
        .key(key.into())
        .center()
        .fill(p.control)
        .border_gradient(1., p.rim, p.border)
        .radius(16.)
        .cursor(rune::Cursor::Pointer)
        .focusable(true)
        .role("button")
        .label(label.to_owned())
        .hover(p.hover)
        .press(p.selection)
        .press_scale(0.96)
}

/// The wash that keeps a context menu's target row highlighted while the
/// menu is open.
///
/// `.hover(p.hover)` only paints while the pointer is on the row, so once
/// the pointer moves onto the menu the row that was right-clicked is no
/// longer marked. Mounting the same hover colour as a pinned child keeps
/// exactly that highlight for as long as the menu's state (`*_context` in
/// `app.rs`) names the row, and unpainting it when the menu closes hands
/// the row back to plain hover. Painted over the row's own fill but under
/// the content added after it — the same layering as a real hover — so a
/// selected target row shows selection + hover, which reads differently
/// from selection alone. Callers insert it as the row's first child (the
/// pinned tab slot, whose content the kit has already built, appends it
/// instead).
///
/// Callers must mount it unconditionally and toggle only `active`
/// (painted vs transparent): inserting or removing the node when the menu
/// opens shifts every following sibling to a new path, the kit rematches
/// them as fresh nodes, and the row's content replays its presence
/// transition — a ghost copy of the row (commit rows) or a squashed
/// text bar at the text rect (tree rows) for a few frames. Toggling the
/// fill keeps every sibling's identity stable.
pub(super) fn context_target_wash(key: &'static str, p: &Palette, radius: f32, active: bool) -> El {
    el().key(key)
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .radius(radius)
        .fill(if active { p.hover } else { Color::TRANSPARENT })
        .a11y_hidden()
}

/// Share the glass surface and interaction colours across all context menus.
pub(super) fn context_menu(root: El, p: &Palette, menu: rune_kit::Menu) -> El {
    let mut kit = super::theme::neutral_kit(p);
    kit.radius.md = 15.;
    kit.metrics.popup_row = Some(rune_kit::PopupRowMetrics {
        height: TREE_ROW,
        radius: 9.,
        selected_fill: None,
    });
    kit.c.text_base = p.text;
    kit.c.icon_base = p.accent;
    kit.c.hover = p.selection;
    kit.c.pressed = p.selection;
    kit.ty.ui_compact = TextStyle::new(13., 500.);
    let mut layer = Vec::new();
    menu.padding(6.)
        .surface_fill(p.context_menu)
        .backdrop_blur(if p.context_menu.a < 1. { 18. } else { 0. })
        .inner_border(1.)
        .border_color(p.border)
        .build_overlay(&kit, &mut layer);
    root.children(layer)
}

pub(super) fn tool(key: &str, label: &str, glyph: &'static rune::Icon, p: &Palette) -> El {
    button(key, label, p)
        .size(28., 28.)
        .help(label.to_owned())
        .child(icon(glyph, 16.).color(p.text))
}

pub(super) fn text_button(key: impl Into<String>, label: &str, p: &Palette) -> El {
    button(key, label, p).size(26., 26.).child(
        text(label.to_owned())
            .font(TextStyle::new(13., 500.))
            .color(p.text),
    )
}

/// The footer every modal overlay panel ends with: its Close button at
/// the panel's bottom-right corner, in the shared action-button style.
/// Panels with their own actions (Compare, the dialogs, Search) keep
/// those buttons in their footer row and place this same Close beside
/// them; the button itself always closes the overlay.
pub(super) fn close_footer(button_key: &str, p: &Palette) -> El {
    row()
        .w_full()
        .justify_end()
        .child(action_button(button_key, "Close", p, State::close_overlay))
}

/// A button that sizes to its label, for dialog actions.
pub(super) fn action_button(
    key: impl Into<String>,
    label: &str,
    p: &Palette,
    on_press: impl Fn(&mut State) + 'static,
) -> El {
    button(key, label, p)
        .h(30.)
        .min_w(72.)
        .px(12.)
        .on_press(on_press)
        .child(
            text(label.to_owned())
                .font(TextStyle::new(12.5, 500.))
                .color(p.text),
        )
}

// ----- pane filters ------------------------------------------------------------

/// Text editing lives in the input. The toolbar wraps it and the search icon in one field.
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
        .px(3.)
        .on_edit(on_edit)
}

/// The toolbar row a `filter_input` sits in: search glyph, the field, then
/// whatever trailing tool the caller adds (`.child(...)`).
pub(super) fn filter_toolbar(key: &str, p: &Palette, input: El) -> El {
    row()
        .key(key.to_owned())
        .w_full()
        .h(SUBROW)
        .gap(6.0)
        .center_y()
        .child(
            row()
                .grow(1.)
                .min_w(0.)
                .h(30.)
                .radius(15.)
                .fill(p.field)
                .border(1., p.border)
                .center_y()
                .pl(10.)
                .pr(6.)
                .gap(3.)
                .child(icon(&g::SEARCH, 14.).color(p.muted))
                .child(input),
        )
}

// ----- panes -------------------------------------------------------------------

pub(super) fn header_row(key: &str) -> El {
    row()
        .key(key.to_owned())
        .w_full()
        .h(HEADER)
        .px(8.)
        .gap(8.)
        .center_y()
}

/// A pane's header row: title and item count. Panes open and close from
/// the footer icons, so the header carries no collapse button.
pub(super) fn pane_header(state: &State, p: &Palette, title: &str, count: usize) -> El {
    header_row(&format!("header-{}", title.to_lowercase()))
        .child(
            text(title.to_owned())
                .font(heading(state))
                .color(p.text)
                .grow(1.),
        )
        .child(text(count.to_string()).font(small(state)).color(p.muted))
}

pub(super) fn empty_hint(state: &State, p: &Palette, title: &str, body: &str) -> El {
    col()
        .key("empty")
        .w_full()
        .h_full()
        .center()
        .gap(8.0)
        .child(text(title.to_owned()).font(heading(state)).color(p.text))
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

pub(super) const TREE_ROW: f32 = 34.;
pub(super) const TREE_INDENT: f32 = 10.;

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
        .radius(14.)
        .fill(p.field)
        .border(1.0, p.border)
        .cursor(rune::Cursor::Pointer)
        .focusable(true)
        .role("button")
        .label(label.to_owned())
        .hover(p.hover)
        .press(p.selection)
        .on_press(on_press)
        .child(text(label.to_owned()).font(small(state)).color(p.text))
}

pub(super) static PIN: rune::Icon = rune::Icon {
    name: "gitto-pin",
    view: 20.,
    body: r#"<path d="M8 3h9v9l-2-2-4 4v3l-8-8h3l4-4zM7 13l-5 5" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"/>"#,
};

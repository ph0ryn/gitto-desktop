//! Theme palettes, typography and shared window metrics.

use rune::{Color, TextStyle};

use crate::app::State;

pub(super) const TITLEBAR: f32 = 42.0;

pub(super) const HEADER: f32 = 44.0;

pub(super) const SUBROW: f32 = 38.0;

/// Colours of one theme, with the alpha each area tints the material with.
#[derive(Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub text: Color,
    pub muted: Color,
    pub border: Color,
    /// Pane divider line. Solid, unlike `border`: the divider column has no
    /// pane fill beneath it, so a translucent colour shows the glass
    /// material through and renders far brighter than intended.
    pub divider: Color,
    pub accent: Color,
    pub addition: Color,
    pub deletion: Color,
    pub selection: Color,
    pub titlebar: Color,
    pub side: Color,
    pub changes: Color,
    pub header: Color,
    pub code: Color,
    pub menu: Color,
}

fn area(hex: u32, alpha: f32, opaque: bool) -> Color {
    let color = Color::srgb(hex);
    if opaque { color } else { color.alpha(alpha) }
}

pub(super) fn palette(
    settings: &crate::settings::Settings,
    system_dark: bool,
    opaque: bool,
) -> Palette {
    let dark = settings.dark(system_dark);
    if dark {
        Palette {
            dark,
            text: Color::srgb(0xEFF2F7),
            muted: Color::srgb(0xB7C1D0),
            border: Color::WHITE.alpha(0.13),
            divider: Color::srgb(0x383C44),
            accent: Color::srgb(0x81A8F8),
            addition: Color::srgb(0x72C58B),
            deletion: Color::srgb(0xF0808A),
            selection: Color::srgb(0x7FB4FF).alpha(0.20),
            titlebar: area(0x10141C, 0.53, opaque),
            side: area(0x1B1F26, 0.80, opaque),
            changes: area(0x20242C, 1.0, opaque),
            header: area(0x1E222A, 1.0, opaque),
            code: area(0x15181E, 1.0, opaque),
            menu: area(0x222731, 0.90, opaque),
        }
    } else {
        Palette {
            dark,
            text: Color::srgb(0x222B39),
            muted: Color::srgb(0x536179),
            border: Color::srgb(0xDDE2EA),
            divider: Color::srgb(0xDDE2EA),
            accent: Color::srgb(0x245BC3),
            addition: Color::srgb(0x237445),
            deletion: Color::srgb(0xBE374A),
            selection: Color::srgb(0x245BC3).alpha(0.12),
            titlebar: area(0xD7E2F2, 0.55, opaque),
            side: area(0xF4F6FA, 0.86, opaque),
            changes: area(0xFFFFFF, 1.0, opaque),
            header: area(0xFAFBFD, 1.0, opaque),
            code: area(0xFFFFFF, 1.0, opaque),
            menu: area(0xFAFBFE, 0.90, opaque),
        }
    }
}

pub(super) fn ui_font(state: &State) -> TextStyle {
    TextStyle::new(state.settings.font_size, 400.0)
}

pub(super) fn strong(state: &State) -> TextStyle {
    TextStyle::new(state.settings.font_size, 600.0)
}

pub(super) fn small(state: &State) -> TextStyle {
    TextStyle::new((state.settings.font_size - 1.).max(12.), 400.0)
}

pub(super) fn code_font(state: &State) -> TextStyle {
    TextStyle::new(state.settings.font_size, 400.0)
        .lh(state.settings.font_size * state.settings.line_height)
}

pub(super) fn badge_font() -> TextStyle {
    TextStyle::new(12., 600.)
}

pub(super) fn neutral_kit(p: &Palette) -> rune_kit::Kit {
    rune_kit::Kit::neutral(p.dark)
}

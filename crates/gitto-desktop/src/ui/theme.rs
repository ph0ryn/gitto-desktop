//! Theme palettes, typography and shared window metrics.

use rune::{Color, TextStyle};

use crate::app::State;

pub(super) const TITLEBAR: f32 = 54.0;

pub(super) const HEADER: f32 = 50.0;

pub(super) const SUBROW: f32 = 38.0;

/// Colours of one theme, with the alpha each area tints the material with.
#[derive(Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub text: Color,
    pub muted: Color,
    pub border: Color,
    pub rim: Color,
    pub control: Color,
    pub hover: Color,
    pub field: Color,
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
            text: Color::srgb(0xF6F9FF),
            muted: Color::srgb(0xC1CDDE),
            border: Color::WHITE.alpha(0.15),
            rim: Color::WHITE.alpha(0.32),
            control: Color::WHITE.alpha(0.09),
            hover: Color::WHITE.alpha(0.10),
            field: Color::srgb(0x051126).alpha(0.32),
            divider: Color::TRANSPARENT,
            accent: Color::srgb(0x94DCFF),
            addition: Color::srgb(0x83E4BC),
            deletion: Color::srgb(0xFF99A7),
            selection: Color::srgb(0x54BCFF).alpha(0.27),
            titlebar: area(0x08152B, 0.64, opaque),
            side: area(0x152238, 0.48, opaque),
            changes: area(0x132036, 0.54, opaque),
            header: Color::WHITE.alpha(0.045),
            code: area(0x0C1527, 0.63, opaque),
            menu: area(0x16243A, 0.91, opaque),
        }
    } else {
        Palette {
            dark,
            text: Color::srgb(0x102239),
            muted: Color::srgb(0x445975),
            border: Color::srgb(0x244877).alpha(0.15),
            rim: Color::WHITE.alpha(0.94),
            control: Color::WHITE.alpha(0.55),
            hover: Color::srgb(0x4485BA).alpha(0.15),
            field: Color::WHITE.alpha(0.63),
            divider: Color::TRANSPARENT,
            accent: Color::srgb(0x065BA9),
            addition: Color::srgb(0x086849),
            deletion: Color::srgb(0xAF2645),
            selection: Color::srgb(0x218AF0).alpha(0.18),
            titlebar: area(0xDFECFA, 0.72, opaque),
            side: area(0xF7FBFF, 0.51, opaque),
            changes: area(0xF4FAFF, 0.60, opaque),
            header: Color::srgb(0x477AB2).alpha(0.055),
            code: area(0xFFFFFF, 0.71, opaque),
            menu: area(0xF6FAFF, 0.92, opaque),
        }
    }
}

pub(super) fn ui_font(state: &State) -> TextStyle {
    TextStyle::new(state.settings.font_size, 400.0)
}

pub(super) fn strong(state: &State) -> TextStyle {
    TextStyle::new(state.settings.font_size, 600.0)
}

pub(super) fn heading(state: &State) -> TextStyle {
    TextStyle::new(state.settings.font_size + 2., 650.)
}

pub(super) fn small(state: &State) -> TextStyle {
    TextStyle::new((state.settings.font_size - 1.).max(11.), 400.0)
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

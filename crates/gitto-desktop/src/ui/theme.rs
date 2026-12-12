//! Theme palettes, typography and shared window metrics.

use rune::{Color, TextStyle};

use crate::app::State;
use crate::settings::Transparency;

pub(super) const TITLEBAR: f32 = 54.0;

pub(super) const HEADER: f32 = 50.0;

pub(super) const TREE_ROW: f32 = 34.;
pub(super) const TREE_INDENT: f32 = 10.;

pub(super) const SUBROW: f32 = 38.0;

/// Colours of one theme, with the alpha each area tints the material with.
#[derive(Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub reduced_transparency: bool,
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
    pub context_menu: Color,
}

pub(super) fn palette(
    settings: &crate::settings::Settings,
    system_dark: bool,
    reduced_transparency: bool,
) -> Palette {
    let dark = settings.dark(system_dark);
    let preset = if dark {
        settings.dark_transparency
    } else {
        settings.light_transparency
    };
    let level = if reduced_transparency {
        0.
    } else {
        preset as usize as f32
    };
    // Every overlay surface (modal panels, toasts, floating tools and
    // context menus) sits directly over other content, so all of them
    // share one fixed mapping from the transparency level: -0.09 per
    // step, reaching 0.46 at Ultra rather than deriving the alpha from
    // the surrounding glass transmission. At Ultra that lands just
    // above the code pane's own alpha (0.45 in Light, 0.43 in Dark), so
    // an overlay reads as the same glass floated over the workspace
    // instead of a far denser slab — the previous -0.055 mapping
    // reached only 0.67 and looked heavy in both themes. Off (and
    // reduced transparency, which zeroes `level`) stays fully opaque
    // at 1.0.
    let menu_alpha = 1. - level * 0.09;
    let strength = match preset {
        _ if reduced_transparency => 0.,
        // Both the shell and reading pane transmit the same fraction.
        // Their product increases by five percentage points per step.
        _ if !dark => (level * 0.05).sqrt(),
        Transparency::Off => 0.,
        Transparency::Low => 0.4,
        Transparency::Mid => 0.65,
        Transparency::High => 0.8,
        Transparency::XHigh => 0.9,
        Transparency::Max => 1.,
        Transparency::Ultra => 1.14,
    };
    // Scale how much of the material passes through each layer. Text and
    // selection colours stay fixed, even at maximum transparency.
    let area = |hex, transmission: f32| Color::srgb(hex).alpha(1. - transmission * strength);
    if dark {
        Palette {
            dark,
            reduced_transparency,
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
            titlebar: area(0x08152B, 0.50),
            side: area(0x152238, 0.70),
            changes: area(0x132036, 0.62),
            header: Color::WHITE.alpha(0.045),
            code: area(0x0C1527, 0.50),
            // Brighter than the glass areas' own fills (0x152238 and
            // darker): at Ultra the surrounding glass transmits most of
            // the material behind the window, so a fill as dark as the
            // areas themselves leaves the panel far below the scrimmed
            // surround it sits on. 0x2A3F5F keeps the same hue with
            // roughly three times the luminance of the former 0x16243A,
            // which also lifts the panel at every other level and at
            // Off. The Light fill stays 0xF6FAFF; only the shared alpha
            // mapping above lightens the density there.
            menu: Color::srgb(0x2A3F5F).alpha(menu_alpha),
            context_menu: Color::srgb(0x2A3F5F).alpha(menu_alpha),
        }
    } else {
        Palette {
            dark,
            reduced_transparency,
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
            titlebar: area(0xDFECFA, 1.0),
            side: area(0xF7FBFF, 1.70),
            changes: area(0xF4FAFF, 1.375),
            header: Color::srgb(0x477AB2).alpha(0.055),
            code: area(0xFFFFFF, 1.0),
            menu: Color::srgb(0xF6FAFF).alpha(menu_alpha),
            context_menu: Color::srgb(0xF6FAFF).alpha(menu_alpha),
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

pub(super) fn tab_kit(p: &Palette) -> rune_kit::Kit {
    let mut kit = neutral_kit(p);
    kit.c.pressed = p.control;
    kit.c.text_faint = p.muted;
    kit.c.icon_base = p.accent;
    kit.c.icon_muted = p.muted;
    kit
}

pub(super) fn slider_kit(p: &Palette) -> rune_kit::Kit {
    let mut kit = neutral_kit(p);
    kit.c.bg_accent = p.accent;
    kit.c.layer_03 = p.border;
    kit
}

pub(super) fn menu_kit(p: &Palette) -> rune_kit::Kit {
    let mut kit = neutral_kit(p);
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
    kit
}

pub(super) fn diff_kit(p: &Palette) -> rune_kit::Kit {
    let mut kit = neutral_kit(p);
    let base = p.code.alpha(1.);
    kit.c.bg_base = base;
    kit.c.layer_01 = base.mix(p.text, if p.dark { 0.025 } else { 0.12 });
    kit.c.text_base = p.text;
    kit.c.text_muted = p.muted;
    kit.c.text_faint = p.muted;
    kit
}

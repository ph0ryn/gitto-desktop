use rune::Color;

use super::chrome::window_titlebar;
use super::panes::commits::relative_time;
use super::panes::files::status_dot_color;
use super::theme::{TITLEBAR, palette};
use crate::settings::{Settings, ThemeChoice, Transparency};
use gitto_core::ChangeStatus;

#[test]
fn palettes_follow_the_theme_and_transparency_choice() {
    let settings = Settings::default();
    let light = palette(&settings, false, false);
    assert!(!light.dark);
    assert!(light.titlebar.a < 1.0);
    let opaque = palette(&settings, false, true);
    assert!((opaque.titlebar.a - 1.0).abs() < f32::EPSILON);
    let dark = palette(&settings, true, false);
    assert!(dark.dark);
    for dark in [true, false] {
        for reduced in [false, true] {
            let p = palette(&settings, dark, reduced);
            for fill in [
                p.titlebar,
                p.side,
                p.changes,
                p.code,
                p.menu,
                p.context_menu,
            ] {
                assert!(fill.a > 0.0);
                assert_eq!(fill.a == 1.0, reduced, "{fill:?}, dark={dark}");
            }
            // The space between surfaces shows the continuous window tint.
            assert_eq!(p.divider, Color::TRANSPARENT);
        }
    }
    let mut forced = settings;
    forced.theme = ThemeChoice::Light;
    assert!(!palette(&forced, true, false).dark);
}

#[test]
fn traffic_lights_centre_on_the_title_bar() {
    let on_bar = window_titlebar();
    assert_eq!(on_bar.height(), TITLEBAR);
    let (_, y) = on_bar.traffic_lights_origin().expect("placed lights");
    assert_eq!(
        y + rune::Chrome::TRAFFIC_LIGHT / 2.0,
        TITLEBAR / 2.0,
        "centred on the title bar when tabs are not on top"
    );
}

#[test]
fn relative_times_read_as_durations() {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    assert_eq!(relative_time(now - 5), "5s");
    assert_eq!(relative_time(now - 120), "2m");
    assert_eq!(relative_time(now - 7200), "2h");
    assert_eq!(relative_time(now - 172_800), "2d");
}

#[test]
fn file_tree_dots_reuse_the_palette_tokens_for_each_kind() {
    use ChangeStatus as S;
    for system_dark in [false, true] {
        let p = palette(&Settings::default(), system_dark, false);
        // Added/untracked reuse the "+N" addition colour, deleted the "−N"
        // deletion colour, renamed/copied the muted diff-status colour, and
        // modified keeps the accent the dot had for every kind before.
        assert_eq!(status_dot_color(S::Added, &p), p.addition);
        assert_eq!(status_dot_color(S::Untracked, &p), p.addition);
        assert_eq!(status_dot_color(S::Deleted, &p), p.deletion);
        assert_eq!(status_dot_color(S::Renamed, &p), p.muted);
        assert_eq!(status_dot_color(S::Copied, &p), p.muted);
        assert_eq!(status_dot_color(S::Modified, &p), p.accent);
        assert_eq!(status_dot_color(S::TypeChanged, &p), p.accent);
        assert_eq!(status_dot_color(S::Conflicted, &p), p.deletion);
    }
}

#[test]
fn transparency_scales_the_material_but_not_the_ink() {
    let settings_at = |amount| Settings {
        light_transparency: amount,
        dark_transparency: amount,
        ..Settings::default()
    };
    for dark in [true, false] {
        let off = palette(&settings_at(Transparency::Off), dark, false);
        let mid = palette(&settings_at(Transparency::Mid), dark, false);
        let max = palette(&settings_at(Transparency::Max), dark, false);
        assert_eq!(off.titlebar.a, 1.);
        assert_eq!(off.text, max.text);
        assert!(off.side.a > mid.side.a && mid.side.a > max.side.a);
        assert!(off.code.a > mid.code.a && mid.code.a > max.code.a);
        assert!(max.code.a > max.side.a && max.side.a > 0.);
        assert_eq!(
            palette(&settings_at(Transparency::Max), dark, true).code.a,
            1.
        );
    }
}

#[test]
fn overlay_surfaces_share_one_uniform_alpha_mapping() {
    use Transparency::*;
    let levels = [Off, Low, Mid, High, XHigh, Max, Ultra];
    for dark in [true, false] {
        let mut previous: Option<f32> = None;
        for preset in levels {
            let settings = Settings {
                light_transparency: preset,
                dark_transparency: preset,
                ..Settings::default()
            };
            let p = palette(&settings, dark, false);
            // Modal/toast/diff-tools (`menu`) and context menus share the
            // same mapping, in both themes.
            assert_eq!(p.menu.a, p.context_menu.a, "preset={preset:?}, dark={dark}");
            if preset == Off {
                assert_eq!(p.menu.a, 1., "Off stays fully opaque");
            } else if let Some(previous) = previous {
                assert!(
                    (previous - p.menu.a - 0.055).abs() < 0.001,
                    "preset={preset:?}, dark={dark}: step {}",
                    previous - p.menu.a
                );
            }
            if preset == Ultra {
                assert!(
                    (0.65..=0.85).contains(&p.menu.a),
                    "Ultra alpha {} must stay readable over content",
                    p.menu.a
                );
            }
            previous = Some(p.menu.a);
            // Reduced transparency keeps the saved choice but goes opaque.
            let reduced = palette(&settings, dark, true);
            assert_eq!(reduced.menu.a, 1.);
            assert_eq!(reduced.context_menu.a, 1.);
        }
    }
}

#[test]
fn light_ultra_glass_is_more_transparent_than_overlays() {
    let settings = Settings {
        light_transparency: Transparency::Ultra,
        dark_transparency: Transparency::Ultra,
        ..Settings::default()
    };
    let light = palette(&settings, false, false);
    let dark = palette(&settings, true, false);
    assert!(light.code.a < 0.46 && light.side.a > 0.);
    assert!((dark.code.a - 0.43).abs() < 0.001);
    for p in [light, dark] {
        assert!(p.context_menu.a > p.code.a && p.context_menu.a < 0.75);
        assert_eq!(p.context_menu.a, p.menu.a);
        assert_eq!(palette(&settings, p.dark, true).context_menu.a, 1.);
    }
}

#[test]
fn light_glass_steps_evenly_through_both_layers() {
    use Transparency::*;
    let mut previous = 0.;
    for preset in [Off, Low, Mid, High, XHigh, Max, Ultra] {
        let settings = Settings {
            light_transparency: preset,
            ..Settings::default()
        };
        let p = palette(&settings, false, false);
        let transmission = (1. - p.titlebar.a) * (1. - p.code.a);
        if preset != Off {
            assert!((transmission - previous - 0.05).abs() < 0.002);
        }
        previous = transmission;
    }
}

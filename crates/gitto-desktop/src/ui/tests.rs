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
            for fill in [p.titlebar, p.side, p.changes, p.code, p.menu] {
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

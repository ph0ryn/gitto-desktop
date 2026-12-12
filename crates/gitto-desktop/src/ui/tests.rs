use rune::Color;

use super::chrome::{TAB_HEIGHT, window_titlebar};
use super::panes::commits::relative_time;
use super::panes::files::status_dot_color;
use super::theme::{TITLEBAR, palette};
use crate::settings::Settings;
use crate::settings::ThemeChoice;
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
    // The pane divider column has no pane fill beneath it, so a translucent
    // colour lets the glass material show through as a bright line. The
    // dark divider is the solid blend the translucent border intended over
    // the pane surfaces; the light divider keeps the border colour.
    assert_eq!(dark.divider, Color::srgb(0x383C44));
    assert_eq!(light.divider, light.border);
    let mut forced = settings;
    forced.theme = ThemeChoice::Light;
    assert!(!palette(&forced, true, false).dark);
}

#[test]
fn traffic_lights_centre_on_the_tab_row_or_the_title_bar() {
    // Buttons are 14 pt squares, so their centre is the origin plus 7 pt.
    let on_top = window_titlebar(true);
    assert_eq!(on_top.height(), TITLEBAR);
    let (x, y) = on_top.traffic_lights_origin().expect("placed lights");
    assert_eq!(x, 16.0);
    assert_eq!(
        y + rune::Chrome::TRAFFIC_LIGHT / 2.0,
        TITLEBAR - TAB_HEIGHT + TAB_HEIGHT / 2.0,
        "centred on the bottom-flush tab row"
    );
    let on_bar = window_titlebar(false);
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

use super::panes::commits::relative_time;
use super::theme::palette;
use crate::settings::Settings;
use crate::settings::ThemeChoice;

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
    let mut forced = settings;
    forced.theme = ThemeChoice::Light;
    assert!(!palette(&forced, true, false).dark);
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

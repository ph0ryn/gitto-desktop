use rune::Color;

use super::chrome::{
    PIN_GAP, PIN_MAX_WIDTH, PIN_MIN_WIDTH, fitting_pins, pin_width, window_titlebar,
};
use super::panes::commits::relative_time;
use super::panes::files::status_dot_color;
use super::theme::{TITLEBAR, palette, tab_kit};
use crate::registry::Registration;
use crate::settings::{Settings, ThemeChoice, Transparency};
use gitto_core::ChangeStatus;

fn pinned(id: u64, name: &str) -> Registration {
    Registration {
        id,
        name: name.to_owned(),
        repository: format!("/repos/{id}/.git").into(),
        worktree: format!("/work/{id}").into(),
        pinned: true,
        last_opened: id,
    }
}

#[test]
fn a_pinned_tab_takes_the_width_its_name_needs() {
    let p = palette(&Settings::default(), true, false);
    let kit = tab_kit(&p);
    let short = pin_width(&kit, "skills");
    assert!(
        short < PIN_MAX_WIDTH && short > PIN_MIN_WIDTH,
        "a short name leaves the maximum width but keeps a readable pill: {short}"
    );
    assert_eq!(
        pin_width(&kit, "long-repository-name"),
        PIN_MAX_WIDTH,
        "a long name stops at the maximum"
    );
    assert_eq!(
        pin_width(&kit, "a"),
        PIN_MIN_WIDTH,
        "a one-character name does not collapse to the pin alone"
    );
}

#[test]
fn pins_fill_the_width_before_a_count() {
    let p = palette(&Settings::default(), true, false);
    let kit = tab_kit(&p);
    let short: Vec<Registration> = (0..12).map(|i| pinned(i, "skills")).collect();
    let long: Vec<Registration> = (0..12).map(|i| pinned(i, "long-repository-name")).collect();
    let budget = 600.;
    let (short_pins, short_used) = fitting_pins(&short, &kit, budget);
    let (long_pins, long_used) = fitting_pins(&long, &kit, budget);
    let fixed = (budget / PIN_MAX_WIDTH) as usize;
    assert!(
        short_pins.len() > fixed,
        "{} `skills` pins fit, against {fixed} at the old fixed width",
        short_pins.len()
    );
    assert!(
        long_pins.len() < short_pins.len(),
        "long names take more room: {} against {}",
        long_pins.len(),
        short_pins.len()
    );
    assert!(short_used <= budget && long_used <= budget);
    assert!(
        short_used + PIN_GAP + pin_width(&kit, "skills") > budget,
        "the pin behind the last one would not fit"
    );
    assert!(
        short_pins.iter().all(|entry| entry.name == "skills"),
        "the fitting pins keep registry order"
    );
}

#[test]
fn a_hidden_pin_waits_behind_a_longer_one() {
    let p = palette(&Settings::default(), true, false);
    let kit = tab_kit(&p);
    let entries = vec![
        pinned(1, "long-repository-name"),
        pinned(2, "skills"),
        pinned(3, "skills"),
    ];
    let budget = pin_width(&kit, "long-repository-name") + PIN_GAP + pin_width(&kit, "skills");
    let (shown, used) = fitting_pins(&entries, &kit, budget);
    assert_eq!(
        shown.iter().map(|entry| entry.id).collect::<Vec<_>>(),
        vec![1, 2],
        "the next pin follows the ones before it"
    );
    assert_eq!(used, budget, "the two pins use the whole budget");
}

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
            assert_eq!(p.divider, Color::TRANSPARENT);
        }
    }
    let mut forced = settings;
    forced.appearance.theme = ThemeChoice::Light;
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
        appearance: crate::settings::AppearanceSettings {
            light_transparency: amount,
            dark_transparency: amount,
            ..Default::default()
        },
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
                appearance: crate::settings::AppearanceSettings {
                    light_transparency: preset,
                    dark_transparency: preset,
                    ..Default::default()
                },
                ..Settings::default()
            };
            let p = palette(&settings, dark, false);
            assert_eq!(p.menu.a, p.context_menu.a, "preset={preset:?}, dark={dark}");
            if preset == Off {
                assert_eq!(p.menu.a, 1., "Off stays fully opaque");
            } else if let Some(previous) = previous {
                assert!(
                    (previous - p.menu.a - 0.09).abs() < 0.001,
                    "preset={preset:?}, dark={dark}: step {}",
                    previous - p.menu.a
                );
            }
            if preset == Ultra {
                assert!(
                    (p.menu.a - 0.46).abs() < 0.001,
                    "Ultra alpha {} must match the code glass density",
                    p.menu.a
                );
            }
            previous = Some(p.menu.a);
            let reduced = palette(&settings, dark, true);
            assert_eq!(reduced.menu.a, 1.);
            assert_eq!(reduced.context_menu.a, 1.);
        }
    }
}

#[test]
fn light_ultra_glass_is_more_transparent_than_overlays() {
    let settings = Settings {
        appearance: crate::settings::AppearanceSettings {
            light_transparency: Transparency::Ultra,
            dark_transparency: Transparency::Ultra,
            ..Default::default()
        },
        ..Settings::default()
    };
    let light = palette(&settings, false, false);
    let dark = palette(&settings, true, false);
    assert!(light.code.a < 0.46 && light.side.a > 0.);
    assert!((dark.code.a - 0.43).abs() < 0.001);
    for p in [light, dark] {
        assert!(p.context_menu.a > p.code.a && p.context_menu.a <= p.code.a + 0.03);
        assert_eq!(p.context_menu.a, p.menu.a);
        assert_eq!(palette(&settings, p.dark, true).context_menu.a, 1.);
    }
}

#[test]
fn dark_overlay_fill_stays_clear_of_the_glass_it_sits_on() {
    fn luminance(rgb: [f32; 3]) -> f32 {
        0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2]
    }
    fn over(fg: Color, behind: [f32; 3]) -> [f32; 3] {
        [
            fg.r * fg.a + behind[0] * (1. - fg.a),
            fg.g * fg.a + behind[1] * (1. - fg.a),
            fg.b * fg.a + behind[2] * (1. - fg.a),
        ]
    }
    fn rgb(c: Color) -> [f32; 3] {
        [c.r, c.g, c.b]
    }
    let at = |amount| Settings {
        appearance: crate::settings::AppearanceSettings {
            dark_transparency: amount,
            light_transparency: amount,
            ..Default::default()
        },
        ..Settings::default()
    };

    let dark_off = palette(&at(Transparency::Off), true, false);
    assert_eq!(dark_off.menu, Color::srgb(0x2A3F5F));
    assert_eq!(dark_off.context_menu, Color::srgb(0x2A3F5F));
    let light_off = palette(&at(Transparency::Off), false, false);
    assert_eq!(light_off.menu, Color::srgb(0xF6FAFF));
    assert_eq!(light_off.context_menu, Color::srgb(0xF6FAFF));
    assert!(
        luminance(rgb(dark_off.menu)) > 2.5 * luminance(rgb(dark_off.side)),
        "Dark overlay fill must stay well clear of the side glass fill"
    );
    let on_menu =
        |ink: Color| (luminance(rgb(ink)) + 0.05) / (luminance(rgb(dark_off.menu)) + 0.05);
    assert!(on_menu(dark_off.text) >= 9.0, "text contrast on Dark menu");
    assert!(
        on_menu(dark_off.muted) >= 6.0,
        "muted contrast on Dark menu"
    );

    let dark_ultra = palette(&at(Transparency::Ultra), true, false);
    assert_eq!(rgb(dark_ultra.menu), rgb(dark_ultra.context_menu));
    let material = rgb(Color::srgb(0x808080));
    let scrimmed = over(Color::BLACK.alpha(0.25), over(dark_ultra.code, material));
    let panel = over(dark_ultra.menu, scrimmed);
    let former = over(Color::srgb(0x16243A).alpha(0.67), scrimmed);
    assert!(
        luminance(panel) > 1.4 * luminance(former),
        "Ultra panel {} must clearly clear the former fill {}",
        luminance(panel),
        luminance(former)
    );
    assert!(
        luminance(panel) > 0.6 * luminance(scrimmed),
        "Ultra panel must not sit far below its scrimmed surround"
    );
}

#[test]
fn light_glass_steps_evenly_through_both_layers() {
    use Transparency::*;
    let mut previous = 0.;
    for preset in [Off, Low, Mid, High, XHigh, Max, Ultra] {
        let settings = Settings {
            appearance: crate::settings::AppearanceSettings {
                light_transparency: preset,
                ..Default::default()
            },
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

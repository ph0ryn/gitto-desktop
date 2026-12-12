//! Window chrome: start screen, title bar, tab strip and revision picker.

use rune::{Color, El, TextStyle, col, el, icon, row, text};
use rune_kit::glyphs as g;
use rune_kit::shell::{TabItem, TabOrientation, TabReorder, TabStrip};

use crate::app::State;
use crate::settings::TabPlacement;
use gitto_core::ViewRequest;

use super::theme::{Palette, TITLEBAR, neutral_kit, strong, ui_font};
use super::widgets::{text_button, tool};

pub(super) fn start_screen(state: &State, p: &Palette) -> El {
    let mut screen = col()
        .key("start-screen")
        .fill(p.side)
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .center()
        .gap(10.0);
    screen = screen
        .child(
            text("gitto")
                .font(TextStyle::new(28.0, 600.0))
                .color(p.text),
        )
        .child(
            text("Browse files, review changes and explore commit history.")
                .font(ui_font(state))
                .color(p.muted),
        )
        .child(
            row()
                .key("start-actions")
                .gap(10.0)
                .child(
                    text_button("start-new-tab", "Repositories", p)
                        .fill(p.code)
                        .border(1., p.border)
                        .size(120.0, 30.0)
                        .on_press(|s: &mut State| s.open_new_tab_overlay()),
                )
                .child(
                    text_button("start-add", "Open Repository…", p)
                        .fill(p.selection)
                        .size(160.0, 30.0)
                        .on_press(|s: &mut State| s.want_folder_pick = true),
                ),
        );
    screen
}

// ----- title bar and tabs ------------------------------------------------------

pub(super) fn tab_context_menu(mut root: El, state: &State, p: &Palette) -> El {
    if let Some((id, press)) = state.tab_context
        && let Some(tab) = state.tabs.get(id)
    {
        let mut layer = Vec::new();
        let pinned = tab.pinned;
        let top = state.settings.tab_placement == TabPlacement::Top;
        let mut menu = rune_kit::context_menu("tab-actions", el(), Some(press))
            .item(
                rune_kit::MenuItem::new(if pinned { "Unpin tab" } else { "Pin tab" })
                    .key("tab-pin")
                    .on_select(move |s: &mut State| {
                        s.tab_context = None;
                        s.tabs.set_pinned(id, !pinned);
                        s.persist_session();
                    }),
            )
            .item(
                rune_kit::MenuItem::new(if top {
                    "Move tabs to left"
                } else {
                    "Move tabs to top"
                })
                .key("tabs-position")
                .on_select(move |s: &mut State| {
                    s.tab_context = None;
                    s.settings.tab_placement = if top {
                        TabPlacement::Left
                    } else {
                        TabPlacement::Top
                    };
                    s.save_settings();
                }),
            );
        if !pinned {
            menu = menu.separator().item(
                rune_kit::MenuItem::new("Close tab")
                    .key("tab-close")
                    .on_select(move |s: &mut State| {
                        s.tab_context = None;
                        s.close_tab(id);
                    }),
            );
        }
        menu.on_close(|s: &mut State| s.tab_context = None)
            .build_overlay(&neutral_kit(p), &mut layer);
        for child in layer {
            root = root.child(child);
        }
    }
    root
}

fn left_curve(p: &Palette) -> El {
    icon(&LEFT_FLARE, FLARE)
        .color(p.header)
        .pin(Some(-FLARE), None, None, Some(0.))
}

fn right_curve(p: &Palette) -> El {
    icon(&RIGHT_FLARE, FLARE)
        .color(p.header)
        .pin(None, None, Some(-FLARE), Some(0.))
}

pub(super) fn tab_strip(
    state: &State,
    p: &Palette,
    key: &'static str,
    orientation: TabOrientation,
    collapsed: bool,
    viewport: Option<f32>,
) -> El {
    let horizontal = matches!(orientation, TabOrientation::Horizontal);
    let mut kit = neutral_kit(p);
    if horizontal {
        kit.c.pressed = Color::TRANSPARENT;
        kit.c.layer_02 = p.muted.alpha(0.42);
        kit.c.layer_03 = kit.c.layer_02;
        kit.c.text_base = p.text;
        kit.c.text_faint = p.text.alpha(0.85);
    }
    let active = state
        .tabs
        .active_tab()
        .map(|tab| tab.registration.to_string());
    TabStrip::new(key, orientation)
        .viewport_width(viewport)
        .gap(if horizontal { 4. } else { 3. })
        .row_height(if horizontal { TAB_HEIGHT } else { 30. })
        .active(active.as_deref())
        .drag_state(&state.drag, |s: &mut State| &mut s.drag)
        .on_select(|s: &mut State, key: &str, _| {
            if let Ok(registration) = key.parse() {
                s.activate_registration(registration);
            }
        })
        .on_close(|s: &mut State, key: &str, _| {
            if let Ok(registration) = key.parse() {
                s.close_registration(registration);
            }
        })
        .on_reorder(|s: &mut State, reorder: TabReorder, _| {
            s.reorder_tab(&reorder.id, reorder.from, reorder.to);
        })
        .hover_none(true)
        .fill(Color::TRANSPARENT)
        .tabs(state.tabs.entries().iter().map(|item| {
            let title = if collapsed {
                String::new()
            } else {
                item.title.clone()
            };
            let id = item.id;
            let selected = state.tabs.active() == Some(id);
            TabItem::new(item.registration.to_string(), title)
                .decorate(move |slot, _| {
                    let slot = slot.label(item.title.clone()).on_secondary_press(
                        move |s: &mut State, press, _| s.tab_context = Some((id, press)),
                    );
                    if !horizontal {
                        return slot;
                    }
                    if !selected {
                        return slot.radius(10.);
                    }
                    slot.fill(p.header)
                        .corners([11., 11., 0., 0.])
                        .continuous_corners()
                        .child(left_curve(p))
                        .child(right_curve(p))
                })
                .pinned(item.pinned)
                .closable(!collapsed && !item.pinned)
                .avatar(if collapsed || (horizontal && item.pinned) {
                    text(item.title.chars().take(2).collect::<String>())
                        .font(strong(state))
                        .color(p.text)
                        .help(item.title.clone())
                } else {
                    icon(&g::FOLDER, 15.).color(p.accent)
                })
        }))
        .build(&kit)
}

pub(super) fn titlebar(state: &State, p: &Palette, viewport: Option<f32>) -> El {
    let horizontal = state.settings.tab_placement == TabPlacement::Top;
    let mut bar = row()
        .key(if horizontal { "titlebar" } else { "window-bar" })
        .w_full()
        .h(TITLEBAR)
        .px(10.)
        .gap(4.)
        .center_y()
        .fill(p.titlebar)
        .child(traffic_light_space());
    if horizontal && !state.tabs.is_empty() {
        let strip = tab_strip(
            state,
            p,
            "tabs",
            TabOrientation::Horizontal,
            false,
            viewport,
        );
        let tabs = state.tabs.entries();
        let width = tabs
            .iter()
            .map(|t| if t.pinned { 36. } else { 224. })
            .sum::<f32>()
            + 4. * (tabs.len() - 1) as f32;
        let mut wrap = row()
            .min_w(0.)
            .w(width)
            .h_full()
            .pt(TITLEBAR - TAB_HEIGHT)
            .shrink()
            .center_y()
            .window_drag()
            .child(strip);
        // The strip clips its scroll content at either end.
        if tabs.first().map(|t| t.id) == state.tabs.active() {
            wrap = wrap.child(left_curve(p));
        }
        if tabs.last().map(|t| t.id) == state.tabs.active() {
            wrap = wrap.child(right_curve(p));
        }
        bar = bar.child(wrap);
    } else {
        let name = state
            .tabs
            .active_tab()
            .map(|t| t.title.as_str())
            .unwrap_or("gitto");
        bar = bar.child(
            text(name.to_owned())
                .font(strong(state))
                .color(p.text)
                .truncate()
                .max_w(220.)
                .min_w(0.)
                .shrink()
                .window_drag(),
        );
    }
    bar = bar.child(
        tool("tab-new", "New tab", &g::PLUS, p).on_press(|s: &mut State| s.open_new_tab_overlay()),
    );
    bar = bar.child(drag_space());
    if !state.tabs.is_empty() {
        bar = bar.child(revision_picker(state, p)).child(
            tool("search-open", "Search repository", &g::SEARCH, p)
                .on_press(|s: &mut State| s.open_search()),
        );
    }
    bar.child(
        tool("settings", "Settings", &SETTINGS_ICON, p).on_press(|s: &mut State| s.open_settings()),
    )
}

static SETTINGS_ICON: rune::Icon = rune::Icon {
    name: "gitto-settings",
    view: 20.,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"><path d="M2 5h3m4 0h9M2 15h9m4 0h3"/><circle cx="7" cy="5" r="2.2"/><circle cx="13" cy="15" r="2.2"/></g>"#,
};

fn drag_space() -> El {
    el().key("drag-space")
        .min_w(16.)
        .grow(1.)
        .h_full()
        .window_drag()
}

/// Room for the system window buttons on the left of the title bar.
fn traffic_light_space() -> El {
    el().key("traffic-lights").w(78.0).h_full().window_drag()
}

/// Leading inset of the close button, in points: the same leading margin
/// Rune centres the traffic lights with when a titlebar does not place them.
const TRAFFIC_LIGHT_X: f32 = 16.0;

/// The titlebar the window draws over ours (`App::titlebar` at launch, then
/// `Cx::set_titlebar` from the view), placing the native traffic lights on
/// the centreline of what sits beside them: the tab row when tabs are on
/// top, where the row is flush with the bar's bottom edge, otherwise the
/// title bar itself. Left at AppKit's default spot the buttons would sit
/// 9 pt above the tab row's centreline (5 pt above the bar's).
pub(super) fn window_titlebar(tabs_on_top: bool) -> rune::Titlebar {
    let centre = if tabs_on_top {
        TITLEBAR - TAB_HEIGHT + TAB_HEIGHT / 2.0
    } else {
        TITLEBAR / 2.0
    };
    rune::Titlebar::new(TITLEBAR)
        .traffic_lights(TRAFFIC_LIGHT_X, centre - rune::Chrome::TRAFFIC_LIGHT / 2.0)
}

fn revision_picker(state: &State, p: &Palette) -> El {
    let label = if matches!(
        state.tabs.active_tab().map(|tab| &tab.point().request),
        Some(ViewRequest::Commit(_))
    ) {
        format!("Commit {}", state.comparison_label())
    } else {
        state.comparison_label()
    };
    row()
        .key("compare-open")
        .h(28.)
        .w(if label.len() > 18 { 210. } else { 150. })
        .min_w(0.)
        .center_y()
        .px(8.)
        .gap(6.)
        .fill(p.code)
        .border_sides([1.; 4], p.border)
        .radius(6.)
        .hover_fill(p.selection)
        .focusable(true)
        .role("button")
        .label("Compare revisions")
        .help(format!("Compare revisions · {label}"))
        .on_press(|s: &mut State| s.open_compare())
        .child(
            text(label)
                .font(strong(state))
                .color(p.text)
                .truncate()
                .grow(1.)
                .min_w(0.),
        )
        .child(icon(&g::CHEVRON_DOWN, 14.).color(p.muted))
}

pub(super) const TAB_HEIGHT: f32 = 34.;

const FLARE: f32 = 8.;

static LEFT_FLARE: rune::Icon = rune::Icon {
    name: "tab-left",
    view: 8.,
    body: r#"<path d="M0 8Q8 8 8 0V8Z" fill="currentColor"/>"#,
};

static RIGHT_FLARE: rune::Icon = rune::Icon {
    name: "tab-right",
    view: 8.,
    body: r#"<path d="M0 0Q0 8 8 8H0Z" fill="currentColor"/>"#,
};

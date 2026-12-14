use super::theme::tab_kit;
use rune::{El, TextStyle, col, el, icon, row, text};
use rune_kit::glyphs as g;
use rune_kit::shell::{TabItem, TabOrientation, TabOverflow, TabReorder, TabStrip};

use crate::app::State;
use crate::registry::Registration;
use gitto_core::ViewRequest;

use super::theme::{Palette, TITLEBAR, strong, ui_font};
use super::widgets::{PIN, button, context_menu, context_target_wash, text_button, tool};

pub(super) fn start_screen(state: &State, p: &Palette) -> El {
    let mut screen = col()
        .key("start-screen")
        .fill(p.side)
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .center()
        .gap(18.0);
    screen = screen
        .child(
            text("gitto")
                .font(TextStyle::new(36.0, 650.0))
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
                        .size(128.0, 36.0)
                        .on_press(|s: &mut State| s.open_new_tab_overlay()),
                )
                .child(
                    text_button("start-add", "Open Repository…", p)
                        .fill(p.selection)
                        .size(164.0, 36.0)
                        .on_press(|s: &mut State| s.want_folder_pick = true),
                ),
        );
    screen
}

fn picker(
    key: &'static str,
    label: &str,
    glyph: &'static rune::Icon,
    state: &State,
    p: &Palette,
) -> El {
    button(key, label, p)
        .max_w(170.)
        .h(32.)
        .px(11.)
        .gap(6.)
        .help(label.to_owned())
        .child(icon(glyph, 16.).color(p.accent))
        .child(
            text(label.to_owned())
                .font(strong(state))
                .truncate()
                .shrink()
                .min_w(0.)
                .color(p.text),
        )
        .child(icon(&g::CHEVRON_DOWN, 12.).color(p.muted))
}

/// The widest a pinned tab grows: a longer repository name fades at its end instead.
pub(super) const PIN_MAX_WIDTH: f32 = 152.;
/// The narrowest a pinned tab shrinks to: past the kit's 44 point icon-only floor, with room
/// for the pin and a couple of characters.
pub(super) const PIN_MIN_WIDTH: f32 = 64.;
/// The points between two pinned tabs, the strip's own gap.
pub(super) const PIN_GAP: f32 = 6.;

/// The width a pinned tab takes for `name`: its label in the strip's title font plus the kit's
/// leading pin, padding and trailing margin, held between [`PIN_MIN_WIDTH`] and
/// [`PIN_MAX_WIDTH`].
///
/// The strip takes the same bounds as its `TabOverflow::Scroll` tab bounds, so the widths
/// counted here are the widths it lays out.
pub(super) fn pin_width(kit: &rune_kit::Kit, name: &str) -> f32 {
    // The kit's `title_font`, `lead_chrome` and `PLAIN_END` (`shell/tab_strip/tab`): 6 points
    // of padding, the 16 point pin, 6 points of gap, 6 more, and 4 after a title with no
    // close or status slot.
    let font = TextStyle {
        weight: kit.ty.ui_medium.weight,
        tracking: 0.0,
        ..kit.ty.ui_compact
    };
    let measured = rune::text::measure(name, &[], font, None).0;
    let label = if measured.is_finite() {
        measured.max(0.0).ceil()
    } else {
        0.0
    };
    let chrome = 6.0 + kit.text_size(16.0) + 6.0 + 6.0 + 4.0;
    (chrome + label).clamp(PIN_MIN_WIDTH, PIN_MAX_WIDTH)
}

/// The pinned `entries` that fit `budget` points, in registry order, and the points they take
/// with the gaps between them.
///
/// Pins are added while the total plus the next pin and its gap still fits, so how many show
/// follows the widths their names need rather than a fixed count. The list keeps registry
/// order: the first pin that does not fit ends it, and a shorter one behind it waits for room
/// instead of jumping ahead.
pub(super) fn fitting_pins<'a>(
    entries: &'a [Registration],
    kit: &rune_kit::Kit,
    budget: f32,
) -> (Vec<&'a Registration>, f32) {
    let mut shown: Vec<&Registration> = Vec::new();
    let mut used = 0.0;
    for entry in entries.iter().filter(|entry| entry.pinned) {
        let width = pin_width(kit, &entry.name);
        let needed = width + if shown.is_empty() { 0. } else { PIN_GAP };
        if used + needed > budget {
            break;
        }
        used += needed;
        shown.push(entry);
    }
    (shown, used)
}

pub(super) fn titlebar(state: &State, p: &Palette, left_width: Option<f32>) -> El {
    let active = state.tabs.active_tab();
    let mut bar = row()
        .key("titlebar")
        .w_full()
        .h(TITLEBAR)
        .px(10.)
        .gap(6.)
        .center_y();
    let mut left = row()
        .key("header-left")
        .h_full()
        .center_y()
        .gap(6.)
        .child(traffic_light_space());
    let repo = active.map_or("Repositories", |tab| tab.title.as_str());
    left = left
        .child(picker("tab-new", repo, &g::FOLDER, state, p).on_press(State::open_new_tab_overlay));
    if let Some(tab) = active {
        if let ViewRequest::Compare(spec) = &tab.point().request {
            let end = |key, endpoint, from| {
                let name = crate::app::endpoint_label(endpoint);
                button(key, &name, p)
                    .max_w(112.)
                    .h(32.)
                    .px(10.)
                    .gap(4.)
                    .help(name.clone())
                    .child(
                        text(name)
                            .font(strong(state))
                            .color(p.text)
                            .shrink()
                            .min_w(0.)
                            .truncate(),
                    )
                    .child(icon(&g::CHEVRON_DOWN, 12.).color(p.muted))
                    .on_press(move |s: &mut State| s.pick_compare_side(from))
            };
            left = left
                .child(end("header-from", &spec.from, true))
                .child(text("→").font(strong(state)).color(p.muted))
                .child(end("header-to", &spec.to, false))
                .child(
                    text_button("header-swap", "⇄", p)
                        .help("Swap revisions")
                        .on_press(|s: &mut State| {
                            s.open_compare();
                            s.compare_swap();
                            s.compare_submit();
                        }),
                );
        } else {
            let revision = match &tab.point().request {
                ViewRequest::Revision(_) | ViewRequest::Commit(_) => state.comparison_label(),
                _ => match state.active_view() {
                    Some(view) => view.branch.as_deref().unwrap_or("Detached HEAD").to_owned(),
                    None => "…".to_owned(),
                },
            };
            left = left.child(
                picker("branch-open", &revision, &BRANCH, state, p).on_press(State::open_revisions),
            );
        }
    }
    let side = left_width.unwrap_or(426.) + 30.;
    let budget = (state.window_width - 2. * side).max(0.);
    let kit = tab_kit(p);
    let (pins, strip_width) = fitting_pins(state.registry.entries(), &kit, budget);
    let mut right = row().gap(6.).center_y().h_full();
    if !pins.is_empty() {
        let wing = || row().w(0.).min_w(0.).grow(1.).h_full().center_y();
        bar = bar.child(wing().child(left).child(drag_space("drag-left")));
        let selected = active.map(|tab| tab.registration.to_string());
        // Content-sized tabs: each pin takes the width its name needs between the bounds, so
        // short names leave no empty room and long ones fade at the maximum.
        let strip = TabStrip::new("pinned-tabs", TabOrientation::Horizontal)
            .viewport_width(Some(strip_width))
            .overflow(TabOverflow::Scroll { fade_width: 0. })
            .tab_min_width(PIN_MIN_WIDTH)
            .tab_max_width(PIN_MAX_WIDTH)
            .gap(PIN_GAP)
            .row_height(32.)
            .active(selected.as_deref())
            .drag_state(&state.drag, |s: &mut State| &mut s.drag)
            .on_select(|s: &mut State, key: &str, _| s.open_registration(key.parse().unwrap()))
            .on_reorder(|s: &mut State, r: TabReorder, _| {
                s.move_pin(r.from, r.to);
            })
            .fill(rune::Color::TRANSPARENT)
            .tabs(pins.iter().map(|item| {
                let id = item.id;
                let targeted = state.tab_context.is_some_and(|(target, _)| target == id);
                TabItem::new(id.to_string(), item.name.clone())
                    .icon(&PIN)
                    .closable(false)
                    .decorate(move |slot, _| {
                        let slot = slot
                            .radius(15.)
                            .clip_rounded(15.)
                            .cursor(rune::Cursor::Grab)
                            .help(item.worktree.display().to_string())
                            .on_secondary_press(move |s: &mut State, press, _| {
                                s.tab_context = Some((id, press))
                            });
                        slot.child(context_target_wash("pin-context-target", p, 15., targeted))
                    })
            }))
            .build(&kit);
        bar = bar.child(el().w(strip_width).h(32.).child(strip));
        right = wing().gap(6.).child(drag_space("drag-right"));
    } else {
        bar = bar.child(left).child(drag_space("drag-left"));
    }
    if active.is_some() {
        right = right
            .child(
                text_button("compare-open", "Compare", p)
                    .size(86., 32.)
                    .radius(16.)
                    .help(state.comparison_label())
                    .on_press(State::open_compare),
            )
            .child(
                tool("search-open", "Search repository", &g::SEARCH, p)
                    .on_press(State::open_search),
            );
    }
    bar.child(
        right.child(tool("settings", "Settings", &SETTINGS_ICON, p).on_press(State::open_settings)),
    )
}
static BRANCH: rune::Icon = rune::Icon {
    name: "gitto-branch",
    view: 20.,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="1.6"><circle cx="5" cy="4" r="2"/><circle cx="15" cy="5" r="2"/><circle cx="5" cy="16" r="2"/><path d="M5 6v8M15 7q0 5-5 5t-5 2"/></g>"#,
};
static SETTINGS_ICON: rune::Icon = rune::Icon {
    name: "gitto-settings",
    view: 20.,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"><path d="M2 5h3m4 0h9M2 15h9m4 0h3"/><circle cx="7" cy="5" r="2.2"/><circle cx="13" cy="15" r="2.2"/></g>"#,
};

fn drag_space(key: &'static str) -> El {
    el().key(key).min_w(16.).grow(1.).h_full().window_drag()
}

fn traffic_light_space() -> El {
    el().key("traffic-lights").w(78.0).h_full().window_drag()
}

/// Leading inset of the close button, in points: the same leading margin
/// Rune centres the traffic lights with when a titlebar does not place them.
const TRAFFIC_LIGHT_X: f32 = 16.0;

pub(super) fn window_titlebar() -> rune::Titlebar {
    rune::Titlebar::new(TITLEBAR).traffic_lights(
        TRAFFIC_LIGHT_X,
        (TITLEBAR - rune::Chrome::TRAFFIC_LIGHT) / 2.,
    )
}

pub(super) fn pin_menu(state: &State, p: &Palette, layer: &mut Vec<El>) {
    if let Some((id, press)) = state.tab_context {
        let menu = rune_kit::context_menu("pin-actions", el(), Some(press))
            .item(
                rune_kit::MenuItem::new("Unpin")
                    .icon(&PIN)
                    .key("tab-pin")
                    .on_select(move |s: &mut State| {
                        s.tab_context = None;
                        s.toggle_pin(id);
                    }),
            )
            .on_close(|s: &mut State| s.tab_context = None);
        context_menu(layer, p, menu);
    }
}

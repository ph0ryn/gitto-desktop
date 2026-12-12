//! Desktop workspace, repository tabs and browsing panes.

use std::path::PathBuf;

use rune::{
    Color, Cx, El, IntersectionSpec, ScrollSpec, SystemMaterial, TextStyle, col, el, icon, row,
    text,
};
use rune_kit::glyphs as g;
use rune_kit::shell::{TabItem, TabOrientation, TabReorder, TabStrip};

use crate::app::{
    CompareDraft, CompareKind, CompareSide, FOLDED_WIDTH, ImagePair, ImageState, Overlay, State,
    TreeRow,
};
use crate::load::Selection;
use crate::session::SourceMode;
use crate::settings::{
    CHANGES_WIDTH, COMMITS_WIDTH, CodeColors, DiffLayout, FILES_WIDTH, Pane, TabPlacement,
    ThemeChoice,
};
use gitto_core::{CompareMode, DiffOutcome, ViewRequest};

const TITLEBAR: f32 = 42.0;
const TAB_HEIGHT: f32 = 34.;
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

const HEADER: f32 = 44.0;
const SUBROW: f32 = 38.0;
const TREE_ROW: f32 = 28.0;
const STATUS: f32 = 26.0;

/// Colours of one theme, with the alpha each area tints the material with.
#[derive(Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub text: Color,
    pub muted: Color,
    pub border: Color,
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

fn palette(settings: &crate::settings::Settings, system_dark: bool, opaque: bool) -> Palette {
    let dark = settings.dark(system_dark);
    if dark {
        Palette {
            dark,
            text: Color::srgb(0xEFF2F7),
            muted: Color::srgb(0xB7C1D0),
            border: Color::WHITE.alpha(0.13),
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

fn ui_font(state: &State) -> TextStyle {
    TextStyle::new(state.settings.font_size, 400.0)
}

fn strong(state: &State) -> TextStyle {
    TextStyle::new(state.settings.font_size, 600.0)
}

fn small(state: &State) -> TextStyle {
    TextStyle::new((state.settings.font_size - 1.).max(12.), 400.0)
}

fn code_font(state: &State) -> TextStyle {
    TextStyle::new(state.settings.font_size, 400.0)
        .lh(state.settings.font_size * state.settings.line_height)
}

/// The window view.
pub fn view(state: &State, cx: &mut Cx<State>) -> El {
    let opaque = cx.system_reduced_transparency();
    let p = palette(&state.settings, cx.system_dark(), opaque);
    let root =
        col()
            .key("gitto-root")
            .w_full()
            .h_full()
            .on_layout(|s: &mut State, rect: [f32; 4]| {
                if (s.window_width - rect[2]).abs() > 0.5 {
                    s.window_width = rect[2];
                }
            });

    // One material plane behind everything; it takes no input.
    let material = el()
        .key("material-plane")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .system_material(SystemMaterial::Glass);

    let mut shell = col().key("shell").w_full().h_full();
    shell = shell.child(titlebar(
        state,
        &p,
        cx.layout_size("tabs").map(|size| size[0]),
    ));
    if state.tabs.is_empty() {
        shell = shell.child(start_screen(state, &p));
    } else {
        shell = shell.child(workspace(state, &p));
    }
    shell = shell.child(status_bar(state, &p));

    let mut root = root.child(material).child(shell);
    if let Some(overlay) = overlay(state, &p) {
        root = root.child(overlay);
    }
    tab_context_menu(root, state, &p)
}

fn start_screen(state: &State, p: &Palette) -> El {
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

fn tool(key: &str, label: &str, glyph: &'static rune::Icon, p: &Palette) -> El {
    row()
        .key(key.to_owned())
        .size(28., 28.)
        .center()
        .radius(6.)
        .focusable(true)
        .role("button")
        .label(label.to_owned())
        .help(label.to_owned())
        .hover_fill(p.selection)
        .child(icon(glyph, 16.).color(p.text))
}

fn tab_context_menu(mut root: El, state: &State, p: &Palette) -> El {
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
            .build_overlay(&rune_kit::Kit::neutral(p.dark), &mut layer);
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

fn tab_strip(
    state: &State,
    p: &Palette,
    key: &'static str,
    orientation: TabOrientation,
    collapsed: bool,
    viewport: Option<f32>,
) -> El {
    let horizontal = matches!(orientation, TabOrientation::Horizontal);
    let mut kit = rune_kit::Kit::neutral(p.dark);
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

fn titlebar(state: &State, p: &Palette, viewport: Option<f32>) -> El {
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

fn text_button(key: impl Into<String>, label: &str, p: &Palette) -> El {
    let mut button = row()
        .key(key.into())
        .size(26.0, 26.0)
        .center()
        .radius(6.0)
        .focusable(true)
        .role("button")
        .label(label.to_owned())
        .hover_fill(p.selection);
    button = button.child(
        text(label.to_owned())
            .font(TextStyle::new(13.0, 500.0))
            .color(p.text),
    );
    button
}

/// A button that sizes to its label, for dialog actions.
fn action_button(
    key: impl Into<String>,
    label: &str,
    p: &Palette,
    on_press: impl Fn(&mut State) + 'static,
) -> El {
    row()
        .key(key.into())
        .h(28.0)
        .min_w(72.0)
        .px(10.0)
        .center_y()
        .justify_center()
        .radius(6.0)
        .focusable(true)
        .role("button")
        .label(label.to_owned())
        .hover_fill(p.selection)
        .on_press(on_press)
        .child(
            text(label.to_owned())
                .font(TextStyle::new(12.5, 500.0))
                .color(p.text),
        )
}

// ----- panes -------------------------------------------------------------------

fn workspace(state: &State, p: &Palette) -> El {
    let (widths, stacked) = state.viewer_layout();
    let viewer = viewer(state, p, widths, stacked);
    let inner = if widths.rail > 0. {
        let rail = rail(state, p, widths.rail);
        let ratio = if widths.total() > 0.0 {
            widths.rail / widths.total()
        } else {
            0.2
        };
        rune_kit::shell::SplitPane::horizontal(ratio, rail, viewer)
            .key("split-rail")
            .min_sizes(widths.rail.min(120.0), 360.0)
            .divider_width(1.0)
            .divider_color(p.border)
            .handle_size(8.0)
            .on_change(|s: &mut State, ratio| s.set_rail_ratio(ratio))
            .on_double_press(|s: &mut State| s.reset_rail())
            .build(&rune_kit::Kit::neutral(p.dark))
    } else {
        viewer
    };
    el().key("workspace")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(inner)
}

fn rail(state: &State, p: &Palette, width: f32) -> El {
    let collapsed = width < crate::settings::RAIL_MIN;
    col()
        .key("rail")
        .w(width)
        .h_full()
        .py(6.0)
        .gap(3.0)
        .fill(p.titlebar)
        .border_sides([0., 0., 0., 1.], p.border)
        .child(
            col()
                .key("rail-tabs-box")
                .w_full()
                .grow(1.)
                .min_h(0.)
                .child(tab_strip(
                    state,
                    p,
                    "rail-tabs",
                    TabOrientation::Vertical,
                    collapsed,
                    None,
                )),
        )
}

fn viewer(state: &State, p: &Palette, widths: crate::settings::PaneWidths, stacked: bool) -> El {
    let kit = rune_kit::Kit::neutral(p.dark);
    let content = content_pane(state, p);
    let shown = state.layout.shown();
    if state.layout.focus {
        return content.w_full();
    }
    let right_panes = shown.changes || shown.commits;
    let side_panes = shown.files;

    let mut inner = content;
    if right_panes {
        let right = if stacked {
            rune_kit::shell::SplitPane::vertical(
                state.stack_ratio,
                changes_pane(state, p),
                commits_pane(state, p),
            )
            .key("stack-right")
            .min_sizes(120., 148.)
            .divider_width(1.)
            .divider_color(p.border)
            .handle_size(8.)
            .on_change(|s: &mut State, ratio| s.stack_ratio = ratio)
            .on_double_press(|s: &mut State| s.stack_ratio = 0.5)
            .build(&kit)
        } else if shown.changes && shown.commits {
            rune_kit::shell::SplitPane::horizontal(
                widths.changes / (widths.changes + widths.commits),
                changes_pane(state, p),
                commits_pane(state, p),
            )
            .key("split-right")
            .min_sizes(190., 190.)
            .divider_width(1.)
            .divider_color(p.border)
            .handle_size(8.)
            .on_change(|s: &mut State, ratio| s.set_changes_ratio(ratio))
            .on_double_press(|s: &mut State| s.reset_changes_width())
            .build(&kit)
        } else if shown.changes {
            row()
                .child(changes_pane(state, p).w(0.).grow(1.).min_w(0.))
                .child(pane_toggle(p, Pane::Commits, true))
        } else {
            row()
                .child(pane_toggle(p, Pane::Changes, true))
                .child(commits_pane(state, p).w(0.).grow(1.).min_w(0.))
        };
        let ratio = widths.content / (widths.content + widths.changes + widths.commits).max(1.0);
        inner = rune_kit::shell::SplitPane::horizontal(ratio, inner, right)
            .key("split-content-right")
            .min_sizes(
                360.0,
                if !stacked && shown.changes && shown.commits {
                    380.
                } else {
                    190.
                },
            )
            .divider_width(1.0)
            .divider_color(p.border)
            .handle_size(8.0)
            .on_change(|s: &mut State, ratio| s.set_content_ratio(ratio))
            .on_double_press(|s: &mut State| s.reset_content_width())
            .build(&kit);
    } else {
        inner = row()
            .w_full()
            .h_full()
            .child(inner)
            .child(pane_toggle(p, Pane::Changes, true))
            .child(pane_toggle(p, Pane::Commits, true));
    }
    if side_panes {
        let ratio = widths.files
            / (widths.files + widths.content + widths.changes + widths.commits).max(1.0);
        let files = files_pane(state, p).w(widths.files);
        inner = rune_kit::shell::SplitPane::horizontal(ratio, files, inner)
            .key("split-files")
            .min_sizes(150.0, 360.0)
            .divider_width(1.0)
            .divider_color(p.border)
            .handle_size(8.0)
            .on_change(|s: &mut State, ratio| s.set_files_ratio(ratio))
            .on_double_press(|s: &mut State| s.reset_files_width())
            .build(&kit);
    } else {
        inner = row()
            .w_full()
            .h_full()
            .child(pane_toggle(p, Pane::Files, true))
            .child(inner.w(0.).min_w(0.).grow(1.));
    }
    let mut outer = el().key("viewer").w_full().h_full();
    if widths.scrolls {
        // Below the minimum widths the whole viewer scrolls rather than crushing
        // Content (`ui.md`).
        outer = outer.scroll_x().child(
            row()
                .key("viewer-wide")
                .h_full()
                .w(widths.total())
                .child(inner),
        );
    } else {
        outer = outer.child(inner);
    }
    outer
}

fn header_row(key: &str, p: &Palette) -> El {
    row()
        .key(key.to_owned())
        .w_full()
        .h(HEADER)
        .px(12.)
        .gap(6.)
        .center_y()
        .fill(p.header)
        .border_sides([0., 0., 1., 0.], p.border)
}

fn pane_toggle(p: &Palette, pane: Pane, folded: bool) -> El {
    let title = match pane {
        Pane::Files => "Files",
        Pane::Changes => "Changes",
        Pane::Commits => "Commits",
        Pane::Rail => "Tabs",
    };
    let hint = format!("{} {title}", if folded { "Show" } else { "Collapse" });
    let arrow = if (pane == Pane::Files) ^ folded {
        &g::CHEVRONS_LEFT
    } else {
        &g::CHEVRONS_RIGHT
    };
    let key = format!("toggle-{}", title.to_lowercase());
    let button = if folded {
        col()
            .key(key)
            .w(FOLDED_WIDTH)
            .h_full()
            .pt(14.)
            .gap(9.)
            .center_y()
            .focusable(true)
            .role("button")
            .label(hint.clone())
            .help(hint)
            .fill(p.side)
            .hover_fill(p.selection)
            .border_sides(
                if pane == Pane::Files {
                    [0., 1., 0., 0.]
                } else {
                    [0., 0., 0., 1.]
                },
                p.border,
            )
            .child(icon(arrow, 16.).color(p.muted))
            .child(
                el().size(FOLDED_WIDTH, 76.).center().child(
                    text(title)
                        .font(TextStyle::new(12., 600.))
                        .color(p.muted)
                        .rotate(std::f32::consts::FRAC_PI_2),
                ),
            )
    } else {
        tool(&key, &hint, arrow, p)
    };
    button.on_press(move |s: &mut State| s.toggle_pane(pane))
}

fn pane_header(state: &State, p: &Palette, title: &str, count: usize, pane: Pane) -> El {
    header_row(&format!("header-{}", title.to_lowercase()), p)
        .child(
            text(title.to_owned())
                .font(strong(state))
                .color(p.text)
                .grow(1.),
        )
        .child(
            row()
                .px(6.)
                .h(19.)
                .center_y()
                .radius(5.)
                .fill(p.muted.alpha(0.09))
                .child(text(count.to_string()).font(small(state)).color(p.muted)),
        )
        .child(pane_toggle(p, pane, false))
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

fn files_pane(state: &State, p: &Palette) -> El {
    let count = state.active_view().map_or(0, |v| v.tree.file_count);
    let filter = row()
        .key("files-toolbar")
        .w_full()
        .h(SUBROW)
        .center_y()
        .gap(6.)
        .px(10.)
        .child(icon(&g::SEARCH, 14.).color(p.muted))
        .child(
            rune::text_input(&state.tree_filter, small(state))
                .key("tree-filter")
                .label("Filter files")
                .placeholder("Filter files", p.muted)
                .pt(6.)
                .color(p.text)
                .grow(1.)
                .min_w(0.)
                .h(28.)
                .on_edit(|s: &mut State| &mut s.tree_filter),
        )
        .child(
            tool("collapse-tree", "Collapse folders", &g::CHEVRON_UP, p)
                .on_press(|s: &mut State| s.collapse_all()),
        );
    col()
        .key("files-pane")
        .w(FILES_WIDTH)
        .h_full()
        .fill(p.side)
        .child(pane_header(state, p, "Files", count, Pane::Files))
        .child(filter)
        .child(tree_list(p, state.tree_rows()))
}

fn file_symbol(name: &str, p: &Palette) -> El {
    let color = match name.rsplit_once('.').map(|(_, ext)| ext) {
        Some("rs" | "toml" | "lock") => {
            if p.dark {
                0xF4AF76
            } else {
                0xB95819
            }
        }
        Some("md" | "txt" | "png" | "svg") => {
            if p.dark {
                0x61D5CB
            } else {
                0x087E83
            }
        }
        Some("ts" | "tsx" | "js" | "jsx" | "py" | "go" | "nix") => {
            if p.dark {
                0x89B5FF
            } else {
                0x3369D0
            }
        }
        _ => return icon(rune_kit::file_icon(name), 16.).color(p.muted),
    };
    icon(rune_kit::file_icon(name), 16.).color(Color::srgb(color))
}

fn folder_symbol(open: bool, p: &Palette) -> El {
    row()
        .gap(3.)
        .center_y()
        .child(
            icon(
                if open {
                    &g::CHEVRON_DOWN
                } else {
                    &g::CHEVRON_RIGHT
                },
                12.,
            )
            .color(p.muted),
        )
        .child(icon(if open { &g::FOLDER_OPEN } else { &g::FOLDER }, 16.).color(p.muted))
}

fn tree_list(p: &Palette, rows: Vec<TreeRow>) -> El {
    let p2 = *p;
    let row_count = rows.len();
    let rows_for_key = std::sync::Arc::new(rows);
    let rows_for_row = rows_for_key.clone();
    col()
        .key("tree-list")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .child(
            col()
                .key("tree-rows")
                .w_full()
                .growth(rune::GrowthSpec::default())
                .virtual_rows(
                    row_count,
                    TREE_ROW,
                    move |_: &State, i| {
                        rows_for_key
                            .get(i)
                            .map(|row| format!("tree-{}", row.path.display()).into())
                            .unwrap_or_else(|| format!("tree-{i}").into())
                    },
                    move |state: &State, i| {
                        let Some(row) = rows_for_row.get(i) else {
                            return el();
                        };
                        tree_row_el(state, &p2, row)
                    },
                ),
        )
}

fn tree_row_el(state: &State, p: &Palette, entry: &TreeRow) -> El {
    let path = entry.path.clone();
    let is_dir = entry.is_dir;
    let unread = entry.unread;
    let mut item = row()
        .key(format!("tree-row-{}", entry.path.display()))
        .w_full()
        .h(TREE_ROW)
        .pl(10.0 + entry.depth as f32 * 15.0)
        .help(entry.path.display())
        .hover_fill(p.muted.alpha(0.07))
        .pr(8.0)
        .gap(4.0)
        .center_y()
        .focusable(true)
        .role("treeitem")
        .label(entry.path.display())
        .on_press(move |s: &mut State| {
            if is_dir {
                s.toggle_expanded(&path);
            } else {
                s.select_path(path.clone());
            }
        });
    let selected = state
        .active_selection()
        .map(|selection| match selection {
            Selection::Path(path) => *path == entry.path,
            Selection::Change(_) => {
                state.selected_change_index().and_then(|index| {
                    state
                        .active_view()
                        .and_then(|v| v.changes.changes.get(index))
                        .and_then(|c| c.new_path.as_ref().or(c.old_path.as_ref()))
                }) == Some(&entry.path)
            }
        })
        .unwrap_or(false);
    if selected {
        item = item.fill(p.selection);
    }
    for level in 0..entry.depth {
        item = item.child(
            el().absolute(16. + 15. * level as f32, 0.)
                .w(1.)
                .h(TREE_ROW)
                .fill(p.border),
        );
    }
    item = item.child(if is_dir {
        folder_symbol(
            state.is_expanded(&entry.path) || !state.tree_filter.text.trim().is_empty(),
            p,
        )
    } else {
        row().pl(15.).child(file_symbol(&entry.name, p))
    });
    item = item.child(
        text(entry.name.clone())
            .font(if unread {
                strong(state)
            } else {
                ui_font(state)
            })
            .color(if entry.changed {
                p.text
            } else {
                p.text.alpha(0.85)
            })
            .truncate()
            .grow(1.0),
    );
    if entry.changed {
        item = item.child(el().size(6., 6.).radius(3.).fill(p.accent));
    }
    item
}

fn content_pane(state: &State, p: &Palette) -> El {
    let mut pane = col()
        .key("content-pane")
        .grow(1.0)
        .min_w(360.0)
        .h_full()
        .fill(p.code);
    let tab = state.tabs.active_tab();
    let can_back = tab.map(|tab| tab.navigation.can_back()).unwrap_or(false);
    let can_forward = tab.map(|tab| tab.navigation.can_forward()).unwrap_or(false);
    let mode = tab.map(|tab| tab.point().mode).unwrap_or(SourceMode::Diff);
    let path = state
        .active_view()
        .and_then(|v| v.file.as_ref())
        .and_then(|file| {
            file.versions
                .new_path
                .as_ref()
                .or(file.versions.old_path.as_ref())
        });
    let mut header = header_row("content-header", p)
        .gap(2.)
        .child(
            tool("nav-back", "Back", &g::CHEVRON_LEFT, p)
                .opacity(if can_back { 1. } else { 0.35 })
                .on_press(|s: &mut State| s.back()),
        )
        .child(
            tool("nav-forward", "Forward", &g::CHEVRON_RIGHT, p)
                .opacity(if can_forward { 1. } else { 0.35 })
                .on_press(|s: &mut State| s.forward()),
        );
    let mut crumb = row().grow(1.).min_w(0.).center_y().px(4.);
    if let Some(path) = path {
        crumb = crumb.help(path.display());
        if let Some(parent) = path.parent() {
            crumb = crumb.child(
                text(format!("{parent}/"))
                    .font(ui_font(state))
                    .color(p.muted)
                    .truncate()
                    .shrink()
                    .min_w(0.),
            );
        }
        crumb = crumb.child(
            text(path.name_display())
                .font(strong(state))
                .color(p.text)
                .truncate()
                .shrink()
                .min_w(0.),
        );
    } else {
        crumb = crumb.child(text("Overview").font(strong(state)).color(p.text));
    }
    let modes = row()
        .padding(2.)
        .radius(7.)
        .fill(p.muted.alpha(0.09))
        .child(segment(state, p, "Diff", mode == SourceMode::Diff, |s| {
            s.set_mode(SourceMode::Diff)
        }))
        .child(segment(state, p, "File", mode == SourceMode::File, |s| {
            s.set_mode(SourceMode::File)
        }));
    let expand = if state.layout.focus {
        action_button("toggle-focus", "Restore panes", p, |s| s.toggle_focus()).fill(p.selection)
    } else {
        tool("toggle-focus", "Expand content", &g::FIT, p)
            .on_press(|s: &mut State| s.toggle_focus())
    };
    header = header.child(crumb);
    if state.viewer_layout().0.content >= 550. {
        header = header.child(
            tool("find-content", "Find in content", &g::SEARCH, p).on_press(|s: &mut State| {
                if s.find.open {
                    s.close_find()
                } else {
                    s.open_find()
                }
            }),
        );
    }
    header = header.child(modes).child(expand);
    pane = pane.child(header);
    if !state.conflict_sides().is_empty() {
        pane = pane.child(conflict_bar(state, p));
    }
    if state.find.open {
        pane = pane.child(find_bar(state, p));
    }
    pane = pane.child(content_body(state, p, mode));
    pane
}

/// The versions of a conflicted path that can be read (`docs/spec.md:47`).
fn conflict_bar(state: &State, p: &Palette) -> El {
    let mut bar = row()
        .key("conflict-bar")
        .w_full()
        .h(SUBROW)
        .px(8.0)
        .gap(6.0)
        .center_y()
        .fill(p.header)
        .border_sides([0.0, 1.0, 0.0, 0.0], p.border)
        .child(text("Conflict").font(small(state)).color(p.muted));
    for (side, label, selected) in state.conflict_sides() {
        bar = bar.child(
            row()
                .key(format!("conflict-{label}"))
                .h(22.0)
                .px(6.0)
                .center_y()
                .radius(4.0)
                .focusable(true)
                .role("button")
                .label(label)
                .checked(selected)
                .fill(if selected {
                    p.selection
                } else {
                    Color::TRANSPARENT
                })
                .on_press(move |s: &mut State| s.set_conflict_side(side))
                .child(
                    text(label.to_owned())
                        .font(small(state))
                        .color(if selected { p.accent } else { p.text }),
                ),
        );
    }
    bar
}

/// The in-content search, inserted under the Content header (`ui.md`: FindBar).
fn find_bar(state: &State, p: &Palette) -> El {
    let count = if state.find.matches.is_empty() {
        "No matches".to_owned()
    } else {
        format!("{} of {}", state.find.current + 1, state.find.matches.len())
    };
    row()
        .key("find-bar")
        .w_full()
        .h(SUBROW)
        .px(8.0)
        .gap(6.0)
        .center_y()
        .fill(p.header)
        .border_sides([0.0, 1.0, 0.0, 0.0], p.border)
        .child(
            rune::text_input(&state.find.query, small(state))
                .key("find-query")
                .label("Find in the open content")
                .placeholder("Find in the open content", p.muted)
                .color(p.text)
                .h(SUBROW - 8.0)
                .px(6.0)
                .radius(5.0)
                .fill(p.code.alpha(0.35))
                .on_edit(|s: &mut State| &mut s.find.query)
                .on_submit(|s: &mut State, tx: &mut rune::Tx| s.find_next(true, tx)),
        )
        .child(
            text(count)
                .key("find-count")
                .font(small(state))
                .color(p.muted),
        )
        .child(
            text("‹")
                .key("find-prev")
                .font(ui_font(state))
                .color(p.text)
                .px(3.0)
                .on_press(|s: &mut State, tx: &mut rune::Tx| s.find_next(false, tx)),
        )
        .child(
            text("›")
                .key("find-next")
                .font(ui_font(state))
                .color(p.text)
                .px(3.0)
                .on_press(|s: &mut State, tx: &mut rune::Tx| s.find_next(true, tx)),
        )
        .child(
            text("×")
                .key("find-close")
                .font(ui_font(state))
                .color(p.muted)
                .px(3.0)
                .on_press(|s: &mut State| s.close_find()),
        )
}

fn segment(
    state: &State,
    p: &Palette,
    label: &str,
    active: bool,
    on_press: impl Fn(&mut State) + 'static,
) -> El {
    let mut el = row()
        .key(format!("segment-{}", label.to_lowercase()))
        .h(24.0)
        .px(8.0)
        .center_y()
        .radius(5.0)
        .focusable(true)
        .role("button")
        .label(label.to_owned())
        .checked(active)
        .fill(if active {
            p.selection
        } else {
            Color::TRANSPARENT
        })
        .on_press(on_press);
    el = el.child(text(label.to_owned()).font(small(state)).color(p.text));
    el
}

fn content_body(state: &State, p: &Palette, mode: SourceMode) -> El {
    if state.active_view().is_none()
        && let Some(tab) = state.tabs.active_tab()
        && let Some(failure) = &tab.failure
    {
        return text_notice(
            state,
            p,
            &format!("This comparison cannot be shown: {failure}"),
        );
    }
    let Some(view) = state.active_view() else {
        return empty_hint(state, p, "Loading…", "Reading the repository");
    };
    if let Some(error) = &view.file_error {
        return text_notice(state, p, &format!("The file could not be read: {error}"));
    }
    if mode == SourceMode::File && view.file.is_none() {
        return empty_hint(
            state,
            p,
            "Choose a file",
            "Pick a change in Changes or a file in Files to read it.",
        );
    }
    if view.file.is_none() {
        if view.files.is_empty() {
            return empty_hint(
                state,
                p,
                if view.changes.changes.is_empty() {
                    "No changes"
                } else {
                    "No preview available"
                },
                "Select a file to read its contents.",
            );
        }
        return diff_panel(state, p);
    }
    let Some(file) = &view.file else {
        return empty_hint(
            state,
            p,
            "No file selected",
            "Choose a change in Changes or a file in Files.",
        );
    };
    match (&file.diff, mode) {
        (DiffOutcome::Text(_), SourceMode::Diff) => diff_panel(state, p),
        (DiffOutcome::Text(_), SourceMode::File) => file_surface(state, p, file),
        (DiffOutcome::NotText { .. }, mode) => image_panel(state, p, mode == SourceMode::Diff),
        (DiffOutcome::Unavailable { failure, .. }, _) => {
            text_notice(state, p, &format!("The file could not be read: {failure}"))
        }
    }
}

fn empty_hint(state: &State, p: &Palette, title: &str, body: &str) -> El {
    col()
        .key("empty")
        .w_full()
        .h_full()
        .center()
        .gap(6.0)
        .child(text(title.to_owned()).font(strong(state)).color(p.text))
        .child(text(body.to_owned()).font(small(state)).color(p.muted))
}

fn text_notice(state: &State, p: &Palette, message: &str) -> El {
    col().key("notice").w_full().h_full().padding(16.0).child(
        text(message.to_owned())
            .font(ui_font(state))
            .color(p.muted)
            .wrap(),
    )
}

fn file_surface(state: &State, p: &Palette, file: &crate::load::LoadedFile) -> El {
    let side = crate::app::file_side(
        file,
        state
            .tabs
            .active_tab()
            .map(|tab| tab.point().side)
            .unwrap_or_default(),
    );
    let Some(content) = crate::load::side_text(side) else {
        return text_notice(state, p, "This version is not text.");
    };
    if content.is_empty() {
        return text_notice(state, p, "Empty file.");
    }
    let path = side.version.path().display();
    let language = rune_kit::syntax::lang_for_path(&path).map(str::to_owned);
    let wrap = state.settings.wrap;
    let kit = rune_kit::Kit::neutral(p.dark);
    let handle = state.code_layout.clone();
    let code = rune_kit::CodeView::new(content)
        .language_opt(language)
        .wrap(wrap)
        .wrap_anywhere(wrap)
        .by_line(wrap)
        .style(code_font(state))
        .active_line(
            state
                .find_current_line()
                .map(|line| line.saturating_sub(1) as usize),
        )
        .layout_handle(&handle)
        .build(&kit);
    let mut body = col().key("file-body").w_full().grow(1.0).min_h(0.0);
    body = if wrap {
        body.scroll(ScrollSpec::default())
    } else {
        body.scroll_xy()
    };
    body.child(code)
        .on_scroll_offset(move |pos| handle.set_scroll_offset(pos.offset))
}

/// The Kit diff of the whole comparison or the selected file.
fn diff_panel(state: &State, p: &Palette) -> El {
    let kit = rune_kit::Kit::neutral(p.dark);
    let mut panel = col().key("diff-panel").w_full().grow(1.0).min_h(0.0);
    if let Some(header) = diff_header(state, p) {
        panel = panel.child(header);
    }
    if let Some(view) = state.active_view()
        && let Some((_, error)) = view.file_failures.first()
    {
        panel = panel.child(
            row()
                .key("diff-failures")
                .w_full()
                .px(12.0)
                .py(4.0)
                .fill(p.header)
                .child(
                    text(format!(
                        "{} file{} could not be read: {error}",
                        view.file_failures.len(),
                        if view.file_failures.len() == 1 {
                            ""
                        } else {
                            "s"
                        }
                    ))
                    .font(small(state))
                    .color(p.deletion)
                    .truncate(),
                ),
        );
    }
    panel.child(
        rune_kit::diff::DiffView::new(
            |s: &State| s.active_diff(),
            |s: &mut State| s.active_diff_mut(),
        )
        .header_height(if state.active_diff().only().is_some() {
            0.
        } else {
            36.
        })
        .key("diff-view")
        .focusable(true)
        .scroll_bar(true)
        .on_visible_file(|s: &mut State, file| s.note_visible_file(file))
        .on_visible_rows(|s: &mut State, range| s.mark_visible_diff(range))
        .build(state, &kit),
    )
}

/// The subject, author, date and totals shown above a whole-comparison diff
/// (`ui.md`, "Content": コミット全体).
fn diff_header(state: &State, p: &Palette) -> Option<El> {
    let view = state.active_view()?;
    if view.file.is_some() {
        return None;
    }
    let (title, meta) = match &view.comparison.kind {
        gitto_core::ComparisonKind::Commit { commit } => {
            let oid = *commit;
            let info = state.commits().into_iter().find(|info| info.id == oid);
            match info {
                Some(info) => (
                    info.summary,
                    format!(
                        "{} · {} · +{} −{}",
                        info.author_name,
                        crate::app::format_time(info.authored_at),
                        view.changes.total_additions,
                        view.changes.total_deletions
                    ),
                ),
                None => (
                    oid.to_hex().chars().take(8).collect::<String>(),
                    format!(
                        "+{} −{}",
                        view.changes.total_additions, view.changes.total_deletions
                    ),
                ),
            }
        }
        _ => (
            state.comparison_label(),
            format!(
                "{} files · +{} −{}",
                view.changes.changes.len(),
                view.changes.total_additions,
                view.changes.total_deletions
            ),
        ),
    };
    Some(
        col()
            .key("diff-summary")
            .w_full()
            .px(12.0)
            .py(6.0)
            .gap(2.0)
            .fill(p.header)
            .border_sides([0.0, 0.0, 1.0, 0.0], p.border)
            .child(text(title).font(strong(state)).color(p.text).truncate())
            .child(text(meta).font(small(state)).color(p.muted).truncate()),
    )
}

/// Images before and after, side by side at the same magnification
/// (`docs/spec.md:59`, `ui.md`: 変更前後を同じ倍率で並べる).
fn image_panel(state: &State, p: &Palette, compare: bool) -> El {
    let Some(pair) = state.active_image_pair() else {
        return text_notice(state, p, "The binary content is not available.");
    };
    let (left, right) = if compare {
        (
            Some(("Before", &pair.old, pair.old_image.as_ref())),
            Some(("After", &pair.new, pair.new_image.as_ref())),
        )
    } else if pair.new_image.is_some() || matches!(pair.new, ImageState::Bytes(_)) {
        (None, Some(("After", &pair.new, pair.new_image.as_ref())))
    } else {
        (Some(("Before", &pair.old, pair.old_image.as_ref())), None)
    };
    let scale = image_scale(state, compare, pair);
    let mut row = row()
        .key("image-compare")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .padding(12.0)
        .gap(12.0)
        .center();
    for side in [left, right].into_iter().flatten() {
        row = row.child(image_side(state, p, side.0, side.1, side.2, scale));
    }
    row
}

/// One magnification for both sides, so their pixels stay comparable.
fn image_scale(state: &State, compare: bool, pair: &ImagePair) -> f32 {
    let sizes = [pair.old_image.as_ref(), pair.new_image.as_ref()]
        .into_iter()
        .flatten()
        .filter_map(|image| image.intrinsic_size())
        .collect::<Vec<_>>();
    let max_w = sizes
        .iter()
        .map(|size| size[0])
        .fold(0.0_f32, f32::max)
        .max(1.0);
    let max_h = sizes
        .iter()
        .map(|size| size[1])
        .fold(0.0_f32, f32::max)
        .max(1.0);
    let content = state.viewer_layout().0.content;
    let available = if compare {
        (content - 72.0) / 2.0
    } else {
        content - 48.0
    };
    (available.max(80.0) / max_w).min(420.0 / max_h).min(1.0)
}

fn image_side(
    state: &State,
    p: &Palette,
    label: &str,
    side: &ImageState,
    image: Option<&rune::Image>,
    scale: f32,
) -> El {
    let mut column = col().key(format!("image-side-{label}")).gap(6.0).center();
    column = column.child(text(label).font(strong(state)).color(p.text));
    if let ImageState::Bytes(_) = side {
        if let Some(image) = image {
            if let Some(error) = image.error() {
                column = column.child(
                    text(format!("The image could not be decoded: {}", error.0))
                        .font(small(state))
                        .color(p.deletion)
                        .wrap(),
                );
            } else if let Some(size) = image.intrinsic_size() {
                let [width, height] = size;
                column = column.child(
                    el().key(format!("image-{label}"))
                        .w(width * scale)
                        .h(height * scale)
                        .radius(6.0)
                        .pixels(image.pixels()),
                );
            } else {
                column = column.child(
                    el().key(format!("image-{label}"))
                        .w(220.0)
                        .h(160.0)
                        .radius(6.0)
                        .pixels_fit(image.pixels(), rune::SurfaceFit::Fit),
                );
            }
        } else {
            column = column.child(
                text("The image is still decoding.")
                    .font(small(state))
                    .color(p.muted),
            );
        }
    } else {
        let reason = crate::app::image_state_label(side)
            .unwrap_or_else(|| "This image is not shown.".to_owned());
        column = column.child(
            col()
                .key(format!("image-note-{label}"))
                .w(220.0)
                .h(120.0)
                .center()
                .padding(8.0)
                .radius(6.0)
                .fill(p.header)
                .child(text(reason).font(small(state)).color(p.muted).wrap()),
        );
    }
    column
}

fn changes_pane(state: &State, p: &Palette) -> El {
    let mut pane = col()
        .key("changes-pane")
        .w(CHANGES_WIDTH)
        .h_full()
        .fill(p.changes);
    let (count, additions, deletions) = state
        .active_view()
        .map(|view| {
            (
                view.changes.changes.len(),
                view.changes.total_additions,
                view.changes.total_deletions,
            )
        })
        .unwrap_or((0, 0, 0));
    let changes = state.change_items();
    pane = pane.child(pane_header(state, p, "Changes", count, Pane::Changes));
    if count > 0
        && changes
            .iter()
            .filter(|r| matches!(r, crate::app::ChangeItem::Group { .. }))
            .count()
            > 1
    {
        pane = pane.child(group_row(state, p, "Total", additions, deletions));
    }
    let mut list = col()
        .key("changes-list")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default());
    if changes.is_empty() {
        list = list.child(empty_hint(state, p, "No changes", "No files differ."));
    } else {
        let count = changes.len();
        let palette = *p;
        list = list.child(
            col()
                .key("changes-rows")
                .w_full()
                .growth(rune::GrowthSpec::default())
                .virtual_rows(
                    count,
                    30.0,
                    |_: &State, i| format!("change-row-{i}").into(),
                    move |state: &State, i| match changes.get(i) {
                        Some(crate::app::ChangeItem::Group {
                            label,
                            additions,
                            deletions,
                        }) => group_row(state, &palette, label, *additions, *deletions),
                        Some(crate::app::ChangeItem::Folder {
                            key,
                            folded,
                            unread,
                        }) => {
                            let key = key.clone();
                            row()
                                .key(format!("folder-{}-{}", key.1, key.2))
                                .w_full()
                                .h(30.)
                                .px(9.)
                                .gap(5.)
                                .center_y()
                                .focusable(true)
                                .role("treeitem")
                                .label(key.2.display())
                                .help(key.2.display())
                                .hover_fill(palette.muted.alpha(0.07))
                                .child(folder_symbol(!folded, &palette))
                                .child(
                                    text(key.2.display())
                                        .font(if *unread {
                                            strong(state)
                                        } else {
                                            ui_font(state)
                                        })
                                        .color(palette.text)
                                        .truncate()
                                        .grow(1.),
                                )
                                .on_press(move |s: &mut State| {
                                    if !s.folded_changes.remove(&key) {
                                        s.folded_changes.insert(key.clone());
                                    }
                                })
                        }
                        Some(crate::app::ChangeItem::Change(index)) => state
                            .active_view()
                            .and_then(|v| v.changes.changes.get(*index))
                            .map(|change| change_row(state, &palette, *index, change))
                            .unwrap_or_else(el),
                        None => el(),
                    },
                ),
        );
    }
    pane = pane.child(list);
    pane
}

fn stats(state: &State, p: &Palette, additions: u32, deletions: u32) -> El {
    row()
        .gap(6.)
        .center_y()
        .child(
            text(format!("+{additions}"))
                .font(small(state))
                .color(p.addition),
        )
        .child(
            text(format!("−{deletions}"))
                .font(small(state))
                .color(p.deletion),
        )
}

fn group_row(state: &State, p: &Palette, label: &str, additions: u32, deletions: u32) -> El {
    row()
        .key(format!("change-group-{label}"))
        .w_full()
        .h(30.)
        .px(12.)
        .center_y()
        .fill(p.muted.alpha(0.04))
        .child(
            text(label.to_owned())
                .font(TextStyle::new(12., 600.))
                .color(p.muted)
                .grow(1.),
        )
        .child(stats(state, p, additions, deletions))
}

fn change_row(state: &State, p: &Palette, index: usize, change: &gitto_core::FileChange) -> El {
    let read = state.is_row_read(index);
    let selected = state.selected_change_index() == Some(index);
    let current = state
        .tabs
        .active()
        .is_some_and(|tab| state.visible_change.get(&tab) == Some(&index));
    let name = change
        .new_path
        .as_ref()
        .or(change.old_path.as_ref())
        .map(|path| path.name_display())
        .unwrap_or_default();
    let mut item = row()
        .key(format!("change-{index}"))
        .w_full()
        .h(30.0)
        .px(8.0)
        .gap(6.0)
        .center_y()
        .focusable(true)
        .role("row")
        .label(format!("{name}, {}", change_status_label(change)))
        .on_press(move |s: &mut State, tx: &mut rune::Tx| {
            s.select_change(index);
            if let Some(path) = s
                .tabs
                .active_tab()
                .and_then(|tab| tab.point().file.as_ref())
            {
                tx.scroll_center_unless_visible_in_instant("tree-list", format!("tree-{path}"));
            }
        });
    if selected {
        item = item.fill(p.selection);
    } else if current && state.active_selection().is_none() {
        // The file the whole diff is scrolled to (`ui.md`, "ペイン間の同期").
        item = item.fill(p.accent.alpha(0.10));
    }
    if let Some(path) = change.new_path.as_ref().or(change.old_path.as_ref()) {
        if !selected {
            item = item.hover_fill(p.muted.alpha(0.07));
        }
        if path.depth() > 1 {
            item = item
                .pl(24.)
                .child(el().absolute(15., 0.).w(1.).h(30.).fill(p.border));
        }
    }
    if let Some(staged) = change.stage_check {
        let mut check = row()
            .size(13., 13.)
            .radius(3.)
            .center()
            .border_sides([1.; 4], p.muted);
        if staged {
            check = check
                .fill(p.accent)
                .child(icon(&g::CHECK_SMALL, 12.).color(p.code));
        }
        item = item.child(check);
    }
    item.child(file_symbol(&name, p))
        .child(
            text(name)
                .help_when_truncated(
                    change
                        .new_path
                        .as_ref()
                        .or(change.old_path.as_ref())
                        .map(|p| p.display())
                        .unwrap_or_default(),
                )
                .font(if read { ui_font(state) } else { strong(state) })
                .color(p.text)
                .truncate()
                .min_w(0.)
                .grow(1.),
        )
        .child(stats(state, p, change.additions, change.deletions))
}

fn change_status_label(change: &gitto_core::FileChange) -> &'static str {
    match change.row {
        gitto_core::ChangeRow::Staged => "staged",
        gitto_core::ChangeRow::Unstaged => "unstaged",
        gitto_core::ChangeRow::Single => "change",
    }
}

fn commits_pane(state: &State, p: &Palette) -> El {
    let mut pane = col()
        .key("commits-pane")
        .w(COMMITS_WIDTH)
        .h_full()
        .fill(p.side);
    let commits = state.commits();
    let header = pane_header(state, p, "Commits", commits.len(), Pane::Commits);
    pane = pane.child(header);
    let mut toolbar = row()
        .key("commits-toolbar")
        .w_full()
        .h(SUBROW)
        .px(8.0)
        .gap(6.0)
        .center_y();
    toolbar = toolbar.child(
        rune::text_input(&state.commit_filter, small(state))
            .key("commit-filter")
            .label("Filter commits")
            .placeholder("Filter commits", p.muted)
            .pt(7.)
            .color(p.text)
            .grow(1.0)
            .h(SUBROW - 8.0)
            .radius(5.0)
            .px(6.0)
            .fill(p.code.alpha(0.35))
            .on_edit(|s: &mut State| &mut s.commit_filter),
    );
    toolbar = toolbar.child(
        row()
            .key("commit-scope")
            .h(22.0)
            .px(6.0)
            .center_y()
            .radius(4.0)
            .fill(if state.commit_for_file {
                p.selection
            } else {
                Color::TRANSPARENT
            })
            .focusable(true)
            .role("button")
            .label("Limit history to the selected file")
            .on_press(|s: &mut State| s.set_commit_for_file(!s.commit_for_file))
            .child(
                text("This file")
                    .font(small(state))
                    .color(if state.commit_for_file {
                        p.text
                    } else {
                        p.muted
                    }),
            ),
    );
    pane = pane.child(toolbar);
    let query = state.commit_filter.text.to_lowercase();
    let working = matches!(
        state.tabs.active_tab().map(|tab| &tab.point().request),
        Some(ViewRequest::WorkingTree)
    );
    pane = pane.child(
        row()
            .key("back-to-work")
            .w_full()
            .h(34.)
            .px(12.)
            .gap(8.)
            .center_y()
            .focusable(true)
            .role("button")
            .label("Working Tree")
            .checked(working)
            .fill(if working {
                p.selection
            } else {
                Color::TRANSPARENT
            })
            .hover_fill(p.muted.alpha(0.08))
            .on_press(|s: &mut State| s.select_commit(None))
            .child(icon(&g::FOLDER_OPEN, 16.).color(if working { p.accent } else { p.muted }))
            .child(text("Working Tree").font(strong(state)).color(p.text)),
    );
    let filtered: Vec<CommitRow> = commits
        .iter()
        .map(|commit| CommitRow {
            oid: commit.id.to_hex(),
            summary: commit.summary.clone(),
            author: commit.author_name.clone(),
            time: commit.authored_at,
        })
        .filter(|row| {
            query.is_empty()
                || row.summary.to_lowercase().contains(&query)
                || row.author.to_lowercase().contains(&query)
        })
        .collect();
    let p2 = *p;
    let selected_commit = state
        .tabs
        .active_tab()
        .map(|tab| match tab.point().request {
            ViewRequest::Commit(oid) => Some(oid.to_hex()),
            _ => None,
        })
        .unwrap_or(None);
    let mut list = col()
        .key("commits-list")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default());
    list = list.child(
        col()
            .key("commit-rows")
            .w_full()
            .growth(rune::GrowthSpec::default())
            .virtual_rows(
                filtered.len(),
                74.0,
                move |_: &State, i| format!("commit-row-{i}").into(),
                move |state: &State, i| {
                    let Some(CommitRow {
                        oid,
                        summary,
                        author,
                        time,
                    }) = filtered.get(i).cloned()
                    else {
                        return el();
                    };
                    let selected = selected_commit.as_ref() == Some(&oid);
                    let meta = format!("{}   {}   {}", &oid[..8], author, relative_time(time));
                    let marker = el()
                        .size(7., 7.)
                        .radius(4.)
                        .border_sides(
                            [1.; 4],
                            if selected {
                                p2.accent
                            } else {
                                p2.muted.alpha(0.6)
                            },
                        )
                        .fill(if selected {
                            p2.accent
                        } else {
                            Color::TRANSPARENT
                        });
                    row()
                        .key(format!("commit-{i}"))
                        .w_full()
                        .h(74.)
                        .px(12.)
                        .gap(9.)
                        .center_y()
                        .focusable(true)
                        .role("row")
                        .label(summary.clone())
                        .help(format!(
                            "{}\n{} · {}",
                            summary,
                            author,
                            crate::app::format_time(time)
                        ))
                        .fill(if selected {
                            p2.selection
                        } else {
                            Color::TRANSPARENT
                        })
                        .hover_fill(p2.muted.alpha(0.07))
                        .on_press(move |s: &mut State| s.select_commit_index(Some(&oid)))
                        .child(marker)
                        .child(
                            col()
                                .grow(1.)
                                .shrink()
                                .min_w(0.)
                                .gap(5.)
                                .child(
                                    text(summary)
                                        .font(if selected {
                                            strong(state)
                                        } else {
                                            ui_font(state)
                                        })
                                        .color(p2.text)
                                        .w_full()
                                        .wrap()
                                        .max_lines(2),
                                )
                                .child(
                                    text(meta)
                                        .font(small(state))
                                        .color(p2.muted)
                                        .w_full()
                                        .truncate(),
                                ),
                        )
                },
            ),
    );
    list = list.child(el().key("commits-end").w_full().h(0.0).on_intersection(
        IntersectionSpec::new(),
        |s: &mut State, entry, _| {
            if entry.is_intersecting {
                s.load_more_history();
            }
        },
    ));
    pane = pane.child(list);
    let loading = state
        .tabs
        .active()
        .and_then(|id| state.tab_data(id))
        .is_some_and(|data| data.history_loading);
    let more = state.history_for_active().and_then(|page| page.next_offset);
    if loading {
        pane = pane.child(
            row()
                .key("commits-more-loading")
                .w_full()
                .h(30.0)
                .px(12.0)
                .center_y()
                .child(
                    text("Loading older commits…")
                        .font(small(state))
                        .color(p.muted),
                ),
        );
    } else if more.is_some() {
        pane = pane.child(
            row()
                .key("commits-more")
                .w_full()
                .h(30.0)
                .px(12.0)
                .center_y()
                .focusable(true)
                .role("button")
                .label("Load older commits")
                .hover_fill(p.muted.alpha(0.08))
                .on_press(|s: &mut State| s.load_more_history())
                .child(
                    text("Load older commits")
                        .font(small(state))
                        .color(p.accent),
                ),
        );
    }
    pane
}

/// One matching commit.
#[derive(Clone)]
struct CommitRow {
    oid: String,
    summary: String,
    author: String,
    time: i64,
}

fn relative_time(at: i64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    let delta = (now - at).max(0);
    if delta < 60 {
        format!("{delta}s")
    } else if delta < 3600 {
        format!("{}m", delta / 60)
    } else if delta < 86_400 {
        format!("{}h", delta / 3600)
    } else {
        format!("{}d", delta / 86_400)
    }
}

// ----- status bar --------------------------------------------------------------

fn status_bar(state: &State, p: &Palette) -> El {
    let mut bar = row()
        .key("statusbar")
        .w_full()
        .h(STATUS)
        .px(10.0)
        .gap(10.0)
        .center_y()
        .fill(p.header)
        .border_sides([1.0, 0.0, 0.0, 0.0], p.border);
    let name = state
        .tabs
        .active_tab()
        .map(|tab| tab.worktree.display().to_string())
        .unwrap_or_else(|| "gitto".to_owned());
    bar = bar.child(
        text(name.clone())
            .help_when_truncated(name)
            .font(small(state))
            .color(p.muted)
            .truncate()
            .min_w(0.)
            .shrink()
            .grow(1.),
    );
    if let Some(failure) = &state.status.failure {
        bar = bar.child(
            text(failure.clone())
                .font(small(state))
                .color(p.deletion)
                .truncate()
                .max_w(360.0),
        );
    } else if state.status.rechecking {
        bar = bar.child(text("Checking…").font(small(state)).color(p.accent));
    } else if let Some(message) = &state.status.message {
        bar = bar.child(
            text(message.clone())
                .font(small(state))
                .color(p.muted)
                .truncate()
                .max_w(360.0),
        );
    }
    let Some(tab) = state.tabs.active_tab() else {
        return bar;
    };
    if tab.point().mode == SourceMode::Diff {
        let split = state.settings.diff_layout == DiffLayout::Split;
        bar = bar.child(
            row()
                .key("diff-layout")
                .h_full()
                .center_y()
                .px(6.)
                .gap(4.)
                .hover_fill(p.selection)
                .role("button")
                .focusable(true)
                .label("Switch diff layout")
                .help(if split {
                    "Switch to unified diff"
                } else {
                    "Switch to split diff"
                })
                .on_press(move |s: &mut State| {
                    s.settings.diff_layout = if split {
                        DiffLayout::Unified
                    } else {
                        DiffLayout::Split
                    };
                    s.save_settings();
                })
                .child(
                    text(if split { "Split" } else { "Unified" })
                        .font(small(state))
                        .color(p.text),
                )
                .child(icon(&g::CHEVRONS_RIGHT, 12.).color(p.muted)),
        );
    }
    bar = bar.child(
        row()
            .key("wrap-lines")
            .h_full()
            .center_y()
            .px(6.)
            .hover_fill(p.selection)
            .focusable(true)
            .role("button")
            .label("Wrap lines")
            .checked(state.settings.wrap)
            .help("Toggle line wrapping")
            .on_press(|s: &mut State| s.toggle_wrap())
            .child(
                text(if state.settings.wrap {
                    "Wrap on"
                } else {
                    "Wrap off"
                })
                .font(small(state))
                .color(if state.settings.wrap {
                    p.accent
                } else {
                    p.text
                }),
            ),
    );
    let line = state.active_view_line();
    bar = bar.child(text(format!("Ln {line}")).font(small(state)).color(p.muted));
    bar = bar.child(text("UTF-8").font(small(state)).color(p.muted));
    bar
}

// ----- overlays ----------------------------------------------------------------

fn overlay(state: &State, p: &Palette) -> Option<El> {
    match &state.overlay {
        Overlay::None => None,
        Overlay::NewTab { query } => Some(scrim(state, p, new_tab_panel(state, p, query))),
        Overlay::Settings => Some(scrim(state, p, settings_panel(state, p))),
        Overlay::Compare { draft } => Some(scrim(state, p, compare_panel(state, p, draft))),
        Overlay::Search => Some(scrim(state, p, search_panel(state, p))),
        Overlay::ConfirmWorktree {
            current, candidate, ..
        } => Some(scrim(
            state,
            p,
            dialog_panel(
                state,
                p,
                "Switch working directory",
                &format!(
                    "This repository is open at {}.\nOpen {} instead?",
                    current.display(),
                    candidate.display()
                ),
                &[
                    ("Switch", DialogAction::ConfirmWorktree),
                    ("Cancel", DialogAction::Cancel),
                ],
            ),
        )),
        Overlay::MissingRepository { registration } => Some(scrim(
            state,
            p,
            dialog_panel(
                state,
                p,
                "Repository not found",
                "The registered directory is no longer there. Locate it again, or remove the registration. The repository on disk is not changed.",
                &[
                    ("Locate…", DialogAction::Relocate(*registration)),
                    ("Remove", DialogAction::Remove(*registration)),
                    ("Cancel", DialogAction::Cancel),
                ],
            ),
        )),
    }
}

fn scrim(state: &State, p: &Palette, panel: El) -> El {
    let _ = state;
    el().key("overlay")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .center()
        .fill(Color::BLACK.alpha(0.25))
        .child(
            col()
                .key("overlay-panel")
                .gap(10.0)
                .padding(16.0)
                .radius(12.0)
                .fill(p.menu)
                .backdrop_blur(18.0)
                .border(1.0, p.border)
                .shadow(8.0, 24.0, Color::BLACK.alpha(0.25))
                .child(panel),
        )
}

fn new_tab_panel(state: &State, p: &Palette, query: &rune::TextEdit) -> El {
    let mut panel = col().key("new-tab").w(520.0).gap(8.0);
    panel = panel.child(text("New Tab").font(strong(state)).color(p.text));
    panel = panel.child(
        rune::text_input(query, ui_font(state))
            .key("new-tab-query")
            .label("Search repositories")
            .placeholder("Search repositories", p.muted)
            .color(p.text)
            .w_full()
            .h(32.0)
            .px(8.0)
            .radius(6.0)
            .fill(p.code.alpha(0.5))
            .on_edit(|s: &mut State| match &mut s.overlay {
                Overlay::NewTab { query } => query,
                _ => unreachable!("the New Tab query is only edited in its overlay"),
            }),
    );
    let query_text = query.text.to_lowercase();
    let entries: Vec<(u64, String, PathBuf, bool)> = state
        .registry
        .ordered()
        .into_iter()
        .filter(|entry| {
            query_text.is_empty()
                || entry.name.to_lowercase().contains(&query_text)
                || entry
                    .worktree
                    .display()
                    .to_string()
                    .to_lowercase()
                    .contains(&query_text)
        })
        .map(|entry| {
            (
                entry.id,
                entry.name.clone(),
                entry.worktree.clone(),
                entry.pinned,
            )
        })
        .collect();
    let mut list = col()
        .key("new-tab-list")
        .w_full()
        .gap(2.0)
        .max_h(218.0)
        .scroll(ScrollSpec::default());
    if entries.is_empty() {
        list = list.child(
            text(if query_text.is_empty() {
                "Open a folder to add your first repository."
            } else {
                "No matching repositories."
            })
            .font(small(state))
            .color(p.muted),
        );
    }
    for (id, name, worktree, pinned) in entries {
        let mut item = row()
            .key(format!("new-tab-{id}"))
            .w_full()
            .h(34.0)
            .px(8.0)
            .gap(8.0)
            .center_y()
            .radius(6.0)
            .focusable(true)
            .role("button")
            .label(name.clone())
            .hover_fill(p.selection)
            .on_press(move |s: &mut State| s.open_registration(id));
        item = item
            .child(icon(if pinned { &g::STAR_FILLED } else { &g::FOLDER }, 16.).color(p.accent));
        item = item
            .child(text(name).font(strong(state)).color(p.text).truncate())
            .child(
                text(worktree.display().to_string())
                    .font(small(state))
                    .color(p.muted)
                    .truncate()
                    .min_w(0.)
                    .grow(1.),
            );
        list = list.child(item);
    }
    panel = panel.child(list);
    panel = panel.child(
        row()
            .key("new-tab-actions")
            .w_full()
            .gap(8.0)
            .justify_end()
            .child(action_button("new-tab-close", "Cancel", p, |s| {
                s.close_overlay()
            }))
            .child(
                action_button("add-repository", "Open Repository…", p, |s| {
                    s.close_overlay();
                    s.want_folder_pick = true;
                })
                .fill(p.selection),
            ),
    );
    panel
}

/// Compare: a side for each end, a swap button between them, the mode below
/// (`ui.md`, "補助画面と操作").
fn compare_panel(state: &State, p: &Palette, draft: &CompareDraft) -> El {
    let mut panel = col().key("compare").w(640.0).gap(10.0);
    panel = panel.child(text("Compare").font(strong(state)).color(p.text));
    let p2 = *p;
    panel = panel.child(
        row()
            .key("compare-sides")
            .w_full()
            .gap(10.0)
            .child(compare_side(state, &p2, true, &draft.from))
            .child(
                col()
                    .key("compare-swap-box")
                    .w(48.0)
                    .center()
                    .gap(6.0)
                    .child(
                        text("⇄")
                            .key("compare-swap")
                            .font(TextStyle::new(18.0, 500.0))
                            .color(p.accent)
                            .px(6.0)
                            .on_press(|s: &mut State| s.compare_swap()),
                    ),
            )
            .child(compare_side(state, &p2, false, &draft.to)),
    );
    let mut modes = row().key("compare-modes").w_full().gap(8.0).center_y();
    modes = modes.child(text("Mode").font(small(state)).color(p.muted));
    for (label, mode) in [
        ("Direct", CompareMode::Direct),
        ("From common ancestor", CompareMode::FromMergeBase),
    ] {
        let selected = draft.mode == mode;
        let mut option = row()
            .key(format!("compare-mode-{label}"))
            .h(26.0)
            .px(9.0)
            .center_y()
            .radius(5.0)
            .fill(if selected {
                p.selection
            } else {
                Color::TRANSPARENT
            })
            .focusable(true)
            .role("button")
            .label(label.to_owned())
            .checked(selected)
            .on_press(move |s: &mut State| s.compare_set_mode(mode));
        option = option.child(
            text(label.to_owned())
                .font(small(state))
                .color(if selected { p.text } else { p.muted }),
        );
        modes = modes.child(option);
    }
    panel = panel.child(modes);
    if let Err(reason) = draft.request() {
        panel = panel.child(
            text(reason)
                .key("compare-reason")
                .font(small(state))
                .color(p.deletion)
                .wrap(),
        );
    }
    panel = panel.child(compare_commit_picks(state, p, draft));
    panel = panel.child(
        row()
            .key("compare-actions")
            .w_full()
            .pt(8.0)
            .gap(8.0)
            .justify_end()
            .child(action_button("compare-cancel", "Cancel", p, |s| {
                s.close_overlay();
            }))
            .child(action_button("compare-run", "Compare", p, |s| {
                s.compare_submit();
            })),
    );
    panel
}

/// One end of Compare: the endpoint kinds and, when needed, a ref name.
fn compare_side(state: &State, p: &Palette, from: bool, side: &CompareSide) -> El {
    let mut column = col()
        .key(if from { "compare-from" } else { "compare-to" })
        .w(240.0)
        .gap(6.0);
    column = column.child(
        text(if from { "From" } else { "To" })
            .font(strong(state))
            .color(p.text),
    );
    let kinds: &[&[(CompareKind, &str)]] = &[
        &[(CompareKind::Head, "HEAD"), (CompareKind::Branch, "Branch")],
        &[(CompareKind::Tag, "Tag"), (CompareKind::Commit, "Commit")],
        &[
            (CompareKind::Index, "Index"),
            (CompareKind::Worktree, "Worktree"),
        ],
        &[(CompareKind::Empty, "Empty")],
    ];
    let mut rows = col()
        .key(if from {
            "compare-from-kinds"
        } else {
            "compare-to-kinds"
        })
        .gap(4.0);
    for group in kinds {
        let mut line = row().key(format!(
            "compare-kinds-{}{}",
            if from { "from" } else { "to" },
            group.len()
        ));
        line = line.gap(4.0);
        for (kind, label) in *group {
            let selected = side.kind == *kind;
            let mut option = row()
                .key(format!(
                    "compare-{}-{label}",
                    if from { "from" } else { "to" }
                ))
                .h(24.0)
                .px(7.0)
                .center_y()
                .radius(5.0)
                .fill(if selected {
                    p.selection
                } else {
                    Color::TRANSPARENT
                })
                .focusable(true)
                .role("button")
                .label((*label).to_owned())
                .checked(selected)
                .on_press(move |s: &mut State| s.compare_set_kind(from, *kind));
            option = option.child(
                text((*label).to_owned())
                    .font(small(state))
                    .color(if selected { p.text } else { p.muted }),
            );
            line = line.child(option);
        }
        rows = rows.child(line);
    }
    column = column.child(rows);
    if matches!(side.kind, CompareKind::Branch | CompareKind::Tag) {
        let placeholder = if side.kind == CompareKind::Branch {
            "Branch name"
        } else {
            "Tag name"
        };
        column = column.child(
            rune::text_input(&side.name, small(state))
                .key(if from {
                    "compare-from-name"
                } else {
                    "compare-to-name"
                })
                .label(placeholder)
                .placeholder(placeholder, p.muted)
                .color(p.text)
                .w_full()
                .h(28.0)
                .px(6.0)
                .radius(5.0)
                .fill(p.code.alpha(0.35))
                .on_edit(move |s: &mut State| s.compare_name_mut(from)),
        );
    }
    column = column.child(
        text(side.label())
            .key(if from {
                "compare-from-label"
            } else {
                "compare-to-label"
            })
            .font(small(state))
            .color(p.muted)
            .truncate(),
    );
    column
}

/// Recent commits with a button for each side, so Commit endpoints need no OID typing.
fn compare_commit_picks(state: &State, p: &Palette, draft: &CompareDraft) -> El {
    let mut list = col()
        .key("compare-commits")
        .w_full()
        .gap(2.0)
        .max_h(170.0)
        .scroll(ScrollSpec::default())
        .child(text("Recent commits").font(small(state)).color(p.muted));
    let commits = state.commits();
    if commits.is_empty() {
        list = list.child(
            text("The history is still loading.")
                .font(small(state))
                .color(p.muted),
        );
    }
    for info in commits.into_iter().take(12) {
        let oid = info.id;
        let short: String = oid.to_hex().chars().take(8).collect();
        let from_selected = draft.from.commit == Some(oid);
        let to_selected = draft.to.commit == Some(oid);
        let mut line = row()
            .key(format!("compare-commit-{short}"))
            .w_full()
            .h(24.0)
            .gap(6.0)
            .center_y()
            .child(
                text(format!("{short} {}", info.summary))
                    .font(small(state))
                    .color(p.text)
                    .truncate()
                    .grow(1.0),
            );
        for (label, from, selected) in [("←", true, from_selected), ("→", false, to_selected)] {
            let mut pick = row()
                .key(format!(
                    "compare-commit-{short}-{}",
                    if from { "from" } else { "to" }
                ))
                .h(20.0)
                .px(6.0)
                .center()
                .radius(4.0)
                .fill(if selected {
                    p.selection
                } else {
                    Color::TRANSPARENT
                })
                .focusable(true)
                .role("button")
                .label(format!("{label} {short}"))
                .on_press(move |s: &mut State| s.compare_set_commit(from, oid));
            pick = pick.child(text(label).font(small(state)).color(p.accent));
            line = line.child(pick);
        }
        list = list.child(line);
    }
    list
}

/// Search: a query over the browsed version and the hits it found
/// (`docs/spec.md:63`).
fn search_panel(state: &State, p: &Palette) -> El {
    let mut panel = col().key("search").w(660.0).gap(8.0);
    panel = panel.child(text("Search").font(strong(state)).color(p.text));
    panel = panel.child(
        text("Searches every file of the version being browsed.")
            .font(small(state))
            .color(p.muted),
    );
    panel = panel.child(
        rune::text_input(&state.search().query, ui_font(state))
            .key("search-query")
            .label("Search the browsed version")
            .placeholder("Search the browsed version", p.muted)
            .color(p.text)
            .w_full()
            .h(32.0)
            .px(8.0)
            .radius(6.0)
            .fill(p.code.alpha(0.5))
            .on_edit(|s: &mut State| &mut s.search_mut().query)
            .on_submit(|s: &mut State, _| s.run_search()),
    );
    let mut results = col()
        .key("search-results")
        .w_full()
        .gap(2.0)
        .max_h(320.0)
        .scroll(ScrollSpec::default());
    if let Some(failure) = &state.search().failure {
        results = results.child(
            text(failure.clone())
                .font(small(state))
                .color(p.deletion)
                .wrap(),
        );
    } else if let Some(found) = &state.search().results {
        results = results.child(
            text(if found.truncated {
                format!("{} matches (more not shown)", found.hits.len())
            } else {
                format!("{} matches", found.hits.len())
            })
            .key("search-count")
            .font(small(state))
            .color(p.muted),
        );
        if found.hits.is_empty() {
            results = results.child(
                text("No matches in this version.")
                    .font(small(state))
                    .color(p.muted),
            );
        }
        for (index, hit) in found.hits.iter().enumerate().take(100) {
            let path = hit.path.clone();
            let line = hit.line;
            let mut item = row()
                .key(format!("search-hit-{index}"))
                .w_full()
                .h(26.0)
                .px(6.0)
                .gap(8.0)
                .center_y()
                .radius(5.0)
                .focusable(true)
                .role("button")
                .label(format!("{}:{line}", path.display()))
                .hover_fill(p.selection)
                .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                    s.open_search_hit(path.clone(), line);
                    tx.scroll_center_unless_visible_in_instant("tree-list", format!("tree-{path}"));
                });
            item = item
                .child(
                    text(format!("{}:{line}", hit.path.display()))
                        .font(small(state))
                        .color(p.accent)
                        .max_w(280.0)
                        .truncate(),
                )
                .child(
                    text(String::from_utf8_lossy(&hit.text).into_owned())
                        .font(small(state))
                        .color(p.text)
                        .truncate()
                        .grow(1.0),
                );
            results = results.child(item);
        }
    } else {
        results = results.child(
            text("Type a query and press Search.")
                .font(small(state))
                .color(p.muted),
        );
    }
    panel = panel.child(results);
    panel = panel.child(
        row()
            .key("search-actions")
            .w_full()
            .gap(8.0)
            .justify_end()
            .child(action_button("search-run", "Search", p, |s| s.run_search()))
            .child(action_button("search-close", "Close", p, |s| {
                s.close_overlay();
            })),
    );
    panel
}

fn settings_panel(state: &State, p: &Palette) -> El {
    let categories = [
        "Appearance",
        "Text & Code",
        "Diff",
        "Launcher",
        "Repositories",
        "Shortcuts",
    ];
    let mut left = col().key("settings-categories").w(160.0).gap(2.0);
    for (index, category) in categories.iter().enumerate() {
        let selected = state.settings_category == index;
        let mut item = row()
            .key(format!("settings-category-{index}"))
            .w_full()
            .h(30.0)
            .px(8.0)
            .center_y()
            .radius(6.0)
            .fill(if selected {
                p.selection
            } else {
                Color::TRANSPARENT
            })
            .focusable(true)
            .role("button")
            .label(category.to_string())
            .on_press(move |s: &mut State| s.settings_category = index);
        item = item.child(
            text((*category).to_owned())
                .font(ui_font(state))
                .color(p.text),
        );
        left = left.child(item);
    }
    let mut right = col()
        .key("settings-items")
        .grow(1.0)
        .gap(10.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default());
    match state.settings_category {
        0 => {
            right = right
                .child(settings_row(
                    state,
                    p,
                    "Theme",
                    &["System", "Light", "Dark"],
                    theme_index(state.settings.theme),
                    |s, index| {
                        s.settings.theme =
                            [ThemeChoice::System, ThemeChoice::Light, ThemeChoice::Dark][index];
                        s.save_settings();
                    },
                ))
                .child(settings_row(
                    state,
                    p,
                    "Tabs",
                    &["Top", "Left"],
                    if state.settings.tab_placement == TabPlacement::Top {
                        0
                    } else {
                        1
                    },
                    |s, index| {
                        s.settings.tab_placement = if index == 0 {
                            TabPlacement::Top
                        } else {
                            TabPlacement::Left
                        };
                        s.save_settings();
                    },
                ))
                .child(toggle_row(
                    state,
                    p,
                    "Collapse vertical tabs",
                    state.settings.rail_collapsed,
                    |s| {
                        s.settings.rail_collapsed = !s.settings.rail_collapsed;
                        s.save_settings();
                    },
                ));
        }
        1 => {
            right = right
                .child(number_row(
                    state,
                    p,
                    "Font size",
                    state.settings.font_size,
                    1.0,
                    |s, by| {
                        s.settings.font_size = (s.settings.font_size + by).clamp(10.0, 20.0);
                        s.save_settings();
                    },
                ))
                .child(number_row(
                    state,
                    p,
                    "Line height",
                    state.settings.line_height,
                    0.1,
                    |s, by| {
                        s.settings.line_height = (s.settings.line_height + by).clamp(1.0, 2.4);
                        s.save_settings();
                    },
                ))
                .child(toggle_row(
                    state,
                    p,
                    "Wrap long lines",
                    state.settings.wrap,
                    |s| s.toggle_wrap(),
                ))
                .child(settings_row(
                    state,
                    p,
                    "Code colours",
                    &["Follow theme", "Light", "Dark"],
                    match state.settings.code_colors {
                        CodeColors::FollowTheme => 0,
                        CodeColors::Light => 1,
                        CodeColors::Dark => 2,
                    },
                    |s, index| {
                        s.settings.code_colors =
                            [CodeColors::FollowTheme, CodeColors::Light, CodeColors::Dark][index];
                        s.save_settings();
                    },
                ));
        }
        2 => {
            right = right.child(settings_row(
                state,
                p,
                "Diff layout",
                &["Unified", "Split"],
                match state.settings.diff_layout {
                    DiffLayout::Unified => 0,
                    DiffLayout::Split => 1,
                },
                |s, index| {
                    s.settings.diff_layout = if index == 0 {
                        DiffLayout::Unified
                    } else {
                        DiffLayout::Split
                    };
                    s.save_settings();
                },
            ));
        }
        3 => {
            right = right
                .child(
                    text("Adds ~/.local/bin/gitto pointing at the gitto launcher beside this app.")
                        .font(small(state))
                        .color(p.muted)
                        .wrap(),
                )
                .child(wide_button(state, p, "", "Install launcher", false, |s| {
                    s.install_launcher();
                }));
        }
        5 => {
            for binding in &state.shortcuts {
                let item = row()
                    .key(format!("shortcut-{}", binding.keys))
                    .w_full()
                    .h(28.0)
                    .gap(8.0)
                    .center_y()
                    .child(
                        text(binding.label)
                            .font(small(state))
                            .color(p.text)
                            .grow(1.0),
                    )
                    .child(
                        text(shortcut_label(binding.keys))
                            .font(small(state))
                            .color(p.muted)
                            .w(180.0),
                    )
                    .on_press(|_: &mut State| {});
                right = right.child(item);
            }
        }
        _ => {
            let entries: Vec<(u64, String, String, bool)> = state
                .registry
                .entries()
                .iter()
                .map(|entry| {
                    (
                        entry.id,
                        entry.name.clone(),
                        entry.worktree.display().to_string(),
                        entry.pinned,
                    )
                })
                .collect();
            if entries.is_empty() {
                right = right.child(text("No registrations.").font(small(state)).color(p.muted));
            }
            for (id, name, worktree, pinned) in entries {
                let mut item = row()
                    .key(format!("registration-{id}"))
                    .w_full()
                    .h(32.0)
                    .gap(8.0)
                    .center_y()
                    .child(text(name).font(ui_font(state)).color(p.text))
                    .child(
                        text(worktree)
                            .font(small(state))
                            .color(p.muted)
                            .truncate()
                            .grow(1.0),
                    )
                    .child(
                        text(if pinned { "Unpin" } else { "Pin" })
                            .font(small(state))
                            .color(p.accent)
                            .px(6.0)
                            .on_press(move |s: &mut State| s.toggle_pin(id)),
                    )
                    .child(
                        text("Remove")
                            .font(small(state))
                            .color(p.deletion)
                            .px(6.0)
                            .on_press(move |s: &mut State| s.unregister(id)),
                    );
                item = item.on_press(move |s: &mut State| s.open_registration(id));
                right = right.child(item);
            }
        }
    }
    col()
        .key("settings")
        .w(680.0)
        .h(346.0)
        .gap(12.0)
        .child(
            row()
                .key("settings-columns")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .gap(16.0)
                .child(left)
                .child(right),
        )
        .child(
            row().key("settings-footer").w_full().justify_end().child(
                text("Close")
                    .font(ui_font(state))
                    .color(p.accent)
                    .px(8.0)
                    .on_press(|s: &mut State| s.close_overlay()),
            ),
        )
}

fn theme_index(theme: ThemeChoice) -> usize {
    match theme {
        ThemeChoice::System => 0,
        ThemeChoice::Light => 1,
        ThemeChoice::Dark => 2,
    }
}

/// How Settings writes a chord for the user.
fn shortcut_label(keys: &str) -> String {
    if cfg!(target_os = "macos") {
        keys.replace("mod", "⌘")
            .replace("shift", "⇧")
            .replace("bracketleft", "[")
            .replace("bracketright", "]")
            .replace("comma", ",")
            .replace("down", "↓")
            .replace("up", "↑")
            .replace("escape", "Esc")
            .replace('+', "")
    } else {
        keys.replace("mod", "Ctrl")
            .replace("bracketleft", "[")
            .replace("bracketright", "]")
            .replace("comma", ",")
            .replace("down", "↓")
            .replace("up", "↑")
            .replace("escape", "Esc")
    }
}

fn settings_row(
    state: &State,
    p: &Palette,
    label: &str,
    options: &[&str],
    active: usize,
    on_change: impl Fn(&mut State, usize) + Clone + 'static,
) -> El {
    let state_label = label.to_owned();
    let mut row_el = row()
        .key(format!("setting-{label}"))
        .w_full()
        .h(34.0)
        .gap(8.0)
        .center_y()
        .child(
            text(state_label)
                .font(ui_font(state))
                .color(p.text)
                .w(160.0),
        );
    for (index, option) in options.iter().enumerate() {
        let selected = index == active;
        let on_change = on_change.clone();
        let mut option_el = row()
            .key(format!("setting-{label}-{index}"))
            .h(26.0)
            .px(9.0)
            .center_y()
            .radius(5.0)
            .fill(if selected {
                p.selection
            } else {
                Color::TRANSPARENT
            })
            .focusable(true)
            .role("button")
            .label((*option).to_owned())
            .checked(selected)
            .on_press(move |s: &mut State| {
                on_change(s, index);
            });
        option_el = option_el.child(
            text((*option).to_owned())
                .font(small(state))
                .color(if selected { p.text } else { p.muted }),
        );
        row_el = row_el.child(option_el);
    }
    row_el
}

fn toggle_row(
    state: &State,
    p: &Palette,
    label: &str,
    on: bool,
    on_press: impl Fn(&mut State) + 'static,
) -> El {
    let mut row_el = row()
        .key(format!("toggle-{label}"))
        .w_full()
        .h(34.0)
        .gap(8.0)
        .center_y()
        .focusable(true)
        .role("switch")
        .label(label.to_owned())
        .checked(on)
        .on_press(on_press)
        .child(
            text(label.to_owned())
                .font(ui_font(state))
                .color(p.text)
                .grow(1.0),
        );
    row_el = row_el.child(
        text(if on { "On" } else { "Off" })
            .font(small(state))
            .color(if on { p.accent } else { p.muted }),
    );
    row_el
}

fn number_row(
    state: &State,
    p: &Palette,
    label: &str,
    value: f32,
    step: f32,
    on_change: impl Fn(&mut State, f32) + Clone + 'static,
) -> El {
    let label_owned = label.to_owned();
    let minus = on_change.clone();
    let plus = on_change;
    row()
        .key(format!("number-{label}"))
        .w_full()
        .h(34.0)
        .gap(8.0)
        .center_y()
        .child(
            text(label_owned)
                .font(ui_font(state))
                .color(p.text)
                .w(160.0),
        )
        .child(
            text("−")
                .font(ui_font(state))
                .color(p.accent)
                .px(8.0)
                .on_press(move |s: &mut State| minus(s, -step)),
        )
        .child(
            text(format!("{value:.1}"))
                .font(small(state))
                .color(p.text)
                .w(40.0),
        )
        .child(
            text("+")
                .font(ui_font(state))
                .color(p.accent)
                .px(8.0)
                .on_press(move |s: &mut State| plus(s, step)),
        )
}

fn wide_button(
    state: &State,
    p: &Palette,
    _key: &str,
    label: &str,
    _checked: bool,
    on_press: impl Fn(&mut State) + 'static,
) -> El {
    row()
        .key(format!("wide-{label}"))
        .size(190.0, 28.0)
        .px(8.0)
        .center_y()
        .radius(6.0)
        .focusable(true)
        .role("button")
        .label(label.to_owned())
        .hover_fill(p.selection)
        .on_press(on_press)
        .child(text(label.to_owned()).font(small(state)).color(p.text))
}

enum DialogAction {
    ConfirmWorktree,
    Relocate(u64),
    Remove(u64),
    Cancel,
}

fn dialog_panel(
    state: &State,
    p: &Palette,
    title: &str,
    body: &str,
    actions: &[(&'static str, DialogAction)],
) -> El {
    let mut panel = col().key("dialog").w(460.0).gap(12.0);
    panel = panel
        .child(text(title.to_owned()).font(strong(state)).color(p.text))
        .child(
            text(body.to_owned())
                .font(ui_font(state))
                .color(p.muted)
                .wrap(),
        );
    let mut buttons = row().key("dialog-actions").gap(8.0).justify_end();
    for (label, action) in actions {
        let label_owned = label.to_string();
        let (confirm, relocate, remove) = match action {
            DialogAction::ConfirmWorktree => (true, None, None),
            DialogAction::Cancel => (false, None, None),
            DialogAction::Relocate(id) => (false, Some(*id), None),
            DialogAction::Remove(id) => (false, None, Some(*id)),
        };
        let button = row()
            .key(format!("dialog-{label}"))
            .size(96.0, 28.0)
            .center()
            .radius(6.0)
            .focusable(true)
            .role("button")
            .label(label.to_owned())
            .hover_fill(p.selection)
            .on_press(move |s: &mut State| {
                if let Some(id) = relocate {
                    s.relocate_registration(id, true);
                } else if let Some(id) = remove {
                    s.unregister(id);
                    s.close_overlay();
                } else if confirm {
                    s.confirm_worktree();
                } else {
                    s.close_overlay();
                }
            })
            .child(
                text(label_owned)
                    .font(TextStyle::new(12.0, 500.0))
                    .color(p.text),
            );
        buttons = buttons.child(button);
    }
    panel.child(buttons)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;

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
}

#[cfg(test)]
mod headless {
    use super::*;
    use crate::app::{Overlay, Shared, State};
    use crate::session::ViewPoint;
    use rune::prefs::Prefs;
    use rune::{Env, Runtime};
    use rune_kit::diff::DiffMode;
    use std::path::Path;
    use std::path::PathBuf;
    use std::sync::Arc;

    /// A 1×1 transparent PNG, enough for the image pipeline.
    const PNG: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f,
        0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0a, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0d, 0x0a, 0x2d, 0xb4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];

    fn git(repo: &Path, args: &[&str]) {
        let status = std::process::Command::new("git")
            .args(args)
            .current_dir(repo)
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .status()
            .expect("run git");
        assert!(status.success(), "git {args:?}");
    }

    fn loaded_state(image: bool, single: bool) -> (State, u64, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("a.txt"), "one\ntwo\n").unwrap();
        git(root, &["init", "-q"]);
        git(root, &["add", "a.txt"]);
        git(root, &["commit", "-qm", "first"]);
        std::fs::write(root.join("a.txt"), "one\ntwo\nthree\n").unwrap();
        if image {
            std::fs::write(root.join("pic.png"), PNG).unwrap();
        } else {
            std::fs::write(root.join("b.txt"), "new\n").unwrap();
        }
        let changes = crate::load::load_view(
            1,
            root.to_path_buf(),
            ViewRequest::WorkingTree,
            None,
            crate::load::ReadContext::default(),
        )
        .unwrap();
        let index = if image {
            changes
                .changes
                .changes
                .iter()
                .position(|change| {
                    change
                        .new_path
                        .as_ref()
                        .is_some_and(|path| path.display() == "pic.png")
                })
                .unwrap_or(0)
        } else {
            0
        };
        let selection = single.then(|| {
            Selection::Change(crate::load::change_id(
                &changes.comparison,
                &changes.changes.changes[index],
            ))
        });
        let view = match &selection {
            Some(selection) => crate::load::load_view(
                1,
                root.to_path_buf(),
                ViewRequest::WorkingTree,
                Some(selection.clone()),
                crate::load::ReadContext::default(),
            )
            .unwrap(),
            None => changes,
        };
        let mut state = State::new(Prefs::memory(), Arc::new(Shared::default()), None);
        let id = state.tabs.open(
            1,
            root.to_path_buf(),
            "repo".into(),
            ViewPoint::diff(ViewRequest::WorkingTree),
        );
        if let Some(selection) = selection {
            state.selection.insert(id, selection);
        }
        state.views.insert(id, crate::app::TabData::loaded(view));
        state.rebuild_diff(id, None);
        state.window_width = 1200.0;
        (state, id, dir)
    }

    fn state_with_tabs() -> State {
        let mut state = State::new(Prefs::memory(), Arc::new(Shared::default()), None);
        for index in 0..2u64 {
            let (registration, _) = state.registry.register(
                &PathBuf::from(format!("/repos/{index}/.git")),
                &PathBuf::from(format!("/work/{index}")),
                index,
            );
            state.tabs.open(
                registration,
                PathBuf::from(format!("/work/{index}")),
                format!("repo{index}"),
                ViewPoint::diff(ViewRequest::WorkingTree),
            );
        }
        state
    }

    #[test]
    fn selecting_a_nested_change_reveals_it_in_the_file_tree() {
        let (mut state, id, dir) = loaded_state(false, false);
        std::fs::create_dir_all(dir.path().join("src/ui")).unwrap();
        std::fs::write(dir.path().join("src/ui/list.rs"), "fn list() {}").unwrap();
        let data = crate::load::load_view(
            1,
            dir.path().to_owned(),
            ViewRequest::WorkingTree,
            None,
            crate::load::ReadContext::default(),
        )
        .unwrap();
        let index = data
            .changes
            .changes
            .iter()
            .position(|c| c.new_path.as_ref().unwrap().display() == "src/ui/list.rs")
            .unwrap();
        state.views.get_mut(&id).unwrap().view = Some(data);
        let mut rt = Runtime::new(
            state,
            view,
            (1200., 800.),
            Env {
                system_dark: false,
                scale: 1.,
            },
        );
        rt.frame(0.);
        assert_eq!(rt.state.tree_rows()[0].name, "src");
        let row = rt
            .state
            .change_items()
            .iter()
            .position(|item| matches!(item,crate::app::ChangeItem::Change(i) if *i==index))
            .unwrap();
        let (x, y) = rt.find(&format!("change-row-{row}")).unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        let rows = rt.state.tree_rows();
        assert_eq!(rows[2].name, "list.rs");
        assert_eq!(rows[2].depth, 2);
        let (x, y) = rt.find("tree-src/ui/list.rs").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.04);
        assert_eq!(
            rt.state.tabs.active_tab().unwrap().point().mode,
            SourceMode::File
        );
        let (x, y) = rt.find(&format!("change-row-{row}")).unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.06);
        assert_eq!(
            rt.state.tabs.active_tab().unwrap().point().mode,
            SourceMode::Diff
        );
    }

    #[test]
    fn each_pane_owns_its_controls_and_its_restore_handle() {
        let mut rt = Runtime::new(
            state_with_tabs(),
            view,
            (1470., 800.),
            Env {
                system_dark: false,
                scale: 1.,
            },
        );
        rt.frame(0.);
        for (key, pane) in [
            ("toggle-files", "files-pane"),
            ("toggle-changes", "changes-pane"),
            ("toggle-commits", "commits-pane"),
            ("toggle-focus", "content-pane"),
        ] {
            let (bounds, _) = rt.presented(pane).unwrap();
            let (x, y) = rt.find(key).unwrap();
            assert!(
                x >= bounds[0]
                    && x <= bounds[0] + bounds[2]
                    && y >= bounds[1]
                    && y < bounds[1] + HEADER,
                "{key} should be in the {pane} header"
            );
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.02);
            if key != "toggle-focus" {
                assert!(rt.find(pane).is_none());
            }
            let (x, y) = rt.find(key).expect("the same pane can be restored");
            assert!(y >= TITLEBAR);
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.04);
            assert!(rt.find(pane).is_some());
        }
    }

    #[test]
    fn collapsed_panes_can_be_restored_in_place() {
        let mut state = state_with_tabs();
        state.layout.visibility.changes = false;
        state.layout.visibility.commits = false;
        state.window_width = 930.0;
        let mut rt = Runtime::new(
            state,
            view,
            (930.0, 800.0),
            Env {
                system_dark: false,
                scale: 2.0,
            },
        );
        rt.frame(0.0);
        assert!(rt.find("settings").is_some());
        for key in [
            "toggle-changes",
            "toggle-commits",
            "toggle-files",
            "toggle-files",
            "toggle-focus",
            "toggle-focus",
        ] {
            let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
            assert!(x > 0.0 && x < 930.0);
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(1.0 / 60.0);
        }
        assert!(rt.find("titlebar").is_some());
        assert!(rt.find("files-pane").is_some());
        let (cx, cy) = rt.find("changes-pane").unwrap();
        let (hx, hy) = rt.find("commits-pane").unwrap();
        assert!((cx - hx).abs() < 1.0 && cy < hy && hx < 930.0);
    }

    #[test]
    fn the_window_draws_and_the_new_tab_button_opens_its_overlay() {
        let state = state_with_tabs();
        let mut rt = Runtime::new(
            state,
            view,
            (1200.0, 800.0),
            Env {
                system_dark: false,
                scale: 2.0,
            },
        );
        rt.frame(0.0);
        assert!(rt.find("titlebar").is_some(), "the title bar draws");
        assert!(rt.find("files-pane").is_some(), "the Files pane draws");
        assert!(rt.find("changes-pane").is_some(), "the Changes pane draws");
        assert!(rt.find("commits-pane").is_some(), "the Commits pane draws");
        assert!(rt.find("statusbar").is_some(), "the status bar draws");
        let (x, y) = rt.find("tab-new").expect("the new tab button");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        assert!(matches!(rt.state.overlay, Overlay::NewTab { .. }));
    }

    #[test]
    fn secondary_click_targets_the_clicked_tab_without_selecting_it() {
        let state = state_with_tabs();
        let active = state.tabs.active();
        let first = state.tabs.entries()[0].id;
        let mut rt = Runtime::new(
            state,
            view,
            (930., 700.),
            Env {
                system_dark: false,
                scale: 1.,
            },
        );
        rt.frame(0.);
        for action in ["tab-pin", "tabs-position"] {
            let (x, y) = rt.find("t-1").unwrap();
            rt.secondary_down(x, y);
            rt.secondary_up(x, y);
            for _ in 0..20 {
                rt.frame(1. / 60.);
            }
            let (x, y) = rt.find(action).expect("context menu action");
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(1. / 60.);
            assert_eq!(rt.state.tabs.active(), active);
            assert!(rt.state.tabs.get(first).unwrap().pinned);
        }
        assert!(rt.find("rail").is_some());
    }

    #[test]
    fn clicking_a_tab_selects_it() {
        let state = state_with_tabs();
        let second = state.tabs.entries()[1].id;
        let first = state.tabs.entries()[0].id;
        let mut rt = Runtime::new(
            state,
            view,
            (1200.0, 800.0),
            Env {
                system_dark: true,
                scale: 2.0,
            },
        );
        rt.frame(0.0);
        assert_eq!(rt.state.tabs.active(), Some(second));
        let registration = rt.state.tabs.get(first).unwrap().registration;
        let (x, y) = rt
            .find(&format!("t-{registration}"))
            .expect("the first tab");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.tabs.active(), Some(first));
    }

    #[test]
    fn the_vertical_rail_replaces_the_title_bar_tabs() {
        let mut state = state_with_tabs();
        state.settings.tab_placement = TabPlacement::Left;
        let mut rt = Runtime::new(
            state,
            view,
            (1200.0, 800.0),
            Env {
                system_dark: false,
                scale: 2.0,
            },
        );
        rt.frame(0.0);
        assert!(rt.find("rail").is_some(), "the rail draws");
        assert!(
            rt.find("titlebar").is_none(),
            "no empty horizontal tab strip remains"
        );
    }

    #[test]
    fn old_hidden_tab_preferences_still_show_the_tabs_and_panes() {
        let mut state = state_with_tabs();
        let mut prefs = Prefs::memory();
        let mut legacy = serde_json::to_value(&state.settings).unwrap();
        legacy["tabs_hidden"] = true.into();
        legacy["wrap"] = true.into();
        prefs.set(crate::settings::SETTINGS_KEY, &legacy).unwrap();
        state.settings = crate::settings::Settings::load(&prefs);
        let mut rt = Runtime::new(
            state,
            view,
            (930., 700.),
            Env {
                system_dark: false,
                scale: 1.,
            },
        );
        rt.frame(0.);
        assert!(rt.state.settings.wrap);
        assert!(rt.find("tab-menu").is_none());
        assert!(rt.find("files-pane").is_some());
        let (bar, _) = rt.presented("titlebar").unwrap();
        let (tab, _) = rt.presented("t-2").unwrap();
        assert!(
            (tab[1] + tab[3] - bar[3]).abs() < 1.,
            "active tab joins the workspace: {tab:?}"
        );
    }

    #[test]
    fn the_whole_diff_and_the_find_bar_draw() {
        let (mut state, id, _dir) = loaded_state(false, false);
        state.settings.diff_layout = DiffLayout::Split;
        state.rebuild_diff(id, None);
        let mut rt = Runtime::new(
            state,
            view,
            (1200.0, 800.0),
            Env {
                system_dark: false,
                scale: 2.0,
            },
        );
        rt.frame(0.0);
        assert!(rt.find("diff-view").is_some(), "the diff view draws");
        assert!(
            rt.find("diff-summary").is_some(),
            "the whole comparison has a header"
        );
        assert_eq!(rt.state.active_diff().mode(), DiffMode::Split);
        rt.state.find.open = true;
        rt.frame(1.0 / 60.0);
        assert!(rt.find("find-bar").is_some());
        assert!(rt.find("find-query").is_some());
    }

    #[test]
    fn the_compare_overlay_draws_and_submits() {
        let (mut state, _id, _dir) = loaded_state(false, false);
        state.open_compare();
        let mut rt = Runtime::new(
            state,
            view,
            (1200.0, 800.0),
            Env {
                system_dark: false,
                scale: 2.0,
            },
        );
        rt.frame(0.0);
        assert!(rt.find("compare").is_some());
        assert!(rt.find("compare-from").is_some());
        assert!(rt.find("compare-to").is_some());
        assert!(rt.find("compare-reason").is_none(), "the default is valid");
        let (x, y) = rt.find("compare-run").expect("the Compare button");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        assert!(matches!(rt.state.overlay, Overlay::None));
        assert!(matches!(
            rt.state.tabs.active_tab().unwrap().point().request,
            ViewRequest::Compare(_)
        ));
    }

    #[test]
    fn the_compare_footer_buttons_do_not_overlap_and_clear_the_commit_arrows() {
        let (mut state, _id, _dir) = loaded_state(false, false);
        state.open_compare();
        let mut rt = Runtime::new(
            state,
            view,
            (1200.0, 800.0),
            Env {
                system_dark: false,
                scale: 2.0,
            },
        );
        rt.frame(0.0);
        let (cancel, _) = rt.presented("compare-cancel").expect("Cancel");
        let (run, _) = rt.presented("compare-run").expect("Compare");
        assert!(
            cancel[0] + cancel[2] <= run[0] - 4.0,
            "Cancel ends before Compare starts, with a gap: {cancel:?} {run:?}"
        );
        assert!(
            (cancel[1] - run[1]).abs() < 0.5,
            "both actions share one row"
        );
        let (commits, _) = rt.presented("compare-commits").expect("commit picks");
        assert!(
            commits[1] + commits[3] <= cancel[1] - 4.0,
            "the footer clears the arrow buttons: {commits:?} {cancel:?}"
        );
    }

    #[test]
    fn the_image_comparison_draws_before_and_after() {
        let (mut state, id, _dir) = loaded_state(true, true);
        state.image_cache = Some(rune::ImageCache::new(Arc::new(|| {})));
        state.load_images(id);
        let mut rt = Runtime::new(
            state,
            view,
            (1200.0, 800.0),
            Env {
                system_dark: false,
                scale: 2.0,
            },
        );
        rt.frame(0.0);
        assert!(rt.find("image-compare").is_some(), "the image pair draws");
        assert!(rt.find("image-side-Before").is_some() || rt.find("image-note-Before").is_some());
        assert!(rt.find("image-side-After").is_some() || rt.find("image-note-After").is_some());
    }

    #[test]
    fn dragging_a_tab_past_its_neighbour_reorders_the_strip() {
        let state = state_with_tabs();
        let order = state.tabs.order();
        let first = order[0];
        let second = order[1];
        let registration = state.tabs.get(first).unwrap().registration;
        let mut rt = Runtime::new(
            state,
            view,
            (1200.0, 800.0),
            Env {
                system_dark: false,
                scale: 2.0,
            },
        );
        rt.frame(0.0);
        let (x, y) = rt
            .find(&format!("t-{registration}"))
            .expect("the first tab");
        rt.pointer_down(x, y);
        for step in 1..=8 {
            rt.pointer_move(x + 30.0 * step as f32, y);
            rt.frame(step as f64 / 60.0);
        }
        rt.pointer_up(x + 240.0, y);
        rt.frame(1.0);
        assert_eq!(
            rt.state.tabs.order(),
            vec![second, first],
            "the dragged tab moved past its neighbour"
        );
    }
}

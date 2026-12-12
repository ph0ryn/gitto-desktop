//! The window: glass plane, title bar with tabs, four panes, status bar and
//! overlays.
//!
//! Sizes and colours come from `ui.md`: title bar 38, pane header 40, sub row
//! 32, tree row 26, status 24. Each area tints one shared material plane rather
//! than moving its own backdrop.

use std::path::PathBuf;

use rune::{Color, Cx, El, ScrollSpec, SystemMaterial, TextStyle, col, el, row, text};
use rune_kit::shell::{TabItem, TabOrientation, TabReorder, TabStrip};

use crate::app::{
    CompareDraft, CompareKind, CompareSide, ImagePair, ImageState, Overlay, State, TreeRow,
};
use crate::load::Selection;
use crate::session::SourceMode;
use crate::settings::{
    CHANGES_WIDTH, COMMITS_WIDTH, CodeColors, DiffLayout, FILES_WIDTH, Pane, TabPlacement,
    ThemeChoice,
};
use gitto_core::{CompareMode, DiffOutcome, ViewRequest};

const TITLEBAR: f32 = 38.0;
const HEADER: f32 = 40.0;
const SUBROW: f32 = 32.0;
const TREE_ROW: f32 = 26.0;
const STATUS: f32 = 24.0;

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
            titlebar: area(0x121722, 0.36, opaque),
            side: area(0x171C25, 0.60, opaque),
            changes: area(0x191E27, 0.69, opaque),
            header: area(0x1A1F29, 0.54, opaque),
            code: area(0x15181E, 0.95, opaque),
            menu: area(0x222731, 0.90, opaque),
        }
    } else {
        Palette {
            dark,
            text: Color::srgb(0x222B39),
            muted: Color::srgb(0x505D70),
            border: Color::BLACK.alpha(0.10),
            accent: Color::srgb(0x3164C5),
            addition: Color::srgb(0x237445),
            deletion: Color::srgb(0xBE374A),
            selection: Color::srgb(0x3164C5).alpha(0.12),
            titlebar: area(0xF3F6FC, 0.36, opaque),
            side: area(0xF5F7FB, 0.60, opaque),
            changes: area(0xF8FAFD, 0.69, opaque),
            header: area(0xF8FAFE, 0.54, opaque),
            code: area(0xFFFFFF, 0.95, opaque),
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
    TextStyle::new((state.settings.font_size - 1.5).max(10.0), 400.0)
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
    if !state.settings.tabs_hidden && state.settings.tab_placement == TabPlacement::Top {
        shell = shell.child(titlebar(state, &p));
    }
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
    root
}

fn start_screen(state: &State, p: &Palette) -> El {
    let mut screen = col()
        .key("start-screen")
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
            text("Open a repository to browse its history, changes and files.")
                .font(ui_font(state))
                .color(p.muted),
        )
        .child(
            row()
                .key("start-actions")
                .gap(10.0)
                .child(
                    text_button("start-new-tab", "New Tab", p)
                        .size(120.0, 30.0)
                        .on_press(|s: &mut State| s.open_new_tab_overlay()),
                )
                .child(
                    text_button("start-add", "Add Repository…", p)
                        .size(160.0, 30.0)
                        .on_press(|s: &mut State| s.want_folder_pick = true),
                ),
        );
    screen
}

// ----- title bar and tabs ------------------------------------------------------

fn titlebar(state: &State, p: &Palette) -> El {
    let mut bar = row()
        .key("titlebar")
        .w_full()
        .h(TITLEBAR)
        .px(10.0)
        .gap(4.0)
        .center_y()
        .fill(p.titlebar)
        .border_sides([0.0, 0.0, 1.0, 0.0], p.border);
    bar = bar.child(traffic_light_space());
    let active = state
        .tabs
        .active_tab()
        .map(|tab| tab.registration.to_string());
    let strip = TabStrip::new("tabs", TabOrientation::Horizontal)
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
        .fill(Color::TRANSPARENT)
        .tabs(state.tabs.entries().iter().map(|item| {
            TabItem::new(item.registration.to_string(), item.title.clone())
                .pinned(item.pinned)
                .avatar(text("●").font(small(state)).color(p.muted))
        }))
        .build(&rune_kit::Kit::neutral(p.dark));
    bar = bar.child(strip);
    bar = bar.child(drag_space());
    let p2 = *p;
    bar = bar
        .child(text_button("tab-new", "+", &p2).on_press(|s: &mut State| s.open_new_tab_overlay()));
    bar = bar
        .child(text_button("tab-menu", "⌄", &p2).on_press(|s: &mut State| s.toggle_tabs_hidden()));
    bar = bar.child(text_button("settings", "⚙", &p2).on_press(|s: &mut State| s.open_settings()));
    bar
}

fn drag_space() -> El {
    el().key("drag-space").grow(1.0).h_full().window_drag()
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
    let widths = state.layout.widths(state.window_width.max(700.0));
    let viewer = viewer(state, p, widths);
    let inner = if state.settings.tab_placement == TabPlacement::Left && !state.settings.tabs_hidden
    {
        let mut rail = rail(state, p, widths.rail);
        rail = rail.w(widths.rail.max(0.0));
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
    let collapsed = state.settings.rail_collapsed;
    let mut rail = col()
        .key("rail")
        .w(width)
        .h_full()
        .py(6.0)
        .gap(3.0)
        .fill(p.titlebar)
        .border_sides([0.0, 0.0, 0.0, 1.0], p.border);
    if !state.settings.tabs_hidden {
        let active = state
            .tabs
            .active_tab()
            .map(|tab| tab.registration.to_string());
        let strip = TabStrip::new("rail-tabs", TabOrientation::Vertical)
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
            .fill(Color::TRANSPARENT)
            .tabs(state.tabs.entries().iter().map(|item| {
                let title = if collapsed {
                    String::new()
                } else {
                    item.title.clone()
                };
                TabItem::new(item.registration.to_string(), title)
                    .pinned(item.pinned)
                    .closable(!collapsed && !item.pinned)
                    .avatar(text("●").font(small(state)).color(p.muted))
            }))
            .build(&rune_kit::Kit::neutral(p.dark));
        rail = rail.child(
            col()
                .key("rail-tabs-box")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .child(strip),
        );
        rail = rail.child(
            text_button("rail-new", "+", p).on_press(|s: &mut State| s.open_new_tab_overlay()),
        );
        rail = rail.child(
            text_button("rail-settings", "⚙", p).on_press(|s: &mut State| s.open_settings()),
        );
    }
    rail
}

fn viewer(state: &State, p: &Palette, widths: crate::settings::PaneWidths) -> El {
    let kit = rune_kit::Kit::neutral(p.dark);
    let content = content_pane(state, p);
    let shown = state.layout.shown();
    let right_panes = shown.changes || shown.commits;
    let side_panes = shown.files;

    let mut inner = content;
    if right_panes {
        let mut right = None;
        if shown.changes && shown.commits {
            let ratio = widths.changes / (widths.changes + widths.commits).max(1.0);
            right = Some(
                rune_kit::shell::SplitPane::horizontal(
                    ratio,
                    changes_pane(state, p),
                    commits_pane(state, p),
                )
                .key("split-right")
                .min_sizes(190.0, 190.0)
                .divider_width(1.0)
                .divider_color(p.border)
                .handle_size(8.0)
                .on_change(|s: &mut State, ratio| s.set_changes_ratio(ratio))
                .on_double_press(|s: &mut State| s.reset_changes_width())
                .build(&kit),
            );
        } else if shown.changes {
            right = Some(changes_pane(state, p).w(widths.changes));
        } else if shown.commits {
            right = Some(commits_pane(state, p).w(widths.commits));
        }
        let right = right.unwrap();
        let ratio = widths.content / (widths.content + widths.changes + widths.commits).max(1.0);
        inner = rune_kit::shell::SplitPane::horizontal(ratio, inner, right)
            .key("split-content-right")
            .min_sizes(360.0, 190.0)
            .divider_width(1.0)
            .divider_color(p.border)
            .handle_size(8.0)
            .on_change(|s: &mut State, ratio| s.set_content_ratio(ratio))
            .on_double_press(|s: &mut State| s.reset_content_width())
            .build(&kit);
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

fn pane_header(state: &State, p: &Palette, title: &str, meta: String, hide: Pane) -> El {
    let mut header = row()
        .key(format!("header-{}", title.to_lowercase()))
        .w_full()
        .h(HEADER)
        .px(10.0)
        .gap(8.0)
        .center_y()
        .fill(p.header)
        .border_sides([0.0, 0.0, 1.0, 0.0], p.border);
    header = header.child(text(title.to_owned()).font(strong(state)).color(p.text));
    if !meta.is_empty() {
        header = header.child(text(meta).font(small(state)).color(p.muted));
    }
    header = header.child(el().grow(1.0));
    header = header.child(
        text("×")
            .font(ui_font(state))
            .color(p.muted)
            .px(3.0)
            .on_press(move |s: &mut State| s.hide_pane(hide)),
    );
    header
}

fn files_pane(state: &State, p: &Palette) -> El {
    let rows = state.tree_rows();
    let mut pane = col().key("files-pane").w(FILES_WIDTH).h_full().fill(p.side);
    let count = state
        .active_view()
        .map(|view| view.tree.file_count)
        .unwrap_or(0);
    pane = pane.child(pane_header(
        state,
        p,
        "Files",
        format!("{count}"),
        Pane::Files,
    ));
    // Version selector and tree toolbar.
    let mut toolbar = row()
        .key("files-toolbar")
        .w_full()
        .h(SUBROW)
        .px(8.0)
        .gap(6.0)
        .center_y();
    toolbar = toolbar.child(
        text(state.comparison_label())
            .font(small(state))
            .color(p.text)
            .truncate()
            .grow(1.0),
    );
    toolbar = toolbar.child(
        text("Compare")
            .key("compare-open")
            .font(small(state))
            .color(p.accent)
            .on_press(|s: &mut State| s.open_compare()),
    );
    toolbar = toolbar.child(
        text("⌕")
            .font(ui_font(state))
            .color(p.muted)
            .on_press(|s: &mut State| s.focus_tree_filter()),
    );
    toolbar = toolbar.child(
        text("⇲")
            .font(ui_font(state))
            .color(p.muted)
            .on_press(|s: &mut State| s.collapse_all()),
    );
    pane = pane.child(toolbar);
    pane = pane.child(tree_filter_field(state, p));
    pane = pane.child(tree_list(state, p, rows));
    pane
}

fn tree_filter_field(state: &State, p: &Palette) -> El {
    let mut field = rune::text_input(&state.tree_filter, small(state))
        .key("tree-filter")
        .label("Filter files")
        .placeholder("Filter files", p.muted)
        .color(p.text)
        .w_full()
        .h(SUBROW - 4.0)
        .px(6.0)
        .radius(5.0)
        .fill(p.code.alpha(0.35))
        .on_edit(|s: &mut State| &mut s.tree_filter);
    field = field.child(el());
    field
}

fn tree_list(_state: &State, p: &Palette, rows: Vec<TreeRow>) -> El {
    let p2 = *p;
    let row_count = rows.len();
    let rows_for_key = rows.clone();
    let rows_for_row = rows;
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
        .pl(6.0 + entry.depth as f32 * 14.0)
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
            Selection::Change(_) => false,
        })
        .unwrap_or(false);
    if selected {
        item = item.fill(p.selection);
    }
    item = item.child(
        text(if is_dir {
            if state.is_expanded(&entry.path) {
                "▾"
            } else {
                "▸"
            }
        } else {
            " "
        })
        .font(small(state))
        .color(p.muted)
        .w(12.0),
    );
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
        item = item.child(text("●").font(small(state)).color(p.accent));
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
    let mut header = row()
        .key("content-header")
        .w_full()
        .h(HEADER)
        .px(8.0)
        .gap(6.0)
        .center_y()
        .fill(p.header)
        .border_sides([0.0, 0.0, 1.0, 0.0], p.border);
    header = header.child(
        text("‹")
            .font(TextStyle::new(16.0, 500.0))
            .color(if can_back { p.text } else { p.muted.alpha(0.5) })
            .px(4.0)
            .on_press(|s: &mut State| s.back()),
    );
    header = header.child(
        text("›")
            .font(TextStyle::new(16.0, 500.0))
            .color(if can_forward {
                p.text
            } else {
                p.muted.alpha(0.5)
            })
            .px(4.0)
            .on_press(|s: &mut State| s.forward()),
    );
    let breadcrumb = tab
        .and_then(|tab| tab.point().file.as_ref())
        .map(|path| path.display())
        .unwrap_or_else(|| "Choose a file".to_owned());
    header = header.child(
        text(breadcrumb)
            .font(ui_font(state))
            .color(p.text)
            .truncate()
            .grow(1.0),
    );
    header = header.child(segment(
        state,
        p,
        "Diff",
        mode == SourceMode::Diff,
        |s: &mut State| s.set_mode(SourceMode::Diff),
    ));
    header = header.child(segment(
        state,
        p,
        "File",
        mode == SourceMode::File,
        |s: &mut State| s.set_mode(SourceMode::File),
    ));
    header = header.child(
        text("⤢")
            .font(ui_font(state))
            .color(if state.layout.focus {
                p.accent
            } else {
                p.muted
            })
            .on_press(|s: &mut State| s.toggle_focus()),
    );
    pane = pane.child(header);
    if state.find.open {
        pane = pane.child(find_bar(state, p));
    }
    pane = pane.child(content_body(state, p, mode));
    pane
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
        return empty_hint(state, p, "Open a file", "Pick a file in Files or Changes.");
    };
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
                "No file selected",
                "Choose a change in Changes or a file in Files.",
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
    let side = if matches!(file.view.new.state, gitto_core::ContentState::Absent) {
        &file.view.old
    } else {
        &file.view.new
    };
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
    panel.child(
        rune_kit::diff::DiffView::new(|s: &State| &s.diff, |s: &mut State| &mut s.diff)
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
    let content = state
        .layout
        .widths(state.window_width.max(700.0))
        .content
        .max(360.0);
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
    pane = pane.child(pane_header(
        state,
        p,
        "Changes",
        format!("{count}"),
        Pane::Changes,
    ));
    let mut summary = row()
        .key("changes-summary")
        .w_full()
        .h(SUBROW)
        .px(10.0)
        .gap(8.0)
        .center_y();
    summary = summary.child(
        text(format!("+{additions}"))
            .font(small(state))
            .color(p.addition),
    );
    summary = summary.child(
        text(format!("−{deletions}"))
            .font(small(state))
            .color(p.deletion),
    );
    pane = pane.child(summary);
    let changes = state.change_items();
    let p2 = *p;
    let mut list = col()
        .key("changes-list")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default());
    if changes.is_empty() {
        list = list.child(empty_hint(
            state,
            p,
            "No changes",
            "This comparison has none.",
        ));
    } else {
        let count = changes.len();
        let p3 = p2;
        list = list.child(
            col()
                .key("changes-rows")
                .w_full()
                .growth(rune::GrowthSpec::default())
                .virtual_rows(
                    count,
                    TREE_ROW + 4.0,
                    |_: &State, i| format!("change-row-{i}").into(),
                    move |state: &State, i| match state.change_items().get(i) {
                        Some(crate::app::ChangeItem::Group {
                            label,
                            additions,
                            deletions,
                        }) => group_row(state, &p3, label, *additions, *deletions),
                        Some(crate::app::ChangeItem::Change(index)) => state
                            .file_changed_list()
                            .get(*index)
                            .cloned()
                            .map(|change| change_row(state, &p3, *index, &change))
                            .unwrap_or_else(el),
                        None => el(),
                    },
                ),
        );
    }
    pane = pane.child(list);
    pane
}

fn group_row(state: &State, p: &Palette, label: &str, additions: u32, deletions: u32) -> El {
    row()
        .key(format!("change-group-{label}"))
        .w_full()
        .h(TREE_ROW + 6.0)
        .px(8.0)
        .gap(8.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], p.border)
        .child(
            text(label.to_owned())
                .font(strong(state))
                .color(p.text)
                .grow(1.0),
        )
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

fn change_row(state: &State, p: &Palette, index: usize, change: &gitto_core::FileChange) -> El {
    let read = state.is_row_read(index);
    let selected =
        matches!(state.active_selection(), Some(Selection::Change(selected)) if *selected == index);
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
        .h(TREE_ROW + 4.0)
        .px(8.0)
        .gap(6.0)
        .center_y()
        .focusable(true)
        .role("row")
        .label(format!("{name}, {}", change_status_label(change)))
        .on_press(move |s: &mut State| s.select_change(index));
    if selected {
        item = item.fill(p.selection);
    } else if current {
        // The file the whole diff is scrolled to (`ui.md`, "ペイン間の同期").
        item = item.fill(p.accent.alpha(0.10));
    }
    item = item.child(
        text(match change.stage_check {
            Some(true) => "☑",
            Some(false) => "☐",
            None => " ",
        })
        .font(ui_font(state))
        .color(p.muted)
        .w(16.0),
    );
    item = item.child(
        text(change_status_glyph(change))
            .font(small(state))
            .color(p.muted)
            .w(12.0),
    );
    item = item.child(
        text(name)
            .font(if read { ui_font(state) } else { strong(state) })
            .color(p.text)
            .truncate()
            .grow(1.0),
    );
    item = item.child(
        text(format!("+{}", change.additions))
            .font(small(state))
            .color(p.addition),
    );
    item = item.child(
        text(format!("−{}", change.deletions))
            .font(small(state))
            .color(p.deletion),
    );
    item
}

fn change_status_glyph(change: &gitto_core::FileChange) -> &'static str {
    match change.status {
        gitto_core::ChangeStatus::Added | gitto_core::ChangeStatus::Untracked => "+",
        gitto_core::ChangeStatus::Deleted => "−",
        gitto_core::ChangeStatus::Renamed => "→",
        gitto_core::ChangeStatus::Conflicted => "!",
        _ => "◇",
    }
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
    pane = pane.child(pane_header(
        state,
        p,
        "Commits",
        format!("{}", commits.len()),
        Pane::Commits,
    ));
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
    let filtered: Vec<CommitRow> = std::iter::once(CommitRow {
        oid: None,
        summary: "Working Tree".to_owned(),
        author: String::new(),
        time: 0,
    })
    .chain(commits.iter().map(|commit| CommitRow {
        oid: Some(commit.id.to_hex()),
        summary: commit.summary.clone(),
        author: commit.author_name.clone(),
        time: commit.authored_at,
    }))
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
                58.0,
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
                    let selected = match (&oid, &selected_commit) {
                        (Some(oid), Some(selected)) => oid == selected,
                        (None, None) => true,
                        _ => false,
                    };
                    let oid_for_press = oid.clone();
                    let mut item = row()
                        .key(format!("commit-{i}"))
                        .w_full()
                        .h(58.0)
                        .px(10.0)
                        .gap(8.0)
                        .center_y()
                        .focusable(true)
                        .role("row")
                        .label(summary.clone())
                        .on_press(move |s: &mut State| {
                            s.select_commit_index(oid_for_press.as_deref())
                        });
                    if selected {
                        item = item.fill(p2.selection);
                    }
                    item = item.child(text("●").font(small(state)).color(if selected {
                        p2.accent
                    } else {
                        p2.muted
                    }));
                    let mut column = col().grow(1.0).gap(2.0).child(
                        text(summary)
                            .font(ui_font(state))
                            .color(p2.text)
                            .max_lines(2)
                            .truncate(),
                    );
                    if let Some(oid) = oid {
                        column = column.child(
                            text(format!(
                                "{} · {} · {}",
                                &oid[..oid.len().min(8)],
                                author,
                                relative_time(time)
                            ))
                            .font(small(state))
                            .color(p2.muted)
                            .truncate(),
                        );
                    }
                    item.child(column)
                },
            ),
    );
    pane = pane.child(list);
    pane
}

/// One row of the Commits pane; no `oid` is the Working Tree row.
#[derive(Clone)]
struct CommitRow {
    oid: Option<String>,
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
        .map(|tab| tab.title.clone())
        .unwrap_or_else(|| "gitto".to_owned());
    bar = bar.child(
        text(format!("{name} › {}", state.comparison_label()))
            .font(small(state))
            .color(p.text)
            .truncate(),
    );
    let files = state.file_changed_list().len();
    bar = bar.child(
        text(format!("{files} files"))
            .font(small(state))
            .color(p.muted),
    );
    bar = bar.child(el().grow(1.0));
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
    if let Some(tab) = state.tabs.active_tab()
        && tab.rechecking
    {
        bar = bar.child(text("Re-reading").font(small(state)).color(p.accent));
    }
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
        .max_h(320.0)
        .scroll(ScrollSpec::default());
    if entries.is_empty() {
        list = list.child(
            text("No registered repositories.")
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
        item = item.child(
            text(if pinned { "◆" } else { "○" })
                .font(small(state))
                .color(p.muted),
        );
        item = item.child(text(name).font(ui_font(state)).color(p.text).truncate());
        item = item.child(
            text(worktree.display().to_string())
                .font(small(state))
                .color(p.muted)
                .truncate()
                .grow(1.0),
        );
        item = item.child(
            text("✕")
                .font(small(state))
                .color(p.muted)
                .on_press(move |s: &mut State| s.unregister(id)),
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
            .child(
                text_button("add-repository", "Add Repository…", p)
                    .on_press(|s: &mut State| s.want_folder_pick = true),
            )
            .child(
                text_button("new-tab-close", "Close", p)
                    .on_press(|s: &mut State| s.close_overlay()),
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
        rune::text_input(&state.search.query, ui_font(state))
            .key("search-query")
            .label("Search the browsed version")
            .placeholder("Search the browsed version", p.muted)
            .color(p.text)
            .w_full()
            .h(32.0)
            .px(8.0)
            .radius(6.0)
            .fill(p.code.alpha(0.5))
            .on_edit(|s: &mut State| &mut s.search.query)
            .on_submit(|s: &mut State, _| s.run_search()),
    );
    let mut results = col()
        .key("search-results")
        .w_full()
        .gap(2.0)
        .max_h(320.0)
        .scroll(ScrollSpec::default());
    if let Some(failure) = &state.search.failure {
        results = results.child(
            text(failure.clone())
                .font(small(state))
                .color(p.deletion)
                .wrap(),
        );
    } else if let Some(found) = &state.search.results {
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
                .on_press(move |s: &mut State| s.open_search_hit(path.clone(), line));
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
                ))
                .child(toggle_row(
                    state,
                    p,
                    "Hide the tab bar",
                    state.settings.tabs_hidden,
                    |s| {
                        s.settings.tabs_hidden = !s.settings.tabs_hidden;
                        s.save_settings();
                    },
                ))
                .child(wide_button(
                    state,
                    p,
                    "Show/hide panes",
                    "Show Files",
                    !state.layout.visibility.files,
                    |s| {
                        s.layout.visibility.files = !s.layout.visibility.files;
                        s.update_layout();
                    },
                ))
                .child(wide_button(
                    state,
                    p,
                    "",
                    "Show Changes",
                    !state.layout.visibility.changes,
                    |s| {
                        s.layout.visibility.changes = !s.layout.visibility.changes;
                        s.update_layout();
                    },
                ))
                .child(wide_button(
                    state,
                    p,
                    "",
                    "Show Commits",
                    !state.layout.visibility.commits,
                    |s| {
                        s.layout.visibility.commits = !s.layout.visibility.commits;
                        s.update_layout();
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
        .w(760.0)
        .h(480.0)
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
            Vec::new(),
            gitto_core::ReadLimits::default(),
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
        let selection = single.then_some(Selection::Change(index));
        let view = crate::load::load_view(
            1,
            root.to_path_buf(),
            ViewRequest::WorkingTree,
            selection.clone(),
            Vec::new(),
            gitto_core::ReadLimits::default(),
        )
        .unwrap();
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
        state.views.insert(
            id,
            crate::app::TabData {
                view: Some(view),
                loading: false,
            },
        );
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
    fn hiding_the_tab_bar_keeps_the_panes() {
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
        let (x, y) = rt.find("tab-menu").expect("the tab menu button");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.settings.tabs_hidden);
        assert!(rt.find("titlebar").is_none());
        assert!(rt.find("files-pane").is_some());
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
        assert_eq!(rt.state.diff.mode(), DiffMode::Split);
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

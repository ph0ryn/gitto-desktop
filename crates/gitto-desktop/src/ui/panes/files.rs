//! The File Tree pane.

use gitto_core::ChangeStatus;
use rune::{Color, El, ScrollSpec, col, el, row, text};
use rune_kit::glyphs as g;

use crate::app::{State, TreeRow};
use crate::load::Selection;
use crate::settings::FILES_WIDTH;

use super::super::theme::{Palette, strong, ui_font};
use super::super::widgets::{
    file_symbol, filter_input, filter_toolbar, folder_symbol, pane_header, tool,
};

pub(in crate::ui) fn files_pane(state: &State, p: &Palette) -> El {
    let count = state.active_view().map_or(0, |v| v.tree.file_count);
    let filter = filter_toolbar(
        "files-toolbar",
        p,
        filter_input(
            state,
            p,
            "tree-filter",
            "Filter files",
            &state.tree_filter,
            |s: &mut State| &mut s.tree_filter,
        ),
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
        .child(pane_header(state, p, "Files", count))
        .child(filter)
        .child(tree_list(p, state.tree_rows()))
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
                // The growth spring paces how fast a closing folder's rows
                // collapse and the rows below slide up, after a short retire
                // delay. 0.15 s here makes that phase land the whole close
                // at TREE_ANIM, matching the open; the stack default (a
                // streaming spring) left it far slower than the fade.
                .growth(rune::GrowthSpec {
                    spring: rune::Spring::new(0.15, 0.0),
                    ..rune::GrowthSpec::default()
                })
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
        .arrives_whole()
        // Rows a folder gains/loses animate in and out over TREE_ANIM seconds
        // in both directions: the explicit transition is what a virtual list
        // replays on insertion (a plain default fade is suppressed there),
        // and the same tween both ways keeps open and close matched.
        .transition(rune::Transition::offset(0.0, 8.0).combined(rune::Transition::opacity()))
        .transition_motion(
            rune::Curve::tween(TREE_ANIM, rune::Easing::EASE_IN_OUT),
            rune::Curve::tween(TREE_ANIM, rune::Easing::EASE_IN_OUT),
        )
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
            .color(if entry.status.is_some() {
                p.text
            } else {
                p.text.alpha(0.85)
            })
            .truncate()
            .grow(1.0),
    );
    if let Some(status) = entry.status {
        item = item.child(
            el().size(6., 6.)
                .radius(3.)
                .fill(status_dot_color(status, p)),
        );
    }
    item
}

/// The status dot's colour for one change kind.
///
/// Every colour is a palette token the app already uses for that kind:
/// `addition`/`deletion` are the +N/−N stat colours of the Changes pane,
/// `muted` is the colour the diff view gives a Renamed/Copied status label,
/// and `accent` is the modified colour the dot had for every kind before.
/// Conflicted has no token of its own; it reuses `deletion`, the palette's
/// danger colour for failures, as the state that needs attention. A
/// type-only change is a modification of the file itself, so it keeps
/// `accent` like `Modified`.
pub(in crate::ui) fn status_dot_color(status: ChangeStatus, p: &Palette) -> Color {
    match status {
        ChangeStatus::Added | ChangeStatus::Untracked => p.addition,
        ChangeStatus::Deleted | ChangeStatus::Conflicted => p.deletion,
        ChangeStatus::Renamed | ChangeStatus::Copied => p.muted,
        ChangeStatus::Modified | ChangeStatus::TypeChanged => p.accent,
    }
}

const TREE_ROW: f32 = 28.0;

/// Folder open/close animation duration, both directions. 0.3 s is the pane
/// slide convention this app already rides on: pane slots in `workspace`
/// spring on the kit disclosure spring, the motion tokens' SETTLE (0.3 s).
const TREE_ANIM: f32 = 0.3;

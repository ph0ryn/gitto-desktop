//! The File Tree pane.

use std::path::Path;

use gitto_core::{ChangeStatus, RepoPath};
use rune::{Color, El, ScrollSpec, col, el, row, text};
use rune_kit::glyphs as g;

use crate::app::{State, TreeRow};
use crate::load::Selection;
use crate::settings::FILES_WIDTH;

use super::super::theme::{Palette, TREE_INDENT, TREE_ROW, strong, ui_font};
use super::super::widgets::{
    context_menu, context_target_wash, file_symbol, filter_input, filter_toolbar, folder_symbol,
    pane_header, tool,
};

pub(in crate::ui) fn files_pane(state: &State, p: &Palette) -> El {
    let count = state.active_view().map_or(0, |v| v.tree.file_count);
    // The selected change, resolved once per frame: the row builder below
    // runs per visible row, and `selected_change_index` walks the whole
    // change list for a `Selection::Path` selection.
    let selected_change = state.selected_change_index();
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
        tool("collapse-tree", "Collapse all", &g::CHEVRON_UP, p)
            .on_press(|s: &mut State| s.collapse_all()),
    )
    .child(
        tool("expand-tree", "Expand all", &g::CHEVRON_DOWN, p)
            .on_press(|s: &mut State| s.expand_all()),
    );
    col()
        .key("files-pane")
        .w(FILES_WIDTH)
        .h_full()
        .px(8.)
        .pb(8.)
        .fill(p.side)
        .child(pane_header(state, p, "Files", count))
        .child(filter)
        .gap(3.)
        .child(tree_list(p, state.tree_rows(), selected_change))
}

fn tree_list(p: &Palette, rows: Vec<TreeRow>, selected_change: Option<usize>) -> El {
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
                        tree_row_el(state, &p2, row, selected_change)
                    },
                ),
        )
}

fn tree_row_el(state: &State, p: &Palette, entry: &TreeRow, selected_change: Option<usize>) -> El {
    let path = entry.path.clone();
    let is_dir = entry.is_dir;
    let unread = entry.unread;
    let path_display = entry.path.display();
    // A secondary press opens the row's context menu without selecting it,
    // the same rule the tab strip's menu follows (`chrome::tab_strip`).
    let menu_path = path.clone();
    let menu_worktree = state.tabs.active_tab().map(|tab| tab.worktree.clone());
    // While this row's context menu is open, keep its hover highlight (see
    // `context_target_wash`); the menu state carries the path and the
    // worktree captured when it opened, so another tab's same-named row
    // does not light up.
    let is_target = state
        .tree_context
        .as_ref()
        .is_some_and(|(target, worktree, _)| {
            target == &path && menu_worktree.as_ref() == Some(worktree)
        });
    let mut item = row()
        .key(format!("tree-row-{path_display}"))
        .w_full()
        .h(TREE_ROW)
        .pl(10.0 + entry.depth as f32 * TREE_INDENT)
        .help(path_display.clone())
        .hover(p.hover)
        .pr(8.0)
        .gap(7.0)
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
        .radius(10.)
        .cursor(rune::Cursor::Pointer)
        .role("treeitem")
        .label(path_display)
        .on_secondary_press(move |s: &mut State, press, _| {
            if let Some(worktree) = &menu_worktree {
                s.tab_context = None;
                s.tree_context = Some((menu_path.clone(), worktree.clone(), press));
            }
        })
        .on_press(move |s: &mut State| {
            if is_dir {
                s.toggle_expanded(&path);
            } else {
                s.select_path(path.clone());
            }
        });
    // Always mounted; `is_target` only toggles its fill (see
    // `context_target_wash` for why inserting it on the press flashes).
    item = item.child(context_target_wash(
        "tree-context-target",
        p,
        10.,
        is_target,
    ));
    let selected = state
        .active_selection()
        .map(|selection| match selection {
            Selection::Path(path) => *path == entry.path,
            Selection::Change(_) => {
                selected_change.and_then(|index| {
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
            el().absolute(16. + TREE_INDENT * level as f32, 0.)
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
            .color(if selected || entry.status.is_some() {
                p.text
            } else {
                p.text.alpha(0.90)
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

/// The context menu for a File Tree row, built and dismissed exactly like
/// the tab strip's (`chrome::tab_context_menu`): it opens at the press
/// point, an outside click or Esc closes it through `on_close`, and
/// choosing an item copies and closes. New actions for a row go here.
pub(in crate::ui) fn tree_context_menu(state: &State, p: &Palette, layer: &mut Vec<El>) {
    if let Some((path, worktree, press)) = &state.tree_context {
        let relative = relative_copy_text(path);
        let absolute = absolute_copy_text(worktree, path);
        let menu = rune_kit::context_menu("tree-actions", el(), Some(*press))
            .item(
                rune_kit::MenuItem::new("Copy relative path")
                    .icon(&g::COPY)
                    .key("tree-copy-relative")
                    .on_select_tx(move |s: &mut State, tx: &mut rune::Tx| {
                        s.tree_context = None;
                        tx.copy(relative.clone());
                    }),
            )
            .item(
                rune_kit::MenuItem::new("Copy absolute path")
                    .icon(&g::FOLDER)
                    .key("tree-copy-absolute")
                    .on_select_tx(move |s: &mut State, tx: &mut rune::Tx| {
                        s.tree_context = None;
                        tx.copy(absolute.clone());
                    }),
            )
            .on_close(|s: &mut State| s.tree_context = None);
        context_menu(layer, p, menu);
    }
}

/// The relative copy text: the row's path as the tree rows themselves
/// display it, relative to the worktree root (`RepoPath::display`).
fn relative_copy_text(path: &RepoPath) -> String {
    path.display()
}

/// The absolute copy text: the worktree root joined with the row's path,
/// for a folder the folder's own path and never its contents.
fn absolute_copy_text(worktree: &Path, path: &RepoPath) -> String {
    worktree.join(path.to_path_buf()).display().to_string()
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

/// Folder open/close animation duration, both directions. 0.3 s is the pane
/// slide convention this app already rides on: pane slots in `workspace`
/// spring on the kit disclosure spring, the motion tokens' SETTLE (0.3 s).
const TREE_ANIM: f32 = 0.3;

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn copy_texts_for_a_file_and_a_folder() {
        let worktree = PathBuf::from("/repo");
        let folder = RepoPath::parse(b"src/ui").unwrap();
        assert_eq!(relative_copy_text(&folder), "src/ui");
        assert_eq!(
            absolute_copy_text(&worktree, &folder),
            PathBuf::from("/repo").join("src/ui").display().to_string()
        );
        let file = RepoPath::parse(b"src/ui/list.rs").unwrap();
        assert_eq!(relative_copy_text(&file), "src/ui/list.rs");
        assert_eq!(
            absolute_copy_text(&worktree, &file),
            PathBuf::from("/repo")
                .join("src/ui/list.rs")
                .display()
                .to_string()
        );
    }
}

//! The Changes pane.

use rune::{El, ScrollSpec, col, el, icon, row, text};
use rune_kit::glyphs as g;

use crate::app::{ChangeItem, State};
use crate::settings::CHANGES_WIDTH;

use super::super::theme::{Palette, TREE_INDENT, TREE_ROW, badge_font, small, strong, ui_font};
use super::super::widgets::{file_symbol, folder_symbol, pane_header};

// Keep the same row mounted when folding a preceding folder. The same
// path can appear in both the index and the working tree.
fn change_key(state: &State, item: &ChangeItem) -> String {
    match item {
        ChangeItem::Group { label, .. } => format!("group-{label}"),
        ChangeItem::Folder {
            key: (_, group, path),
            ..
        } => format!("folder-{group}-{}", path.as_bytes().escape_ascii()),
        ChangeItem::Change { index, .. } => {
            let file = &state
                .active_view()
                .expect("changes require a view")
                .changes
                .changes[*index];
            let path = file
                .new_path
                .as_ref()
                .or(file.old_path.as_ref())
                .expect("a change has a source or destination");
            format!("change-{:?}-{}", file.row, path.as_bytes().escape_ascii())
        }
    }
}

pub(in crate::ui) fn changes_pane(state: &State, p: &Palette) -> El {
    let mut pane = col()
        .key("changes-pane")
        .w(CHANGES_WIDTH)
        .h_full()
        .px(8.)
        .pb(8.)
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
    // The selected change, resolved once per frame: the row builder below
    // runs per visible row, and `selected_change_index` walks the whole
    // change list for a `Selection::Path` selection.
    let selected_change = state.selected_change_index();
    pane = pane.child(pane_header(state, p, "Changes", count));
    if count > 0
        && changes
            .iter()
            .filter(|r| matches!(r, ChangeItem::Group { .. }))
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
        list = list.child(
            col()
                .key("empty")
                .w_full()
                .h_full()
                .center()
                .gap(10.)
                .child(icon(&g::CHECK, 26.).color(p.muted))
                .child(text("No changes").font(ui_font(state)).color(p.muted)),
        );
    } else {
        let changes = std::rc::Rc::new(changes);
        let rows_for_key = changes.clone();
        let palette = *p;
        list = list.child(
            col()
                .key("changes-rows")
                .w_full()
                .growth(rune::GrowthSpec::default())
                .virtual_rows(
                    changes.len(),
                    TREE_ROW,
                    move |state: &State, i| change_key(state, &rows_for_key[i]).into(),
                    move |state: &State, i| match changes.get(i) {
                        Some(ChangeItem::Group {
                            label,
                            additions,
                            deletions,
                        }) => group_row(state, &palette, label, *additions, *deletions),
                        Some(ChangeItem::Folder {
                            key,
                            folded,
                            unread,
                            depth,
                        }) => {
                            let key = key.clone();
                            let mut item = row()
                                .w_full()
                                .h(TREE_ROW)
                                .pl(9. + *depth as f32 * TREE_INDENT)
                                .pr(9.)
                                .gap(5.)
                                .center_y()
                                .focusable(true)
                                .radius(10.)
                                .cursor(rune::Cursor::Pointer)
                                .role("treeitem")
                                .label(key.2.display())
                                .help(key.2.display())
                                .hover(palette.hover);
                            for level in 0..*depth {
                                item = item.child(
                                    el().absolute(15. + TREE_INDENT * level as f32, 0.)
                                        .w(1.)
                                        .h(TREE_ROW)
                                        .fill(palette.border),
                                );
                            }
                            item.child(folder_symbol(!folded, &palette))
                                .child(
                                    text(key.2.name_display())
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
                        Some(ChangeItem::Change { index, depth }) => state
                            .active_view()
                            .and_then(|v| v.changes.changes.get(*index))
                            .map(|change| {
                                change_row(state, &palette, *index, *depth, change, selected_change)
                            })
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
        .h(TREE_ROW)
        .px(8.)
        .center_y()
        .radius(9.)
        .fill(p.header)
        .child(
            text(label.to_owned())
                .font(badge_font())
                .color(p.muted)
                .grow(1.),
        )
        .child(stats(state, p, additions, deletions))
}

fn change_row(
    state: &State,
    p: &Palette,
    index: usize,
    depth: usize,
    change: &gitto_core::FileChange,
    selected_change: Option<usize>,
) -> El {
    let read = state.is_row_read(index);
    let selected = selected_change == Some(index);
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
        .w_full()
        .h(TREE_ROW)
        .px(8.0)
        .gap(6.0)
        .center_y()
        .focusable(true)
        .radius(10.)
        .cursor(rune::Cursor::Pointer)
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
    if (change.new_path.is_some() || change.old_path.is_some()) && !selected {
        item = item.hover(p.hover);
    }
    if depth > 0 {
        item = item.pl(9. + depth as f32 * TREE_INDENT);
        for level in 0..depth {
            item = item.child(
                el().absolute(15. + TREE_INDENT * level as f32, 0.)
                    .w(1.)
                    .h(TREE_ROW)
                    .fill(p.border),
            );
        }
    }
    item = item
        .child(file_symbol(&name, p))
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
        .child(stats(state, p, change.additions, change.deletions));
    if let Some(staged) = change.stage_check {
        let mut check = row()
            .key(format!("change-stage-check-{index}"))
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
    item
}

fn change_status_label(change: &gitto_core::FileChange) -> &'static str {
    match change.row {
        gitto_core::ChangeRow::Staged => "staged",
        gitto_core::ChangeRow::Unstaged => "unstaged",
        gitto_core::ChangeRow::Single => "change",
    }
}

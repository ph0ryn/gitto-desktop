//! Modal overlays, dialogs and their actions.

use std::path::PathBuf;

use rune::{Color, El, ScrollSpec, TextStyle, col, el, icon, row, text};
use rune_kit::glyphs as g;

use crate::app::{CompareDraft, CompareKind, CompareSide, Overlay, State};
use gitto_core::CompareMode;

use super::settings::settings_panel;
use super::theme::{Palette, small, strong, ui_font};
use super::widgets::{PIN, action_button, button, close_footer, tool};

pub(super) fn overlay(state: &State, p: &Palette) -> Option<El> {
    match &state.overlay {
        Overlay::None => None,
        Overlay::NewTab { query } => Some(scrim(state, p, new_tab_panel(state, p, query))),
        Overlay::Revisions(picker) => Some(scrim(state, p, revisions_panel(state, p, picker))),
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
                    ("Close", DialogAction::Cancel),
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
                    ("Close", DialogAction::Cancel),
                ],
            ),
        )),
    }
}

/// The one modal treatment every [`Overlay`] variant shares: a full-window
/// dimming scrim with the panel centred on it. The panel is a Rune modal, so
/// while it is mounted the window underneath is inert (pointer, wheel and
/// keyboard focus stay inside the panel), a primary press outside the panel
/// dismisses it as a plain cancel and is swallowed, and Escape dismisses it
/// the same way. Presses that start inside the panel never dismiss it, even
/// when the pointer is released outside.
fn scrim(state: &State, p: &Palette, panel: El) -> El {
    let _ = state;
    el().key("overlay")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .center()
        .hit()
        .fill(Color::BLACK.alpha(0.25))
        // No presence fade on the scrim or its panel: Rune multiplies the
        // backdrop-blur record by the effective opacity, so the default
        // enter fade would mix the sharp background into the panel's
        // translucent fill until the fade settles. Both land whole.
        .transition(rune::Transition::none())
        .child(
            col()
                .key("overlay-panel")
                .gap(10.0)
                .padding(16.0)
                .radius(22.)
                .continuous_corners()
                .fill(p.menu)
                .backdrop_blur(18.0)
                .border_gradient(1., p.rim, p.border)
                .shadow(8.0, 24.0, Color::BLACK.alpha(0.25))
                .transition(rune::Transition::none())
                .modal(true, |s: &mut State| s.close_overlay())
                .child(panel),
        )
}

fn new_tab_panel(state: &State, p: &Palette, query: &rune::TextEdit) -> El {
    let mut panel = col().key("new-tab").w(520.0).gap(8.0);
    panel = panel.child(
        row()
            .w_full()
            .center_y()
            .gap(8.)
            .child(
                tool("add-repository", "Open repository…", &g::PLUS, p).on_press(
                    |s: &mut State| {
                        s.close_overlay();
                        s.want_folder_pick = true;
                    },
                ),
            )
            .child(
                rune::text_input(query, ui_font(state))
                    .key("new-tab-query")
                    .autofocus()
                    .label("Search repositories")
                    .placeholder("Search repositories", p.muted)
                    // Centre the glyphs in the h32 field, as the search
                    // query does: same UI font and height, measured at
                    // the same baseline offset from the field centre.
                    .pt(8.)
                    .color(p.text)
                    .grow(1.)
                    .min_w(0.)
                    .h(32.0)
                    .px(8.0)
                    .radius(10.)
                    .fill(p.field)
                    .on_edit(|s: &mut State| match &mut s.overlay {
                        Overlay::NewTab { query } => query,
                        _ => unreachable!("the New Tab query is only edited in its overlay"),
                    }),
            ),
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
            .grow(1.)
            .min_w(0.)
            .h(34.0)
            .px(8.0)
            .gap(8.0)
            .center_y()
            .radius(10.)
            .focusable(true)
            .role("button")
            .label(name.clone())
            .cursor(rune::Cursor::Pointer)
            .hover(p.selection)
            .on_press(move |s: &mut State| s.open_registration(id));
        item = item.child(icon(&g::FOLDER, 16.).color(p.accent));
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
        let mut pin = tool(
            &format!("pin-{id}"),
            if pinned { "Unpin" } else { "Pin" },
            &PIN,
            p,
        )
        .on_press(move |s: &mut State| s.toggle_pin(id));
        if pinned {
            pin = pin.fill(p.selection);
        }
        list = list.child(
            row()
                .w_full()
                .center_y()
                .gap(4.)
                .child(item)
                .child(pin)
                .child(
                    tool(&format!("remove-{id}"), "Remove registration", &TRASH, p)
                        .on_press(move |s: &mut State| s.unregister(id)),
                ),
        );
    }
    panel.child(list).child(close_footer("new-tab-close", p))
}

static TRASH: rune::Icon = rune::Icon {
    name: "gitto-trash",
    view: 20.,
    body: r#"<path d="M2 5h16M7 5V2h6v3M4 5l1 13h10l1-13M8 8v7m4-7v7" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"/>"#,
};

fn revisions_panel(state: &State, p: &Palette, picker: &crate::app::RevisionPicker) -> El {
    let input = rune::text_input(&picker.query, ui_font(state))
        .key("revision-query")
        .autofocus()
        // Centre the glyphs in the h32 field, as the search query
        // does: same UI font and height, measured at the same
        // baseline offset from the field centre.
        .pt(8.)
        .w_full()
        .h(32.)
        .px(8.)
        .radius(10.)
        .fill(p.field)
        .color(p.text)
        .label("Find revision")
        .placeholder("Search branches, tags or enter a full commit ID", p.muted)
        .on_edit(|s: &mut State| match &mut s.overlay {
            Overlay::Revisions(r) => &mut r.query,
            _ => unreachable!(),
        })
        .on_submit(|s: &mut State, _| s.submit_revision());
    let mut filters = row().gap(6.);
    for (kind, label) in [
        (CompareKind::Branch, "Branches"),
        (CompareKind::Tag, "Tags"),
    ] {
        let mut button = action_button(format!("filter-{label}"), label, p, move |s| {
            if let Overlay::Revisions(r) = &mut s.overlay {
                r.filter = (r.filter != Some(kind)).then_some(kind);
            }
        });
        if picker.filter == Some(kind) {
            button = button.fill(p.selection);
        }
        filters = filters.child(button);
    }
    let mut list = col()
        .key("revision-list")
        .w_full()
        .max_h(232.)
        .scroll(ScrollSpec::default());
    let choices: Vec<_> = picker.matches().cloned().collect();
    if choices.is_empty() {
        let hint = if picker.hash_len.is_none() {
            "Loading…"
        } else if picker.hash_len == Some(picker.query.text.len())
            && gitto_core::Oid::from_hex(&picker.query.text).is_ok()
        {
            "Press Enter to open commit"
        } else {
            "No matching branches or tags"
        };
        list = list.child(text(hint).font(small(state)).color(p.muted));
    } else {
        let choices = std::rc::Rc::new(choices);
        let keys = choices.clone();
        let colors = *p;
        list = list.child(
            col()
                .key("revision-rows")
                .w_full()
                .growth(rune::GrowthSpec::default())
                .virtual_rows(
                    choices.len(),
                    REVISION_ROW,
                    move |_: &State, i| {
                        let (end, current) = &keys[i];
                        format!(
                            "revision-{}-{}",
                            revision_kind(end, *current),
                            crate::app::endpoint_label(end)
                        )
                        .into()
                    },
                    move |state: &State, i| revision_row(state, &colors, choices[i].clone()),
                ),
        );
    }
    col()
        .w(520.)
        .gap(8.)
        .child(input)
        .child(filters)
        .child(list)
        .child(close_footer("revision-close", p))
}

const REVISION_ROW: f32 = 32.;

fn revision_row(state: &State, p: &Palette, (end, current): (gitto_core::Endpoint, bool)) -> El {
    let kind = revision_kind(&end, current);
    let name = crate::app::endpoint_label(&end);
    row()
        .w_full()
        .h(REVISION_ROW)
        .gap(8.)
        .px(8.)
        .center_y()
        .radius(10.)
        .cursor(rune::Cursor::Pointer)
        .hover(p.selection)
        .focusable(true)
        .role("button")
        .label(format!("{kind} {name}"))
        .on_press(move |s: &mut State| s.choose_revision(end.clone(), current))
        .child(
            text(name)
                .font(strong(state))
                .color(p.text)
                .grow(1.)
                .min_w(0.)
                .truncate(),
        )
        .child(text(kind).font(small(state)).color(p.muted))
}

fn revision_kind(end: &gitto_core::Endpoint, current: bool) -> &'static str {
    if current {
        "Working Tree"
    } else if matches!(end, gitto_core::Endpoint::Branch(_)) {
        "Branch"
    } else {
        "Tag"
    }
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
            .radius(11.)
            .cursor(rune::Cursor::Pointer)
            .hover(p.hover)
            .press(p.selection)
            .border(1., p.border)
            .fill(if selected { p.selection } else { p.control })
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
            .child(action_button("compare-run", "Compare", p, |s| {
                s.compare_submit();
            }))
            .child(action_button("compare-close", "Close", p, |s| {
                s.close_overlay();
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
                .radius(11.)
                .cursor(rune::Cursor::Pointer)
                .hover(p.hover)
                .press(p.selection)
                .border(1., p.border)
                .fill(if selected { p.selection } else { p.control })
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
                // Centre the glyphs in the h28 small-font field
                // (measured ~6pt above centre before this, where the
                // h30 pane filters need 7pt).
                .pt(6.)
                .color(p.text)
                .w_full()
                .h(28.0)
                .px(6.0)
                .radius(9.)
                .fill(p.field)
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
                .radius(11.)
                .cursor(rune::Cursor::Pointer)
                .hover(p.hover)
                .press(p.selection)
                .border(1., p.border)
                .fill(if selected { p.selection } else { p.control })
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
            // Centre the glyphs inside the fixed-height field, as the
            // pane filters and the find query do (`widgets.rs`,
            // `content.rs`): a text input draws its text at the top of
            // its box without top padding, leaving the placeholder and
            // typed text ~8pt above centre (measured in the real
            // window and in headless captures; the horizontal padding
            // is honoured, so only the vertical needs this).
            .pt(8.)
            .color(p.text)
            .w_full()
            .h(32.0)
            .px(8.0)
            .radius(10.)
            .fill(p.field)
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
        for (index, hit) in found.hits.iter().enumerate() {
            let path = hit.path.clone();
            let line = hit.line;
            let mut item = row()
                .key(format!("search-hit-{index}"))
                .w_full()
                .h(26.0)
                .px(6.0)
                .gap(8.0)
                .center_y()
                .radius(9.)
                .focusable(true)
                .role("button")
                .label(format!("{}:{line}", path.display()))
                .cursor(rune::Cursor::Pointer)
                .hover(p.selection)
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
    let mut buttons = row().key("dialog-actions").w_full().gap(8.0).justify_end();
    for (label, action) in actions {
        let label_owned = label.to_string();
        let (confirm, relocate, remove) = match action {
            DialogAction::ConfirmWorktree => (true, None, None),
            DialogAction::Cancel => (false, None, None),
            DialogAction::Relocate(id) => (false, Some(*id), None),
            DialogAction::Remove(id) => (false, None, Some(*id)),
        };
        let button = button(format!("dialog-{label}"), label, p)
            .size(96., 28.)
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

//! Modal overlays, dialogs and their actions.

use std::path::PathBuf;

use rune::{Color, El, ScrollSpec, TextStyle, col, el, icon, row, text};
use rune_kit::glyphs as g;

use crate::app::{CompareDraft, CompareKind, Overlay, RevisionPicker, State, endpoint_label};
use gitto_core::{CompareMode, Endpoint};

use super::settings::settings_panel;
use super::theme::{Palette, heading, small, strong, ui_font};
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

fn compare_panel(state: &State, p: &Palette, draft: &CompareDraft) -> El {
    let selector = |from: bool, label: String| {
        let (key, title) = if from {
            ("compare-from", "From")
        } else {
            ("compare-to", "To")
        };
        let active = draft.picker.as_ref().is_some_and(|(side, _)| *side == from);
        col()
            .w(234.)
            .gap(5.)
            .child(text(title).font(small(state)).color(p.muted))
            .child(
                button(key, &format!("{title}: {label}"), p)
                    .w_full()
                    .h(38.)
                    .px(12.)
                    .radius(10.)
                    .fill(if active { p.selection } else { p.field })
                    .help(label.clone())
                    .child(
                        text(label)
                            .font(strong(state))
                            .color(p.text)
                            .grow(1.)
                            .min_w(0.)
                            .truncate(),
                    )
                    .child(icon(&g::CHEVRON_DOWN, 14.).color(p.muted))
                    .on_press(move |s: &mut State| s.pick_compare_side(from)),
            )
    };
    let mut panel = col()
        .key("compare")
        .w(520.)
        .gap(12.)
        .child(text("Compare").font(heading(state)).color(p.text))
        .child(
            row()
                .gap(10.)
                .child(selector(true, draft.from.label()))
                .child(
                    col().pt(22.).child(
                        button("compare-swap", "Swap revisions", p)
                            .size(32., 32.)
                            .help("Swap revisions")
                            .child(text("⇄").font(heading(state)).color(p.accent))
                            .on_press(State::compare_swap),
                    ),
                )
                .child(selector(false, draft.to.label())),
        );
    if let Some((from, picker)) = &draft.picker {
        panel = panel.child(compare_choices(state, p, *from, picker));
    }
    let mut footer = row()
        .key(if draft.picker.is_some() {
            "compare-select-actions"
        } else {
            "compare-actions"
        })
        .w_full()
        .center_y()
        .gap(8.)
        .justify_end();
    if draft.from.is_commitish() && draft.to.is_commitish() {
        let checked = draft.mode == CompareMode::FromMergeBase;
        let mut check = row()
            .size(16., 16.)
            .center()
            .radius(4.)
            .border(1., p.border)
            .fill(p.field);
        if checked {
            check = check
                .fill(p.selection)
                .child(icon(&g::CHECK_SMALL, 14.).color(p.text));
        }
        footer = footer.child(
            row()
                .key("compare-ancestor")
                .center_y()
                .gap(7.)
                .grow(1.)
                .h(30.)
                .focusable(true)
                .role("checkbox")
                .checked(checked)
                .label("Compare from common ancestor")
                .cursor(rune::Cursor::Pointer)
                .on_press(move |s: &mut State| {
                    s.compare_set_mode(if checked {
                        CompareMode::Direct
                    } else {
                        CompareMode::FromMergeBase
                    })
                })
                .child(check)
                .child(
                    text("Compare from common ancestor")
                        .font(small(state))
                        .color(p.text),
                ),
        );
    }
    panel.child(
        footer
            .child(
                action_button("compare-run", "Compare", p, State::compare_submit).fill(p.selection),
            )
            .child(action_button(
                "compare-close",
                "Cancel",
                p,
                State::close_overlay,
            )),
    )
}

fn compare_choices(state: &State, p: &Palette, from: bool, picker: &RevisionPicker) -> El {
    let hint = "Search branches, tags and recent commits";
    let query = rune::text_input(&picker.query, ui_font(state))
        .key("compare-query")
        .autofocus()
        .label(hint)
        .placeholder(hint, p.muted)
        .w_full()
        .h(32.)
        .pt(8.)
        .px(10.)
        .radius(8.)
        .fill(p.field)
        .color(p.text)
        .on_edit(|s: &mut State| {
            let Some(CompareDraft {
                picker: Some((_, picker)),
                ..
            }) = s.compare_draft_mut()
            else {
                unreachable!("the search field belongs to an open Compare picker");
            };
            &mut picker.query
        });
    let selected = state.compare_draft().and_then(|draft| {
        if from {
            draft.from.endpoint()
        } else {
            draft.to.endpoint()
        }
    });
    let search = picker.query.text.trim().to_lowercase();
    let mut entries = Vec::new();
    let mut add = |end: Endpoint, kind: &'static str, name: String| {
        if search.is_empty()
            || kind.to_lowercase().contains(&search)
            || name.to_lowercase().contains(&search)
        {
            entries.push((end, kind, name));
        }
    };
    for end in [
        Endpoint::Worktree,
        Endpoint::Index,
        Endpoint::Head,
        Endpoint::Empty,
    ] {
        let label = endpoint_label(&end);
        add(end, "", label);
    }
    for (end, _) in &picker.choices {
        let kind = if matches!(end, Endpoint::Branch(_)) {
            "Branch"
        } else {
            "Tag"
        };
        add(end.clone(), kind, endpoint_label(end));
    }
    if let Some(page) = state.history_for_active() {
        for info in page.commits.iter().take(12) {
            let end = Endpoint::Commit(info.id);
            let short = endpoint_label(&end);
            add(end, "Commit", format!("{short}  {}", info.summary));
        }
    }
    let unique = match entries.as_slice() {
        [(end, _, _)] => Some(end.clone()),
        _ => None,
    };
    let mut list = col()
        .key("compare-choices")
        .w_full()
        .h(160.)
        .scroll(ScrollSpec::default());
    if entries.is_empty() {
        list = list.child(
            text(if picker.hash_len.is_none() {
                "Loading…"
            } else {
                "No matching revisions"
            })
            .font(small(state))
            .color(p.muted),
        );
    } else {
        let entries = std::rc::Rc::new(entries);
        let keys = entries.clone();
        let colors = *p;
        list = list.child(
            col()
                .key(if from { "from-rows" } else { "to-rows" })
                .w_full()
                .growth(rune::GrowthSpec::default())
                .virtual_rows(
                    entries.len(),
                    REVISION_ROW,
                    move |_: &State, i| format!("compare-choice-{:?}", keys[i].0).into(),
                    move |s: &State, i| {
                        let (end, kind, label) = entries[i].clone();
                        let checked = selected.as_ref() == Some(&end);
                        row()
                            .checked(checked)
                            .child(icon(&g::CHECK_SMALL, 14.).color(if checked {
                                colors.accent
                            } else {
                                rune::Color::TRANSPARENT
                            }))
                            .w_full()
                            .h(REVISION_ROW)
                            .px(10.)
                            .gap(10.)
                            .center_y()
                            .radius(7.)
                            .cursor(rune::Cursor::Pointer)
                            .hover(colors.selection)
                            .focusable(true)
                            .role("button")
                            .label(format!("{kind} {label}"))
                            .on_press(move |s: &mut State| s.choose_compare_endpoint(&end))
                            .child(
                                text(label)
                                    .font(ui_font(s))
                                    .color(colors.text)
                                    .grow(1.)
                                    .min_w(0.)
                                    .truncate(),
                            )
                            .child(text(kind).font(small(s)).color(colors.muted))
                    },
                ),
        );
    }
    col()
        .w_full()
        .gap(4.)
        .child(query.on_submit(move |s: &mut State, _| {
            if let Some(end) = &unique {
                s.choose_compare_endpoint(end);
            }
        }))
        .child(list)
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

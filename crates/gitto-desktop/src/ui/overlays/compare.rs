use crate::app::{CompareDraft, RevisionPicker, State, endpoint_label};
use crate::ui::theme::{Palette, heading, small, strong, ui_font};
use crate::ui::widgets::{action_button, button};
use gitto_core::{CompareMode, Endpoint};
use rune::{El, ScrollSpec, col, icon, row, text};
use rune_kit::glyphs as g;

pub(super) fn compare_panel(state: &State, p: &Palette, draft: &CompareDraft) -> El {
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
        panel = panel.child(choices(state, p, *from, picker));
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

fn choices(state: &State, p: &Palette, from: bool, picker: &RevisionPicker) -> El {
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
                    super::REVISION_ROW,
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
                            .h(super::REVISION_ROW)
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

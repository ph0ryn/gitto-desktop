//! The Commits pane.

use rune::{Color, El, ScrollSpec, col, el, icon, row, text};
use rune_kit::glyphs as g;

use crate::app::State;
use crate::settings::COMMITS_WIDTH;
use gitto_core::ViewRequest;

use super::super::theme::{Palette, small, strong, ui_font};
use super::super::widgets::{
    button, context_menu, context_target_wash, filter_input, filter_toolbar, pane_header,
};

/// Funnel glyph for the scope toggle (the kit glyphs have no filter icon).
static FILTER_ICON: rune::Icon = rune::Icon {
    name: "gitto-filter",
    view: 16.0,
    body: r#"<path d="M2.5 3h11l-4.25 4.75V13l-2.5-1.5V7.75Z" stroke="currentColor" stroke-linejoin="round"/>"#,
};

/// Tooltip and accessible name of the scope toggle.
const SCOPE_HELP: &str = "Show only commits touching the currently open file";

const COMMIT_ROW: f32 = 82.;

pub(in crate::ui) fn commits_pane(state: &State, p: &Palette) -> El {
    let mut pane = col()
        .key("commits-pane")
        .w(COMMITS_WIDTH)
        .h_full()
        .px(8.)
        .pb(8.)
        .fill(p.side)
        .gap(3.);
    let commits = state.commits();
    // The header count is the exact total for the endpoint and path, not
    // the loaded rows; the text filter below only narrows the displayed
    // rows, as in the Files pane.
    let header = pane_header(state, p, "Commits", state.commit_count());
    pane = pane.child(header);
    let mut toolbar = filter_toolbar(
        "commits-toolbar",
        p,
        filter_input(
            state,
            p,
            "commit-filter",
            "Filter commits",
            &state.commit_filter,
            |s: &mut State| &mut s.commit_filter,
        ),
    );
    // Scope toggle: while on, history is narrowed to the selected file
    // (`commit_for_file`, resolved in `app.rs`). With no file selected,
    // toggling only flips the flag and the list stays unfiltered, as
    // before; the icon button looks the same either way.
    toolbar = toolbar.child(
        button("commit-scope", SCOPE_HELP, p)
            .size(28., 28.)
            .fill(if state.commit_for_file {
                p.selection
            } else {
                p.control
            })
            .checked(state.commit_for_file)
            .help(SCOPE_HELP)
            .on_press(|s: &mut State| s.set_commit_for_file(!s.commit_for_file))
            .child(icon(&FILTER_ICON, 16.).color(if state.commit_for_file {
                p.accent
            } else {
                p.muted
            })),
    );
    pane = pane.child(toolbar);
    let query = state.commit_filter.text.to_lowercase();
    let working = matches!(
        state.tabs.active_tab().map(|tab| &tab.point().request),
        Some(ViewRequest::WorkingTree)
    );
    // One wall-clock sample per frame: the relative times below are all
    // computed against it instead of one `SystemTime::now()` per visible
    // row.
    let now = now_secs();
    pane = pane.child(
        row()
            .key("back-to-work")
            .radius(11.)
            .w_full()
            .h(38.)
            .px(9.)
            .gap(8.)
            .center_y()
            .focusable(true)
            .cursor(rune::Cursor::Pointer)
            .role("button")
            .label("Working Tree")
            .checked(working)
            .fill(if working {
                p.selection
            } else {
                Color::TRANSPARENT
            })
            .hover(p.hover)
            .on_press(|s: &mut State| s.select_commit(None))
            .child(icon(&g::FOLDER_OPEN, 16.).color(if working { p.accent } else { p.muted }))
            .child(text("Working Tree").font(strong(state)).color(p.text)),
    );
    // Filter before building: the query match runs on the history's own
    // `CommitInfo` refs, and only matching commits pay for the `to_hex`
    // and the summary/author clones below (`CommitRow`).
    let filtered: Vec<CommitRow> = commits
        .iter()
        .filter(|commit| {
            query.is_empty()
                || commit.summary.to_lowercase().contains(&query)
                || commit.author_name.to_lowercase().contains(&query)
        })
        .map(|commit| CommitRow {
            oid: commit.id.to_hex(),
            summary: commit.summary.clone(),
            author: commit.author_name.clone(),
            time: commit.authored_at,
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
    // The load-more button is one extra virtual row below the last commit
    // row: the growth stack must stay the scroll viewport's only child, so
    // a sibling below it would overlap its rows. As a row it keeps the
    // shown rows, selection and scroll position when a page appends, and
    // it vanishes on the last page (`next_offset` is `None`).
    let has_more = state
        .history_for_active()
        .is_some_and(|page| page.next_offset.is_some());
    let loading = state
        .tabs
        .active()
        .and_then(|id| state.views.get(&id))
        .is_some_and(|data| data.history_loading);
    let filtered = std::rc::Rc::new(filtered);
    let rows_for_key = filtered.clone();
    let filtered_len = filtered.len();
    let row_count = filtered_len + usize::from(has_more);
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
                row_count,
                COMMIT_ROW,
                move |_: &State, i| {
                    if i < filtered_len {
                        format!("commit-row-{}", rows_for_key[i].oid).into()
                    } else {
                        "commit-load-more".into()
                    }
                },
                move |state: &State, i| {
                    let Some(CommitRow {
                        oid,
                        summary,
                        author,
                        time,
                    }) = filtered.get(i).cloned()
                    else {
                        if has_more && i == filtered_len {
                            let label = if loading { "Loading…" } else { "Load more" };
                            return row()
                                .key("commit-load-more-button")
                                .w_full()
                                .h(COMMIT_ROW)
                                .px(9.)
                                .center_y()
                                .child(
                                    button("commit-load-more-btn", label, &p2)
                                        .w_full()
                                        .h(34.)
                                        .on_press(|s: &mut State| s.load_more_history())
                                        .child(text(label).font(ui_font(state)).color(p2.text)),
                                );
                        }
                        return el();
                    };
                    let selected = selected_commit.as_ref() == Some(&oid);
                    // While this row's context menu is open, keep its hover
                    // highlight (see `context_target_wash`).
                    let is_target = state
                        .commit_context
                        .as_ref()
                        .is_some_and(|(target, _)| target == &oid);
                    // A secondary press opens the row's context menu without
                    // selecting it, the same rule the File Tree and tab strip
                    // follow. `oid` here is the full hex (`commit.id.to_hex()`
                    // in `commits_pane`), never the truncated display form.
                    let menu_oid = oid.clone();
                    let short_id = oid[..8].to_owned();
                    let meta = format!("{}  ·  {}", author, relative_time_at(time, now));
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
                    let mut item = row()
                        .w_full()
                        .h(COMMIT_ROW)
                        .px(9.)
                        .gap(9.)
                        .center_y()
                        .focusable(true)
                        .radius(10.)
                        .cursor(rune::Cursor::Pointer)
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
                        .hover(p2.hover)
                        .on_secondary_press(move |s: &mut State, press, _| {
                            s.tab_context = None;
                            s.tree_context = None;
                            s.commit_context = Some((menu_oid.clone(), press));
                        })
                        .on_press(move |s: &mut State| s.select_commit_index(Some(&oid)));
                    // Always mounted; `is_target` only toggles its fill
                    // (see `context_target_wash`).
                    item = item.child(context_target_wash(
                        "commit-context-target",
                        &p2,
                        10.,
                        is_target,
                    ));
                    item.child(marker).child(
                        col()
                            .grow(1.)
                            .shrink()
                            .min_w(0.)
                            .gap(7.)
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
                                row()
                                    .w_full()
                                    .gap(8.)
                                    .center_y()
                                    .child(text(short_id).font(small(state)).color(p2.accent))
                                    .child(
                                        text(meta)
                                            .font(small(state))
                                            .color(p2.muted)
                                            .grow(1.)
                                            .min_w(0.)
                                            .truncate(),
                                    ),
                            ),
                    )
                },
            ),
    );
    pane = pane.child(list);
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

/// The context menu for a Commits row, built and dismissed exactly like
/// the File Tree's (`files::tree_context_menu`): it opens at the press
/// point, an outside click or Esc closes it through `on_close`, and
/// choosing an item copies and closes. The Working Tree pseudo-row has no
/// hash and deliberately gets no secondary-press handler, so it shows no
/// menu at all.
pub(in crate::ui) fn commit_context_menu(state: &State, p: &Palette, layer: &mut Vec<El>) {
    if let Some((oid, press)) = &state.commit_context {
        let sha = oid.clone();
        let menu = rune_kit::context_menu("commit-actions", el(), Some(*press))
            .item(
                rune_kit::MenuItem::new("Copy SHA")
                    .icon(&g::COPY)
                    .key("commit-copy-sha")
                    .on_select_tx(move |s: &mut State, tx: &mut rune::Tx| {
                        s.commit_context = None;
                        tx.copy(sha.clone());
                    }),
            )
            .on_close(|s: &mut State| s.commit_context = None);
        context_menu(layer, p, menu);
    }
}

/// The one-argument form the unit test drives (`ui/tests.rs`); the pane
/// computes against its frame's own sample (`relative_time_at`).
#[cfg(test)]
pub(in crate::ui) fn relative_time(at: i64) -> String {
    relative_time_at(at, now_secs())
}

/// The wall-clock seconds relative times are computed against, sampled once
/// per frame (`now_secs` in `commits_pane`).
fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

/// The relative age of `at`, as of the frame's own `now` sample.
fn relative_time_at(at: i64, now: i64) -> String {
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

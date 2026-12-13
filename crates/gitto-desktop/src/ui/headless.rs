use super::*;
use crate::app::{Overlay, Shared, State};
use crate::load::Selection;
use crate::session::SourceMode;
use crate::session::ViewPoint;
use crate::settings::{DiffLayout, Transparency};
use gitto_core::ViewRequest;
use rune::prefs::Prefs;
use rune::{Env, Key, KeyEvent, Mods, Runtime};
use rune_kit::diff::DiffMode;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;

/// A 1×1 transparent PNG, enough for the image pipeline.
const PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4,
    0x89, 0x00, 0x00, 0x00, 0x0a, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0d, 0x0a, 0x2d, 0xb4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae,
    0x42, 0x60, 0x82,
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
    loaded_state_with_texts(image, single, "one\ntwo\n", "one\ntwo\nthree\n")
}

fn loaded_state_with_texts(
    image: bool,
    single: bool,
    committed: &str,
    working: &str,
) -> (State, u64, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::write(root.join("a.txt"), committed).unwrap();
    git(root, &["init", "-q"]);
    git(root, &["add", "a.txt"]);
    git(root, &["commit", "-qm", "first"]);
    std::fs::write(root.join("a.txt"), working).unwrap();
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
    let (x, y) = rt.find("change-Single-src/ui/list.rs").unwrap();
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
    let (x, y) = rt.find("change-Single-src/ui/list.rs").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.06);
    assert_eq!(
        rt.state.tabs.active_tab().unwrap().point().mode,
        SourceMode::Diff
    );
}

#[test]
fn each_pane_owns_its_footer_toggle() {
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
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    for (key, pane) in [
        ("status-toggle-files", "files-pane"),
        ("status-toggle-changes", "changes-pane"),
        ("status-toggle-commits", "commits-pane"),
    ] {
        let dock = pane.replace("-pane", "-dock");
        for round in 0..2 {
            let (x, y) = rt.find(key).expect("the footer toggle draws");
            assert!(y > 700.0, "{key} should sit in the footer, at y={y}");
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            for _ in 0..40 {
                rt.frame(1.0 / 60.0);
            }
            let (rect, _) = rt.presented(&dock).unwrap();
            if round == 0 {
                assert!(rect[2] < 1.5, "{dock} folded to {rect:?}, want width 0");
            } else {
                assert!(rect[2] > 100.0, "{dock} reopened to {rect:?}");
            }
        }
        assert!(rt.find(pane).is_some());
    }
    // Focus Mode still rides on the content header button.
    for _ in 0..2 {
        let (x, y) = rt.find("toggle-focus").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        for _ in 0..40 {
            rt.frame(1.0 / 60.0);
        }
    }
    assert!(rt.find("content-pane").is_some());
    let (rect, _) = rt.presented("files-dock").unwrap();
    assert!(rect[2] > 100.0, "files-dock restored after focus: {rect:?}");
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
        "status-toggle-changes",
        "status-toggle-commits",
        "status-toggle-files",
        "status-toggle-files",
        "toggle-focus",
        "toggle-focus",
    ] {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
        assert!(x > 0.0 && x < 930.0);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
    }
    for _ in 0..40 {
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
fn toasts_float_above_the_footer_and_close_early() {
    let mut state = state_with_tabs();
    state.notify_error("boom");
    state.notify_info("note");
    state.notify_error(
        "gitto was not found next to the app: \
         /Users/someone/orca/workspaces/gitto-desktop/ui-toast/target/debug/gitto",
    );
    let mut rt = Runtime::new(
        state,
        view,
        (1200.0, 800.0),
        Env {
            system_dark: false,
            scale: 1.,
        },
    );
    rt.frame(0.);
    assert!(rt.find("statusbar").is_some(), "the footer itself stays");
    let (_, error_y) = rt.find("toast-1").expect("the error toast draws");
    let (_, info_y) = rt.find("toast-2").expect("the info toast draws");
    assert!(
        info_y < 800.0 - 26.0 && error_y < info_y,
        "toasts stack above the footer, newest nearest the bottom: {error_y} {info_y}"
    );
    assert!(rt.find("toast-searching").is_none());
    // A long unbroken path wraps inside the card instead of pushing it
    // off the window's right edge.
    let (rect, _) = rt.presented("toast-3").expect("the long error toast");
    assert!(
        rect[2] <= 430.0 && rect[0] + rect[2] <= 1200.0 - 8.0 && rect[3] > 40.0,
        "the long toast stays on-window and wraps: {rect:?}"
    );

    // Searching… is state-bound: present exactly while a search is
    // pending, a single instance above the event toasts, with no timer
    // or close button of its own.
    rt.state.search_mut().query.text = "disk".into();
    rt.state.run_search();
    rt.frame(1.0 / 60.0);
    let (_, searching_y) = rt.find("toast-searching").expect("the searching toast");
    assert!(
        searching_y < error_y,
        "searching sits above the event toasts"
    );
    assert!(rt.find("toast-close-searching").is_none());
    // The outcome lands instantly: landing results ends the pending
    // state (apply_search pairing it with the result toast is covered
    // by the app unit test). Idle frames do not recommit the view on
    // a bare state change, so drive the commit through a handler (in
    // the app, `poll` reporting the change does this): dismissing the
    // info toast commits a tree with neither it nor Searching… in it.
    rt.state.search_mut().results = Some(gitto_core::SearchResults {
        hits: vec![],
        truncated: false,
    });
    let (x, y) = rt.find("toast-close-2").expect("the info close button");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    assert!(
        rt.find("toast-searching").is_none(),
        "the outcome removes it"
    );
    assert!(rt.find("toast-2").is_none());
    assert!(rt.find("toast-1").is_some(), "the error toast is untouched");

    // The close button dismisses the error toast early.
    let (x, y) = rt.find("toast-close-1").expect("the error close button");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    assert!(rt.find("toast-1").is_none());
}

#[test]
fn secondary_click_on_a_tree_row_copies_its_relative_and_absolute_path() {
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
    state.views.get_mut(&id).unwrap().view = Some(data);
    let worktree = dir.path().to_path_buf();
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
    let selection_before = rt.state.active_selection().cloned();
    let settle = |rt: &mut Runtime<State>| {
        for _ in 0..20 {
            rt.frame(1. / 60.);
        }
    };
    let secondary_click = |rt: &mut Runtime<State>, key: &str| {
        let (x, y) = rt.find(key).expect("tree row");
        rt.secondary_down(x, y);
        rt.secondary_up(x, y);
        settle(rt);
    };
    let choose = |rt: &mut Runtime<State>, key: &str| {
        let (x, y) = rt.find(key).expect("context menu action");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1. / 60.);
    };

    settle(&mut rt);
    // A folder row: the relative copy is the folder's own path, and the
    // right-click does not change the current selection.
    secondary_click(&mut rt, "tree-src");
    assert!(
        rt.presented("tree-copy-relative").unwrap().0[3] >= 34.,
        "menu targets should match the tree row height"
    );
    assert_eq!(
        rt.state.active_selection().cloned(),
        selection_before,
        "a secondary click does not select the row"
    );
    // While the menu is open the target row keeps its hover highlight,
    // even once the pointer has moved onto the menu itself.
    assert_wash_covers(&rt, "tree-context-target", "tree-src");
    let (mx, my) = rt.find("tree-copy-relative").expect("menu item");
    rt.pointer_move(mx, my);
    settle(&mut rt);
    assert_wash_covers(&rt, "tree-context-target", "tree-src");
    choose(&mut rt, "tree-copy-relative");
    let copied = rt
        .take_copy_request()
        .expect("relative path copy request")
        .content()
        .text()
        .to_owned();
    assert_eq!(copied, "src");
    assert!(rt.state.tree_context.is_none(), "choosing closes the menu");
    settle(&mut rt);
    assert!(
        wash_alpha(&rt, "tree-context-target") < 0.01,
        "closing the menu hands the row back to plain hover"
    );

    // Expand down to the file, then copy its absolute path.
    for key in ["tree-src", "tree-src/ui"] {
        let (x, y) = rt.find(key).expect("folder row");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        settle(&mut rt);
    }
    secondary_click(&mut rt, "tree-src/ui/list.rs");
    choose(&mut rt, "tree-copy-absolute");
    let copied = rt
        .take_copy_request()
        .expect("absolute path copy request")
        .content()
        .text()
        .to_owned();
    assert_eq!(
        copied,
        worktree.join("src/ui/list.rs").display().to_string()
    );
    assert!(rt.state.tree_context.is_none(), "choosing closes the menu");

    // The file's relative copy, for completeness.
    secondary_click(&mut rt, "tree-src/ui/list.rs");
    choose(&mut rt, "tree-copy-relative");
    let copied = rt
        .take_copy_request()
        .expect("relative path copy request")
        .content()
        .text()
        .to_owned();
    assert_eq!(copied, "src/ui/list.rs");
}

#[test]
fn secondary_click_on_a_commit_row_copies_its_full_sha() {
    let (mut state, id, dir) = loaded_state(false, false);
    let page = gitto_core::Repository::discover(dir.path())
        .unwrap()
        .history(
            &gitto_core::HistoryRequest::default(),
            &gitto_core::ReadOptions::default(),
        )
        .unwrap();
    assert_eq!(page.commits.len(), 1, "the fixture makes one commit");
    let expected = page.commits[0].id.to_hex();
    // Cross-check against system Git: the copied value must be HEAD's
    // complete OID, not the 8-character display form.
    let git_head = String::from_utf8(
        std::process::Command::new("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(dir.path())
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(expected, git_head.trim(), "fixture OID matches git HEAD");
    assert_eq!(
        expected.len(),
        40,
        "a SHA-1 repo's full OID is 40 hex chars"
    );
    state.history.insert(id, page);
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
    for _ in 0..20 {
        rt.frame(1. / 60.);
    }
    assert!(rt.find("commits-pane").is_some(), "the Commits pane draws");
    let key = format!("commit-row-{expected}");
    assert!(rt.find(&key).is_some(), "the commit row draws");

    // The Working Tree pseudo-row has no hash: right-clicking it opens no
    // menu.
    let (x, y) = rt.find("back-to-work").expect("the Working Tree row");
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    for _ in 0..20 {
        rt.frame(1. / 60.);
    }
    assert!(
        rt.state.commit_context.is_none(),
        "the Working Tree row shows no Copy SHA menu"
    );
    assert!(rt.find("commit-copy-sha").is_none());

    // A commit row: the right-click opens the menu without selecting the
    // commit (still on Working Tree), and choosing Copy SHA copies the
    // full OID and closes the menu.
    let (x, y) = rt.find(&key).expect("the commit row");
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    for _ in 0..20 {
        rt.frame(1. / 60.);
    }
    assert!(
        matches!(
            rt.state.tabs.active_tab().map(|tab| &tab.point().request),
            Some(ViewRequest::WorkingTree)
        ),
        "a secondary click does not select the commit"
    );
    assert!(rt.state.commit_context.is_some(), "the menu opened");
    // The target commit row keeps its hover highlight while the menu is
    // open, including after the pointer moves onto the menu.
    assert_wash_covers(&rt, "commit-context-target", &key);
    let (mx, my) = rt.find("commit-copy-sha").expect("Copy SHA item");
    rt.pointer_move(mx, my);
    for _ in 0..20 {
        rt.frame(1.0 / 60.0);
    }
    assert_wash_covers(&rt, "commit-context-target", &key);
    let (x, y) = rt.find("commit-copy-sha").expect("Copy SHA item");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1. / 60.);
    let copied = rt
        .take_copy_request()
        .expect("SHA copy request")
        .content()
        .text()
        .to_owned();
    assert_eq!(copied, expected, "the full OID, not the short display form");
    assert_eq!(copied.len(), 40);
    assert!(
        rt.state.commit_context.is_none(),
        "choosing closes the menu"
    );
    for _ in 0..20 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        wash_alpha(&rt, "commit-context-target") < 0.01,
        "closing the menu hands the row back to plain hover"
    );
    assert!(
        matches!(
            rt.state.tabs.active_tab().map(|tab| &tab.point().request),
            Some(ViewRequest::WorkingTree)
        ),
        "choosing Copy SHA does not select the commit either"
    );
}

#[test]
fn load_more_button_sits_below_the_last_row_and_hides_on_the_last_page() {
    let (mut state, id, dir) = loaded_state(false, false);
    git(dir.path(), &["commit", "--allow-empty", "-qm", "second"]);
    let page = gitto_core::Repository::discover(dir.path())
        .unwrap()
        .history(
            &gitto_core::HistoryRequest::default(),
            &gitto_core::ReadOptions::default(),
        )
        .unwrap();
    let commit = page.commits[0].clone();
    let key = format!("commit-row-{}", commit.id.to_hex());
    let appended = format!("commit-row-{}", page.commits[1].id.to_hex());
    // One row loaded of a two-commit total, with a next page pending.
    state.history.insert(
        id,
        gitto_core::HistoryPage {
            commits: vec![commit.clone()],
            next_offset: Some(1),
            total: 2,
        },
    );
    assert_eq!(state.commit_count(), 2);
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
    for _ in 0..20 {
        rt.frame(1. / 60.);
    }
    let (_, row_y) = rt.find(&key).expect("the loaded commit row");
    let (_, button_y) = rt
        .find("commit-load-more")
        .expect("the load-more button below the last row");
    assert!(button_y > row_y, "the button hangs below the last row");

    let (click_x, click_y) = rt
        .find("commit-load-more-btn")
        .expect("the load-more button itself");
    rt.pointer_down(click_x, click_y);
    rt.pointer_up(click_x, click_y);
    rt.frame(1. / 60.);
    assert!(
        rt.state.views.get(&id).unwrap().history_loading,
        "pressing the button requests the next page"
    );

    // The last page arrives appended, with no next page left. A fresh
    // Runtime over the same state draws it from scratch.
    let mut state = rt.state;
    state.views.get_mut(&id).unwrap().history_loading = false;
    state.history.insert(
        id,
        gitto_core::HistoryPage {
            commits: page.commits,
            next_offset: None,
            total: 2,
        },
    );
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
    for _ in 0..20 {
        rt.frame(1. / 60.);
    }
    assert!(rt.find(&appended).is_some(), "the appended row draws");
    assert!(
        rt.find("commit-load-more").is_none(),
        "no button on the last page"
    );
}

#[test]
fn clicking_a_pin_selects_it() {
    let mut state = state_with_tabs();
    state.toggle_pin(1);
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
fn legacy_settings_keep_panes_without_tab_strips() {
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

    assert!(rt.find("rail").is_none());
    assert!(rt.find("t-2").is_none());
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
    // The query grows to fill the bar, so the count and controls keep one
    // row instead of the placeholder crushing them into a narrow column.
    let (bar, _) = rt.presented("find-bar").unwrap();
    assert!(
        (bar[3] - 38.).abs() < 1.,
        "the find bar hugs its content at SUBROW height: {bar:?}"
    );
    let mut right = bar[0];
    for key in [
        "find-query",
        "find-count",
        "find-prev",
        "find-next",
        "find-close",
    ] {
        let (rect, _) = rt.presented(key).unwrap();
        assert!(
            rect[2] > 0. && rect[0] >= right - 1.,
            "{key} follows the previous item without overlap: {rect:?} after {right}"
        );
        assert!(
            rect[1] < bar[1] + bar[3] && rect[1] + rect[3] > bar[1],
            "{key} stays on the find-bar row: {rect:?} in {bar:?}"
        );
        // Every child sits centred on the bar's midline, not at its top
        // edge. (The harness exposes element boxes, not glyphs; the query
        // field's internal text centring is covered by the real-window
        // screenshot check.)
        let delta = (rect[1] + rect[3] / 2.) - (bar[1] + bar[3] / 2.);
        assert!(
            delta.abs() < 2.,
            "{key} is centred in the find bar: {rect:?} in {bar:?} (delta {delta})"
        );
        right = rect[0] + rect[2];
    }
    let (query, _) = rt.presented("find-query").unwrap();
    assert!(
        query[2] >= 150.,
        "the find query has a usable width: {query:?}"
    );
}

#[test]
fn the_pane_filters_sit_centred_in_their_toolbars() {
    let (state, _id, _dir) = loaded_state(false, false);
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
    for (toolbar_key, filter_key) in [
        ("files-toolbar", "tree-filter"),
        ("commits-toolbar", "commit-filter"),
    ] {
        let (toolbar, _) = rt
            .presented(toolbar_key)
            .unwrap_or_else(|| panic!("{toolbar_key} draws"));
        assert!(
            (toolbar[3] - 38.).abs() < 1.,
            "{toolbar_key} hugs its content at SUBROW height: {toolbar:?}"
        );
        let (field, _) = rt.presented(filter_key).unwrap();
        // The 7pt top padding in `filter_input` was measured for this h30
        // field; changing the height without it would re-shift the glyphs.
        assert!(
            (field[3] - 30.).abs() < 1.,
            "{filter_key} keeps the h30 field: {field:?}"
        );
        // The box sits centred in the toolbar. (The harness exposes element
        // boxes, not glyphs; the glyphs' centring inside the box is covered
        // by the screenshot check, as for the find query.)
        let delta = (field[1] + field[3] / 2.) - (toolbar[1] + toolbar[3] / 2.);
        assert!(
            delta.abs() < 2.,
            "{filter_key} is centred in its toolbar: {field:?} in {toolbar:?} (delta {delta})"
        );
    }
}

#[test]
fn the_search_query_keeps_the_h32_field_its_top_padding_was_measured_for() {
    let rt = overlay_runtime(State::open_search);
    let (field, _) = rt.presented("search-query").expect("the search query");
    // The 8pt top padding in `search_panel` was measured for this h32
    // field at the default 13pt UI font; changing the height without
    // it would re-shift the glyphs to the top of the box.
    assert!(
        (field[3] - 32.).abs() < 1.,
        "search-query keeps the h32 field: {field:?}"
    );
    assert!(
        (field[2] - 660.).abs() < 1.,
        "search-query spans the panel width: {field:?}"
    );
    // The box sits inside the panel. (The harness exposes element
    // boxes, not glyphs; the glyphs' centring inside the box is
    // covered by the screenshot check, as for the pane filters.)
    let (panel, _) = rt.presented("search").expect("the search panel");
    assert!(
        field[0] >= panel[0] - 1.
            && field[0] + field[2] <= panel[0] + panel[2] + 1.
            && field[1] >= panel[1] - 1.
            && field[1] + field[3] <= panel[1] + panel[3] + 1.,
        "search-query sits inside the panel: {field:?} in {panel:?}"
    );
}

#[test]
fn the_other_overlay_queries_keep_the_fields_their_top_padding_was_measured_for() {
    // The 8pt top padding in `new_tab_panel` was measured for this h32
    // field at the default 13pt UI font (the same baseline offset as
    // the search query); changing the height without it would
    // re-shift the glyphs to the top of the box.
    let rt = overlay_runtime(State::open_new_tab_overlay);
    let (field, _) = rt.presented("new-tab-query").expect("the new tab query");
    assert!(
        (field[3] - 32.).abs() < 1.,
        "new-tab-query keeps the h32 field: {field:?}"
    );
    // The 8pt top padding in `revisions_panel` was measured for this
    // h32 field at the default 13pt UI font.
    let rt = overlay_runtime(State::open_revisions);
    let (field, _) = rt.presented("revision-query").expect("the revision query");
    assert!(
        (field[3] - 32.).abs() < 1. && (field[2] - 520.).abs() < 1.,
        "revision-query keeps the h32/520 field: {field:?}"
    );
    let mut rt = overlay_runtime(State::open_compare);
    for key in ["compare-from", "compare-to"] {
        let (x, y) = rt.find(key).unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1. / 60.);
        let (field, _) = rt
            .presented("compare-query")
            .expect("search the selected endpoint");
        assert!((field[3] - 32.).abs() < 1.);
    }
}

#[test]
fn the_mode_button_and_floating_diff_tools_switch_the_content() {
    // A single file is open: the Diff button belongs to that file's view.
    let (state, _id, _dir) = loaded_state(false, true);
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
    // No Diff/File segment and no "File" button: one button, always
    // labeled "Diff" (highlighted while the diff shows).
    assert!(rt.find("segment-diff").is_none());
    assert!(rt.find("segment-file").is_none());
    assert!(rt.find("mode-diff").is_some());
    assert!(rt.find("mode-file").is_none());
    // Only the Unified/Split switch floats over the diff, both layouts
    // shown side by side; wrap lives in Settings, and neither switch
    // stays in the status bar.
    assert!(rt.find("diff-tools-unified").is_some());
    assert!(rt.find("diff-tools-split").is_some());
    assert!(rt.find("diff-tools-wrap").is_none());
    assert!(rt.find("diff-layout").is_none());
    assert!(rt.find("wrap-lines").is_none());
    let (tools, _) = rt.presented("diff-tools").unwrap();
    assert!(
        tools[1] + tools[3] > 700.0,
        "the switch hugs the bottom of the content: {tools:?}"
    );

    let (x, y) = rt.find("diff-tools-split").expect("the Split segment");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.settings.diff_layout, DiffLayout::Split);

    let (x, y) = rt.find("diff-tools-unified").expect("the Unified segment");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.settings.diff_layout, DiffLayout::Unified);

    let (x, y) = rt.find("mode-diff").expect("the Diff button");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    assert_eq!(
        rt.state.tabs.active_tab().unwrap().point().mode,
        SourceMode::File
    );
    assert!(
        rt.find("diff-tools-unified").is_none(),
        "the switch leaves with the diff"
    );
    assert!(
        rt.find("mode-diff").is_some(),
        "the button stays, unhighlighted, in the File view"
    );
    assert!(rt.find("mode-file").is_none());
}

#[test]
fn the_diff_tools_have_one_pill_that_slides_behind_the_active_segment() {
    // One pill (the indicator) sits behind the active segment in both
    // themes; the inactive segment carries no fill of its own, and the
    // pill travels between the segments instead of jumping.
    for system_dark in [false, true] {
        let (state, _id, _dir) = loaded_state(false, true);
        let mut rt = Runtime::new(
            state,
            view,
            (1200.0, 800.0),
            Env {
                system_dark,
                scale: 2.0,
            },
        );
        rt.frame(0.0);
        for _ in 0..120 {
            rt.frame(1.0 / 60.0);
        }
        let info = |rt: &Runtime<State>, key: &str| {
            rt.elements()
                .into_iter()
                .find(|element| element.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("{key} draws"))
        };
        let settle = |rt: &Runtime<State>, segment: &str| {
            let (pill, _) = rt
                .presented("diff-tools-indicator")
                .expect("the single indicator pill");
            let (seg, _) = rt.presented(segment).expect("the active segment");
            assert!(
                (pill[0] - seg[0]).abs() < 1.0
                    && (pill[1] - seg[1]).abs() < 1.0
                    && (pill[2] - seg[2]).abs() < 1.0
                    && (pill[3] - seg[3]).abs() < 1.0,
                "dark={system_dark}: the pill settles exactly behind {segment}: pill {pill:?} seg {seg:?}"
            );
            pill
        };
        let pills = rt
            .elements()
            .iter()
            .filter(|element| element.key.as_deref() == Some("diff-tools-indicator"))
            .count();
        assert_eq!(pills, 1, "dark={system_dark}: exactly one pill");
        let on_unified = settle(&rt, "diff-tools-unified");
        assert!(
            info(&rt, "diff-tools-split").fill.a < 0.01,
            "dark={system_dark}: the inactive Split segment has no pill fill"
        );
        assert!(
            info(&rt, "diff-tools-indicator").fill.a > 0.1,
            "dark={system_dark}: the pill itself is filled"
        );

        let (x, y) = rt.find("diff-tools-split").expect("the Split segment");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        let mut travelled = false;
        for _ in 0..120 {
            rt.frame(1.0 / 60.0);
            let (pill, _) = rt.presented("diff-tools-indicator").unwrap();
            if pill[0] > on_unified[0] + 1.0 && pill[0] < x - 1.0 {
                travelled = true;
            }
        }
        assert_eq!(rt.state.settings.diff_layout, DiffLayout::Split);
        assert!(
            travelled,
            "dark={system_dark}: the pill slides through intermediate positions instead of jumping"
        );
        settle(&rt, "diff-tools-split");
        assert!(
            info(&rt, "diff-tools-unified").fill.a < 0.01,
            "dark={system_dark}: the inactive Unified segment has no pill fill"
        );

        let (x, y) = rt.find("diff-tools-unified").expect("the Unified segment");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        for _ in 0..120 {
            rt.frame(1.0 / 60.0);
        }
        assert_eq!(rt.state.settings.diff_layout, DiffLayout::Unified);
        settle(&rt, "diff-tools-unified");
    }
}

#[test]
fn the_diff_button_stays_out_of_the_overview_and_sits_left_of_find() {
    // A single file is open: the Diff button draws, left of the find tool
    // in the Content header.
    let (state, _id, _dir) = loaded_state(false, true);
    let mut rt = Runtime::new(
        state,
        view,
        (1600.0, 800.0),
        Env {
            system_dark: false,
            scale: 1.,
        },
    );
    rt.frame(0.0);
    // The header's width gate reads the layout width, which the root's
    // layout callback publishes after the first frame.
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
    let (diff, _) = rt.presented("mode-diff").expect("the Diff button");
    let (find, _) = rt.presented("find-content").expect("the find tool");
    assert!(
        diff[0] + diff[2] <= find[0] + 1.,
        "the Diff button sits left of the find tool: {diff:?} vs {find:?}"
    );

    // The overview (no file selected) keeps the find tool but carries no
    // Diff button at all: it is not a resident control.
    let (state, _id, _dir) = loaded_state(false, false);
    let mut rt = Runtime::new(
        state,
        view,
        (1600.0, 800.0),
        Env {
            system_dark: false,
            scale: 1.,
        },
    );
    rt.frame(0.0);
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        rt.find("mode-diff").is_none(),
        "no Diff button in the overview"
    );
    assert!(rt.find("find-content").is_some(), "the find tool stays");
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
    let toolbar_fill = |rt: &Runtime<State>, key: &str| {
        rt.elements()
            .iter()
            .find(|el| el.key.as_deref() == Some(key))
            .unwrap()
            .fill
    };
    assert_eq!(
        toolbar_fill(&rt, "compare-open"),
        toolbar_fill(&rt, "search-open")
    );
    assert!(rt.find("compare").is_some());
    assert!(rt.find("compare-from").is_some());
    assert!(rt.find("compare-to").is_some());
    assert!(rt.find("compare-query").is_none());
    assert!(rt.find("compare-reason").is_none(), "the default is valid");
    let (x, y) = rt.find("compare-run").expect("the Compare button");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    assert!(matches!(rt.state.overlay, Overlay::None));
    assert_eq!(
        toolbar_fill(&rt, "compare-open"),
        toolbar_fill(&rt, "search-open")
    );
    assert!(rt.find("header-from").is_some());
    assert!(rt.find("header-to").is_some());
    assert!(matches!(
        rt.state.tabs.active_tab().unwrap().point().request,
        ViewRequest::Compare(_)
    ));
}

#[test]
fn the_compare_footer_buttons_do_not_overlap_and_clear_the_revision_picker() {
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
    let (x, y) = rt.find("compare-from").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1. / 60.);
    let (close, _) = rt.presented("compare-close").expect("Close");
    let (run, _) = rt.presented("compare-run").expect("Compare");
    assert!(
        run[0] + run[2] <= close[0] - 4.0,
        "Compare ends before Close starts, with a gap: {run:?} {close:?}"
    );
    assert!(
        (close[1] - run[1]).abs() < 0.5,
        "both actions share one row"
    );
    let (commits, _) = rt.presented("compare-choices").expect("revision choices");
    assert!(
        commits[1] + commits[3] <= close[1] - 4.0,
        "the footer clears the revision choices: {commits:?} {close:?}"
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
fn folding_a_pane_slides_without_flashing() {
    // Folding retargets the pane's slot width (to zero) and the
    // slot springs: the pane body keeps its full width, clipped by the slot,
    // Content slides to fill. Neighbours that end where
    // they started (Commits when Changes folds) must not move at all.
    let panes = ["files-pane", "content-pane", "changes-pane", "commits-pane"];
    for (key, dock, folded) in [
        ("status-toggle-changes", "changes-dock", "changes-pane"),
        ("status-toggle-files", "files-dock", "files-pane"),
        ("status-toggle-commits", "commits-dock", "commits-pane"),
    ] {
        let mut rt = Runtime::new(
            state_with_tabs(),
            view,
            (1470., 800.),
            Env {
                system_dark: false,
                scale: 1.,
            },
        );
        rt.frame(0.0);
        for _ in 0..10 {
            rt.frame(1.0 / 60.0);
        }
        let before: Vec<([f32; 4], f32)> = panes
            .iter()
            .map(|pane| rt.presented(pane).unwrap())
            .collect();
        let (bdock, _) = rt.presented(dock).unwrap();
        let mut saw_slide = false;
        for round in 0..2 {
            let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            for _ in 0..40 {
                rt.frame(1.0 / 60.0);
                for (name, (want, _)) in panes.iter().zip(&before) {
                    let (rect, opacity) = rt.presented(name).unwrap();
                    if *name == folded {
                        // The folding pane itself fades out at the tail of
                        // the slide (and back in on open); nothing else may.
                        assert!(
                            (rect[2] - want[2]).abs() < 0.5,
                            "{key}: {name} width {} squashed from {}",
                            rect[2],
                            want[2]
                        );
                    } else {
                        assert!(
                            (opacity - 1.0).abs() < 0.01,
                            "{key}: {name} opacity {opacity} during the slide"
                        );
                    }
                }
                if key == "status-toggle-changes" {
                    let (commits, _) = rt.presented("commits-pane").unwrap();
                    let want = before[3].0;
                    assert!(
                        (0..4).all(|i| (commits[i] - want[i]).abs() < 0.5),
                        "{key}: commits-pane drifted to {commits:?}, want {want:?}"
                    );
                }
                let (rect, _) = rt.presented(dock).unwrap();
                let lo = bdock[2].min(0.0);
                let hi = bdock[2].max(0.0);
                if rect[2] > lo + 20.0 && rect[2] < hi - 20.0 {
                    saw_slide = true;
                }
            }
            let (rect, _) = rt.presented(dock).unwrap();
            let want_w = if round == 0 { 0.0 } else { bdock[2] };
            assert!(
                (rect[2] - want_w).abs() < 1.5,
                "{key}: {dock} settled at {}, want {want_w}",
                rect[2]
            );
            let (_, folded_opacity) = rt.presented(folded).unwrap();
            let want_opacity = if round == 0 { 0.0 } else { 1.0 };
            assert!(
                (folded_opacity - want_opacity).abs() < 0.01,
                "{key}: {folded} settled opacity {folded_opacity}, want {want_opacity}"
            );
        }
        assert!(saw_slide, "{key}: {dock} never slid through its widths");
    }
}

#[test]
fn focus_toggle_is_icon_only_in_both_states() {
    let mut rt = Runtime::new(
        state_with_tabs(),
        view,
        (1470., 800.),
        Env {
            system_dark: false,
            scale: 1.,
        },
    );
    rt.frame(0.0);
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    // Collapsed: the expand icon tool, 28pt square like the other tools.
    assert!(
        rt.find_by_role("button", "Expand content").is_ok(),
        "collapsed: the button reads as Expand content"
    );
    let (rect, _) = rt.presented("toggle-focus").unwrap();
    assert!(
        (rect[2] - 28.0).abs() < 1.5,
        "collapsed: toggle-focus is icon-sized, got width {}",
        rect[2]
    );
    let (x, y) = rt.find("toggle-focus").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
    // Expanded: still the icon tool, now reading as the collapse action —
    // never the old "Restore panes" text button.
    assert!(
        rt.find_by_role("button", "Collapse content").is_ok(),
        "expanded: the button reads as Collapse content"
    );
    assert!(
        rt.find_all_by_role("button", "Restore panes").is_empty(),
        "expanded: no Restore panes text button remains"
    );
    assert!(
        rt.find_all_by_role("button", "Expand content").is_empty(),
        "expanded: the Expand content name is gone"
    );
    let (rect, _) = rt.presented("toggle-focus").unwrap();
    assert!(
        (rect[2] - 28.0).abs() < 1.5,
        "expanded: toggle-focus stays icon-sized, got width {}",
        rect[2]
    );
}

#[test]
fn focus_mode_slides_without_flashing() {
    // Focus Mode retargets every slot to width 0 on the same springs:
    // side panes clip and fade away at the tail while Content grows over them.
    let panes = ["files-pane", "content-pane", "changes-pane", "commits-pane"];
    let docks = ["files-dock", "changes-dock", "commits-dock"];
    let mut rt = Runtime::new(
        state_with_tabs(),
        view,
        (1470., 800.),
        Env {
            system_dark: false,
            scale: 1.,
        },
    );
    rt.frame(0.0);
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    let (before_content, _) = rt.presented("content-pane").unwrap();
    for round in 0..2 {
        let (x, y) = rt.find("toggle-focus").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        let mut saw_slide = false;
        for _ in 0..40 {
            rt.frame(1.0 / 60.0);
            let (_, opacity) = rt.presented("content-pane").unwrap();
            assert!(
                (opacity - 1.0).abs() < 0.01,
                "focus round {round}: content-pane opacity {opacity} during the slide"
            );
            let (content, _) = rt.presented("content-pane").unwrap();
            let lo = before_content[2].min(1400.0);
            if content[2] > lo + 30.0 && content[2] < 1400.0 {
                saw_slide = true;
            }
        }
        assert!(saw_slide, "focus round {round}: content never slid");
        for (dock, pane) in docks
            .iter()
            .zip(panes.iter().filter(|p| **p != "content-pane"))
        {
            let (rect, _) = rt.presented(dock).unwrap();
            let (_, opacity) = rt.presented(pane).unwrap();
            let want_opacity = if round == 0 { 0.0 } else { 1.0 };
            assert!(
                (opacity - want_opacity).abs() < 0.01,
                "focus round {round}: {pane} settled opacity {opacity}, want {want_opacity}"
            );
            if round == 0 {
                assert!(
                    rect[2] < 1.5,
                    "focus: {dock} settled at {}, want 0",
                    rect[2]
                );
            } else {
                assert!(rect[2] > 100.0, "focus restore: {dock} at {rect:?}");
            }
        }
    }
}

#[test]
fn folding_a_right_pane_while_stacked_lands_without_flashing() {
    // At narrow widths Changes and Commits stack vertically. Folding one
    // flips the right split back to horizontal, remounting its subtree;
    // that one transition lands at once instead of crossfading.
    let mut state = state_with_tabs();
    state.window_width = 930.0;
    let mut rt = Runtime::new(
        state,
        view,
        (930., 800.),
        Env {
            system_dark: false,
            scale: 1.,
        },
    );
    rt.frame(0.0);
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.state.viewer_layout().1, "the panes start stacked");
    for toggle in ["status-toggle-changes", "status-toggle-changes"] {
        let (x, y) = rt
            .find(toggle)
            .unwrap_or_else(|| panic!("missing {toggle}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        for step in 0..40 {
            rt.frame(1.0 / 60.0);
            for pane in ["content-pane", "changes-pane", "commits-pane"] {
                let (_, opacity) = rt.presented(pane).unwrap();
                // The stacked flip lands at once: opacity is only ever
                // fully on or fully off, never partway through a fade.
                assert!(
                    opacity < 0.01 || (opacity - 1.0).abs() < 0.01,
                    "{toggle} step {step}: {pane} opacity {opacity}"
                );
                if pane == "content-pane" {
                    assert!(
                        (opacity - 1.0).abs() < 0.01,
                        "{toggle} step {step}: content-pane opacity {opacity}"
                    );
                }
            }
        }
    }
    assert!(rt.state.viewer_layout().1, "back to stacked");
}

#[test]
fn tree_rows_carry_each_files_change_status() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::write(root.join("a.txt"), "one\n").unwrap();
    std::fs::write(root.join("c.txt"), "gone\n").unwrap();
    git(root, &["init", "-q"]);
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "first"]);
    std::fs::write(root.join("a.txt"), "one\ntwo\n").unwrap();
    std::fs::remove_file(root.join("c.txt")).unwrap();
    std::fs::write(root.join("b.txt"), "new\n").unwrap();
    std::fs::write(root.join("d.txt"), "staged\n").unwrap();
    git(root, &["add", "d.txt"]);
    let view = crate::load::load_view(
        1,
        root.to_path_buf(),
        ViewRequest::WorkingTree,
        None,
        crate::load::ReadContext::default(),
    )
    .unwrap();
    let mut state = State::new(Prefs::memory(), Arc::new(Shared::default()), None);
    let id = state.tabs.open(
        1,
        root.to_path_buf(),
        "repo".into(),
        ViewPoint::diff(ViewRequest::WorkingTree),
    );
    state.views.insert(id, crate::app::TabData::loaded(view));
    let rows = state.tree_rows();
    let status = |name: &str| rows.iter().find(|r| r.name == name).map(|r| r.status);
    use gitto_core::ChangeStatus as S;
    assert_eq!(status("a.txt"), Some(Some(S::Modified)));
    assert_eq!(status("b.txt"), Some(Some(S::Untracked)));
    assert_eq!(status("c.txt"), Some(Some(S::Deleted)));
    assert_eq!(status("d.txt"), Some(Some(S::Added)));
}

#[test]
fn untracked_changes_row_draws_the_empty_stage_check() {
    // One staged, one unstaged and one untracked row: all three carry the
    // 13x13 check in the same column at the row's right end. A conflicted
    // row carries no check at all.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::write(root.join("unstaged.txt"), "one\n").unwrap();
    git(root, &["init", "-q"]);
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "first"]);
    std::fs::write(root.join("staged.txt"), "staged\n").unwrap();
    git(root, &["add", "staged.txt"]);
    std::fs::write(root.join("unstaged.txt"), "one\ntwo\n").unwrap();
    std::fs::write(root.join("untracked.txt"), "new\n").unwrap();
    let loaded = crate::load::load_view(
        1,
        root.to_path_buf(),
        ViewRequest::WorkingTree,
        None,
        crate::load::ReadContext::default(),
    )
    .unwrap();
    let index_of = |name: &str, row: gitto_core::ChangeRow| {
        loaded
            .changes
            .changes
            .iter()
            .position(|change| {
                change.row == row
                    && change.new_path.as_ref().map(|p| p.display()).as_deref() == Some(name)
            })
            .unwrap_or_else(|| panic!("no {row:?} row for {name}"))
    };
    let staged = index_of("staged.txt", gitto_core::ChangeRow::Staged);
    let unstaged = index_of("unstaged.txt", gitto_core::ChangeRow::Unstaged);
    let untracked = index_of("untracked.txt", gitto_core::ChangeRow::Single);
    let mut state = State::new(Prefs::memory(), Arc::new(Shared::default()), None);
    let id = state.tabs.open(
        1,
        root.to_path_buf(),
        "repo".into(),
        ViewPoint::diff(ViewRequest::WorkingTree),
    );
    state.views.insert(id, crate::app::TabData::loaded(loaded));
    state.window_width = 1200.0;
    let mut rt = Runtime::new(
        state,
        view,
        (1200.0, 800.0),
        Env {
            system_dark: false,
            scale: 1.,
        },
    );
    rt.frame(0.0);
    let check = |rt: &Runtime<State>, index: usize| {
        rt.presented(&format!("change-stage-check-{index}"))
            .unwrap_or_else(|| panic!("change {index} draws its stage check"))
            .0
    };
    let staged_rect = check(&rt, staged);
    let unstaged_rect = check(&rt, unstaged);
    let untracked_rect = check(&rt, untracked);
    for rect in [staged_rect, unstaged_rect, untracked_rect] {
        assert!((rect[2] - 13.0).abs() < 0.5, "check width {rect:?}");
        assert!((rect[3] - 13.0).abs() < 0.5, "check height {rect:?}");
        assert!(
            (rect[0] - untracked_rect[0]).abs() < 0.5,
            "checks share one column: {rect:?} vs {untracked_rect:?}"
        );
    }

    // A conflicted row keeps no check column.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::write(root.join("f.txt"), "base\n").unwrap();
    git(root, &["init", "-q"]);
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);
    git(root, &["checkout", "-q", "-b", "other"]);
    std::fs::write(root.join("f.txt"), "theirs\n").unwrap();
    git(root, &["commit", "-qam", "theirs"]);
    git(root, &["checkout", "-q", "-"]);
    std::fs::write(root.join("f.txt"), "ours\n").unwrap();
    git(root, &["commit", "-qam", "ours"]);
    let merged = std::process::Command::new("git")
        .args(["merge", "other"])
        .current_dir(root)
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .status()
        .expect("run git");
    assert!(!merged.success(), "merge should conflict");
    let loaded = crate::load::load_view(
        1,
        root.to_path_buf(),
        ViewRequest::WorkingTree,
        None,
        crate::load::ReadContext::default(),
    )
    .unwrap();
    let conflicted = loaded
        .changes
        .changes
        .iter()
        .position(|change| change.status == gitto_core::ChangeStatus::Conflicted)
        .expect("conflicted row");
    let mut state = State::new(Prefs::memory(), Arc::new(Shared::default()), None);
    let id = state.tabs.open(
        1,
        root.to_path_buf(),
        "repo".into(),
        ViewPoint::diff(ViewRequest::WorkingTree),
    );
    state.views.insert(id, crate::app::TabData::loaded(loaded));
    state.window_width = 1200.0;
    let mut rt = Runtime::new(
        state,
        view,
        (1200.0, 800.0),
        Env {
            system_dark: false,
            scale: 1.,
        },
    );
    rt.frame(0.0);
    assert!(
        rt.presented(&format!("change-stage-check-{conflicted}"))
            .is_none(),
        "a conflicted row draws no stage check"
    );
}

#[test]
fn the_footer_shows_the_displayed_files_size() {
    // The harness exposes element boxes, not glyphs, so the size text itself
    // is pinned through `active_file_size` (the value the footer formats)
    // plus the keyed element's presence in the footer row.
    let (state, _id, _dir) = loaded_state(false, true);
    let mut rt = Runtime::new(
        state,
        view,
        (1200.0, 800.0),
        Env {
            system_dark: false,
            scale: 1.,
        },
    );
    rt.frame(0.0);
    let file = rt.state.active_view().and_then(|view| view.file.as_ref());
    let file = file.expect("a single file is selected");
    assert_eq!(
        file.versions.new_path.as_ref().map(|path| path.display()),
        Some("a.txt".to_owned()),
        "the fixture selects a.txt first"
    );
    // a.txt on disk is "one\ntwo\nthree\n" (the new side of the pair).
    assert_eq!(rt.state.active_file_size(), Some(14));
    let (_, y) = rt
        .find("status-file-size")
        .expect("the file size draws in the footer");
    assert!(y > 700.0, "the file size sits in the footer, at y={y}");
    assert!(rt.find("statusbar").is_some());

    // No single file (whole-comparison diff): no size, as there was no
    // meaningful Ln value to mirror — the footer keeps the rest.
    let (state, _id, _dir) = loaded_state(false, false);
    let mut rt = Runtime::new(
        state,
        view,
        (1200.0, 800.0),
        Env {
            system_dark: false,
            scale: 1.,
        },
    );
    rt.frame(0.0);
    assert_eq!(rt.state.active_file_size(), None);
    assert!(
        rt.find("status-file-size").is_none(),
        "no single file, no size"
    );
    assert!(rt.find("statusbar").is_some(), "the footer itself stays");
}

#[test]
fn the_footer_centres_the_version_label_on_the_window() {
    // The harness exposes element boxes, not glyphs (see the file-size test
    // above), so the label's centre is pinned through its keyed element's
    // box: it must sit at the window's centre however wide the footer's
    // left and right contents are. The string itself is pinned by the
    // `version_label` unit test in `status.rs`.
    let (state, _id, _dir) = loaded_state(false, false);
    let mut rt = Runtime::new(
        state,
        view,
        (1200.0, 800.0),
        Env {
            system_dark: false,
            scale: 1.,
        },
    );
    rt.frame(0.0);
    let (rect, _) = rt
        .presented("status-version")
        .expect("the version label draws in the footer");
    let centre_x = rect[0] + rect[2] / 2.0;
    assert!(rect[2] > 0.0, "the version label has width: {rect:?}");
    assert!(
        (centre_x - 600.0).abs() < 1.0,
        "the version label centres on the window despite the long left path: {rect:?}"
    );
    assert!(
        rect[1] > 700.0,
        "the version label sits in the footer: {rect:?}"
    );
    let centre_y = rect[1] + rect[3] / 2.0;
    assert!(
        (centre_y - 782.0).abs() < 2.0,
        "the version label centres vertically in the 36pt footer: {rect:?}"
    );

    // No tab open: the right side is empty and the left shows only the
    // fallback name, yet the centre must not move.
    let state = State::new(Prefs::memory(), Arc::new(Shared::default()), None);
    let mut rt = Runtime::new(
        state,
        view,
        (800.0, 600.0),
        Env {
            system_dark: false,
            scale: 1.,
        },
    );
    rt.frame(0.0);
    let (rect, _) = rt
        .presented("status-version")
        .expect("the version label draws without a tab too");
    let centre_x = rect[0] + rect[2] / 2.0;
    assert!(
        (centre_x - 400.0).abs() < 1.0,
        "the version label centres on the window with an empty right side: {rect:?}"
    );
}

#[test]
fn the_file_view_has_a_vertical_scroll_bar_like_the_diff() {
    // A file far taller than the pane, opened in File mode (the default
    // the Diff button switches away from).
    let committed: String = (1..=300).map(|line| format!("line {line}\n")).collect();
    let working = format!("{committed}line 301\n");
    let (mut state, _id, _dir) = loaded_state_with_texts(false, true, &committed, &working);
    state.set_mode(SourceMode::File);
    let mut rt = Runtime::new(
        state,
        view,
        (1200.0, 800.0),
        Env {
            system_dark: false,
            scale: 1.,
        },
    );
    rt.set_system_scroll_bars(rune::ScrollBars::Always);
    rt.frame(0.0);
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.find("file-body").is_some(), "the file body draws");
    let thumb = |rt: &Runtime<State>| {
        rt.elements()
            .into_iter()
            .find(|element| element.path.ends_with("/scroll-bar/thumb-slot/thumb"))
            .map(|element| element.rect)
            .expect("the file view mounts a vertical scroll bar thumb")
    };
    let (track, _) = rt
        .presented("scroll-bar")
        .expect("the file view mounts a vertical scroll bar");
    let (body, _) = rt.presented("file-body").unwrap();
    assert!(
        track[0] >= body[0] + body[2] - 1.0,
        "the scroll bar sits outside (right of) the file body's viewport: track {track:?}, body {body:?}"
    );
    let (lane, _) = rt
        .presented("file-v-bar-lane")
        .expect("the file view reserves a sibling lane for the vertical bar");
    assert!(
        lane[2] >= 11.5
            && body[0] + body[2] <= lane[0] + 1.0
            && track[0] >= lane[0] - 1.0
            && track[0] + track[2] <= lane[0] + lane[2] + 1.0,
        "the vertical track sits in the sibling lane right of the file body: lane {lane:?}, track {track:?}, body {body:?}"
    );
    assert!(
        track[2] >= 11.5,
        "the reserved strip is 12pt wide: track {track:?}"
    );
    let thumb_el = rt
        .elements()
        .into_iter()
        .find(|element| element.path.ends_with("/scroll-bar/thumb-slot/thumb"))
        .expect("the file view mounts a vertical scroll bar thumb");
    assert!(
        thumb_el.rect[2] >= 7.5,
        "the thumb itself is 8pt thick inside the strip: thumb {:?}",
        thumb_el.rect
    );
    // The shared Content-pane style: palette muted at 35% (light theme), not
    // the kit's near-transparent border tokens.
    let expected = rune::Color::srgb(0x445975).alpha(0.35);
    assert!(
        (thumb_el.fill.r - expected.r).abs() < 0.01
            && (thumb_el.fill.g - expected.g).abs() < 0.01
            && (thumb_el.fill.b - expected.b).abs() < 0.01
            && (thumb_el.fill.a - expected.a).abs() < 0.01,
        "the thumb paints in the shared muted 35% ink: fill {:?}, expected {expected:?}",
        thumb_el.fill
    );
    let at_top = thumb(&rt);
    assert!(
        at_top[3] > 20.0 && at_top[3] < track[3] * 0.5,
        "the thumb is sized to the visible fraction of a long file: thumb {at_top:?}, track {track:?}"
    );
    assert!(
        (at_top[1] - track[1]).abs() < 12.0,
        "the thumb starts at the top before scrolling: thumb {at_top:?}, track {track:?}"
    );

    // Dragging the thumb scrolls the file, and the thumb follows.
    let (x, y) = (at_top[0] + at_top[2] / 2.0, at_top[1] + at_top[3] / 2.0);
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_move(x, y + 120.0);
    rt.frame(1.0 / 60.0);
    rt.pointer_up(x, y + 120.0);
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    let dragged = thumb(&rt);
    assert!(
        dragged[1] > at_top[1] + 40.0,
        "the thumb moves down when dragged: {at_top:?} -> {dragged:?}"
    );
    assert!(
        rt.state.code_layout.scroll_offset()[1] > 40.0,
        "dragging the thumb scrolls the file body: offset {:?}",
        rt.state.code_layout.scroll_offset()
    );
}

#[test]
fn the_wrapped_file_view_has_only_a_vertical_scroll_bar() {
    let committed: String = (1..=300).map(|line| format!("line {line}\n")).collect();
    let working = format!("{committed}line 301\n");
    let (mut state, _id, _dir) = loaded_state_with_texts(false, true, &committed, &working);
    state.settings.wrap = true;
    state.set_mode(SourceMode::File);
    let mut rt = Runtime::new(
        state,
        view,
        (1200.0, 800.0),
        Env {
            system_dark: false,
            scale: 1.,
        },
    );
    rt.set_system_scroll_bars(rune::ScrollBars::Always);
    rt.frame(0.0);
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        rt.presented("scroll-bar").is_some(),
        "the wrapped file view mounts a vertical scroll bar"
    );
    assert!(
        rt.presented("file-v-bar-lane").is_some(),
        "the wrapped file view reserves the sibling lane for the vertical bar"
    );
    assert!(
        rt.find("scroll-bar-x").is_none(),
        "the wrapped file view has no horizontal scroll bar, as in the wrapped diff"
    );
}

#[test]
fn the_unwrapped_file_view_has_a_horizontal_scroll_bar_outside_the_code() {
    // A file taller and wider than the pane, opened unwrapped in File mode.
    // Neither bar may overlay the code: the vertical strip sits right of the
    // viewport, the horizontal strip below it, starting at the line-number
    // gutter's right edge, and the corner between them stays empty.
    let committed: String = (1..=300).map(|line| format!("line {line}\n")).collect();
    let working = format!("{committed}line 301 config: {}\n", "x".repeat(400));
    let (mut state, _id, _dir) = loaded_state_with_texts(false, true, &committed, &working);
    state.settings.wrap = false;
    state.set_mode(SourceMode::File);
    let mut rt = Runtime::new(
        state,
        view,
        (1200.0, 800.0),
        Env {
            system_dark: false,
            scale: 1.,
        },
    );
    rt.frame(0.0);
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    let (body, _) = rt.presented("file-body").expect("the file body draws");
    let (vtrack, _) = rt.presented("scroll-bar").expect("the vertical scroll bar");
    let (htrack, _) = rt
        .presented("scroll-bar-x")
        .expect("the horizontal scroll bar shows for the overflowing line");
    let (gutter, _) = rt.presented("gutter").expect("the line-number gutter");
    assert!(
        htrack[2] > 20.0 && htrack[3] >= 11.5,
        "horizontal strip is 12pt thick: {htrack:?}"
    );
    assert!(
        vtrack[2] >= 11.5,
        "vertical strip is 12pt thick: {vtrack:?}"
    );
    let hthumb = rt
        .elements()
        .into_iter()
        .find(|element| element.path.ends_with("/scroll-bar-x/thumb-slot/thumb"))
        .expect("the horizontal thumb");
    assert!(
        hthumb.rect[3] >= 7.5,
        "the horizontal thumb itself is 8pt thick: {:?}",
        hthumb.rect
    );
    assert!(
        vtrack[0] >= body[0] + body[2] - 1.0,
        "vertical bar right of the viewport, not over the code: track {vtrack:?}, body {body:?}"
    );
    let (lane, _) = rt
        .presented("file-v-bar-lane")
        .expect("the file view reserves a sibling lane for the vertical bar");
    assert!(
        lane[2] >= 11.5
            && body[0] + body[2] <= lane[0] + 1.0
            && vtrack[0] >= lane[0] - 1.0
            && vtrack[0] + vtrack[2] <= lane[0] + lane[2] + 1.0,
        "the vertical track sits in the sibling lane right of the file body: lane {lane:?}, track {vtrack:?}, body {body:?}"
    );
    assert!(
        htrack[1] >= body[1] + body[3] - 1.0,
        "horizontal bar below the viewport, not over the code: track {htrack:?}, body {body:?}"
    );
    assert!(
        htrack[0] >= gutter[0] + gutter[2] - 1.0,
        "horizontal bar starts at or after the gutter's right edge: track {htrack:?}, gutter {gutter:?}"
    );
    assert!(
        htrack[0] + htrack[2] <= vtrack[0] + 1.0 && vtrack[1] + vtrack[3] <= htrack[1] + 1.0,
        "the bottom-right corner between the bars stays clear: v {vtrack:?}, h {htrack:?}"
    );

    // Dragging the horizontal thumb scrolls sideways; the gutter stays pinned.
    let thumb = rt
        .elements()
        .into_iter()
        .find(|element| element.path.ends_with("/scroll-bar-x/thumb-slot/thumb"))
        .map(|element| element.rect)
        .expect("the horizontal thumb");
    let (x, y) = (thumb[0] + thumb[2] / 2.0, thumb[1] + thumb[3] / 2.0);
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_move(htrack[0] + htrack[2], y);
    rt.frame(1.0 / 60.0);
    rt.pointer_up(htrack[0] + htrack[2], y);
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        rt.state.code_layout.scroll_offset()[0] > 40.0,
        "dragging the horizontal thumb scrolls the file sideways: offset {:?}",
        rt.state.code_layout.scroll_offset()
    );
    let (gutter_after, _) = rt.presented("gutter").unwrap();
    assert!(
        (gutter_after[0] - body[0]).abs() < 1.0,
        "the gutter stays pinned to the left edge while scrolling sideways: gutter {gutter_after:?}, body {body:?}"
    );
    // At the far right the code pane's right edge is exactly reachable.
    let (code_pane, _) = rt.presented("code-pane").unwrap();
    assert!(
        (code_pane[0] + code_pane[2] - (body[0] + body[2])).abs() < 4.0,
        "the code's right edge lands at the viewport's right edge at full scroll: pane {code_pane:?}, body {body:?}"
    );
}

#[test]
fn the_diff_view_scroll_bars_sit_outside_the_viewport_like_the_file_view() {
    // Every line changed, so the diff overflows both axes in every mode.
    let committed: String = (1..=300).map(|line| format!("old line {line}\n")).collect();
    let working: String = (1..=300)
        .map(|line| format!("new line {line} config: {}\n", "x".repeat(400)))
        .collect();
    // (wrap, split layout, drag the thumbs afterwards, dark theme thumb
    // fill, single file — the last two cases are the whole-comparison
    // overview, whose sticky file headers a lane inside the root would
    // cover)
    for (wrap, split, drag, dark, single) in [
        (true, false, false, false, true),
        (true, true, false, false, true),
        (false, false, true, false, true),
        (false, true, false, false, true),
        (true, false, false, true, true),
        (true, false, false, false, false),
        (false, false, true, false, false),
    ] {
        let (mut state, id, _dir) = loaded_state_with_texts(false, single, &committed, &working);
        state.settings.wrap = wrap;
        state.settings.diff_layout = if split {
            DiffLayout::Split
        } else {
            DiffLayout::Unified
        };
        state.rebuild_diff(id, None);
        state.set_mode(SourceMode::Diff);
        let mut rt = Runtime::new(
            state,
            view,
            (1200.0, 800.0),
            Env {
                system_dark: dark,
                scale: 1.,
            },
        );
        rt.set_system_scroll_bars(rune::ScrollBars::WhenScrolling);
        rt.frame(0.0);
        for _ in 0..10 {
            rt.frame(1.0 / 60.0);
        }
        let label = format!("wrap={wrap} split={split} dark={dark} single={single}");
        let scroll = rt
            .elements()
            .into_iter()
            .find(|e| e.path.contains("diff-view") && e.path.ends_with("/scroll"))
            .map(|e| e.rect)
            .unwrap_or_else(|| panic!("{label}: the diff scroll viewport draws"));
        let (vtrack, _) = rt
            .presented("scroll-bar")
            .unwrap_or_else(|| panic!("{label}: the diff mounts a vertical scroll bar"));
        assert!(
            vtrack[0] >= scroll[0] + scroll[2] - 1.0 && vtrack[2] >= 11.5,
            "{label}: vertical bar sits outside the diff viewport in a 12pt strip: track {vtrack:?}, scroll {scroll:?}"
        );
        // The lane is a sibling right of the diff root: the root (and the
        // sticky file header bounded by it) ends where the lane begins,
        // and the track sits inside the lane.
        let (lane, _) = rt
            .presented("diff-v-bar-lane")
            .unwrap_or_else(|| panic!("{label}: the diff reserves a sibling lane"));
        let (root, _) = rt.presented("diff-view").unwrap();
        assert!(
            lane[2] >= 11.5
                && root[0] + root[2] <= lane[0] + 1.0
                && vtrack[0] >= lane[0] - 1.0
                && vtrack[0] + vtrack[2] <= lane[0] + lane[2] + 1.0,
            "{label}: vertical track sits in the sibling lane right of the diff root: lane {lane:?}, root {root:?}, track {vtrack:?}"
        );
        if let Some(sticky) = rt
            .elements()
            .into_iter()
            .find(|e| e.path.contains("diff-view") && e.path.ends_with("/sticky"))
            .map(|e| e.rect)
        {
            assert!(
                sticky[0] + sticky[2] <= lane[0] + 1.0 || sticky[1] + sticky[3] <= lane[1] + 1.0,
                "{label}: the sticky file header does not cover the lane: sticky {sticky:?}, lane {lane:?}"
            );
        }
        // The vertical track spans the whole viewport from the 4pt inset.
        // The overview's sticky header no longer offsets its start: the
        // track begins at the lane's top (inset 4), above the header's
        // bottom, and a single file's bar starts at the same inset. Its
        // bottom stops at the same 4pt inset in both cases.
        if single {
            assert!(
                vtrack[1] <= scroll[1] + 10.0,
                "{label}: vertical track starts at the viewport top: track {vtrack:?}, scroll {scroll:?}"
            );
        } else {
            assert!(
                (vtrack[1] - (scroll[1] + 4.0)).abs() < 2.0,
                "{label}: vertical track starts at the lane top, not below the sticky header: track {vtrack:?}, scroll {scroll:?}"
            );
        }
        assert!(
            (vtrack[1] + vtrack[3] - (scroll[1] + scroll[3] - 4.0)).abs() < 2.0,
            "{label}: vertical track spans the viewport to its bottom inset: track {vtrack:?}, scroll {scroll:?}"
        );
        let (vthumb, vfill) = rt
            .elements()
            .into_iter()
            .find(|e| e.path.ends_with("/scroll-bar/thumb-slot/thumb"))
            .map(|e| (e.rect, e.fill))
            .unwrap_or_else(|| panic!("{label}: the diff mounts a vertical thumb"));
        assert!(
            vthumb[2] >= 7.5 && vtrack[3] > 20.0,
            "{label}: diff thumb is 8pt thick and the track sized: thumb {vthumb:?}, track {vtrack:?}"
        );
        // The same ink as the file view (asserted there): palette muted at
        // 35%, per theme.
        let expected = if dark {
            rune::Color::srgb(0xC1CDDE).alpha(0.35)
        } else {
            rune::Color::srgb(0x445975).alpha(0.35)
        };
        assert!(
            (vfill.r - expected.r).abs() < 0.01
                && (vfill.g - expected.g).abs() < 0.01
                && (vfill.b - expected.b).abs() < 0.01
                && (vfill.a - expected.a).abs() < 0.01,
            "{label}: diff thumb paints in the shared muted 35% ink: fill {vfill:?}, expected {expected:?}"
        );
        if wrap {
            assert!(
                rt.find("scroll-bar-x").is_none(),
                "{label}: the wrapped diff has no horizontal scroll bar"
            );
            continue;
        }
        let (htrack, _) = rt
            .presented("scroll-bar-x")
            .unwrap_or_else(|| panic!("{label}: the unwrapped diff mounts a horizontal bar"));
        assert!(
            htrack[1] >= scroll[1] + scroll[3] - 1.0 && htrack[3] >= 11.5,
            "{label}: horizontal bar sits below the diff viewport in a 12pt strip: track {htrack:?}, scroll {scroll:?}"
        );
        assert!(
            htrack[0] + htrack[2] <= vtrack[0] + 1.0 && vtrack[1] + vtrack[3] <= htrack[1] + 1.0,
            "{label}: the bottom-right corner between the bars stays clear: v {vtrack:?}, h {htrack:?}"
        );
        // The horizontal track starts at the left line-number area's right
        // edge: the sticky gutter in unified mode, the first number cell
        // in split mode. (Kit's single-style bars cannot offset the two
        // axes independently, so the diff mounts its own bars — see
        // `diff_panel`.)
        let gutter_right = rt
            .elements()
            .into_iter()
            .find(|e| {
                e.path.contains("diff-view")
                    && (e.path.ends_with("/gutter") || e.path.ends_with("/old/n"))
            })
            .map(|e| e.rect[0] + e.rect[2])
            .unwrap_or_else(|| panic!("{label}: a diff line-number area draws"));
        assert!(
            htrack[0] >= gutter_right - 1.0 && htrack[0] <= gutter_right + 10.0,
            "{label}: horizontal bar starts at the line-number area's right edge: track {htrack:?}, gutter right {gutter_right}"
        );
        let hthumb = rt
            .elements()
            .into_iter()
            .find(|e| e.path.ends_with("/scroll-bar-x/thumb-slot/thumb"))
            .map(|e| e.rect)
            .unwrap_or_else(|| panic!("{label}: the horizontal thumb draws"));
        assert!(
            hthumb[3] >= 7.5,
            "{label}: the horizontal thumb itself is 8pt thick: {hthumb:?}"
        );
        if drag {
            // Dragging either thumb scrolls the diff; the sticky line
            // numbers stay pinned to the left edge.
            let rows_top = rt
                .elements()
                .into_iter()
                .find(|e| e.path.ends_with("/rows"))
                .map(|e| e.rect[1])
                .expect("the diff rows draw");
            let (x, y) = (vthumb[0] + vthumb[2] / 2.0, vthumb[1] + vthumb[3] / 2.0);
            rt.pointer_move(x, y);
            rt.pointer_down(x, y);
            rt.pointer_move(x, y + 120.0);
            rt.frame(1.0 / 60.0);
            rt.pointer_up(x, y + 120.0);
            for _ in 0..10 {
                rt.frame(1.0 / 60.0);
            }
            let dragged = rt
                .elements()
                .into_iter()
                .find(|e| e.path.ends_with("/scroll-bar/thumb-slot/thumb"))
                .map(|e| e.rect)
                .expect("the vertical thumb after dragging");
            assert!(
                dragged[1] > vthumb[1] + 40.0,
                "{label}: dragging the vertical thumb moves it down: {vthumb:?} -> {dragged:?}"
            );
            let rows_after = rt
                .elements()
                .into_iter()
                .find(|e| e.path.ends_with("/rows"))
                .map(|e| e.rect[1])
                .expect("the diff rows after dragging");
            assert!(
                rows_after < rows_top - 40.0,
                "{label}: dragging the vertical thumb scrolls the diff: rows {rows_top} -> {rows_after}"
            );
            if !single {
                // Scrolled into a file section, the sticky header shows;
                // bounded by the root, it must stop at the lane's edge.
                let sticky = rt
                    .elements()
                    .into_iter()
                    .find(|e| e.path.contains("diff-view") && e.path.ends_with("/sticky"))
                    .map(|e| e.rect)
                    .unwrap_or_else(|| {
                        panic!("{label}: the sticky file header shows after scrolling")
                    });
                assert!(
                    sticky[0] + sticky[2] <= lane[0] + 1.0
                        || sticky[1] + sticky[3] <= lane[1] + 1.0,
                    "{label}: the scrolled sticky header does not cover the lane: sticky {sticky:?}, lane {lane:?}"
                );
            }
            let hthumb_now = rt
                .elements()
                .into_iter()
                .find(|e| e.path.ends_with("/scroll-bar-x/thumb-slot/thumb"))
                .map(|e| e.rect)
                .expect("the horizontal thumb before its drag");
            let (hx, hy) = (
                hthumb_now[0] + hthumb_now[2] / 2.0,
                hthumb_now[1] + hthumb_now[3] / 2.0,
            );
            rt.pointer_move(hx, hy);
            rt.pointer_down(hx, hy);
            rt.pointer_move(hx + 120.0, hy);
            rt.frame(1.0 / 60.0);
            rt.pointer_up(hx + 120.0, hy);
            for _ in 0..10 {
                rt.frame(1.0 / 60.0);
            }
            let hdragged = rt
                .elements()
                .into_iter()
                .find(|e| e.path.ends_with("/scroll-bar-x/thumb-slot/thumb"))
                .map(|e| e.rect)
                .expect("the horizontal thumb after dragging");
            assert!(
                hdragged[0] > hthumb_now[0] + 40.0,
                "{label}: dragging the horizontal thumb moves it right: {hthumb_now:?} -> {hdragged:?}"
            );
            let gutter_after = rt
                .elements()
                .into_iter()
                .find(|e| e.path.contains("diff-view") && e.path.ends_with("/gutter"))
                .map(|e| e.rect[0])
                .expect("the sticky gutter after scrolling sideways");
            assert!(
                (gutter_after - scroll[0]).abs() < 1.0,
                "{label}: the line numbers stay pinned while scrolling sideways: gutter x {gutter_after}, scroll {scroll:?}"
            );
        }
    }
}

#[test]
fn expanding_and_collapsing_a_folder_animate_at_the_same_speed() {
    // Opening used to land instantly (virtual rows mount settled with no
    // explicit transition) while closing faded out and then collapsed on
    // the growth stack's streaming spring, taking far longer. Both
    // directions now run over the same moderate duration, and reversing
    // mid-animation must still land exactly on the settled rows.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).unwrap();
    for name in ["src/a.rs", "src/b.rs", "src/c.rs", "src/d.rs", "z.txt"] {
        std::fs::write(root.join(name), "x\n").unwrap();
    }
    git(root, &["init", "-q"]);
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "first"]);
    let data = crate::load::load_view(
        1,
        root.to_path_buf(),
        ViewRequest::WorkingTree,
        None,
        crate::load::ReadContext::default(),
    )
    .unwrap();
    let mut state = State::new(Prefs::memory(), Arc::new(Shared::default()), None);
    let id = state.tabs.open(
        1,
        root.to_path_buf(),
        "repo".into(),
        ViewPoint::diff(ViewRequest::WorkingTree),
    );
    state.views.insert(id, crate::app::TabData::loaded(data));
    state.window_width = 1200.0;
    let mut rt = Runtime::new(
        state,
        view,
        (1200.0, 800.0),
        Env {
            system_dark: false,
            scale: 1.,
        },
    );
    rt.frame(0.);
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    let click_src = |rt: &mut Runtime<State>| {
        let (x, y) = rt.find("tree-src").expect("the src folder row");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
    };
    let child = |rt: &Runtime<State>| rt.presented("tree-src/b.rs");
    let sibling = |rt: &Runtime<State>| rt.presented("tree-z.txt").expect("z.txt row");
    let closed_y = sibling(&rt).0[1];
    assert!(child(&rt).is_none(), "src starts collapsed");

    // Open: the revealed rows fade/slide in over the shared duration
    // instead of snapping to full opacity on the first frame.
    click_src(&mut rt);
    let mut open_steps = None;
    for step in 1..=60 {
        rt.frame(1.0 / 60.0);
        let (_, opacity) = child(&rt).expect("b.rs mounts on open");
        if step == 1 {
            assert!(opacity < 0.5, "open step1 opacity {opacity}, want mid-fade");
        }
        if step == 9 {
            assert!(
                (0.3..0.7).contains(&opacity),
                "open step9 opacity {opacity}, want partially open"
            );
        }
        if opacity >= 0.99 {
            open_steps = Some(step);
            break;
        }
    }
    let open_steps: usize = open_steps.expect("the revealed rows settle open");
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    let (rect, opacity) = child(&rt).unwrap();
    assert!(
        (opacity - 1.0).abs() < 0.01,
        "open settled opacity {opacity}"
    );
    let open_y = rect[1];
    let open_sibling_y = sibling(&rt).0[1];
    assert!(
        (open_sibling_y - closed_y - 4.0 * 34.0).abs() < 1.0,
        "open sibling at {open_sibling_y}, want {}",
        closed_y + 4.0 * 34.0
    );

    // Close: the rows fade/collapse and the sibling below slides back up
    // over about the same number of frames as the open took.
    click_src(&mut rt);
    let mut close_steps = None;
    for step in 1..=60 {
        rt.frame(1.0 / 60.0);
        if step == 12 {
            let (_, opacity) = child(&rt).expect("b.rs still fading at step12");
            let mid_y = sibling(&rt).0[1];
            assert!(
                opacity < 0.99 && mid_y > closed_y + 10.0 && mid_y < open_sibling_y - 10.0,
                "close step12 opacity {opacity}, sibling y {mid_y} between {closed_y} and {open_sibling_y}"
            );
        }
        let settled = child(&rt).is_none() && (sibling(&rt).0[1] - closed_y).abs() < 1.0;
        if settled {
            close_steps = Some(step);
            break;
        }
    }
    let close_steps: usize = close_steps.expect("the tree settles closed");
    assert!(
        close_steps.abs_diff(open_steps) <= 6,
        "close took {close_steps} frames, open took {open_steps}"
    );

    // Rapid toggling mid-animation reverses from the drawn state and
    // lands exactly: no row stuck at an intermediate height or opacity.
    let settle_open = |rt: &mut Runtime<State>| {
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
        }
        let (rect, opacity) = child(rt).expect("b.rs ends presented");
        assert!(
            (opacity - 1.0).abs() < 0.01
                && (rect[1] - open_y).abs() < 1.0
                && (rect[3] - 34.0).abs() < 1.0,
            "settled open b.rs at {rect:?} opacity {opacity}"
        );
        assert!(
            (sibling(rt).0[1] - open_sibling_y).abs() < 1.0,
            "settled open z.txt at {}",
            sibling(rt).0[1]
        );
    };
    let settle_closed = |rt: &mut Runtime<State>| {
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
        }
        assert!(child(rt).is_none(), "ends collapsed");
        assert!(
            (sibling(rt).0[1] - closed_y).abs() < 1.0,
            "settled closed z.txt at {}",
            sibling(rt).0[1]
        );
    };
    // Reverse a close mid-flight, back to open.
    click_src(&mut rt);
    settle_open(&mut rt);
    click_src(&mut rt);
    for _ in 0..6 {
        rt.frame(1.0 / 60.0);
    }
    click_src(&mut rt);
    settle_open(&mut rt);
    // Reverse an open mid-flight, then open again.
    click_src(&mut rt);
    settle_closed(&mut rt);
    click_src(&mut rt);
    for _ in 0..6 {
        rt.frame(1.0 / 60.0);
    }
    click_src(&mut rt);
    for _ in 0..6 {
        rt.frame(1.0 / 60.0);
    }
    click_src(&mut rt);
    settle_open(&mut rt);
    // And a plain close still lands exactly.
    click_src(&mut rt);
    settle_closed(&mut rt);
}

#[test]
fn collapse_all_and_expand_all_drive_every_folder_through_the_tree_animation() {
    // Both toolbar tools act on the whole tree, not on the folders a
    // filter happens to show: Collapse all clears the expanded set
    // outright (a filtered view still shows its matches, because the
    // filter auto-opens their ancestors), so Expand all fills the set
    // with every directory in the tree. Clearing the filter afterwards
    // is what reveals which scope each tool used.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for folder in ["src/ui", "docs/guide"] {
        std::fs::create_dir_all(root.join(folder)).unwrap();
    }
    for name in [
        "src/ui/list.rs",
        "src/main.rs",
        "docs/guide/intro.md",
        "z.txt",
    ] {
        std::fs::write(root.join(name), "x\n").unwrap();
    }
    git(root, &["init", "-q"]);
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "first"]);
    let data = crate::load::load_view(
        1,
        root.to_path_buf(),
        ViewRequest::WorkingTree,
        None,
        crate::load::ReadContext::default(),
    )
    .unwrap();
    let mut state = State::new(Prefs::memory(), Arc::new(Shared::default()), None);
    let id = state.tabs.open(
        1,
        root.to_path_buf(),
        "repo".into(),
        ViewPoint::diff(ViewRequest::WorkingTree),
    );
    state.views.insert(id, crate::app::TabData::loaded(data));
    state.window_width = 1200.0;
    let mut rt = Runtime::new(
        state,
        view,
        (1200.0, 800.0),
        Env {
            system_dark: false,
            scale: 1.,
        },
    );
    rt.frame(0.);
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    let settle = |rt: &mut Runtime<State>| {
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
        }
    };
    let click_tool = |rt: &mut Runtime<State>, key: &str| {
        let (x, y) = rt.find(key).expect("the toolbar tool");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
    };
    let deep = |rt: &Runtime<State>| rt.presented("tree-src/ui/list.rs");
    let nested = |rt: &Runtime<State>| rt.presented("tree-docs/guide/intro.md");
    assert!(
        deep(&rt).is_none() && nested(&rt).is_none(),
        "every folder starts collapsed"
    );

    // Expand all opens folders at every depth through the same fade the
    // per-folder toggle uses, not an instant jump to settled rows.
    click_tool(&mut rt, "expand-tree");
    rt.frame(1.0 / 60.0);
    let (_, opacity) = deep(&rt).expect("list.rs mounts on expand all");
    assert!(
        opacity < 0.99,
        "expand all step1 opacity {opacity}, want the shared tree animation"
    );
    settle(&mut rt);
    for (row, path) in [
        ("list.rs", "src/ui/list.rs"),
        ("intro.md", "docs/guide/intro.md"),
    ] {
        let (_, opacity) = rt
            .presented(&format!("tree-{path}"))
            .expect("the nested file opens");
        assert!(
            (opacity - 1.0).abs() < 0.01,
            "{row} settled opacity {opacity}"
        );
    }
    assert!(nested(&rt).is_some(), "expand all reaches every folder");

    // Collapse all closes every folder again through the same path.
    click_tool(&mut rt, "collapse-tree");
    settle(&mut rt);
    assert!(
        deep(&rt).is_none() && nested(&rt).is_none(),
        "collapse all closes every folder"
    );

    // Under a filter, the matched file stays visible through both tools
    // (the filter auto-opens its ancestors), and the tools still act on
    // the whole tree: after Expand all and clearing the filter, the
    // non-matching nested file is open too.
    // Type the filter for real: assigning the TextEdit directly does not
    // dirty the runtime, so the drawn tree would keep the old rows.
    let (fx, fy) = rt.find("tree-filter").expect("the filter field");
    click(&mut rt, fx, fy);
    for ch in "list".chars() {
        rt.key(KeyEvent {
            key: Key::Text(ch.to_string()),
            mods: Mods::NONE,
        });
        rt.frame(1.0 / 60.0);
    }
    settle(&mut rt);
    assert_eq!(rt.state.tree_filter.text, "list");
    assert!(deep(&rt).is_some(), "the filter shows its match");
    click_tool(&mut rt, "collapse-tree");
    settle(&mut rt);
    assert!(
        deep(&rt).is_some(),
        "collapse all does not hide a filtered match"
    );
    click_tool(&mut rt, "expand-tree");
    settle(&mut rt);
    // The tool press moved focus; return to the field to clear it.
    let (fx, fy) = rt.find("tree-filter").expect("the filter field");
    click(&mut rt, fx, fy);
    for _ in 0.."list".len() {
        rt.key(KeyEvent {
            key: Key::Backspace,
            mods: Mods::NONE,
        });
        rt.frame(1.0 / 60.0);
    }
    settle(&mut rt);
    assert!(rt.state.tree_filter.text.trim().is_empty());
    assert!(
        deep(&rt).is_some() && nested(&rt).is_some(),
        "expand all under a filter expands the whole tree, not only matches"
    );
}

fn overlay_runtime(open: fn(&mut State)) -> Runtime<State> {
    let mut state = state_with_tabs();
    open(&mut state);
    let mut rt = Runtime::new(
        state,
        view,
        (1200.0, 800.0),
        Env {
            system_dark: false,
            scale: 1.,
        },
    );
    rt.frame(0.0);
    rt
}

fn click(rt: &mut Runtime<State>, x: f32, y: f32) {
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
}

/// Assert the context-menu target wash (`wash`) is presented covering the
/// target row (`row`) edge to edge, so the row stays highlighted while the
/// pointer is over the menu.
fn assert_wash_covers(rt: &Runtime<State>, wash: &str, row: &str) {
    let (target, _) = rt
        .presented(wash)
        .unwrap_or_else(|| panic!("{wash} wash draws"));
    let (row_rect, _) = rt.presented(row).expect("target row draws");
    for edge in 0..4 {
        assert!(
            (target[edge] - row_rect[edge]).abs() <= 1.5,
            "{wash} {target:?} does not cover {row} {row_rect:?}"
        );
    }
}

/// The fill alpha of the wash element `key` (0 when it carries no fill).
fn wash_alpha(rt: &Runtime<State>, key: &str) -> f32 {
    rt.elements()
        .iter()
        .find(|e| e.key.as_deref() == Some(key))
        .map_or(0., |e| e.fill.a)
}

/// `(path, rect, target, exiting)` for every element under `subtree` whose
/// text is exactly `text`, in `elements()` order.
fn text_snapshots(
    rt: &Runtime<State>,
    subtree: &str,
    text: &str,
) -> Vec<(String, [f32; 4], [f32; 4], bool)> {
    rt.elements()
        .iter()
        .filter(|e| e.path.contains(subtree) && e.text.as_deref() == Some(text))
        .map(|e| (e.path.clone(), e.rect, e.target, e.exiting))
        .collect()
}

/// Assert the row subtree's `text` element is settled in the very first
/// frame after the menu opens: one copy, same path as `before`, presented
/// rect on its target (no exiting ghost, no mid-flight rect).
fn assert_content_settled(
    rt: &Runtime<State>,
    subtree: &str,
    text: &str,
    before: &[(String, [f32; 4], [f32; 4], bool)],
) {
    let after = text_snapshots(rt, subtree, text);
    assert_eq!(
        after.len(),
        before.len(),
        "one {text:?} element under {subtree} (no ghost copy): {after:?}"
    );
    for ((path, rect, target, exiting), (before_path, _, _, _)) in after.iter().zip(before.iter()) {
        assert_eq!(
            path, before_path,
            "opening the menu must not rematch {text:?} to a new node"
        );
        assert!(!exiting, "{text:?} is exiting: {path}");
        for edge in 0..4 {
            assert!(
                (rect[edge] - target[edge]).abs() <= 0.01,
                "{text:?} rect {rect:?} is not on its target {target:?} in the first frame"
            );
        }
    }
}

#[test]
fn opening_a_tree_rows_context_menu_does_not_remount_its_content() {
    let (state, _id, _dir) = loaded_state(false, false);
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
    for _ in 0..20 {
        rt.frame(1. / 60.);
    }
    let before = text_snapshots(&rt, "tree-a.txt/", "a.txt");
    assert_eq!(before.len(), 1, "the a.txt label draws once: {before:?}");
    let (x, y) = rt.find("tree-a.txt").expect("tree row");
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    rt.frame(1.0 / 60.0);
    assert_content_settled(&rt, "tree-a.txt/", "a.txt", &before);
    assert_wash_covers(&rt, "tree-context-target", "tree-a.txt");
    assert!(wash_alpha(&rt, "tree-context-target") > 0., "wash paints");
    // Closing hands the row back: the wash stops painting at once.
    rt.pointer_down(8.0, 792.0);
    rt.pointer_up(8.0, 792.0);
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        wash_alpha(&rt, "tree-context-target") < 0.01,
        "closing the menu fades the wash out"
    );
}

#[test]
fn opening_a_commit_rows_context_menu_does_not_remount_its_content() {
    let (mut state, id, dir) = loaded_state(false, false);
    let page = gitto_core::Repository::discover(dir.path())
        .unwrap()
        .history(
            &gitto_core::HistoryRequest::default(),
            &gitto_core::ReadOptions::default(),
        )
        .unwrap();
    let key = format!("commit-row-{}", page.commits[0].id.to_hex());
    let path = format!("/{key}/");
    state.history.insert(id, page);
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
    for _ in 0..20 {
        rt.frame(1. / 60.);
    }
    let before = text_snapshots(&rt, &path, "first");
    assert_eq!(before.len(), 1, "the commit summary draws once: {before:?}");
    let (x, y) = rt.find(&key).expect("commit row");
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    rt.frame(1.0 / 60.0);
    assert_content_settled(&rt, &path, "first", &before);
    assert_wash_covers(&rt, "commit-context-target", &key);
    assert!(wash_alpha(&rt, "commit-context-target") > 0., "wash paints");
    rt.pointer_down(8.0, 792.0);
    rt.pointer_up(8.0, 792.0);
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        wash_alpha(&rt, "commit-context-target") < 0.01,
        "closing the menu fades the wash out"
    );
}

#[test]
fn every_overlay_closes_on_an_outside_click_and_swallows_the_press_underneath() {
    fn confirm_worktree(state: &mut State) {
        state.overlay = Overlay::ConfirmWorktree {
            tab: 1,
            registration: 1,
            current: PathBuf::from("/repos/current"),
            candidate: PathBuf::from("/repos/candidate"),
        };
    }
    fn missing_repository(state: &mut State) {
        state.overlay = Overlay::MissingRepository { registration: 1 };
    }
    type Opener = fn(&mut State);
    let variants: [(&str, Opener); 6] = [
        ("new tab", State::open_new_tab_overlay),
        ("settings", State::open_settings),
        ("compare", State::open_compare),
        ("search", State::open_search),
        ("confirm worktree", confirm_worktree),
        ("missing repository", missing_repository),
    ];
    for (name, open) in variants {
        let mut rt = overlay_runtime(open);
        assert!(
            rt.find("overlay-panel").is_some(),
            "{name}: the panel draws over the dimmed window"
        );
        // A press on the scrim, far from the panel, closes it as a cancel.
        click(&mut rt, 8.0, 8.0);
        assert!(
            matches!(rt.state.overlay, Overlay::None),
            "{name}: an outside click closes the overlay"
        );
        assert!(
            rt.find("overlay-panel").is_none(),
            "{name}: the panel leaves"
        );

        // A press landing on a toolbar button underneath is swallowed by
        // the dismissal: "tab-new" would reopen New Tab if it got through.
        let mut rt = overlay_runtime(open);
        let (x, y) = rt.find("tab-new").expect("the new tab tool underneath");
        click(&mut rt, x, y);
        assert!(
            matches!(rt.state.overlay, Overlay::None),
            "{name}: pressing underneath closes without firing the button, got {:?}",
            matches!(rt.state.overlay, Overlay::NewTab { .. })
        );
    }
}

#[test]
fn pressing_inside_a_panel_never_closes_it_and_a_drag_out_does_not_either() {
    let mut rt = overlay_runtime(State::open_new_tab_overlay);
    let (panel, _) = rt.presented("overlay-panel").expect("the panel");
    // The panel's padding corner: inside the modal surface, on no control.
    let (inside_x, inside_y) = (panel[0] + 3.0, panel[1] + 3.0);
    click(&mut rt, inside_x, inside_y);
    assert!(
        matches!(rt.state.overlay, Overlay::NewTab { .. }),
        "a press inside the panel leaves it open"
    );

    // Pressing inside and releasing outside is not an outside click.
    rt.pointer_down(inside_x, inside_y);
    rt.pointer_move(8.0, 8.0);
    rt.frame(1.0 / 60.0);
    rt.pointer_up(8.0, 8.0);
    rt.frame(1.0 / 60.0);
    assert!(
        matches!(rt.state.overlay, Overlay::NewTab { .. }),
        "dragging out of the panel does not dismiss it"
    );

    // The query field still takes focus and text while the modal is up.
    let (x, y) = rt.find("new-tab-query").expect("the query field");
    click(&mut rt, x, y);
    rt.key(KeyEvent {
        key: Key::Text("a".into()),
        mods: Mods::NONE,
    });
    rt.frame(1.0 / 60.0);
    match &rt.state.overlay {
        Overlay::NewTab { query } => {
            assert_eq!(query.text, "a", "the field received the typed text")
        }
        _ => panic!("typing in the panel must not close it"),
    }

    // Escape still dismisses the overlay with the field focused.
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::NONE,
    });
    rt.frame(1.0 / 60.0);
    assert!(
        matches!(rt.state.overlay, Overlay::None),
        "Escape dismisses the overlay even while its text field is focused"
    );

    // Inside controls keep their behaviour: Close still closes.
    let mut rt = overlay_runtime(State::open_new_tab_overlay);
    let (x, y) = rt.find("new-tab-close").expect("the Close button");
    click(&mut rt, x, y);
    assert!(
        matches!(rt.state.overlay, Overlay::None),
        "Close inside the panel still closes it"
    );
}

#[test]
fn every_overlay_panel_carries_its_close_button_at_the_bottom_right() {
    fn assert_close_at_bottom_right(rt: &mut Runtime<State>, name: &str, key: &str) {
        let (panel, _) = rt.presented("overlay-panel").expect("the panel");
        let (close, _) = rt
            .presented(key)
            .unwrap_or_else(|| panic!("{name} draws its Close button"));
        // `overlay-panel` pads its content by 16 on every side and the
        // panel's own footer is its last row, so the Close button's
        // right and bottom edges sit 16pt inside the panel's.
        let right_gap = (panel[0] + panel[2]) - (close[0] + close[2]);
        let bottom_gap = (panel[1] + panel[3]) - (close[1] + close[3]);
        assert!(
            (right_gap - 16.).abs() < 2.,
            "{name}: Close hugs the panel's right edge: {close:?} in {panel:?} (gap {right_gap})"
        );
        assert!(
            (bottom_gap - 16.).abs() < 2.,
            "{name}: Close hugs the panel's bottom edge: {close:?} in {panel:?} (gap {bottom_gap})"
        );
        click(rt, close[0] + close[2] / 2., close[1] + close[3] / 2.);
        assert!(
            matches!(rt.state.overlay, Overlay::None),
            "{name}: Close closes the overlay"
        );
    }
    for (name, open, key) in [
        (
            "new tab",
            State::open_new_tab_overlay as fn(&mut State),
            "new-tab-close",
        ),
        ("revisions", State::open_revisions, "revision-close"),
        ("settings", State::open_settings, "settings-close"),
        ("compare", State::open_compare, "compare-close"),
        ("search", State::open_search, "search-close"),
    ] {
        let mut rt = overlay_runtime(open);
        assert_close_at_bottom_right(&mut rt, name, key);
    }
    // The two dialogs share `dialog_panel`.
    for (name, overlay) in [
        (
            "confirm worktree",
            Overlay::ConfirmWorktree {
                tab: 1,
                registration: 1,
                current: PathBuf::from("/repos/current"),
                candidate: PathBuf::from("/repos/candidate"),
            },
        ),
        (
            "missing repository",
            Overlay::MissingRepository { registration: 1 },
        ),
    ] {
        let mut state = state_with_tabs();
        state.overlay = overlay;
        let mut rt = Runtime::new(
            state,
            view,
            (1200.0, 800.0),
            Env {
                system_dark: false,
                scale: 1.,
            },
        );
        rt.frame(0.0);
        assert_close_at_bottom_right(&mut rt, name, "dialog-Close");
    }
}

#[test]
fn escape_closes_an_overlay_but_not_the_find_bar_behind_it() {
    let mut rt = overlay_runtime(State::open_settings);
    rt.state.find.open = true;
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::NONE,
    });
    rt.frame(1.0 / 60.0);
    assert!(
        matches!(rt.state.overlay, Overlay::None),
        "Escape dismisses the overlay"
    );
    assert!(
        rt.state.find.open,
        "the same Escape must not fall through to the find bar"
    );
}

#[test]
fn dragging_a_tab_past_its_neighbour_reorders_the_strip() {
    let mut state = state_with_tabs();
    state.toggle_pin(1);
    state.toggle_pin(2);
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
        rt.state
            .registry
            .entries()
            .iter()
            .map(|e| e.id)
            .collect::<Vec<_>>(),
        vec![second, first],
        "the dragged tab moved past its neighbour"
    );
}

#[test]
fn the_tab_context_menu_closes_on_an_outside_click_without_selecting() {
    let mut state = state_with_tabs();
    state.toggle_pin(1);
    let active = state.tabs.active();
    let mut rt = Runtime::new(
        state,
        view,
        (1200.0, 800.0),
        Env {
            system_dark: false,
            scale: 1.,
        },
    );
    rt.frame(0.0);
    let (x, y) = rt.find("t-1").expect("the first tab");
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    for _ in 0..20 {
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.find("tab-pin").is_some(), "the context menu draws");
    // The pinned tab keeps its hover highlight while the menu is open,
    // including after the pointer moves onto the menu.
    assert_wash_covers(&rt, "pin-context-target", "t-1");
    let (mx, my) = rt.find("tab-pin").expect("Unpin item");
    rt.pointer_move(mx, my);
    for _ in 0..20 {
        rt.frame(1.0 / 60.0);
    }
    assert_wash_covers(&rt, "pin-context-target", "t-1");
    click(&mut rt, 8.0, 792.0);
    for _ in 0..20 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        rt.find("tab-pin").is_none(),
        "an outside press dismisses the context menu"
    );
    assert!(
        wash_alpha(&rt, "pin-context-target") < 0.01,
        "closing the menu hands the tab back to plain hover"
    );
    assert_eq!(
        rt.state.tabs.active(),
        active,
        "the outside press selects nothing underneath"
    );
}

#[test]
fn repository_actions_do_not_activate_the_row() {
    let mut rt = overlay_runtime(State::open_new_tab_overlay);
    let active = rt.state.tabs.active();
    for key in ["pin-1", "remove-1"] {
        let (x, y) = rt.find(key).unwrap();
        click(&mut rt, x, y);
        assert!(matches!(rt.state.overlay, Overlay::NewTab { .. }));
        assert_eq!(rt.state.tabs.active(), active);
        if key == "pin-1" {
            assert!(rt.state.registry.get(1).unwrap().pinned);
        }
    }
    assert!(rt.state.registry.get(1).is_none());
}

#[test]
fn visible_pins_are_centered_on_the_window_and_show_longer_names() {
    for (width, count) in [(1200., 1), (1200., 2), (960., 2)] {
        let mut state = state_with_tabs();
        for id in 1..=count {
            state.registry.get_mut(id).unwrap().name = "long-repository-name".into();
            state.toggle_pin(id);
        }
        let mut rt = Runtime::new(
            state,
            view,
            (width, 800.),
            Env {
                system_dark: false,
                scale: 2.,
            },
        );
        for _ in 0..30 {
            rt.frame(1. / 60.);
        }
        let (first, _) = rt.presented("t-1").unwrap();
        let (last, _) = rt.presented(&format!("t-{count}")).unwrap();
        let center = (first[0] + last[0] + last[2]) / 2.;
        assert!(
            (center - width / 2.).abs() < 1.,
            "width {width}, center {center}, {first:?} {last:?}"
        );
        assert!(first[2] >= 140., "{first:?}");
        let (branch, _) = rt.presented("branch-open").unwrap();
        assert!(branch[0] + branch[2] < first[0]);
    }
}

#[test]
fn pane_surfaces_leave_room_for_the_resize_handles() {
    let mut rt = Runtime::new(
        state_with_tabs(),
        view,
        (1470., 800.),
        Env {
            system_dark: true,
            scale: 1.,
        },
    );
    rt.frame(0.);
    let panes = ["files-pane", "content-pane", "changes-pane", "commits-pane"]
        .map(|key| rt.presented(key).unwrap().0);
    for pair in panes.windows(2) {
        let gap = pair[1][0] - pair[0][0] - pair[0][2];
        assert!(gap >= 8., "resize handle needs 8pt between panes: {pair:?}");
    }
}

#[test]
fn appearance_sliders_snap_to_seven_levels_independently() {
    let mut rt = overlay_runtime(State::open_settings);
    let theme = rt.state.settings.theme;
    for (label, dark) in [("Light", false), ("Dark", true)] {
        let other = palette(&rt.state.settings, !dark, false).side;
        let mut previous = 1.1;
        let ([x, y, w, h], _) = rt
            .presented(&format!("transparency-{label}"))
            .expect("transparency slider");
        let y = y + h / 2.;
        for index in 0..7 {
            click(&mut rt, x + 2. + (w - 4.) * index as f32 / 6., y);
            let current = palette(&rt.state.settings, dark, false);
            assert!(current.side.a < previous);
            assert_eq!(current.code.a == 1., index == 0);
            assert_eq!(palette(&rt.state.settings, !dark, false).side, other);
            assert_eq!(palette(&rt.state.settings, dark, true).side.a, 1.);
            previous = current.side.a;
        }
        rt.pointer_down(x + w - 8., y);
        rt.pointer_move(x + w * 0.55, y);
        rt.frame(1. / 60.);
        let preview = palette(&rt.state.settings, dark, false).side;
        rt.pointer_up(x + w * 0.55, y);
        rt.frame(1. / 60.);
        click(&mut rt, x + w / 2., y);
        assert_eq!(preview, palette(&rt.state.settings, dark, false).side);
    }
    assert_eq!(rt.state.settings.theme, theme);
}

#[test]
fn glass_keeps_the_diff_content_at_full_opacity() {
    for layout in [DiffLayout::Unified, DiffLayout::Split] {
        let (mut state, id, _dir) = loaded_state(false, false);
        state.settings.diff_layout = layout;
        state.rebuild_diff(id, None);
        let mut rt = Runtime::new(
            state,
            view,
            (1200., 800.),
            Env {
                system_dark: true,
                scale: 1.,
            },
        );
        rt.frame(0.);
        let (_, opacity) = rt.presented("diff-view").unwrap();
        assert_eq!(
            opacity, 1.,
            "diff text and markers must not fade with the glass"
        );
    }
}

/// The backdrop-blur record's alpha is multiplied by the element's effective
/// opacity when Rune paints it, so a glass surface that fades in on the
/// default presence transition shows the sharp (unblurred) background through
/// its translucent fill for the whole fade. Every glass overlay surface must
/// therefore land at full opacity on its first presented frame, with its
/// settled blur sigma and fill alpha unchanged.
fn assert_glass_lands_at_full_opacity(
    rt: &mut Runtime<State>,
    key: &str,
    want_blur: f32,
    want_fill_a: f32,
) {
    for step in 0..16 {
        rt.frame(1. / 60.);
        let (_, opacity) = rt
            .presented(key)
            .unwrap_or_else(|| panic!("{key} presented at open step {step}"));
        assert!(
            (opacity - 1.).abs() < 0.01,
            "{key}: opacity {opacity} at open step {step}, want landed at 1 \
             (a presence fade dilutes the backdrop blur with sharp pixels)"
        );
        let info = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("{key} in elements at open step {step}"));
        assert_eq!(
            info.backdrop_blur, want_blur,
            "{key}: settled blur must not change"
        );
        assert!(
            (info.fill.a - want_fill_a).abs() < 0.001,
            "{key}: fill alpha {} at open step {step}, want settled {want_fill_a}",
            info.fill.a
        );
    }
}

#[test]
fn glass_overlays_land_at_full_opacity_on_their_first_opening_frame() {
    let (state, _id, _dir) = loaded_state(false, false);
    let menu_alpha = palette(&state.settings, false, false).menu.a;
    assert!(
        menu_alpha < 1.,
        "the default preset must be translucent: {menu_alpha}"
    );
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
    for _ in 0..30 {
        rt.frame(1. / 60.);
    }
    // Modal panel, opened by the Settings tool.
    let (x, y) = rt.find("settings").expect("settings button");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    assert_glass_lands_at_full_opacity(&mut rt, "overlay-panel", 18., menu_alpha);
    // Close it so the toast is not under a modal.
    let (x, y) = rt.find("settings-close").expect("settings close");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    for _ in 0..40 {
        rt.frame(1. / 60.);
    }
    assert!(rt.presented("overlay-panel").is_none());
    // Toast card: a bare notify plus a harmless handler click commits it.
    rt.state.notify_error("glass opener");
    let (x, y) = rt.find("diff-tools-split").expect("diff split segment");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    assert_glass_lands_at_full_opacity(&mut rt, "toast-1", 12., menu_alpha);
    // Tree context menu (rune_kit's anchored surface lands instantly).
    let (x, y) = rt.find("tree-b.txt").expect("tree row");
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    assert_glass_lands_at_full_opacity(&mut rt, "tree-actions-menu", 18., menu_alpha);
}

#[test]
fn glass_overlays_are_opaque_from_the_first_frame_when_transparency_is_off() {
    let (mut state, _id, _dir) = loaded_state(false, false);
    state.settings.light_transparency = Transparency::Off;
    assert_eq!(palette(&state.settings, false, false).menu.a, 1.);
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
    for _ in 0..30 {
        rt.frame(1. / 60.);
    }
    let (x, y) = rt.find("settings").expect("settings button");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    assert_glass_lands_at_full_opacity(&mut rt, "overlay-panel", 18., 1.);
}

#[test]
fn diff_tools_land_at_full_opacity_on_their_first_frame() {
    let (state, _id, _dir) = loaded_state(false, true);
    let menu_alpha = palette(&state.settings, false, false).menu.a;
    let mut rt = Runtime::new(
        state,
        view,
        (1200., 800.),
        Env {
            system_dark: false,
            scale: 2.,
        },
    );
    rt.frame(0.);
    for _ in 0..30 {
        rt.frame(1. / 60.);
    }
    // The Diff button toggles Diff/File; leave and re-enter Diff so the
    // tools mount after the first frame, as they do in the window.
    let (x, y) = rt.find("mode-diff").expect("Diff toggle");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    for _ in 0..40 {
        rt.frame(1. / 60.);
    }
    assert!(rt.presented("diff-tools").is_none());
    let (x, y) = rt.find("mode-diff").expect("Diff toggle");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    assert_glass_lands_at_full_opacity(&mut rt, "diff-tools", 12., menu_alpha);
}

/// The texts the Content pane (the Overview when nothing is selected)
/// actually shows, read back from the presented tree.
fn overview_texts(state: State) -> Vec<String> {
    let mut rt = Runtime::new(
        state,
        view,
        (1200.0, 800.0),
        Env {
            system_dark: false,
            scale: 1.,
        },
    );
    rt.frame(0.0);
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    rt.elements()
        .into_iter()
        .filter(|element| element.path.contains("content-pane"))
        .filter_map(|element| element.text)
        .collect()
}

#[test]
fn the_overview_empty_state_names_the_selection_not_the_changes() {
    // No changes and nothing selected: a clean repository loaded with no
    // selection (`load_view` with `None`), so the comparison is empty and
    // no file is open. The Overview must say that no file is selected and
    // scope the zero-change fact to the comparison in its subtitle; the
    // bare "No changes" title belongs to the Changes pane alone.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::write(root.join("a.txt"), "one\n").unwrap();
    git(root, &["init", "-q"]);
    git(root, &["add", "a.txt"]);
    git(root, &["commit", "-qm", "first"]);
    let loaded = crate::load::load_view(
        1,
        root.to_path_buf(),
        ViewRequest::WorkingTree,
        None,
        crate::load::ReadContext::default(),
    )
    .unwrap();
    assert!(
        loaded.changes.changes.is_empty() && loaded.file.is_none() && loaded.files.is_empty(),
        "fixture: a clean comparison with nothing selected"
    );
    let mut state = State::new(Prefs::memory(), Arc::new(Shared::default()), None);
    let id = state.tabs.open(
        1,
        root.to_path_buf(),
        "repo".into(),
        ViewPoint::diff(ViewRequest::WorkingTree),
    );
    state.views.insert(id, crate::app::TabData::loaded(loaded));
    state.rebuild_diff(id, None);
    state.window_width = 1200.0;
    let texts = overview_texts(state);
    assert!(
        texts.iter().any(|text| text == "No file selected"),
        "no changes, nothing selected: the Overview titles the selection: {texts:?}"
    );
    assert!(
        texts.iter().any(|text| text
            == "This comparison has no changes. \
                                Select a file to read its contents."),
        "no changes, nothing selected: the subtitle scopes the fact: {texts:?}"
    );
    assert!(
        !texts.iter().any(|text| text == "No changes"),
        "no changes, nothing selected: the Overview never reuses the \
         Changes pane's empty title: {texts:?}"
    );

    // Changes exist but nothing is selected and no preview could be read:
    // the loaded view's files are cleared to stand in for every whole-diff
    // read having failed, which is the state the branch keys on.
    let (mut state, id, _dir) = loaded_state(false, false);
    state
        .views
        .get_mut(&id)
        .unwrap()
        .view
        .as_mut()
        .expect("a loaded view")
        .files
        .clear();
    state.rebuild_diff(id, None);
    let view = state.active_view().expect("a loaded view");
    assert!(
        view.file.is_none() && view.files.is_empty() && !view.changes.changes.is_empty(),
        "fixture: changes present, nothing selected, no preview read"
    );
    let texts = overview_texts(state);
    assert!(
        texts.iter().any(|text| text == "No preview available"),
        "changes present, no preview: the Overview says so: {texts:?}"
    );
    assert!(
        texts
            .iter()
            .any(|text| text == "Select a file to read its contents."),
        "changes present, no preview: the subtitle still prompts selection: {texts:?}"
    );
    assert!(
        !texts.iter().any(|text| text == "No changes"),
        "changes present, no preview: no Changes-pane title leaks in: {texts:?}"
    );
}

#[test]
fn the_file_gutter_column_continues_below_the_last_line() {
    // A short file in a tall window: the text ends long before the viewport
    // bottom. The line-number column is a fixed element, so its tint and
    // width must run the full height of the body (through the reserved
    // bottom strip) even though the numbers end with the last line, in both
    // wrap modes and themes. The kit gutter itself stays transparent; the
    // column behind it carries the header tint exactly once.
    let committed: String = (1..=28).map(|line| format!("line {line}\n")).collect();
    let working = committed.replacen("line 28\n", "line 28 changed\n", 1);
    for wrap in [false, true] {
        for dark in [false, true] {
            let (mut state, _id, _dir) = loaded_state_with_texts(false, true, &committed, &working);
            state.settings.wrap = wrap;
            state.set_mode(SourceMode::File);
            let mut rt = Runtime::new(
                state,
                view,
                (1200.0, 800.0),
                Env {
                    system_dark: dark,
                    scale: 1.,
                },
            );
            rt.set_system_scroll_bars(rune::ScrollBars::Always);
            rt.frame(0.0);
            for _ in 0..10 {
                rt.frame(1.0 / 60.0);
            }
            let label = format!("wrap={wrap} dark={dark}");
            let p = palette(&rt.state.settings, dark, false);
            let (body, _) = rt.presented("file-body").expect("the file body draws");
            let (column, _) = rt
                .presented("file-gutter-column")
                .unwrap_or_else(|| panic!("{label}: the gutter column draws"));
            let (gutter, _) = rt
                .presented("gutter")
                .unwrap_or_else(|| panic!("{label}: the line-number gutter draws"));
            let fill_of = |key: &str| {
                rt.elements()
                    .into_iter()
                    .find(|e| e.path.ends_with(key))
                    .map(|e| e.fill)
                    .unwrap_or_else(|| panic!("{label}: element {key} draws"))
            };
            let column_fill = fill_of("/file-gutter-column");
            let gutter_fill = fill_of("/gutter");
            let border_of = |key: &str| {
                rt.elements()
                    .into_iter()
                    .find(|e| e.path.ends_with(key))
                    .map(|e| e.border_color)
                    .unwrap_or_else(|| panic!("{label}: element {key} draws"))
            };
            let column_border = border_of("/file-gutter-column");
            let gutter_border = border_of("/gutter");
            assert!(
                (column[0] - body[0]).abs() < 1.0 && (column[2] - gutter[2]).abs() < 1.0,
                "{label}: the column sits under the gutter numbers: column {column:?}, gutter {gutter:?}"
            );
            assert!(
                gutter[3] < body[3] - 40.0,
                "{label}: the short file's numbers end above the viewport bottom: gutter {gutter:?}, body {body:?}"
            );
            assert!(
                column[3] >= body[3] - 1.0
                    && (column[1] + column[3] - (body[1] + body[3])).abs() < 13.0,
                "{label}: the column runs the body's full height (through the bottom strip): column {column:?}, body {body:?}"
            );
            assert_eq!(
                column_fill, p.header,
                "{label}: the column carries the header tint over the pane"
            );
            assert_eq!(
                gutter_fill.a, 0.0,
                "{label}: the kit gutter fill is transparent so the tint is laid once: {:?}",
                gutter_fill
            );
            // One border line, drawn by the fixed column alone: the kit
            // gutter's right border is cleared, so nothing overlaps at the
            // joint below the last line where the column's line continues.
            assert!(
                matches!(column_border, Some(c) if c.a > 0.0),
                "{label}: the fixed column draws the gutter border: {column_border:?}"
            );
            assert!(
                gutter_border.is_none_or(|c| c.a == 0.0),
                "{label}: the kit gutter draws no border of its own: {gutter_border:?}"
            );
        }
    }
}

#[test]
fn the_diff_strip_paints_in_the_normal_row_colour() {
    // The diff root fill paints the reserved strips and the corner; it must
    // be the normal (context) row colour — the opaque pane code colour —
    // in both themes, so no band shows beside or below the rows.
    for dark in [false, true] {
        let (state, _id, _dir) = loaded_state(false, true);
        let mut rt = Runtime::new(
            state,
            view,
            (1200.0, 800.0),
            Env {
                system_dark: dark,
                scale: 1.,
            },
        );
        rt.frame(0.0);
        for _ in 0..10 {
            rt.frame(1.0 / 60.0);
        }
        let p = palette(&rt.state.settings, dark, false);
        let expected = p.code.alpha(1.0);
        let root_fill = rt
            .elements()
            .into_iter()
            .find(|e| e.path.ends_with("/diff-view"))
            .map(|e| e.fill)
            .unwrap_or_else(|| panic!("dark={dark}: the diff root draws"));
        assert_eq!(
            root_fill, expected,
            "dark={dark}: the diff root (and its strips) paint in the normal row colour"
        );
        let context_row = rt
            .elements()
            .into_iter()
            .find(|e| {
                e.path.contains("diff-view")
                    && e.path.contains("/rows/")
                    && !e.path.contains("/gutter")
                    && e.fill == expected
            })
            .unwrap_or_else(|| panic!("dark={dark}: a context row paints in the root colour"));
        assert!(
            context_row.rect[3] > 0.0,
            "dark={dark}: the matching row is a drawn context row: {context_row:?}"
        );
    }
}

#[test]
fn a_single_file_diff_keeps_its_gutter_column_below_the_last_row() {
    // A single selected file is one continuous run of lines, like the file
    // view: its annotation gutter column is a fixed element behind the
    // rows, running the panel's full height (through the bottom strip)
    // even though the rows end above the viewport bottom. The whole-
    // comparison overview is exempt: no fixed column there.
    for wrap in [false, true] {
        let (mut state, _id, _dir) = loaded_state(false, true);
        state.settings.wrap = wrap;
        let mut rt = Runtime::new(
            state,
            view,
            (1200.0, 800.0),
            Env {
                system_dark: false,
                scale: 1.,
            },
        );
        rt.frame(0.0);
        for _ in 0..10 {
            rt.frame(1.0 / 60.0);
        }
        let label = format!("wrap={wrap}");
        let p = palette(&rt.state.settings, false, false);
        let (root, _) = rt
            .presented("diff-view")
            .unwrap_or_else(|| panic!("{label}: the diff root draws"));
        let (column, _) = rt
            .presented("diff-gutter-column")
            .unwrap_or_else(|| panic!("{label}: the single-file gutter column draws"));
        let gutter = rt
            .elements()
            .into_iter()
            .find(|e| e.path.contains("diff-view") && e.path.ends_with("/gutter"))
            .map(|e| e.rect)
            .unwrap_or_else(|| panic!("{label}: a diff row gutter draws"));
        assert!(
            (column[0] - root[0]).abs() < 1.0
                && ((gutter[0] + gutter[2]) - (column[0] + column[2])).abs() < 1.0,
            "{label}: the column sits under the row gutters, right edges aligned after the five-digit shift: column {column:?}, gutter {gutter:?}"
        );
        assert!(
            (column[3] - root[3]).abs() < 1.0,
            "{label}: the column runs the diff's full height: column {column:?}, root {root:?}"
        );
        let column_fill = rt
            .elements()
            .into_iter()
            .find(|e| e.path.ends_with("/diff-gutter-column"))
            .map(|e| e.fill)
            .unwrap_or_else(|| panic!("{label}: the gutter column element draws"));
        assert_eq!(
            column_fill, p.header,
            "{label}: the column carries the header tint over the pane"
        );
    }
    // The overview (no single file selected) keeps no fixed column.
    let (state, _id, _dir) = loaded_state(false, false);
    let mut rt = Runtime::new(
        state,
        view,
        (1200.0, 800.0),
        Env {
            system_dark: false,
            scale: 1.,
        },
    );
    rt.frame(0.0);
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        rt.presented("diff-gutter-column").is_none(),
        "the whole-comparison overview has no fixed gutter column"
    );
}

#[test]
fn the_file_gutter_is_five_digits_wide_and_grows_at_six() {
    // The line-number column is five digits wide whatever the file (the
    // kit measure for five `8` glyphs plus its symmetric padding), in both
    // wrap modes, and widens to the six-digit measure only when the file's
    // own numbers reach six digits. The fixed column and the kit gutter
    // carry that same width, so the numbers never drift from the column.
    // The six-digit case runs unwrapped only (the standalone gutter): the
    // wrapped case above pins `gutter_digits(5)` wiring on 28 lines, and
    // the expansion past five digits is the kit's own digit resolution,
    // shared by both modes.
    for (lines, digits, wraps) in [
        (28usize, 5usize, [false, true].as_slice()),
        (100_000, 6, [false].as_slice()),
    ] {
        let committed: String = (1..=lines).map(|line| format!("line {line}\n")).collect();
        let working = committed.replacen(
            &format!("line {lines}\n"),
            &format!("line {lines} changed\n"),
            1,
        );
        for &wrap in wraps {
            let (mut state, _id, _dir) = loaded_state_with_texts(false, true, &committed, &working);
            state.settings.wrap = wrap;
            state.set_mode(SourceMode::File);
            let mut rt = Runtime::new(
                state,
                view,
                (1200.0, 800.0),
                Env {
                    system_dark: false,
                    scale: 1.,
                },
            );
            rt.frame(0.0);
            for _ in 0..10 {
                rt.frame(1.0 / 60.0);
            }
            let label = format!("lines={lines} wrap={wrap}");
            let style = super::theme::code_font(&rt.state);
            let expected = rune_kit::code_editor::gutter_width_for_digits(digits, style);
            let (gutter, _) = rt
                .presented("gutter")
                .unwrap_or_else(|| panic!("{label}: the line-number gutter draws"));
            let (column, _) = rt
                .presented("file-gutter-column")
                .unwrap_or_else(|| panic!("{label}: the gutter column draws"));
            assert!(
                (gutter[2] - expected).abs() < 1.0,
                "{label}: the kit gutter is the {digits}-digit measure: gutter {gutter:?}, expected {expected}"
            );
            assert!(
                (column[2] - expected).abs() < 1.0,
                "{label}: the fixed column is the {digits}-digit measure: column {column:?}, expected {expected}"
            );
        }
    }
}

#[test]
fn a_single_file_diff_gutter_is_five_digits_wide_and_grows_at_six() {
    // A single file's diff gutter is shifted to the five-digit measure
    // whatever the file: the fixed column takes that width, the diff root
    // is padded left by the same extra, and the kit gutter's right edge
    // lands on the column's right edge. At six digits the kit gutter is
    // already wider than five, so no shift is needed and the column simply
    // follows it. The column width is the same for a three-line and a
    // 28-line file, and wider once numbers reach six digits.
    let measure = |committed: &str, working: &str| {
        let (state, _id, _dir) = loaded_state_with_texts(false, true, committed, working);
        let mut rt = Runtime::new(
            state,
            view,
            (1200.0, 800.0),
            Env {
                system_dark: false,
                scale: 1.,
            },
        );
        rt.frame(0.0);
        for _ in 0..10 {
            rt.frame(1.0 / 60.0);
        }
        let (column, _) = rt
            .presented("diff-gutter-column")
            .expect("the single-file gutter column draws");
        let gutter = rt
            .elements()
            .into_iter()
            .find(|e| e.path.contains("diff-view") && e.path.ends_with("/gutter"))
            .map(|e| e.rect)
            .expect("a diff row gutter draws");
        (column, gutter)
    };
    let three = measure("one\ntwo\n", "one\ntwo\nthree\n");
    let committed28: String = (1..=28).map(|line| format!("line {line}\n")).collect();
    let working28 = committed28.replacen("line 28\n", "line 28 changed\n", 1);
    let short = measure(&committed28, &working28);
    for (label, (column, gutter)) in [("three lines", three), ("28 lines", short)] {
        assert!(
            (column[2] - short.0[2]).abs() < 1.0,
            "{label}: the column is the same five-digit width for every short file: {column:?} vs {short:?}"
        );
        assert!(
            column[2] > gutter[2] + 1.0,
            "{label}: the short file's column is wider than the kit's natural gutter (the shift): column {column:?}, gutter {gutter:?}"
        );
        assert!(
            ((gutter[0] + gutter[2]) - (column[0] + column[2])).abs() < 1.0,
            "{label}: the kit gutter's right edge lands on the column's: column {column:?}, gutter {gutter:?}"
        );
    }
    let committed_big: String = (1..=100_000).map(|line| format!("line {line}\n")).collect();
    let working_big = committed_big.replacen("line 100000\n", "line 100000 changed\n", 1);
    let (column, gutter) = measure(&committed_big, &working_big);
    assert!(
        column[2] > short.0[2] + 1.0,
        "six-digit numbers widen the column: column {column:?} vs short {short:?}"
    );
    assert!(
        (column[2] - gutter[2]).abs() < 1.0,
        "at six digits no shift is needed, the column follows the kit gutter: column {column:?}, gutter {gutter:?}"
    );
    assert!(
        ((gutter[0] + gutter[2]) - (column[0] + column[2])).abs() < 1.0,
        "at six digits the right edges still align: column {column:?}, gutter {gutter:?}"
    );
}

#[test]
fn the_diff_follows_the_text_size_setting() {
    // The diff draws code and line numbers in the same text style the file
    // view uses, so the font-size setting moves both: row height and the
    // five-digit gutter's measured width grow with it, and the column's
    // right edge still lands on the kit gutter's at either size (the lane
    // measure and the drawn font are the same face).
    let measure = |font_size: f32| {
        let (mut state, _id, _dir) = loaded_state(false, true);
        state.settings.font_size = font_size;
        state.set_mode(SourceMode::Diff);
        let mut rt = Runtime::new(
            state,
            view,
            (1200.0, 800.0),
            Env {
                system_dark: false,
                scale: 1.,
            },
        );
        rt.frame(0.0);
        for _ in 0..10 {
            rt.frame(1.0 / 60.0);
        }
        let row_h = rt
            .elements()
            .into_iter()
            .find(|e| e.path.contains("/rows/") && e.rect[3] > 1.0)
            .map(|e| e.rect[3])
            .expect("a diff row draws");
        let (column, _) = rt
            .presented("diff-gutter-column")
            .expect("the single-file gutter column draws");
        let gutter = rt
            .elements()
            .into_iter()
            .find(|e| e.path.contains("diff-view") && e.path.ends_with("/gutter"))
            .map(|e| e.rect)
            .expect("a diff row gutter draws");
        (row_h, column, gutter)
    };
    let (row_small, column_small, gutter_small) = measure(10.0);
    let (row_large, column_large, gutter_large) = measure(20.0);
    assert!(
        row_large > row_small + 5.0,
        "diff row height follows font_size: 10pt row {row_small}, 20pt row {row_large}"
    );
    assert!(
        column_large[2] > column_small[2] + 5.0,
        "the five-digit gutter measures in the diff font: 10pt column {column_small:?}, 20pt column {column_large:?}"
    );
    for (label, column, gutter) in [
        ("10pt", &column_small, &gutter_small),
        ("20pt", &column_large, &gutter_large),
    ] {
        assert!(
            ((gutter[0] + gutter[2]) - (column[0] + column[2])).abs() < 1.0,
            "{label}: the kit gutter's right edge lands on the column's: column {column:?}, gutter {gutter:?}"
        );
    }
}

#[test]
fn search_exposes_every_returned_hit() {
    let (mut state, _, _dir) = loaded_state(false, false);
    state.overlay = Overlay::Search;
    let path = gitto_core::RepoPath::parse(b"a.txt").unwrap();
    state.search_mut().results = Some(gitto_core::SearchResults {
        hits: (1..=101)
            .map(|line| gitto_core::SearchHit {
                path: path.clone(),
                line,
                text: b"match".to_vec(),
            })
            .collect(),
        truncated: false,
    });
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
    assert!(rt.find("search-hit-100").is_some());
}

#[test]
fn theme_options_support_arrow_navigation() {
    use crate::settings::ThemeChoice;
    let (mut state, _, _dir) = loaded_state(false, false);
    state.settings.theme = ThemeChoice::System;
    state.open_settings();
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
    for _ in 0..20 {
        rt.frame(1. / 60.);
    }
    let (x, y) = rt.find("setting-Theme-1").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert_eq!(rt.state.settings.theme, ThemeChoice::Light);
    rt.key(KeyEvent {
        key: Key::Right,
        mods: Mods::NONE,
    });
    rt.frame(0.02);
    assert_eq!(rt.state.settings.theme, ThemeChoice::Dark);
}

#[test]
fn revision_picker_mounts_distant_choices_only_after_scrolling() {
    let (mut state, _, _dir) = loaded_state(false, false);
    state.open_revisions();
    let Overlay::Revisions(picker) = &mut state.overlay else {
        unreachable!()
    };
    picker.choices = (0..500)
        .map(|i| (gitto_core::Endpoint::Branch(format!("topic-{i}")), false))
        .collect();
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
    for _ in 0..20 {
        rt.frame(1. / 60.);
    }
    assert!(rt.find("revision-Branch-topic-0").is_some());
    assert!(rt.find("revision-Branch-topic-499").is_none());
    let (x, y) = rt.find("revision-list").unwrap();
    rt.wheel(x, y, -20000.);
    for _ in 0..60 {
        rt.frame(1. / 60.);
    }
    assert!(rt.find("revision-Branch-topic-499").is_some());
}

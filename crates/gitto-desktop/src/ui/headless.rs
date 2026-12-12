use super::theme::{HEADER, TITLEBAR};
use super::*;
use crate::app::{Overlay, Shared, State};
use crate::load::Selection;
use crate::session::SourceMode;
use crate::session::ViewPoint;
use crate::settings::{DiffLayout, TabPlacement};
use gitto_core::ViewRequest;
use rune::prefs::Prefs;
use rune::{Env, Runtime};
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

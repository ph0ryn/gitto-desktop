//! Desktop workspace, repository tabs and browsing panes.

use rune::{Cx, El, SystemMaterial, col, el};

use crate::app::State;

use chrome::{start_screen, titlebar, window_titlebar};
use overlays::overlay;
use panes::commits::commit_context_menu;
use panes::files::tree_context_menu;
use status::{status_bar, toast_stack};
use theme::palette;
use workspace::workspace;

mod chrome;
mod overlays;
mod panes;
mod settings;
mod status;
mod theme;
mod widgets;
mod workspace;

#[cfg(test)]
mod headless;
#[cfg(test)]
mod tests;

pub use theme::Palette;

pub fn base_titlebar() -> rune::Titlebar {
    window_titlebar()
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

    let mut shell = col()
        .key("shell")
        .fill(p.titlebar)
        .linear_gradient(
            2.1,
            [
                (0., p.accent.alpha(0.13)),
                (0.46, rune::Color::TRANSPARENT),
                (1., p.accent.alpha(0.07)),
            ],
        )
        .w_full()
        .h_full();
    shell = shell.child(titlebar(
        state,
        &p,
        cx.layout_size("header-left").map(|size| size[0]),
    ));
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
    // Toasts sit above modal overlays too: an error raised inside Settings
    // (installing the launcher) must stay visible over its scrim.
    if let Some(toasts) = toast_stack(state, &p) {
        root = root.child(toasts);
    }
    let mut menus = Vec::new();
    chrome::pin_menu(state, &p, &mut menus);
    tree_context_menu(state, &p, &mut menus);
    commit_context_menu(state, &p, &mut menus);
    root.children(menus)
}

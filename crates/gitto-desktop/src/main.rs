//! gitto desktop entry point.
//!
//! The window owns the IPC endpoint: the first instance binds it, and a second
//! instance forwards `activate` and exits. Directory arguments on the command
//! line are not accepted; the launcher never passes them, and Rune's headless
//! flags (`--snap`, `--tree`, `--script`) keep working.

#![forbid(unsafe_code)]

use std::sync::Arc;

use gitto_desktop::app::{self, Shared, State};
use gitto_desktop::settings::{DiffLayout, TabPlacement, ThemeChoice};
use gitto_desktop::{ipc, ui};
use rune::{App, AppSpec, Waker};

const APP_ID: &str = "dev.gitto.gitto";

fn headless() -> bool {
    std::env::args().skip(1).any(|argument| {
        matches!(
            argument.as_str(),
            "--snap"
                | "--tree"
                | "--script"
                | "--trace"
                | "--strip"
                | "--video"
                | "--html"
                | "--help"
                | "-h"
                | "--version"
        ) || argument.starts_with("--snap=")
            || argument.starts_with("--scene")
    })
}

fn main() {
    let headless = headless();
    let shared = Arc::new(Shared::default());
    let server = match app::start_server(Arc::clone(&shared), headless) {
        Ok(server) => server,
        Err(ipc::ServerError::AlreadyRunning) => {
            // A window already owns the endpoint: bring it forward and stop.
            if !app::forward_activate() {
                eprintln!("gitto: another window is running but did not answer");
                std::process::exit(1);
            }
            return;
        }
        Err(error) => {
            eprintln!("gitto: cannot listen for open requests: {error}");
            None
        }
    };

    let prefs = rune::prefs::Prefs::open(APP_ID);
    let state = State::new(prefs, shared, server);

    let spec = AppSpec::<State> {
        min_size: Some((760.0, 420.0)),
        scenes: &[
            ("vertical", |state: &mut State| {
                state.settings.tab_placement = TabPlacement::Left;
                state.sync_rail();
            }),
            ("dark", |state: &mut State| {
                state.settings.theme = ThemeChoice::Dark;
            }),
            ("light", |state: &mut State| {
                state.settings.theme = ThemeChoice::Light;
            }),
            ("focus", |state: &mut State| {
                state.layout.focus = true;
            }),
            ("settings", |state: &mut State| {
                state.settings_category = 0;
                state.overlay = gitto_desktop::app::Overlay::Settings;
            }),
            ("split", |state: &mut State| {
                state.settings.diff_layout = DiffLayout::Split;
            }),
            ("compare", |state: &mut State| {
                state.open_compare();
            }),
            ("find", |state: &mut State| {
                state.find.open = true;
                state.find.query.text = "disk".to_owned();
                state.recompute_find();
            }),
            ("file", |state: &mut State| {
                state.set_mode(gitto_desktop::session::SourceMode::File);
            }),
            ("search", |state: &mut State| {
                state.open_search();
                state.search_mut().query.text = "disk".to_owned();
                state.run_search();
            }),
            ("shortcuts", |state: &mut State| {
                state.settings_category = 4;
                state.overlay = gitto_desktop::app::Overlay::Settings;
            }),
        ],
        setup: Some(|state: &mut State, waker: Waker| state.setup(waker)),
        poll: Some(|state: &mut State, seconds: f64, tx: &mut rune::Tx| state.poll(seconds, tx)),
        on_key: Some(gitto_desktop::app::handle_key),
        ..AppSpec::without_init("gitto", (1470.0, 900.0), ui::view)
    };
    let application = App::new(spec).with_state(state).transparent(true);
    // macOS only: Rune centres the native traffic lights in this titlebar
    // band unless it places them (see `ui::base_titlebar`), and the view
    // re-places them per tab placement. Other platforms keep their native
    // frame, which already positions its own controls.
    #[cfg(target_os = "macos")]
    let application = application.titlebar(ui::base_titlebar());
    application.run();
}

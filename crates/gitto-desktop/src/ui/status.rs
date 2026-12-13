//! The bottom status bar.

use rune::{Color, El, GridTrack, Icon, col, icon, row, text};
use rune_kit::glyphs as g;

use crate::app::{State, ToastSeverity};
use crate::settings::Pane;

use super::theme::{Palette, small};

/// Panel-layout glyphs for the footer pane toggles (left panel, right panel
/// with change rows). Commits reuses the kit clock (history).
static PANEL_LEFT: Icon = Icon {
    name: "gitto-panel-left",
    view: 16.0,
    body: r#"<path d="M2.5 3.5h11v9h-11z" stroke="currentColor" stroke-linejoin="round"/><path d="M6 3.5v9" stroke="currentColor"/>"#,
};
static PANEL_RIGHT: Icon = Icon {
    name: "gitto-panel-right",
    view: 16.0,
    body: r#"<path d="M2.5 3.5h11v9h-11z" stroke="currentColor" stroke-linejoin="round"/><path d="M10 3.5v9" stroke="currentColor"/><path d="M4 6.2h3M4 8h3M4 9.8h2" stroke="currentColor" stroke-linecap="round"/>"#,
};

/// A footer pane toggle (Zed-style): highlighted while its pane is open,
/// muted while folded.
fn pane_button(p: &Palette, pane: Pane, title: &str, shown: bool, glyph: &'static Icon) -> El {
    let key = format!("status-toggle-{}", title.to_lowercase());
    let label = format!("Toggle {title} pane");
    row()
        .key(key)
        .size(30., 24.)
        .center()
        .radius(10.)
        .border(1., p.border)
        .cursor(rune::Cursor::Pointer)
        .focusable(true)
        .role("button")
        .label(label.clone())
        .help(label)
        .checked(shown)
        .fill(if shown { p.selection } else { p.control })
        .hover(p.hover)
        .press(p.selection)
        .on_press(move |s: &mut State, tx: &mut rune::Tx| s.toggle_pane_committed(pane, tx))
        .child(icon(glyph, 15.).color(if shown { p.accent } else { p.muted }))
}

pub(super) fn status_bar(state: &State, p: &Palette) -> El {
    let shown = state.layout.shown();
    let has_tab = state.tabs.active_tab().is_some();
    // The left cell: the Files toggle and the worktree path, which grows
    // and truncates into whatever the cell is given.
    let mut left = row().gap(10.0).center_y().min_w(0.0);
    if has_tab {
        left = left.child(pane_button(
            p,
            Pane::Files,
            "Files",
            shown.files,
            &PANEL_LEFT,
        ));
    }
    let name = state
        .tabs
        .active_tab()
        .map(|tab| tab.worktree.display().to_string())
        .unwrap_or_else(|| "gitto".to_owned());
    left = left.child(
        text(name.clone())
            .help_when_truncated(name)
            .font(small(state))
            .color(p.muted)
            .truncate()
            .min_w(0.)
            .shrink()
            .grow(1.),
    );
    // The right cell: the file size and UTF-8 marks with the Changes and
    // Commits toggles at the far end. The diff layout and wrap switches
    // float in the Content pane while a diff is showing
    // (`ui/panes/content.rs`); the bar keeps only the size.
    let mut right = row().gap(10.0).center_y().justify_end().min_w(0.0);
    if has_tab {
        if let Some(size) = state.active_file_size() {
            right = right.child(
                text(format_file_size(size))
                    .key("status-file-size")
                    .font(small(state))
                    .color(p.muted),
            );
        }
        right = right
            .child(text("UTF-8").font(small(state)).color(p.muted))
            .child(pane_button(
                p,
                Pane::Changes,
                "Changes",
                shown.changes,
                &PANEL_RIGHT,
            ))
            .child(pane_button(
                p,
                Pane::Commits,
                "Commits",
                shown.commits,
                &g::CLOCK,
            ));
    }
    // Three columns, `1fr auto 1fr`: the flexible sides share the leftover
    // width equally (minimum 0 so the left cell can shrink into truncation),
    // so the auto centre column — the version label — sits at the footer's
    // centre however wide either side's contents are. A plain centred flex
    // child would drift with the asymmetric sides. The symmetric padding
    // keeps the content box's centre on the footer's.
    row()
        .key("statusbar")
        .w_full()
        .h(STATUS)
        .px(14.0)
        .gap(10.0)
        .center_y()
        .grid_columns(&[
            GridTrack::new(0.0, 1.0),
            GridTrack::auto(),
            GridTrack::new(0.0, 1.0),
        ])
        .child(left)
        .child(
            text(version_label())
                .key("status-version")
                .font(small(state))
                .color(p.muted),
        )
        .child(right)
}

/// The toasts floating above the footer's right end, newest nearest the
/// bottom edge. Event toasts dismiss themselves on their own timer (the
/// × is only an early exit); the Searching… indicator is state-bound: it
/// is present exactly while the selected tab's search is pending and
/// leaves the moment its outcome lands, never on a timer.
pub(super) fn toast_stack(state: &State, p: &Palette) -> Option<El> {
    if state.toasts.is_empty() && !state.searching() {
        return None;
    }
    let mut stack = col()
        .key("toasts")
        .pin(None, None, Some(12.0), Some(STATUS + 12.0))
        .gap(8.0)
        .items_end()
        // No presence fade: it would dilute each card's backdrop blur with
        // the sharp background behind it (see `overlays::scrim`).
        .transition(rune::Transition::none())
        // A dismissed or expired toast leaves at once; the default exit
        // spring would keep it presented well past its deadline.
        .child_exit_motion(rune::Anim::INSTANT);
    if state.searching() {
        stack = stack.child(
            toast_shell("toast-searching", p)
                .child(text("Searching…").font(small(state)).color(p.muted)),
        );
    }
    for toast in &state.toasts {
        let id = toast.id;
        let color = match toast.severity {
            ToastSeverity::Error => p.deletion,
            ToastSeverity::Info => p.text,
        };
        stack = stack.child(
            toast_shell(&format!("toast-{id}"), p)
                .child(
                    // No grow/max_w here: in the shrink-to-fit row they
                    // collapse the text to its longest word. Wrap anywhere
                    // so a long path breaks instead of forcing the card
                    // past the window edge (the row's max_w caps it).
                    text(toast.text.clone())
                        .font(small(state))
                        .color(color)
                        .wrap()
                        .wrap_anywhere()
                        .min_w(0.0)
                        .shrink(),
                )
                .child(
                    row()
                        .key(format!("toast-close-{id}"))
                        .size(20.0, 20.0)
                        .center()
                        .radius(10.)
                        .border(1., p.border)
                        .cursor(rune::Cursor::Pointer)
                        .focusable(true)
                        .role("button")
                        .label("Dismiss")
                        .hover(p.hover)
                        .press(p.selection)
                        .on_press(move |s: &mut State| s.dismiss_toast(id))
                        .child(text("×").font(small(state)).color(p.muted)),
                ),
        );
    }
    Some(stack)
}

/// One toast's card, after the floating diff tools (`ui/panes/content.rs`).
fn toast_shell(key: &str, p: &Palette) -> El {
    row()
        .key(key.to_owned())
        .max_w(420.0)
        .padding(10.0)
        .gap(8.0)
        .center_y()
        .radius(8.0)
        .fill(p.menu)
        .backdrop_blur(12.0)
        .transition(rune::Transition::none())
        .border(1.0, p.border)
        .shadow(6.0, 12.0, Color::BLACK.alpha(0.25))
}

// ----- overlays ----------------------------------------------------------------

const STATUS: f32 = 36.0;

/// The version label centred in the footer. The version is the one Cargo
/// stamps at build time: this crate inherits the workspace version
/// (`version.workspace = true`), so the label tracks the root
/// `Cargo.toml` version with no second string to keep in sync.
pub(super) fn version_label() -> String {
    format!("gitto-desktop v{}", env!("CARGO_PKG_VERSION"))
}

/// Human-readable byte size for the footer: plain bytes below 1 KiB, then
/// one-decimal binary units (`12.3 KiB`, `1.5 MiB`). No formatter existed in
/// the codebase before this (only the integer-MiB limit message in
/// `app.rs`), so this is the addition.
pub(super) fn format_file_size(bytes: u64) -> String {
    const KIB: u64 = 1024;
    const MIB: u64 = 1024 * KIB;
    const GIB: u64 = 1024 * MIB;
    if bytes < KIB {
        format!("{bytes} B")
    } else if bytes < MIB {
        format!("{:.1} KiB", bytes as f64 / KIB as f64)
    } else if bytes < GIB {
        format!("{:.1} MiB", bytes as f64 / MIB as f64)
    } else {
        format!("{:.1} GiB", bytes as f64 / GIB as f64)
    }
}

#[cfg(test)]
mod tests {
    use super::{format_file_size, version_label};

    #[test]
    fn version_label_names_the_app_and_its_version() {
        assert_eq!(
            version_label(),
            format!("gitto-desktop v{}", env!("CARGO_PKG_VERSION"))
        );
    }

    #[test]
    fn formats_byte_sizes() {
        assert_eq!(format_file_size(0), "0 B");
        assert_eq!(format_file_size(42), "42 B");
        assert_eq!(format_file_size(1023), "1023 B");
        assert_eq!(format_file_size(1024), "1.0 KiB");
        assert_eq!(format_file_size(1536), "1.5 KiB");
        assert_eq!(format_file_size(12_345), "12.1 KiB");
        assert_eq!(format_file_size(1024 * 1024), "1.0 MiB");
        assert_eq!(format_file_size(3 * 1024 * 1024 * 1024 / 2), "1.5 GiB");
    }
}

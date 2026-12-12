//! Appearance settings and pane widths, persisted through Rune's `Prefs`.
//!
//! Widths are kept as the points the user chose; the split ratios are computed
//! from the window width each frame, so a resize keeps the side panes at their
//! size and gives the change to Content (`ui.md`, "レイアウトと共通部品").

use rune::prefs::{Prefs, PrefsError};
use serde::{Deserialize, Serialize};

/// Preference key of [`Settings`].
pub const SETTINGS_KEY: &str = "settings";

/// Light, dark, or the system setting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeChoice {
    #[default]
    System,
    Light,
    Dark,
}

/// Where the tab strip is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TabPlacement {
    #[default]
    Top,
    Left,
}

/// Which colours the code and diff surfaces use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CodeColors {
    #[default]
    FollowTheme,
    Light,
    Dark,
}

/// Unified or side-by-side diff.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DiffLayout {
    #[default]
    Unified,
    Split,
}

/// Everything the Settings screen writes, applied immediately.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub theme: ThemeChoice,
    pub tab_placement: TabPlacement,
    /// The vertical tab rail is folded to icons only.
    pub rail_collapsed: bool,
    /// The tab strip is hidden entirely.
    pub tabs_hidden: bool,
    pub font_size: f32,
    /// Line height as a multiple of the font size.
    pub line_height: f32,
    pub wrap: bool,
    pub code_colors: CodeColors,
    pub diff_layout: DiffLayout,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: ThemeChoice::System,
            tab_placement: TabPlacement::Top,
            rail_collapsed: false,
            tabs_hidden: false,
            font_size: 13.0,
            line_height: 1.5,
            wrap: false,
            code_colors: CodeColors::FollowTheme,
            diff_layout: DiffLayout::Unified,
        }
    }
}

impl Settings {
    pub fn load(prefs: &Prefs) -> Settings {
        prefs.get(SETTINGS_KEY).unwrap_or_default()
    }

    pub fn save(&self, prefs: &mut Prefs) -> Result<(), PrefsError> {
        prefs.set(SETTINGS_KEY, self)
    }

    pub fn code_is_dark(&self, system_dark: bool) -> bool {
        match self.code_colors {
            CodeColors::FollowTheme => match self.theme {
                ThemeChoice::System => system_dark,
                ThemeChoice::Light => false,
                ThemeChoice::Dark => true,
            },
            CodeColors::Light => false,
            CodeColors::Dark => true,
        }
    }

    pub fn dark(&self, system_dark: bool) -> bool {
        match self.theme {
            ThemeChoice::System => system_dark,
            ThemeChoice::Light => false,
            ThemeChoice::Dark => true,
        }
    }
}

/// Standard widths in points (`ui.md`).
pub const RAIL_WIDTH: f32 = 180.0;
pub const FILES_WIDTH: f32 = 220.0;
pub const CHANGES_WIDTH: f32 = 260.0;
pub const COMMITS_WIDTH: f32 = 260.0;
/// Minimum widths, from the same table.
pub const RAIL_MIN: f32 = 140.0;
pub const FILES_MIN: f32 = 150.0;
pub const CHANGES_MIN: f32 = 190.0;
pub const COMMITS_MIN: f32 = 190.0;
/// Content never goes below this before the viewer scrolls horizontally.
pub const CONTENT_MIN: f32 = 360.0;

/// Which panes are shown. Content is never hidden.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneVisibility {
    pub rail: bool,
    pub files: bool,
    pub changes: bool,
    pub commits: bool,
}

impl Default for PaneVisibility {
    fn default() -> Self {
        Self {
            rail: false,
            files: true,
            changes: true,
            commits: true,
        }
    }
}

/// The widths the user chose, in points, per pane.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PaneLayout {
    pub rail: f32,
    pub files: f32,
    pub changes: f32,
    pub commits: f32,
    pub visibility: PaneVisibility,
    /// Focus Mode hides the other panes without forgetting their visibility.
    #[serde(default)]
    pub focus: bool,
}

impl Default for PaneLayout {
    fn default() -> Self {
        Self {
            rail: RAIL_WIDTH,
            files: FILES_WIDTH,
            changes: CHANGES_WIDTH,
            commits: COMMITS_WIDTH,
            visibility: PaneVisibility::default(),
            focus: false,
        }
    }
}

/// Widths for one frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaneWidths {
    pub rail: f32,
    pub files: f32,
    pub content: f32,
    pub changes: f32,
    pub commits: f32,
    /// The viewer is narrower than its minimum: it scrolls horizontally.
    pub scrolls: bool,
}

impl PaneWidths {
    /// Points taken by the panes to the left and right of Content.
    pub fn sides(&self) -> f32 {
        self.rail + self.files + self.changes + self.commits
    }

    pub fn total(&self) -> f32 {
        self.sides() + self.content
    }
}

impl PaneLayout {
    /// Visible panes after Focus Mode.
    pub fn shown(&self) -> PaneVisibility {
        if self.focus {
            PaneVisibility {
                rail: false,
                files: false,
                changes: false,
                commits: false,
            }
        } else {
            self.visibility
        }
    }

    /// Computes the pane widths for a viewer `available` points wide.
    ///
    /// The side panes keep their chosen widths while Content stays above its
    /// minimum; then they shrink to their minimums, and past that the viewer
    /// keeps its minimum total width and scrolls (`ui.md`: 狭幅時は最小幅→横スクロール).
    pub fn widths(&self, available: f32) -> PaneWidths {
        let shown = self.shown();
        let sides = [
            (shown.rail, self.rail, RAIL_MIN),
            (shown.files, self.files, FILES_MIN),
            (shown.changes, self.changes, CHANGES_MIN),
            (shown.commits, self.commits, COMMITS_MIN),
        ];
        let wanted: f32 = sides
            .iter()
            .filter(|(shown, _, _)| *shown)
            .map(|(_, width, _)| *width)
            .sum();
        let minimum: f32 = sides
            .iter()
            .filter(|(shown, _, _)| *shown)
            .map(|(_, _, min)| *min)
            .sum();
        let available = available.max(0.0);
        let mut widths = [0.0f32; 4];
        if available - wanted >= CONTENT_MIN {
            for (index, (shown, width, _)) in sides.iter().enumerate() {
                widths[index] = if *shown { *width } else { 0.0 };
            }
        } else if available - minimum >= CONTENT_MIN {
            // Each side takes its minimum; the space above the minimums is
            // shared in proportion to the chosen widths, so a resize moves every
            // divider by the same rule.
            let free = available - CONTENT_MIN - minimum;
            let over: f32 = sides
                .iter()
                .filter(|(shown, _, _)| *shown)
                .map(|(_, width, min)| (width - min).max(0.0))
                .sum();
            let scale = if over > 0.0 {
                (free / over).min(1.0)
            } else {
                0.0
            };
            for (index, (shown, width, min)) in sides.iter().enumerate() {
                widths[index] = if *shown {
                    *min + (width - min).max(0.0) * scale
                } else {
                    0.0
                };
            }
        } else {
            for (index, (shown, _, min)) in sides.iter().enumerate() {
                widths[index] = if *shown { *min } else { 0.0 };
            }
        }
        let sides_total: f32 = widths.iter().sum();
        let content = (available - sides_total).max(if sides_total + CONTENT_MIN > available {
            CONTENT_MIN
        } else {
            0.0
        });
        PaneWidths {
            rail: widths[0],
            files: widths[1],
            content,
            changes: widths[2],
            commits: widths[3],
            scrolls: sides_total + CONTENT_MIN > available,
        }
    }

    /// Default width of one pane, for the divider double-click.
    pub fn default_width(&self, pane: Pane) -> f32 {
        match pane {
            Pane::Rail => RAIL_WIDTH,
            Pane::Files => FILES_WIDTH,
            Pane::Changes => CHANGES_WIDTH,
            Pane::Commits => COMMITS_WIDTH,
        }
    }

    pub fn width_mut(&mut self, pane: Pane) -> &mut f32 {
        match pane {
            Pane::Rail => &mut self.rail,
            Pane::Files => &mut self.files,
            Pane::Changes => &mut self.changes,
            Pane::Commits => &mut self.commits,
        }
    }

    pub fn min_width(pane: Pane) -> f32 {
        match pane {
            Pane::Rail => RAIL_MIN,
            Pane::Files => FILES_MIN,
            Pane::Changes => CHANGES_MIN,
            Pane::Commits => COMMITS_MIN,
        }
    }

    pub fn max_width(pane: Pane) -> f32 {
        match pane {
            Pane::Rail => 320.0,
            Pane::Files => 520.0,
            Pane::Changes => 560.0,
            Pane::Commits => 560.0,
        }
    }
}

/// A resizable pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pane {
    Rail,
    Files,
    Changes,
    Commits,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_standard_widths_leave_content_the_rest() {
        let layout = PaneLayout::default();
        let widths = layout.widths(1470.0);
        assert_eq!(widths.files, FILES_WIDTH);
        assert_eq!(widths.changes, CHANGES_WIDTH);
        assert_eq!(widths.commits, COMMITS_WIDTH);
        assert_eq!(widths.rail, 0.0, "the rail is hidden by default");
        assert_eq!(widths.content, 1470.0 - 220.0 - 260.0 - 260.0);
        assert!(!widths.scrolls);
    }

    #[test]
    fn narrow_windows_shrink_the_sides_to_their_minimums() {
        let layout = PaneLayout::default();
        let widths = layout.widths(900.0);
        assert!(widths.files >= FILES_MIN && widths.files < FILES_WIDTH);
        assert!(widths.changes >= CHANGES_MIN && widths.changes < CHANGES_WIDTH);
        assert!(widths.content >= CONTENT_MIN);
        assert!(!widths.scrolls);
    }

    #[test]
    fn below_the_minimum_total_the_viewer_scrolls() {
        let layout = PaneLayout::default();
        let widths = layout.widths(500.0);
        assert_eq!(widths.files, FILES_MIN);
        assert_eq!(widths.changes, CHANGES_MIN);
        assert_eq!(widths.commits, COMMITS_MIN);
        assert_eq!(widths.content, CONTENT_MIN);
        assert!(widths.scrolls);
        assert!(widths.total() > 500.0);
    }

    #[test]
    fn focus_mode_keeps_the_chosen_widths_for_when_it_ends() {
        let mut layout = PaneLayout {
            focus: true,
            ..PaneLayout::default()
        };
        let widths = layout.widths(1000.0);
        assert_eq!(widths.content, 1000.0);
        assert_eq!(widths.files, 0.0);
        assert_eq!(layout.files, FILES_WIDTH);
        layout.focus = false;
        assert_eq!(layout.widths(1470.0).files, FILES_WIDTH);
    }

    #[test]
    fn hiding_a_pane_keeps_its_width() {
        let mut layout = PaneLayout::default();
        layout.visibility.changes = false;
        let widths = layout.widths(1470.0);
        assert_eq!(widths.changes, 0.0);
        assert_eq!(layout.changes, CHANGES_WIDTH);
        layout.visibility.changes = true;
        assert_eq!(layout.widths(1470.0).changes, CHANGES_WIDTH);
    }

    #[test]
    fn a_vertical_rail_takes_its_width_from_the_side() {
        let mut layout = PaneLayout::default();
        layout.visibility.rail = true;
        let widths = layout.widths(1600.0);
        assert_eq!(widths.rail, RAIL_WIDTH);
        assert_eq!(
            widths.content,
            1600.0 - RAIL_WIDTH - FILES_WIDTH - CHANGES_WIDTH - COMMITS_WIDTH
        );
    }

    #[test]
    fn settings_round_trip_through_prefs() {
        let mut prefs = Prefs::memory();
        let settings = Settings {
            theme: ThemeChoice::Dark,
            wrap: true,
            font_size: 15.0,
            ..Settings::default()
        };
        settings.save(&mut prefs).unwrap();
        let loaded = Settings::load(&prefs);
        assert_eq!(loaded, settings);
        assert!(loaded.dark(true));
        assert!(loaded.code_is_dark(false));
    }
}

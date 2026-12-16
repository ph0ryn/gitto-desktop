use std::ffi::OsStr;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;

use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher as _};
use serde::{Deserialize, Serialize, Serializer};
use thiserror::Error;

pub const SETTINGS_FILE_NAME: &str = "gitto-desktop.toml";
pub const FONT_SIZE_MIN: f32 = 10.0;
pub const FONT_SIZE_MAX: f32 = 20.0;
pub const LINE_HEIGHT_MIN: f32 = 1.0;
pub const LINE_HEIGHT_MAX: f32 = 2.4;

#[derive(Debug, Error)]
pub enum SettingsError {
    #[error("failed to read settings file {path}: {source}")]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to write settings file {path}: {source}")]
    Write {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to parse settings TOML: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("failed to format settings TOML: {0}")]
    Format(#[from] toml::ser::Error),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeChoice {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Transparency {
    #[serde(rename = "none")]
    Off,
    Low,
    Mid,
    #[default]
    High,
    XHigh,
    Max,
    Ultra,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CodeColors {
    #[default]
    FollowTheme,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffLayout {
    #[default]
    Unified,
    Split,
}

fn round_tenths(value: f32) -> f32 {
    (value * 10.0).round() / 10.0
}

fn serialize_tenths<S: Serializer>(value: &f32, serializer: S) -> Result<S::Ok, S::Error> {
    let rounded = ((*value as f64) * 10.0).round() / 10.0;
    serializer.serialize_f64(rounded)
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceSettings {
    pub theme: ThemeChoice,
    pub light_transparency: Transparency,
    pub dark_transparency: Transparency,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CodeSettings {
    #[serde(serialize_with = "serialize_tenths")]
    pub font_size: f32,
    #[serde(serialize_with = "serialize_tenths")]
    pub line_height: f32,
    pub wrap: bool,
    pub colors: CodeColors,
}

impl Default for CodeSettings {
    fn default() -> Self {
        Self {
            font_size: 13.0,
            line_height: 1.5,
            wrap: false,
            colors: CodeColors::FollowTheme,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiffSettings {
    pub layout: DiffLayout,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub appearance: AppearanceSettings,
    pub code: CodeSettings,
    pub diff: DiffSettings,
}

impl Settings {
    pub fn sanitized(mut self) -> Self {
        let defaults = CodeSettings::default();
        self.code.font_size = if self.code.font_size.is_finite() {
            round_tenths(self.code.font_size.clamp(FONT_SIZE_MIN, FONT_SIZE_MAX))
        } else {
            defaults.font_size
        };
        self.code.line_height = if self.code.line_height.is_finite() {
            round_tenths(
                self.code
                    .line_height
                    .clamp(LINE_HEIGHT_MIN, LINE_HEIGHT_MAX),
            )
        } else {
            defaults.line_height
        };
        self
    }

    pub fn parse_toml(text: &str) -> Result<Settings, SettingsError> {
        let parsed: Settings = toml::from_str(text)?;
        Ok(parsed.sanitized())
    }

    pub fn to_toml(&self) -> Result<String, SettingsError> {
        let normalized = self.clone().sanitized();
        Ok(toml::to_string_pretty(&normalized)?)
    }

    pub fn load_from_path(path: &Path) -> Result<Settings, SettingsError> {
        match fs::read_to_string(path) {
            Ok(text) => Self::parse_toml(&text),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Settings::default()),
            Err(source) => Err(SettingsError::Read {
                path: path.to_path_buf(),
                source,
            }),
        }
    }

    pub fn save_to_path(&self, path: &Path) -> Result<(), SettingsError> {
        let body = self.to_toml()?;
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent).map_err(|source| SettingsError::Write {
            path: path.to_path_buf(),
            source,
        })?;
        static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let file_name = path
            .file_name()
            .and_then(OsStr::to_str)
            .unwrap_or(SETTINGS_FILE_NAME);
        let tmp_path = parent.join(format!(".{file_name}.{}.{seq}.tmp", std::process::id()));
        fs::write(&tmp_path, &body).map_err(|source| SettingsError::Write {
            path: tmp_path.clone(),
            source,
        })?;
        match fs::rename(&tmp_path, path) {
            Ok(()) => Ok(()),
            Err(rename_err) => {
                let _ = fs::remove_file(&tmp_path);
                if cfg!(windows) {
                    fs::write(path, &body).map_err(|source| SettingsError::Write {
                        path: path.to_path_buf(),
                        source,
                    })
                } else {
                    Err(SettingsError::Write {
                        path: path.to_path_buf(),
                        source: rename_err,
                    })
                }
            }
        }
    }

    pub fn code_is_dark(&self, system_dark: bool) -> bool {
        match self.code.colors {
            CodeColors::FollowTheme => self.dark(system_dark),
            CodeColors::Light => false,
            CodeColors::Dark => true,
        }
    }

    pub fn dark(&self, system_dark: bool) -> bool {
        match self.appearance.theme {
            ThemeChoice::System => system_dark,
            ThemeChoice::Light => false,
            ThemeChoice::Dark => true,
        }
    }
}

pub fn default_settings_path() -> Option<PathBuf> {
    let xdg = std::env::var_os("XDG_CONFIG_HOME");
    let home = std::env::var_os("HOME");
    let userprofile = std::env::var_os("USERPROFILE");
    settings_path_from(xdg.as_deref(), home.as_deref(), userprofile.as_deref())
}

fn settings_path_from(
    xdg: Option<&OsStr>,
    home: Option<&OsStr>,
    userprofile: Option<&OsStr>,
) -> Option<PathBuf> {
    if let Some(dir) = xdg.filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(dir).join(SETTINGS_FILE_NAME));
    }
    if let Some(dir) = home.filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(dir).join(".config").join(SETTINGS_FILE_NAME));
    }
    if let Some(dir) = userprofile.filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(dir).join(".config").join(SETTINGS_FILE_NAME));
    }
    None
}

pub struct SettingsWatcher {
    _watcher: RecommendedWatcher,
    rx: mpsc::Receiver<()>,
}

impl SettingsWatcher {
    pub fn start(
        path: &Path,
        wake: impl Fn() + Send + 'static,
    ) -> Result<Option<Self>, notify::Error> {
        let Some(parent) = path.parent() else {
            return Ok(None);
        };
        if !parent.is_dir() {
            return Ok(None);
        }
        let target_name = path.file_name().map(OsStr::to_os_string);
        let (tx, rx) = mpsc::channel();
        let mut watcher =
            notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
                let Ok(event) = result else {
                    return;
                };
                if matches!(event.kind, EventKind::Access(_)) {
                    return;
                }
                let matches_target = event.paths.is_empty()
                    || event
                        .paths
                        .iter()
                        .any(|p| p.file_name() == target_name.as_deref());
                if matches_target {
                    let _ = tx.send(());
                    wake();
                }
            })?;
        watcher.watch(parent, RecursiveMode::NonRecursive)?;
        Ok(Some(Self {
            _watcher: watcher,
            rx,
        }))
    }

    pub fn take_changed(&self) -> bool {
        let mut changed = false;
        while self.rx.try_recv().is_ok() {
            changed = true;
        }
        changed
    }
}

pub const FILES_WIDTH: f32 = 220.0;
pub const CHANGES_WIDTH: f32 = 260.0;
pub const COMMITS_WIDTH: f32 = 260.0;
pub const FILES_MIN: f32 = 150.0;
pub const CHANGES_MIN: f32 = 190.0;
pub const COMMITS_MIN: f32 = 190.0;
pub const CONTENT_MIN: f32 = 360.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneVisibility {
    pub files: bool,
    pub changes: bool,
    pub commits: bool,
}

impl Default for PaneVisibility {
    fn default() -> Self {
        Self {
            files: true,
            changes: true,
            commits: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PaneLayout {
    pub files: f32,
    pub changes: f32,
    pub commits: f32,
    pub visibility: PaneVisibility,
    #[serde(default)]
    pub focus: bool,
}

impl Default for PaneLayout {
    fn default() -> Self {
        Self {
            files: FILES_WIDTH,
            changes: CHANGES_WIDTH,
            commits: COMMITS_WIDTH,
            visibility: PaneVisibility::default(),
            focus: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaneWidths {
    pub files: f32,
    pub content: f32,
    pub changes: f32,
    pub commits: f32,
    pub scrolls: bool,
}

impl PaneWidths {
    pub fn sides(&self) -> f32 {
        self.files + self.changes + self.commits
    }

    pub fn total(&self) -> f32 {
        self.sides() + self.content
    }
}

impl PaneLayout {
    pub fn shown(&self) -> PaneVisibility {
        if self.focus {
            PaneVisibility {
                files: false,
                changes: false,
                commits: false,
            }
        } else {
            self.visibility
        }
    }

    pub fn widths(&self, available: f32) -> PaneWidths {
        let shown = self.shown();
        let sides = [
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
        let mut widths = [0.0f32; 3];
        if available - wanted >= CONTENT_MIN {
            for (index, (shown, width, _)) in sides.iter().enumerate() {
                widths[index] = if *shown { *width } else { 0.0 };
            }
        } else if available - minimum >= CONTENT_MIN {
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
            files: widths[0],
            content,
            changes: widths[1],
            commits: widths[2],
            scrolls: sides_total + CONTENT_MIN > available,
        }
    }

    pub fn default_width(&self, pane: Pane) -> f32 {
        match pane {
            Pane::Files => FILES_WIDTH,
            Pane::Changes => CHANGES_WIDTH,
            Pane::Commits => COMMITS_WIDTH,
        }
    }

    pub fn width_mut(&mut self, pane: Pane) -> &mut f32 {
        match pane {
            Pane::Files => &mut self.files,
            Pane::Changes => &mut self.changes,
            Pane::Commits => &mut self.commits,
        }
    }

    pub fn min_width(pane: Pane) -> f32 {
        match pane {
            Pane::Files => FILES_MIN,
            Pane::Changes => CHANGES_MIN,
            Pane::Commits => COMMITS_MIN,
        }
    }

    pub fn max_width(pane: Pane) -> f32 {
        match pane {
            Pane::Files => 520.0,
            Pane::Changes => 560.0,
            Pane::Commits => 560.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pane {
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
    fn settings_path_prefers_xdg_config_home_then_home_config() {
        assert_eq!(
            settings_path_from(
                Some(OsStr::new("/tmp/xdg")),
                Some(OsStr::new("/tmp/home")),
                None,
            ),
            Some(PathBuf::from("/tmp/xdg/gitto-desktop.toml"))
        );
        assert_eq!(
            settings_path_from(Some(OsStr::new("")), Some(OsStr::new("/tmp/home")), None,),
            Some(PathBuf::from("/tmp/home/.config/gitto-desktop.toml"))
        );
        assert_eq!(
            settings_path_from(None, None, Some(OsStr::new("C:\\Users\\me"))),
            Some(
                PathBuf::from("C:\\Users\\me")
                    .join(".config")
                    .join(SETTINGS_FILE_NAME)
            )
        );
        assert_eq!(settings_path_from(None, None, None), None);
    }

    #[test]
    fn partial_toml_fills_unspecified_fields_with_defaults() {
        let loaded = Settings::parse_toml(
            r#"
            [appearance]
            theme = "light"

            [code]
            font_size = 16
            wrap = true
            "#,
        )
        .unwrap();
        assert_eq!(loaded.appearance.theme, ThemeChoice::Light);
        assert_eq!(loaded.code.font_size, 16.0);
        assert!(loaded.code.wrap);
        assert_eq!(loaded.appearance.light_transparency, Transparency::High);
        assert_eq!(loaded.appearance.dark_transparency, Transparency::High);
        assert_eq!(loaded.code.line_height, 1.5);
        assert_eq!(loaded.code.colors, CodeColors::FollowTheme);
        assert_eq!(loaded.diff.layout, DiffLayout::Unified);
    }

    #[test]
    fn default_toml_uses_grouped_tables() {
        let raw = Settings::default().to_toml().unwrap();
        assert_eq!(
            raw,
            concat!(
                "[appearance]\n",
                "theme = \"system\"\n",
                "light_transparency = \"high\"\n",
                "dark_transparency = \"high\"\n",
                "\n",
                "[code]\n",
                "font_size = 13.0\n",
                "line_height = 1.5\n",
                "wrap = false\n",
                "colors = \"follow_theme\"\n",
                "\n",
                "[diff]\n",
                "layout = \"unified\"\n",
            )
        );
    }

    #[test]
    fn settings_round_trip_through_toml_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join(SETTINGS_FILE_NAME);
        let settings = Settings {
            appearance: AppearanceSettings {
                theme: ThemeChoice::Dark,
                light_transparency: Transparency::Off,
                dark_transparency: Transparency::Max,
            },
            code: CodeSettings {
                font_size: 15.0,
                line_height: 1.6,
                wrap: true,
                colors: CodeColors::Light,
            },
            diff: DiffSettings {
                layout: DiffLayout::Split,
            },
        };
        settings.save_to_path(&path).unwrap();
        let raw = fs::read_to_string(&path).unwrap();
        assert!(
            raw.contains(
                "[appearance]\ntheme = \"dark\"\nlight_transparency = \"none\"\ndark_transparency = \"max\""
            ),
            "{raw}"
        );
        assert!(
            raw.contains(
                "[code]\nfont_size = 15.0\nline_height = 1.6\nwrap = true\ncolors = \"light\""
            ),
            "{raw}"
        );
        assert!(raw.contains("[diff]\nlayout = \"split\""), "{raw}");

        let loaded = Settings::load_from_path(&path).unwrap();
        assert_eq!(loaded, settings);
        assert!(loaded.dark(false));
        assert!(!loaded.code_is_dark(true));
    }

    #[test]
    fn missing_settings_file_loads_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SETTINGS_FILE_NAME);
        assert_eq!(
            Settings::load_from_path(&path).unwrap(),
            Settings::default()
        );
    }

    #[test]
    fn invalid_toml_returns_parse_error_and_out_of_range_numbers_clamp() {
        assert!(Settings::parse_toml("[appearance]\ntheme = [broken").is_err());
        let clamped = Settings::parse_toml("[code]\nfont_size = 99\nline_height = 0.2\n").unwrap();
        assert_eq!(clamped.code.font_size, FONT_SIZE_MAX);
        assert_eq!(clamped.code.line_height, LINE_HEIGHT_MIN);
    }

    #[test]
    fn settings_watcher_detects_external_file_edits() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SETTINGS_FILE_NAME);
        let (wake_tx, wake_rx) = mpsc::channel();
        let watcher = SettingsWatcher::start(&path, move || {
            let _ = wake_tx.send(());
        })
        .unwrap()
        .expect("watcher started for existing parent directory");

        fs::write(&path, "[appearance]\ntheme = \"dark\"\n").unwrap();
        wake_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("watcher wakes on settings edit");
        assert!(watcher.take_changed());
        assert!(!watcher.take_changed());
    }
}

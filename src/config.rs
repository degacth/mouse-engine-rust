use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

pub const DEFAULT_INTERVAL_SECS: u64 = 60;
pub const DEFAULT_STEP: u16 = 1;
pub const DEFAULT_HOTKEY_STEP: u16 = 3;
pub const DEFAULT_HOTKEY_FAST_STEP: u16 = 9;
pub const DEFAULT_HOTKEY_SLOW_STEP: u16 = 1;

/// Settings as they appear in the configuration file.
/// Every field is optional, a missing field falls back to its default.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileConfig {
    interval_secs: Option<u64>,
    step: Option<u16>,
    hotkeys: Option<FileHotkeys>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileHotkeys {
    enabled: Option<bool>,
    step: Option<u16>,
    fast_step: Option<u16>,
    slow_step: Option<u16>,
}

/// Keyboard control: Ctrl+Super with HJKL moves the pointer while the keys are
/// held. `step` is the offset of one tick, `fast_step` and `slow_step` are used
/// with Shift and Alt+Shift respectively.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HotkeyConfig {
    pub enabled: bool,
    pub step: u16,
    pub fast_step: u16,
    pub slow_step: u16,
}

impl Default for HotkeyConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            step: DEFAULT_HOTKEY_STEP,
            fast_step: DEFAULT_HOTKEY_FAST_STEP,
            slow_step: DEFAULT_HOTKEY_SLOW_STEP,
        }
    }
}

/// Effective settings after merging defaults, file and command line flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Config {
    pub interval_secs: u64,
    pub step: u16,
    pub hotkeys: HotkeyConfig,
}

impl Config {
    /// Reads the configuration file.
    ///
    /// When `explicit_path` is given the file must exist and be valid.
    /// Otherwise the default location is used and a missing file is not an error.
    pub fn load(explicit_path: Option<&Path>) -> Result<Self, String> {
        let file = match explicit_path {
            Some(path) => parse_file(path)?,
            None => match default_path() {
                Some(path) if path.exists() => parse_file(&path)?,
                _ => FileConfig::default(),
            },
        };

        Ok(Self::from_file(file))
    }

    /// Fills every field the file left out with its default.
    fn from_file(file: FileConfig) -> Self {
        let hotkeys = file.hotkeys.unwrap_or_default();
        let defaults = HotkeyConfig::default();

        Self {
            interval_secs: file.interval_secs.unwrap_or(DEFAULT_INTERVAL_SECS),
            step: file.step.unwrap_or(DEFAULT_STEP),
            hotkeys: HotkeyConfig {
                enabled: hotkeys.enabled.unwrap_or(defaults.enabled),
                step: hotkeys.step.unwrap_or(defaults.step),
                fast_step: hotkeys.fast_step.unwrap_or(defaults.fast_step),
                slow_step: hotkeys.slow_step.unwrap_or(defaults.slow_step),
            },
        }
    }

    /// Command line flags win over the configuration file.
    pub fn with_overrides(mut self, interval_secs: Option<u64>, step: Option<u16>) -> Self {
        if let Some(value) = interval_secs {
            self.interval_secs = value;
        }
        if let Some(value) = step {
            self.step = value;
        }
        self
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.interval_secs == 0 {
            return Err("interval must be at least 1 second".to_owned());
        }
        if self.step == 0 {
            return Err("step must be at least 1 pixel".to_owned());
        }
        for (name, value) in [
            ("hotkeys.step", self.hotkeys.step),
            ("hotkeys.fast_step", self.hotkeys.fast_step),
            ("hotkeys.slow_step", self.hotkeys.slow_step),
        ] {
            if value == 0 {
                return Err(format!("{name} must be at least 1 pixel"));
            }
        }
        Ok(())
    }
}

fn parse_file(path: &Path) -> Result<FileConfig, String> {
    let text = fs::read_to_string(path)
        .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    toml::from_str(&text).map_err(|error| format!("invalid config {}: {error}", path.display()))
}

/// `$XDG_CONFIG_HOME/mouse-engine/config.toml`, falling back to `~/.config`.
pub fn default_path() -> Option<PathBuf> {
    match env::var_os("XDG_CONFIG_HOME") {
        Some(dir) if !dir.is_empty() => {
            Some(PathBuf::from(dir).join("mouse-engine").join("config.toml"))
        }
        _ => env::var_os("HOME")
            .map(|home| PathBuf::from(home).join(".config").join("mouse-engine").join("config.toml")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_applied_when_no_file_is_given() {
        let config = Config::from_file(FileConfig::default());
        assert_eq!(
            config,
            Config {
                interval_secs: DEFAULT_INTERVAL_SECS,
                step: DEFAULT_STEP,
                hotkeys: HotkeyConfig::default(),
            }
        );
    }

    #[test]
    fn file_values_are_read() {
        let dir = std::env::temp_dir().join("mouse-engine-test-read");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ok.toml");
        fs::write(&path, "interval_secs = 30\nstep = 3\n").unwrap();

        let config = Config::load(Some(&path)).unwrap();
        assert_eq!(config.interval_secs, 30);
        assert_eq!(config.step, 3);
        assert_eq!(config.hotkeys, HotkeyConfig::default());

        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn hotkey_section_is_read() {
        let dir = std::env::temp_dir().join("mouse-engine-test-hotkeys");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("hotkeys.toml");
        fs::write(
            &path,
            "[hotkeys]\nenabled = false\nstep = 5\nfast_step = 20\n",
        )
        .unwrap();

        let config = Config::load(Some(&path)).unwrap();
        assert!(!config.hotkeys.enabled);
        assert_eq!(config.hotkeys.step, 5);
        assert_eq!(config.hotkeys.fast_step, 20);
        assert_eq!(config.hotkeys.slow_step, DEFAULT_HOTKEY_SLOW_STEP);

        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn flags_win_over_file() {
        let config = Config {
            interval_secs: 30,
            step: 3,
            hotkeys: HotkeyConfig::default(),
        }
        .with_overrides(Some(5), None);

        assert_eq!(config.interval_secs, 5);
        assert_eq!(config.step, 3);
    }

    #[test]
    fn zero_values_are_rejected() {
        let base = Config {
            interval_secs: 1,
            step: 1,
            hotkeys: HotkeyConfig::default(),
        };

        let mut config = base;
        config.interval_secs = 0;
        assert!(config.validate().is_err());

        let mut config = base;
        config.step = 0;
        assert!(config.validate().is_err());

        let mut config = base;
        config.hotkeys.slow_step = 0;
        assert!(config.validate().is_err());
    }

    #[test]
    fn unknown_key_is_reported() {
        let dir = std::env::temp_dir().join("mouse-engine-test-unknown");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("bad.toml");
        fs::write(&path, "interval = 30\n").unwrap();

        assert!(Config::load(Some(&path)).is_err());

        fs::remove_dir_all(&dir).ok();
    }
}

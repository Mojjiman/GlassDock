//! `settings.json` (docs/design.md §10), the same file the C# dock wrote. The file's own JSON is kept next to the
//! typed values and changes go into it, so that values this build does not know survive.

use crate::json::Value;
use crate::log;
use crate::metrics::{Edge, Metrics};
use crate::pins::Pin;
use std::path::{Path, PathBuf};
use windows::Win32::Storage::FileSystem::{REPLACEFILE_IGNORE_MERGE_ERRORS, ReplaceFileW};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::core::{HSTRING, PCWSTR};

const SCHEMA_VERSION: i32 = 4;
const SHOW_DESKTOP_ID: &str = "t-desk";
/// Room for the hover plate and the running indicator around an icon.
const TILE_ROOM_DIP: f32 = 12.0;

const DEFAULT_TILES: [(&str, &str); 8] = [
    ("t-start", "start"),
    ("t-apps", "apps"),
    ("t-sp", "spacer"),
    ("t-tray", "tray"),
    ("t-qs", "quickSettings"),
    ("t-clock", "clock"),
    ("t-notif", "notifications"),
    (SHOW_DESKTOP_ID, "showDesktop"),
];

#[derive(Clone, Debug, PartialEq)]
pub struct TileSpec {
    pub id: String,
    pub kind: String,
    pub enabled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AutoHide {
    pub enabled: bool,
    /// Only while a window lies where the dock belongs.
    pub only_covered: bool,
    pub reveal_ms: u32,
    pub on_dock_area: bool,
    pub dock_area_ms: u32,
    pub hide_ms: u32,
    pub on_win_key: bool,
    pub win_key_ms: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Shortcuts {
    /// "dock" | "native"
    pub win_number: String,
    pub win_t: bool,
    pub win_b: bool,
    pub take_over: bool,
    pub suspend_in_fullscreen: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Clock {
    pub hour12: bool,
    pub seconds: bool,
    pub date: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub launch_at_startup: bool,
    pub first_run_done: bool,
    pub check_for_updates: bool,
    pub skipped_update: Option<String>,

    pub hide_taskbar: bool,
    pub restore_on_session_end: bool,

    pub metrics: Metrics,
    /// As set, also while the dock's shape or the switch for the magnification leave them unused.
    pub edge_gap: f64,
    pub magnify: bool,
    pub magnified: f64,
    /// "S" | "M" | "L"
    pub size: String,
    pub max_length_percent: f32,
    pub reserve_space: bool,
    pub fill_band: bool,
    pub locked: bool,
    pub labels: bool,

    pub hide_in_fullscreen: bool,
    pub auto_hide: AutoHide,

    /// "liquidGlass" | "frosted" | "clear" | "midnight" | "black" | "white"
    pub style: String,
    /// How much of what lies behind shows through styles of glass, in percent; 50 is the style as it is meant.
    pub transparency: f64,
    /// The same for menus, flyouts and the settings window.
    pub window_transparency: f64,
    /// The user's own accent colour as hex; none means the one set in Windows.
    pub accent: Option<String>,
    /// "system" | "light" | "dark"
    pub theme: String,
    pub animations: bool,

    pub shortcuts: Shortcuts,

    pub group_windows: bool,
    pub show_indicator: bool,
    pub show_badges: bool,
    /// A click on an app with several windows shows the next one instead of previews.
    pub cycle_windows: bool,
    /// "accent" | "foreground" | "white" | a hex colour
    pub active_indicator: String,
    pub pins: Vec<Pin>,

    pub clock: Clock,
    /// "claude" | "codex" | "both" | "auto"
    pub ai_view: String,
    pub tiles: Vec<TileSpec>,
    pub log_level: String,
}

/// `GLASSDOCK_HOME` is for tests.
pub fn root() -> PathBuf {
    match std::env::var_os("GLASSDOCK_HOME").filter(|v| !v.is_empty()) {
        Some(home) => home.into(),
        None => PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("GlassDock"),
    }
}

impl Settings {
    /// Missing values take the defaults.
    pub fn read(all: &Value) -> Self {
        let flag = |path: &str, default: bool| all.get(path).bool().unwrap_or(default);
        let number =
            |path: &str, default: f32| all.get(path).number().map_or(default, |v| v as f32);
        let text = |path: &str, default: &str| all.get(path).text().unwrap_or(default).to_string();
        let ms = |path: &str, default: f32| number(path, default).max(0.0) as u32;

        let size = text("dock.size", "M");
        let icon = match size.as_str() {
            "S" => 32.0,
            "L" => 48.0,
            _ => 40.0,
        };
        let bar = text("dock.shape", "pill") == "bar";
        let tile = icon + TILE_ROOM_DIP;
        let padding = number("dock.paddingDip", 8.0);
        let radius = if bar {
            0.0
        } else {
            (tile + 2.0 * padding) / 2.4
        };
        let magnify = flag("appearance.magnification.enabled", false);
        let exact = |path: &str, default: f64| all.get(path).number().unwrap_or(default);
        let edge_gap = exact("dock.edgeGapDip", 8.0);
        let magnified = exact("appearance.magnification.maxScale", 1.5);
        Self {
            launch_at_startup: flag("general.launchAtStartup", false),
            first_run_done: flag("general.firstRunDone", false),
            check_for_updates: flag("general.checkForUpdates", true),
            skipped_update: all.get("general.skippedUpdate").text().map(Into::into),
            hide_taskbar: flag("taskbar.hideNative", true),
            restore_on_session_end: flag("taskbar.restoreOnSessionEnd", true),
            metrics: Metrics {
                icon,
                tile,
                spacing: number("dock.itemSpacingDip", 6.0),
                padding,
                edge_gap: if bar { 0.0 } else { edge_gap as f32 },
                reserve_gap: if bar {
                    0.0
                } else {
                    number("dock.reserveGapDip", 6.0)
                },
                radius: number("dock.cornerRadiusDip", radius),
                max_scale: if magnify {
                    (magnified as f32).max(1.0)
                } else {
                    1.0
                },
                range_items: number("appearance.magnification.rangeItems", 2.5).max(0.1),
                edge: Edge::parse(&text("dock.edge", "bottom")),
                bar,
            },
            edge_gap,
            magnify,
            magnified,
            size,
            max_length_percent: number("dock.maxWidthPercent", 92.0).clamp(10.0, 100.0),
            reserve_space: flag("dock.reserveSpace", true),
            fill_band: flag("dock.fillMaximizedBand", true),
            locked: flag("dock.locked", false),
            labels: flag("dock.showLabelsOnHover", true),
            hide_in_fullscreen: flag("fullscreen.hideDock", true),
            auto_hide: AutoHide {
                enabled: flag("autoHide.enabled", false),
                only_covered: text("autoHide.when", "covered") != "always",
                reveal_ms: ms("autoHide.revealDelayMs", 80.0),
                on_dock_area: flag("autoHide.revealOnDockArea", true),
                dock_area_ms: ms("autoHide.dockAreaRevealDelayMs", 120.0),
                hide_ms: ms("autoHide.hideDelayMs", 600.0),
                on_win_key: flag("autoHide.showOnWinKey", true),
                win_key_ms: ms("autoHide.winKeyLingerMs", 1200.0),
            },
            style: text("appearance.style", "liquidGlass"),
            transparency: exact("appearance.glass.transparency", 50.0),
            window_transparency: exact("appearance.glass.windowTransparency", 50.0),
            accent: all.get("appearance.accentColor").text().map(Into::into),
            theme: text("appearance.theme", "system"),
            animations: flag("appearance.animations", true),
            shortcuts: Shortcuts {
                win_number: text("shortcuts.winNumberMode", "dock"),
                win_t: flag("shortcuts.interceptWinT", true),
                win_b: flag("shortcuts.interceptWinB", true),
                take_over: flag("shortcuts.takeOverExplorerHotkeys", true),
                suspend_in_fullscreen: flag("shortcuts.suspendHookInFullscreen", false),
            },
            group_windows: flag("apps.groupWindows", true),
            show_indicator: flag("apps.showRunningIndicator", true),
            show_badges: flag("apps.showBadges", true),
            cycle_windows: text("apps.multiWindowClick", "preview") == "cycle",
            active_indicator: text("apps.activeIndicatorColor", "accent"),
            pins: all.get("apps.items").list().iter().map(Pin::read).collect(),
            clock: Clock {
                hour12: flag("clock.hour12", false),
                seconds: flag("clock.showSeconds", false),
                date: flag("clock.showDate", true),
            },
            ai_view: text("aiUsage.view", "auto"),
            tiles: all
                .get("tiles")
                .list()
                .iter()
                .map(|t| TileSpec {
                    id: t.get("id").text().unwrap_or_default().into(),
                    kind: t.get("type").text().unwrap_or_default().into(),
                    enabled: t.get("enabled").bool().unwrap_or(true),
                })
                .collect(),
            log_level: text("diagnostics.logLevel", "info"),
        }
    }
}

pub fn tile(id: &str, kind: &str) -> Value {
    let mut tile = Value::default();
    tile.set("id", id);
    tile.set("type", kind);
    tile.set("enabled", true);
    tile
}

/// Brings an older file up to this version. Every version of the dock wrote its number, so a file without one is new or
/// made by hand.
fn migrate(all: &mut Value) {
    let version = all.get("schemaVersion").number();
    let version = version.map_or(SCHEMA_VERSION, |v| v as i32);
    if version > SCHEMA_VERSION {
        log::warn(format!(
            "settings version {version} is newer than this build's {SCHEMA_VERSION}; unknown values are kept"
        ));
        return;
    }
    if version < 2 {
        // Version 1 paused the hook in full screen by default, which broke Win+1..0 in games; nobody chose that.
        all.set("shortcuts.suspendHookInFullscreen", false);
    }
    if version < 4 && all.get("autoHide.enabled").bool() == Some(true) {
        // Until then a dock that hides was always hidden, and it stays so for those who chose that.
        all.set("autoHide.when", "always");
    }
    if !matches!(all.get("tiles"), Value::List(_)) {
        let tiles = DEFAULT_TILES.map(|(id, kind)| tile(id, kind));
        *all.entry("tiles") = Value::List(tiles.into());
    }
    let tiles = all.entry("tiles").list_mut();
    if version < 3
        && !tiles
            .iter()
            .any(|t| t.get("type").text() == Some("showDesktop"))
    {
        // It became a default tile. A disabled entry means the user hid it, so only a list without one gets it.
        tiles.push(tile(SHOW_DESKTOP_ID, "showDesktop"));
    }
    all.set("schemaVersion", SCHEMA_VERSION);
}

/// Owns the settings and writes them back.
pub struct Store {
    path: PathBuf,
    all: Value,
    pub now: Settings,
    unsaved: bool,
    /// Set when the file was unreadable and the defaults were taken: what to tell the user.
    pub problem: Option<String>,
}

impl Store {
    pub fn load() -> Self {
        let path = root().join("settings.json");
        let mut problem = None;
        let mut all = match std::fs::read_to_string(&path) {
            Ok(text) => Value::parse(&text).unwrap_or_else(|e| {
                problem = Some(set_aside(&path, &e));
                Value::default()
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                log::info("no settings file yet; taking the defaults");
                Value::default()
            }
            Err(e) => {
                problem = Some(set_aside(&path, &e.to_string()));
                Value::default()
            }
        };
        migrate(&mut all);
        Self {
            now: Settings::read(&all),
            path,
            all,
            unsaved: false,
            problem,
        }
    }

    /// Changes go into the file's JSON; the typed values follow. The caller saves a little later.
    pub fn update(&mut self, change: impl FnOnce(&mut Value)) {
        let before = self.all.clone();
        change(&mut self.all);
        if self.all != before {
            self.now = Settings::read(&self.all);
            self.unsaved = true;
        }
    }

    pub fn unsaved(&self) -> bool {
        self.unsaved
    }

    pub fn save(&mut self) {
        if !std::mem::take(&mut self.unsaved) {
            return;
        }
        if let Err(e) = write_atomic(&self.path, &self.all.pretty(), true) {
            log::error(format!("saving {} failed: {e}", self.path.display()));
        }
    }
}

/// Never resets silently: the broken file stays next to the new one.
fn set_aside(path: &Path, why: &str) -> String {
    let now = unsafe { GetLocalTime() };
    let kept = path.with_file_name(format!(
        "settings.corrupt-{:04}{:02}{:02}-{:02}{:02}{:02}.json",
        now.wYear, now.wMonth, now.wDay, now.wHour, now.wMinute, now.wSecond
    ));
    if let Err(e) = std::fs::rename(path, &kept) {
        log::error(format!("moving the unreadable settings aside failed: {e}"));
    }
    log::error(format!(
        "settings unreadable ({why}); the defaults are in use and the file is now {}",
        kept.display()
    ));
    format!(
        "설정 파일을 읽지 못해 기본값으로 시작했습니다. 원래 파일: {}",
        kept.display()
    )
}

/// A crash never leaves half a file: it is written next to the old one and then takes its place.
pub fn write_atomic(path: &Path, text: &str, backup: bool) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let with = |suffix: &str| {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        PathBuf::from(name)
    };
    let new = with(".tmp");
    std::fs::write(&new, text)?;
    if !path.exists() {
        return std::fs::rename(&new, path);
    }
    let old = HSTRING::from(with(".bak").as_os_str());
    let (path, new) = (
        HSTRING::from(path.as_os_str()),
        HSTRING::from(new.as_os_str()),
    );
    let old = if backup {
        PCWSTR(old.as_ptr())
    } else {
        PCWSTR::null()
    };
    unsafe {
        ReplaceFileW(
            &path,
            &new,
            old,
            REPLACEFILE_IGNORE_MERGE_ERRORS,
            None,
            None,
        )?
    };
    Ok(())
}

#[cfg(test)]
pub fn parse(text: &str) -> Settings {
    let mut all = Value::parse(text).unwrap();
    migrate(&mut all);
    Settings::read(&all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dock_that_always_hid_still_does() {
        let only_covered = |json| parse(json).auto_hide.only_covered;
        assert!(only_covered(r#"{ "schemaVersion": 3 }"#));
        let hid = r#"{ "schemaVersion": 3, "autoHide": { "enabled": true } }"#;
        assert!(!only_covered(hid));
        let new = r#"{ "schemaVersion": 4, "autoHide": { "enabled": true } }"#;
        assert!(only_covered(new));
    }

    #[test]
    fn missing_values_take_the_defaults() {
        let s = parse("{}");
        let m = s.metrics;
        assert_eq!((m.tile, m.spacing, m.max_scale), (52.0, 6.0, 1.0));
        assert!(s.group_windows && s.show_indicator && s.pins.is_empty() && !s.launch_at_startup);
        assert_eq!(s.tiles.len(), DEFAULT_TILES.len());
    }

    #[test]
    fn reads_the_dock_and_nested_pins() {
        let s = parse(
            r#"{ "schemaVersion": 3,
            "dock": { "size": "L", "itemSpacingDip": 10, "cornerRadiusDip": null, "edge": "left" },
            "appearance": { "magnification": { "enabled": true, "maxScale": 1.8 } },
            "apps": { "groupWindows": false, "items": [
                { "id": "a", "kind": "group", "displayName": "새 묶음",
                  "children": [ { "id": "b", "aumid": "X!App", "iconIndex": 3 } ] },
                { "id": "c", "target": "C:\\a.exe", "aumid": null } ] } }"#,
        );
        let m = s.metrics;
        assert_eq!((m.tile, m.spacing, m.max_scale), (60.0, 10.0, 1.8));
        assert_eq!(m.edge, Edge::Left);
        assert!((m.radius - 76.0 / 2.4).abs() < 0.001);
        assert!(!s.group_windows);
        assert_eq!(s.pins[0].name.as_deref(), Some("새 묶음"));
        assert_eq!(s.pins[0].children[0].icon_index, 3);
        assert_eq!(s.pins[1].target.as_deref(), Some(r"C:\a.exe"));
        assert_eq!(s.pins[1].aumid, None);
    }

    #[test]
    fn old_files_get_the_new_defaults_once() {
        let old = r#"{ "schemaVersion": 2, "tiles": [ { "id": "x", "type": "apps" } ] }"#;
        assert_eq!(parse(old).tiles.len(), 2);
        let hidden = r#"{ "schemaVersion": 2, "tiles": [
            { "id": "x", "type": "showDesktop", "enabled": false } ] }"#;
        let s = parse(hidden);
        assert!(s.tiles.len() == 1 && !s.tiles[0].enabled);
        let first = r#"{ "schemaVersion": 1, "shortcuts": { "suspendHookInFullscreen": true } }"#;
        assert!(!parse(first).shortcuts.suspend_in_fullscreen);
    }

    #[test]
    fn unknown_values_survive_a_change() {
        let folder = std::env::temp_dir().join(format!("glassdock-test-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("settings.json");
        let all = Value::parse(r#"{ "schemaVersion": 9, "future": { "x": 1 } }"#).unwrap();
        let mut store = Store {
            now: Settings::read(&all),
            path: path.clone(),
            all,
            unsaved: false,
            problem: None,
        };
        for edge in ["top", "left"] {
            store.update(|all| all.set("dock.edge", edge));
            store.save();
        }
        assert_eq!(store.now.metrics.edge, Edge::Left);
        let read = |name: &str| {
            Value::parse(&std::fs::read_to_string(folder.join(name)).unwrap()).unwrap()
        };
        let (now, before) = (read("settings.json"), read("settings.json.bak"));
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(now.get("future.x").number(), Some(1.0));
        assert_eq!(now.get("dock.edge").text(), Some("left"));
        assert_eq!(before.get("dock.edge").text(), Some("top"));
    }
}

//! The user's pins: how they are read, made from files and running apps, and moved around in the settings.
//! Port of `PinStore` and of the editing half of `AppsModel`.

use crate::identity::{packaged_aumid, real_aumid};
use crate::json::Value;
use crate::settings::{self, root};
use crate::{log, shell};
use std::path::Path;
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::*;
use windows::core::{GUID, HSTRING, Interface, Result};

pub const GROUP_NAME: &str = "새 묶음";
const TASKBAR_PINS: &str = r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pin {
    pub id: String,
    /// "app" | "folder" | "group"
    pub kind: String,
    pub aumid: Option<String>,
    /// Copied shortcut, relative to the settings folder.
    pub shortcut: Option<String>,
    pub target: Option<String>,
    pub arguments: Option<String>,
    pub working_dir: Option<String>,
    /// The icon picked on the shortcut, which wins over the target's own.
    pub icon_path: Option<String>,
    pub icon_index: i32,
    pub name: Option<String>,
    pub path: Option<String>,
    /// Folders by name instead of newest first.
    pub by_name: bool,
    pub children: Vec<Pin>,
}

impl Pin {
    pub fn read(v: &Value) -> Self {
        let text = |name: &str| v.get(name).text().map(String::from);
        Self {
            id: text("id").unwrap_or_default(),
            kind: text("kind").unwrap_or_else(|| "app".into()),
            aumid: text("aumid"),
            shortcut: text("shortcut"),
            target: text("target"),
            arguments: text("arguments"),
            working_dir: text("workingDir"),
            icon_path: text("iconPath"),
            icon_index: v.get("iconIndex").number().unwrap_or(0.0) as i32,
            name: text("displayName"),
            path: text("path"),
            by_name: text("sort").as_deref() == Some("name"),
            children: v.get("children").list().iter().map(Pin::read).collect(),
        }
    }

    pub fn is_group(&self) -> bool {
        self.kind == "group"
    }
    pub fn is_folder(&self) -> bool {
        self.kind == "folder"
    }
    pub fn label(&self) -> &str {
        self.name.as_deref().unwrap_or("?")
    }
}

fn new_id() -> String {
    let id = unsafe { CoCreateGuid() }.unwrap_or_else(|e| {
        log::warn(format!("making an id failed: {e}"));
        GUID::zeroed()
    });
    format!("{:08x}", id.data1)
}

fn new_pin(kind: &str, name: &str) -> Value {
    let mut pin = Value::default();
    pin.set("id", new_id());
    pin.set("kind", kind);
    pin.set("displayName", name);
    pin
}

/// A pin for a dropped shortcut, program, folder or any other file.
pub fn from_path(path: &Path) -> Option<Value> {
    let name = |part: Option<&std::ffi::OsStr>| match part {
        Some(name) => name.to_string_lossy().into_owned(),
        None => path.to_string_lossy().into_owned(),
    };
    if path.is_dir() {
        let mut pin = new_pin("folder", &name(path.file_name()));
        pin.set("path", path.to_string_lossy().into_owned());
        return Some(pin);
    }
    if !path.is_file() {
        return None;
    }
    let mut pin = new_pin("app", &name(path.file_stem()));
    let is_link = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("lnk"));
    if !is_link {
        pin.set("target", path.to_string_lossy().into_owned());
        return Some(pin);
    }
    let link = match read_shortcut(path) {
        Ok(link) => link,
        Err(e) => {
            log::warn(format!("reading {} failed: {e}", path.display()));
            return None;
        }
    };
    // A copy, so the pin outlives the original.
    let copy = format!(r"pins\{}.lnk", pin.get("id").text().unwrap_or_default());
    let copied = std::fs::create_dir_all(root().join("pins"))
        .and_then(|()| std::fs::copy(path, root().join(&copy)));
    match copied {
        Ok(_) => pin.set("shortcut", copy),
        Err(e) => log::warn(format!(
            "copying {} failed, the pin keeps only its target: {e}",
            path.display()
        )),
    }
    pin.set("target", link.target);
    pin.set("arguments", link.arguments);
    pin.set("workingDir", link.working_dir);
    pin.set("aumid", link.aumid);
    pin.set("iconPath", link.icon_path);
    pin.set("iconIndex", link.icon_index);
    Some(pin)
}

/// A packaged app's exe path breaks with its next update and cannot be started directly, so its id is kept.
pub fn from_running(aumid: Option<&str>, exe: Option<&str>, name: &str) -> Value {
    let id = match real_aumid(aumid) {
        Some(id) => Some(id.to_string()),
        None => exe.and_then(packaged_aumid),
    };
    let known = id.as_deref().and_then(shell::app_name);
    let mut pin = new_pin("app", known.as_deref().unwrap_or(name));
    match id {
        Some(id) => pin.set("aumid", id),
        None => pin.set("target", exe.map(String::from)),
    }
    pin
}

struct Shortcut {
    target: Option<String>,
    arguments: Option<String>,
    working_dir: Option<String>,
    aumid: Option<String>,
    /// The icon the shortcut names; none when it uses its target's.
    icon_path: Option<String>,
    icon_index: i32,
}

fn read_shortcut(path: &Path) -> Result<Shortcut> {
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.cast::<IPersistFile>()?
            .Load(&HSTRING::from(path.as_os_str()), STGM_READ)?;
        let mut buffer = [0u16; 1024];
        let text = |buffer: &[u16]| {
            let end = buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len());
            (end > 0).then(|| String::from_utf16_lossy(&buffer[..end]))
        };
        link.GetPath(&mut buffer, std::ptr::null_mut(), 0)?;
        let target = text(&buffer);
        link.GetArguments(&mut buffer)?;
        let arguments = text(&buffer);
        link.GetWorkingDirectory(&mut buffer)?;
        let working_dir = text(&buffer);
        let mut icon_index = 0;
        link.GetIconLocation(&mut buffer, &mut icon_index)?;
        let icon_path = text(&buffer).map(|p| crate::identity::expand(&p));
        let store: IPropertyStore = link.cast()?;
        let aumid = shell::text_property(&store, &PKEY_AppUserModel_ID);
        Ok(Shortcut {
            target,
            arguments,
            working_dir,
            aumid,
            icon_path,
            icon_index,
        })
    }
}

/// The apps pinned to the Windows taskbar, oldest first: their real order is only in an undocumented registry value.
pub fn from_taskbar() -> Vec<Value> {
    let folder = Path::new(&std::env::var_os("APPDATA").unwrap_or_default()).join(TASKBAR_PINS);
    let files = match std::fs::read_dir(&folder) {
        Ok(files) => files.flatten(),
        Err(e) => {
            log::info(format!("no taskbar pins to take over: {e}"));
            return Vec::new();
        }
    };
    let mut links: Vec<_> = files
        .map(|f| (f.metadata().and_then(|m| m.created()).ok(), f.path()))
        .filter(|(_, path)| {
            path.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
        })
        .collect();
    links.sort();
    let pins: Vec<_> = links
        .iter()
        .filter_map(|(_, path)| from_path(path))
        .collect();
    log::info(format!("{} pins taken over from the taskbar", pins.len()));
    pins
}

/// Brings pins of older versions up to date; true when something changed.
pub fn refresh(pins: &mut [Value]) -> bool {
    let mut changed = false;
    for value in pins {
        if matches!(value.get("children"), Value::List(_)) {
            changed |= refresh(value.entry("children").list_mut());
        }
        let pin = Pin::read(value);
        if pin.kind != "app" {
            continue;
        }
        let mut set = |name: &str, new: Value| {
            log::info(format!("pin {}: {name} is now {new:?}", pin.label()));
            value.set(name, new);
            changed = true;
        };
        match &pin.shortcut {
            // Made before pins kept the shortcut's own icon.
            Some(shortcut) if pin.icon_path.is_none() => {
                let copy = root().join(shortcut);
                if copy.is_file()
                    && let Ok(link) = read_shortcut(&copy)
                    && let Some(icon) = link.icon_path
                {
                    set("iconPath", icon.into());
                    set("iconIndex", link.icon_index.into());
                }
            }
            Some(_) => {}
            None => {
                let mut id = real_aumid(pin.aumid.as_deref()).map(String::from);
                // An exe inside a package is gone after the app's next update; its id stays.
                if id.is_none()
                    && let Some(found) = pin.target.as_deref().and_then(packaged_aumid)
                {
                    set("aumid", found.clone().into());
                    set("target", Value::Null);
                    id = Some(found);
                } else if pin.target.is_some() {
                    continue;
                }
                // Such pins came from a running window, which for a web app carries the browser's name.
                if let Some(name) = id.as_deref().and_then(shell::app_name)
                    && pin.name.as_ref() != Some(&name)
                {
                    set("displayName", name.into());
                }
            }
        }
    }
    changed
}

/// The copied shortcuts of a removed pin.
pub fn delete_files(pin: &Pin) {
    if let Some(shortcut) = &pin.shortcut
        && let Err(e) = std::fs::remove_file(root().join(shortcut))
    {
        log::warn(format!("deleting {shortcut} failed: {e}"));
    }
    pin.children.iter().for_each(delete_files);
}

// ---- editing ------------------------------------------------------------------------------------

fn items(all: &mut Value) -> &mut Vec<Value> {
    all.entry("apps.items").list_mut()
}

fn find(list: &[Value], id: &str) -> Option<usize> {
    list.iter().position(|p| p.get("id").text() == Some(id))
}

fn put(list: &mut Vec<Value>, index: usize, pin: Value) {
    list.insert(index.min(list.len()), pin);
}

pub fn insert(all: &mut Value, index: usize, pin: Value) {
    put(items(all), index, pin);
}

pub fn remove(all: &mut Value, id: &str) -> Option<Value> {
    let list = items(all);
    find(list, id).map(|at| list.remove(at))
}

pub fn move_to(all: &mut Value, id: &str, index: usize) {
    if let Some(pin) = remove(all, id) {
        put(items(all), index, pin);
    }
}

/// Adds an app to a group, or makes a group of it and another app in that one's place.
pub fn merge(all: &mut Value, app: Value, into: &str) {
    if let Some(id) = app.get("id").text() {
        remove(all, id);
    }
    let list = items(all);
    let Some(at) = find(list, into) else {
        log::warn("the app to group with is gone");
        return put(list, usize::MAX, app);
    };
    if list[at].get("kind").text() == Some("group") {
        list[at].entry("children").list_mut().push(app);
        return;
    }
    let mut group = new_pin("group", GROUP_NAME);
    let host = std::mem::take(&mut list[at]);
    *group.entry("children") = Value::List(vec![host, app]);
    list[at] = group;
}

/// Puts an app of a group on the dock right after it. A group of one is just that app again.
pub fn take_out(all: &mut Value, group: &str, child: &str) {
    let list = items(all);
    let Some(at) = find(list, group) else { return };
    let children = list[at].entry("children").list_mut();
    let Some(from) = find(children, child) else {
        return;
    };
    let app = children.remove(from);
    let last = (children.len() < 2).then(|| children.pop());
    put(list, at + 1, app);
    match last {
        Some(Some(only)) => list[at] = only,
        Some(None) => drop(list.remove(at)),
        None => {}
    }
}

/// Puts every app of a group back on the dock in its place.
pub fn ungroup(all: &mut Value, group: &str) {
    let list = items(all);
    let Some(at) = find(list, group) else { return };
    let children = std::mem::take(list[at].entry("children").list_mut());
    list.splice(at..=at, children);
}

pub fn move_in_group(all: &mut Value, group: &str, child: &str, index: usize) {
    let list = items(all);
    let Some(at) = find(list, group) else { return };
    let children = list[at].entry("children").list_mut();
    if let Some(from) = find(children, child) {
        let app = children.remove(from);
        put(children, index, app);
    }
}

pub fn set(all: &mut Value, id: &str, name: &str, value: &str) {
    let list = items(all);
    if let Some(at) = find(list, id) {
        list[at].set(name, value);
    }
}

// ---- tiles --------------------------------------------------------------------------------------

/// Adds a widget at the start of the right-hand group, else before the tray.
pub fn add_widget(all: &mut Value, kind: &str) {
    let tiles = all.entry("tiles").list_mut();
    let place = |kind: &str| {
        tiles
            .iter()
            .position(|t| t.get("type").text() == Some(kind))
    };
    if place(kind).is_some() {
        return;
    }
    let at = place("spacer").map(|i| i + 1).or_else(|| place("tray"));
    put(
        tiles,
        at.unwrap_or(usize::MAX),
        settings::tile(&format!("w-{kind}-{}", new_id()), kind),
    );
}

pub fn remove_tile(all: &mut Value, id: &str) {
    let tiles = all.entry("tiles").list_mut();
    tiles.retain(|t| t.get("id").text() != Some(id) && t.get("type").text() != Some(id));
}

/// Hiding keeps the tile in the list, so it comes back in the same place. `which` is an id or a type.
pub fn show_tile(all: &mut Value, which: &str, shown: bool) {
    let tiles = all.entry("tiles").list_mut();
    let known = tiles
        .iter_mut()
        .find(|t| [t.get("id").text(), t.get("type").text()].contains(&Some(which)));
    match known {
        Some(tile) => tile.set("enabled", shown),
        None if shown => tiles.push(settings::tile(&format!("t-{which}-{}", new_id()), which)),
        None => {}
    }
}

/// One visible place to the left or right.
pub fn nudge_tile(all: &mut Value, id: &str, right: bool) {
    let tiles = all.entry("tiles").list_mut();
    let Some(from) = find(tiles, id) else { return };
    let shown = |t: &Value| t.get("enabled").bool() != Some(false);
    let to = if right {
        (from + 1..tiles.len()).find(|&i| shown(&tiles[i]))
    } else {
        (0..from).rev().find(|&i| shown(&tiles[i]))
    };
    if let Some(to) = to {
        let tile = tiles.remove(from);
        tiles.insert(to, tile);
    }
}

/// Puts the named tiles into that order, in the places they already have; all others stay where they are.
pub fn reorder_tiles(all: &mut Value, ids: &[String]) {
    let tiles = all.entry("tiles").list_mut();
    let places: Vec<usize> = (0..tiles.len())
        .filter(|&i| {
            tiles[i]
                .get("id")
                .text()
                .is_some_and(|id| ids.iter().any(|x| x == id))
        })
        .collect();
    let wanted: Option<Vec<Value>> = ids
        .iter()
        .map(|id| find(tiles, id).map(|at| tiles[at].clone()))
        .collect();
    match wanted {
        Some(wanted) if wanted.len() == places.len() => {
            for (place, tile) in places.into_iter().zip(wanted) {
                tiles[place] = tile;
            }
        }
        _ => log::warn("the tiles changed while one was dragged; their order stays"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dock(items: &str) -> Value {
        Value::parse(&format!(r#"{{ "apps": {{ "items": [{items}] }} }}"#)).unwrap()
    }

    /// Ids, with a group's children in brackets.
    fn order(all: &Value) -> String {
        fn ids(list: &[Value]) -> String {
            let id = |p: &Value| match p.get("children").list() {
                [] => p.get("id").text().unwrap().to_string(),
                children => format!("[{}]", ids(children)),
            };
            list.iter().map(id).collect::<Vec<_>>().join(" ")
        }
        ids(all.get("apps.items").list())
    }

    fn app(id: &str) -> Value {
        Value::parse(&format!(
            r#"{{ "id": "{id}", "kind": "app", "future": 1 }}"#
        ))
        .unwrap()
    }

    const FOUR: &str = r#"{ "id": "a", "x": 1 }, { "id": "b" }, { "id": "c" }, { "id": "d" }"#;

    #[test]
    fn pins_move_and_keep_what_they_hold() {
        let mut all = dock(FOUR);
        move_to(&mut all, "a", 2);
        insert(&mut all, 99, app("e"));
        assert_eq!(order(&all), "b c a d e");
        assert_eq!(all.get("apps.items").list()[2].get("x").number(), Some(1.0));
    }

    #[test]
    fn groups_form_grow_and_dissolve() {
        let mut all = dock(FOUR);
        merge(&mut all, app("a"), "c");
        assert_eq!(order(&all), "b [c a] d");
        let group = all.get("apps.items").list()[1]
            .get("id")
            .text()
            .unwrap()
            .to_string();
        merge(&mut all, app("new"), &group);
        move_in_group(&mut all, &group, "new", 0);
        assert_eq!(order(&all), "b [new c a] d");
        take_out(&mut all, &group, "c");
        assert_eq!(order(&all), "b [new a] c d");
        take_out(&mut all, &group, "new");
        assert_eq!(order(&all), "b a new c d");
    }

    #[test]
    fn ungrouping_puts_the_apps_in_the_groups_place() {
        let mut all = dock(
            r#"{ "id": "a" }, { "id": "g", "kind": "group", "children": [{ "id": "x" }, { "id": "y" }] }, { "id": "b" }"#,
        );
        ungroup(&mut all, "g");
        assert_eq!(order(&all), "a x y b");
    }

    fn tiles(all: &Value) -> Vec<&str> {
        let list = all.get("tiles").list().iter();
        list.map(|t| t.get("id").text().unwrap()).collect()
    }

    #[test]
    fn tiles_move_past_hidden_ones() {
        let mut all = Value::parse(
            r#"{ "tiles": [ { "id": "1", "type": "start" }, { "id": "2", "type": "apps" },
                { "id": "3", "type": "tray", "enabled": false }, { "id": "4", "type": "clock" } ] }"#,
        )
        .unwrap();
        nudge_tile(&mut all, "2", true);
        assert_eq!(tiles(&all), ["1", "3", "4", "2"]);
        reorder_tiles(&mut all, &["2", "1", "4"].map(String::from));
        assert_eq!(tiles(&all), ["2", "3", "1", "4"]);
        reorder_tiles(&mut all, &["2", "gone"].map(String::from));
        assert_eq!(tiles(&all), ["2", "3", "1", "4"]);
        show_tile(&mut all, "tray", true);
        assert_eq!(all.get("tiles").list()[1].get("enabled").bool(), Some(true));
        add_widget(&mut all, "cpu");
        assert!(tiles(&all)[1].starts_with("w-cpu-"));
    }
}

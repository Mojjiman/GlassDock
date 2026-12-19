//! Pins and running windows merged into the dock's buttons: pins in the user's order, then the other running
//! apps in the order they first appeared. Port of `AppsModel.Rebuild`.

use crate::identity::*;
use crate::json::Value;
use crate::pins::{self, Pin};
use crate::settings::{Settings, root};
use crate::shell::{self, Picture, Source};
use crate::tasks::{self, Window};
use std::cell::RefCell;
use std::collections::HashMap;

/// A group's icon shows its first apps.
pub const COLLAGE_ITEMS: usize = 4;

#[derive(Clone, Debug)]
pub struct Item {
    pub key: String,
    pub pin: Option<Pin>,
    pub name: String,
    pub windows: Vec<Window>,
    /// One of its windows is in front.
    pub active: bool,
    /// It is starting or wants attention.
    pub bouncing: bool,
    /// A folder's first files, which its icon shows.
    pub inside: Vec<String>,
}

impl Item {
    fn new(key: String, pin: Option<Pin>, name: String) -> Self {
        Self {
            key,
            pin,
            name,
            windows: Vec::new(),
            active: false,
            bouncing: false,
            inside: Vec::new(),
        }
    }

    pub fn is_group(&self) -> bool {
        self.pin.as_ref().is_some_and(Pin::is_group)
    }

    pub fn is_folder(&self) -> bool {
        self.pin.as_ref().is_some_and(Pin::is_folder)
    }

    /// The windows of one app of a group.
    pub fn windows_of(&self, child: &Pin) -> Vec<&Window> {
        self.windows.iter().filter(|w| owns(child, w)).collect()
    }

    /// The exe or folder behind it.
    pub fn file(&self) -> Option<String> {
        let pin = self.pin.as_ref();
        if self.is_group() {
            return None;
        }
        pin.and_then(|p| p.path.clone())
            .or_else(|| self.windows.first()?.exe.clone())
            .or_else(|| pin?.target.as_deref().map(current_squirrel_path))
    }

    /// The pin for an app that only runs so far.
    pub fn to_pin(&self) -> Value {
        let w = self.windows.first();
        let aumid = w.and_then(|w| w.aumid.as_deref());
        pins::from_running(aumid, w.and_then(|w| w.exe.as_deref()), &self.name)
    }

    pub fn picture(&self) -> Picture {
        if let Some(group) = self.pin.as_ref().filter(|p| p.is_group()) {
            return pin_picture(group);
        }
        if !self.inside.is_empty() {
            let shown = self.inside.iter().cloned();
            return Picture::Collage(shown.map(|f| vec![Source::Thumbnail(f)]).collect());
        }
        let mut sources = self.pin.as_ref().map(pin_sources).unwrap_or_default();
        if let Some(w) = self.windows.first() {
            match real_aumid(w.aumid.as_deref()) {
                Some(id) => sources.push(Source::app(id)),
                None => sources.extend(w.exe.clone().map(Source::Item)),
            }
            sources.push(Source::Window(w.handle));
        }
        Picture::Single(sources)
    }
}

/// What a pin looks like when nothing of it is open.
pub fn pin_picture(pin: &Pin) -> Picture {
    if pin.is_group() {
        let shown = pin.children.iter().take(COLLAGE_ITEMS);
        return Picture::Collage(shown.map(pin_sources).collect());
    }
    Picture::Single(pin_sources(pin))
}

pub fn pin_sources(pin: &Pin) -> Vec<Source> {
    if pin.is_folder() {
        return pin.path.clone().map(Source::Item).into_iter().collect();
    }
    let mut sources = Vec::new();
    // An icon picked on the shortcut wins, as on the taskbar (a game launcher's shortcut shows the game).
    if let Some(file) = &pin.icon_path {
        sources.push(Source::Resource(file.clone(), pin.icon_index));
    }
    sources.extend(real_aumid(pin.aumid.as_deref()).map(Source::app));
    let target = pin.target.as_deref().map(current_squirrel_path);
    sources.extend(target.map(Source::Item));
    // Last, as its picture carries the shortcut arrow.
    let shortcut = pin.shortcut.as_ref().map(|s| root().join(s));
    sources.extend(shortcut.map(|s| Source::Item(s.to_string_lossy().into_owned())));
    sources
}

/// A pinned app owns its windows; a group owns the windows of every app inside it.
fn owns(pin: &Pin, w: &Window) -> bool {
    match pin.kind.as_str() {
        "app" => matches(pin, w.aumid.as_deref(), w.exe.as_deref()),
        "group" => pin.children.iter().any(|c| c.kind == "app" && owns(c, w)),
        _ => false,
    }
}

/// `front` is the window in front; `previous` the last result, whose order stays.
pub fn build(
    settings: &Settings,
    windows: Vec<Window>,
    front: isize,
    previous: &[Item],
    name_of: impl Fn(&Window) -> String,
) -> Vec<Item> {
    let mut items: Vec<Item> = Vec::new();
    for pin in &settings.pins {
        let mut key = key_for_pin(pin);
        if items.iter().any(|i| i.key == key) {
            key = format!("pin:{}", pin.id); // two pins for the same app stay separate
        }
        let name = pin.name.clone().unwrap_or_else(|| "?".into());
        items.push(Item::new(key, Some(pin.clone()), name));
    }
    let pinned = items.len();

    for w in windows {
        let owned = |i: &Item| i.pin.as_ref().is_some_and(|p| owns(p, &w));
        let at = items[..pinned].iter().position(owned).unwrap_or_else(|| {
            let key = if settings.group_windows {
                key_for_window(w.aumid.as_deref(), w.exe.as_deref())
            } else {
                format!("hwnd:{}", w.handle)
            };
            let known = items.iter().position(|i| i.key == key);
            known.unwrap_or_else(|| {
                items.push(Item::new(key, None, String::new()));
                items.len() - 1
            })
        });
        items[at].active |= w.handle == front;
        items[at].windows.push(w);
    }

    for item in &mut items {
        // Windows come front to back, which changes with every switch; keep the order they were first seen in.
        let before = previous.iter().find(|p| p.key == item.key);
        let place = |w: &Window| before?.windows.iter().position(|b| b.handle == w.handle);
        item.windows.sort_by_key(|w| place(w).unwrap_or(usize::MAX));
        if item.pin.is_none() {
            item.name = name_of(&item.windows[0]);
        }
    }
    let place = |i: &Item| previous.iter().position(|p| p.key == i.key);
    items[pinned..].sort_by_key(|i| place(i).unwrap_or(usize::MAX));
    items
}

thread_local!(static NAMES: RefCell<HashMap<String, Option<String>>> = RefCell::default());

/// The app's name as Start shows it, else the exe's description, else the window title. A web app runs as the
/// browser's exe, so only its app id leads to its own name.
pub fn name_of(w: &Window) -> String {
    let cached = |key: &str, look_up: fn(&str) -> Option<String>| {
        if let Some(name) = NAMES.with_borrow(|n| n.get(key).cloned()) {
            return name;
        }
        let name = look_up(key);
        NAMES.with_borrow_mut(|n| n.insert(key.into(), name.clone()));
        name
    };
    effective_aumid(w.aumid.as_deref(), w.exe.as_deref())
        .and_then(|id| cached(&id, shell::app_name))
        .or_else(|| cached(w.exe.as_deref()?, tasks::description))
        .unwrap_or_else(|| w.title.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(handle: isize, exe: &str) -> Window {
        Window {
            handle,
            aumid: None,
            exe: Some(format!(r"C:\{exe}.exe")),
            title: format!("w{handle}"),
        }
    }

    fn built(json: &str, windows: &[(isize, &str)], front: isize, previous: &[Item]) -> Vec<Item> {
        let settings = crate::settings::parse(json);
        let windows = windows.iter().map(|(h, exe)| window(*h, exe)).collect();
        build(&settings, windows, front, previous, |w| w.title.clone())
    }

    fn summary(items: &[Item]) -> Vec<(&str, Vec<isize>, bool)> {
        let handles = |i: &Item| i.windows.iter().map(|w| w.handle).collect();
        items
            .iter()
            .map(|i| (i.name.as_str(), handles(i), i.active))
            .collect()
    }

    #[test]
    fn windows_go_to_their_pin_or_group_and_the_rest_follow() {
        let pins = r#"{ "apps": { "items": [
            { "id": "a", "displayName": "A", "target": "C:\\a.exe" },
            { "id": "g", "kind": "group", "displayName": "G", "children": [
                { "id": "b", "target": "C:\\b.exe" }, { "id": "c", "target": "C:\\c.exe" } ] } ] } }"#;
        let open = [(1, "x"), (2, "c"), (3, "A"), (4, "b"), (5, "x")];
        let items = built(pins, &open, 4, &[]);
        let expected = [
            ("A", vec![3], false),
            ("G", vec![2, 4], true),
            ("w1", vec![1, 5], false),
        ];
        assert_eq!(summary(&items), expected);
    }

    #[test]
    fn switching_windows_moves_nothing() {
        let first = built("{}", &[(1, "x"), (2, "y"), (3, "x")], 1, &[]);
        let second = built("{}", &[(3, "x"), (4, "z"), (2, "y"), (1, "x")], 3, &first);
        let expected = [
            ("w1", vec![1, 3], true),
            ("w2", vec![2], false),
            ("w4", vec![4], false),
        ];
        assert_eq!(summary(&second), expected);
    }

    #[test]
    fn ungrouped_windows_get_a_button_each() {
        let json = r#"{ "apps": { "groupWindows": false } }"#;
        assert_eq!(built(json, &[(1, "x"), (2, "x")], 0, &[]).len(), 2);
    }

    #[test]
    fn two_pins_for_one_app_stay_separate() {
        let pin = |id: &str| format!(r#"{{ "id": "{id}", "target": "C:\\a.exe" }}"#);
        let json = format!(
            r#"{{ "apps": {{ "items": [ {}, {} ] }} }}"#,
            pin("1"),
            pin("2")
        );
        let items = built(&json, &[(1, "a")], 0, &[]);
        assert_ne!(items[0].key, items[1].key);
        assert_eq!((items[0].windows.len(), items[1].windows.len()), (1, 0));
    }
}

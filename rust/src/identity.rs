//! How a pin and a running window are recognised as the same app. Port of `AppIdentity` and `PackagedApps`.

use crate::log;
use crate::pins::Pin;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use windows::Data::Xml::Dom::{XmlDocument, XmlElement};
use windows::Win32::Foundation::ERROR_INSUFFICIENT_BUFFER;
use windows::Win32::Storage::Packaging::Appx::PackageFamilyNameFromFullName;
use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows::core::{HSTRING, Interface, PWSTR, Result};

/// The app id Windows gives File Explorer windows, which carry none of their own.
const EXPLORER_AUMID: &str = "Microsoft.Windows.Explorer";
/// Packaged apps run from `...\WindowsApps\<package full name>\`.
const PACKAGES_FOLDER: &str = r"\windowsapps\";

pub fn expand(path: &str) -> String {
    let source = HSTRING::from(path);
    let mut buffer = vec![0u16; unsafe { ExpandEnvironmentStringsW(&source, None) } as usize];
    let length = unsafe { ExpandEnvironmentStringsW(&source, Some(&mut buffer)) } as usize;
    if length == 0 || length > buffer.len() {
        return path.into();
    }
    String::from_utf16_lossy(&buffer[..length - 1])
}

fn normalize(path: &str) -> String {
    let path = expand(path);
    let full = std::path::absolute(&path).map(|p| p.to_string_lossy().into_owned());
    full.unwrap_or(path).to_lowercase()
}

/// Where the first `\app-<version>\` of a path starts and ends (both backslashes included). Squirrel installs
/// (Discord, Slack) run from such a folder, and its name changes with every update.
fn squirrel_folder(path: &str) -> Option<(usize, usize)> {
    let lower = path.to_ascii_lowercase();
    lower.match_indices(r"\app-").find_map(|(start, dir)| {
        let version = start + dir.len();
        let end = version + lower[version..].find('\\')?;
        is_version(&lower[version..end]).then_some((start, end + 1))
    })
}

fn is_version(text: &str) -> bool {
    text.split('.')
        .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
}

/// The path with a Squirrel version folder made version-free, for telling apps apart.
fn identity_path(path: &str) -> String {
    let path = normalize(path);
    match squirrel_folder(&path) {
        Some((start, end)) => format!(r"{}\app-*\{}", &path[..start], &path[end..]),
        None => path,
    }
}

/// The same file in the newest `app-<version>` folder that has it. A pin keeps the version it was made with,
/// which the app's updater leaves outdated and later deletes. Any other path comes back unchanged.
pub fn current_squirrel_path(path: &str) -> String {
    let newest = || {
        let (start, end) = squirrel_folder(path)?;
        let folders = std::fs::read_dir(&path[..start]).ok()?;
        let candidates = folders.flatten().filter_map(|folder| {
            let name = folder.file_name().to_string_lossy().to_ascii_lowercase();
            let version = name.strip_prefix("app-").filter(|v| is_version(v))?;
            let version: Vec<u64> = version.split('.').filter_map(|n| n.parse().ok()).collect();
            let file = folder.path().join(&path[end..]);
            file.is_file()
                .then(|| (version, file.to_string_lossy().into_owned()))
        });
        candidates.max().map(|(_, file)| file)
    };
    newest().unwrap_or_else(|| path.into())
}

/// An app id, not an exe path where one was expected.
pub fn real_aumid(id: Option<&str>) -> Option<&str> {
    id.filter(|id| !id.is_empty() && !id.contains(['\\', '/']))
}

/// A window's own app id, or the one Windows goes by when the window sets none.
pub fn effective_aumid(aumid: Option<&str>, exe: Option<&str>) -> Option<String> {
    if let Some(id) = real_aumid(aumid) {
        return Some(id.into());
    }
    let exe = exe?;
    if normalize(exe) == normalize(r"%SystemRoot%\explorer.exe") {
        return Some(EXPLORER_AUMID.into());
    }
    packaged_aumid(exe)
}

/// Pins made before packaged apps were recognised hold the exe path inside the package.
fn pin_aumid(pin: &Pin) -> Option<String> {
    match real_aumid(pin.aumid.as_deref()) {
        Some(id) => Some(id.into()),
        None if pin.shortcut.is_none() => packaged_aumid(pin.target.as_deref()?),
        None => None,
    }
}

pub fn key_for_window(aumid: Option<&str>, exe: Option<&str>) -> String {
    match (effective_aumid(aumid, exe), exe) {
        (Some(id), _) => format!("aumid:{}", id.to_lowercase()),
        (None, Some(exe)) => format!("path:{}", identity_path(exe)),
        (None, None) => "unknown".into(),
    }
}

pub fn key_for_pin(pin: &Pin) -> String {
    match (pin_aumid(pin), &pin.target) {
        (Some(id), _) => format!("aumid:{}", id.to_lowercase()),
        (None, Some(target)) => format!("path:{}", identity_path(target)),
        (None, None) => format!("pin:{}", pin.id),
    }
}

/// Does this running window belong to the pinned app?
pub fn matches(pin: &Pin, aumid: Option<&str>, exe: Option<&str>) -> bool {
    if let (Some(pinned), Some(window)) = (pin_aumid(pin), effective_aumid(aumid, exe)) {
        return pinned.to_lowercase() == window.to_lowercase();
    }
    let (Some(exe), Some(target)) = (exe, &pin.target) else {
        return false;
    };
    identity_path(target) == identity_path(exe) || started_by_updater(pin, target, exe)
}

/// Squirrel installers pin "Update.exe --processStart App.exe"; the app itself lives in a versioned folder
/// below Update.exe's.
fn started_by_updater(pin: &Pin, target: &str, exe: &str) -> bool {
    let Some(arguments) = &pin.arguments else {
        return false;
    };
    let mut words = arguments.split_whitespace();
    if !words.any(|w| w.eq_ignore_ascii_case("--processStart")) {
        return false;
    }
    let Some(name) = words.next() else {
        return false;
    };
    let name = name.trim_matches('"').to_lowercase();
    let (exe, target) = (normalize(exe), normalize(target));
    let Some((root, _)) = target.rsplit_once('\\') else {
        return false;
    };
    exe.starts_with(root) && exe.rsplit('\\').next() == Some(name.as_str())
}

thread_local!(static PACKAGED: RefCell<HashMap<String, Option<String>>> = RefCell::default());

/// The app id (`family!appId`) of the packaged app whose exe this is. Users may not start those exes directly,
/// their windows carry no app id, and the folder name changes with every update; the id stays.
pub fn packaged_aumid(exe: &str) -> Option<String> {
    let start = exe.to_ascii_lowercase().find(PACKAGES_FOLDER)? + PACKAGES_FOLDER.len();
    if let Some(known) = PACKAGED.with_borrow(|cache| cache.get(exe).cloned()) {
        return known;
    }
    let end = start + exe[start..].find('\\')?;
    let id = resolve_package(&exe[..end], &exe[start..end], &exe[end + 1..]);
    PACKAGED.with_borrow_mut(|cache| cache.insert(exe.into(), id.clone()));
    id
}

fn resolve_package(folder: &str, package: &str, exe: &str) -> Option<String> {
    let family = family_name(package)?;
    let manifest = format!(r"{folder}\AppxManifest.xml");
    let app = std::fs::read_to_string(&manifest)
        .map_err(windows::core::Error::from)
        .and_then(|text| application_id(&text, exe));
    match app {
        Ok(Some(app)) => Some(format!("{family}!{app}")),
        Ok(None) => {
            log::warn(format!("no application for {exe} in {manifest}"));
            None
        }
        Err(e) => {
            log::warn(format!("reading {manifest} failed: {e}"));
            None
        }
    }
}

/// The manifest's entry for an exe: the one that names it, else the one called like it (Spotify's entry is a
/// launcher, and the window then belongs to Spotify.exe), else the package's only one.
fn application_id(manifest: &str, exe: &str) -> Result<Option<String>> {
    let document = XmlDocument::new()?;
    document.LoadXml(&HSTRING::from(manifest.trim_start_matches('\u{feff}')))?;
    let nodes = document.GetElementsByTagName(&HSTRING::from("Application"))?;
    let mut apps = Vec::new();
    for i in 0..nodes.Length()? {
        let app: XmlElement = nodes.Item(i)?.cast()?;
        let attribute = |name: &str| {
            app.GetAttribute(&HSTRING::from(name))
                .map(|v| v.to_string_lossy())
        };
        apps.push((
            attribute("Id")?,
            attribute("Executable")?.replace('/', "\\"),
        ));
    }
    let stem = Path::new(exe).file_stem().unwrap_or_default();
    let stem = stem.to_string_lossy();
    let only = || match &apps[..] {
        [only] => Some(only),
        _ => None,
    };
    let found = (apps.iter().find(|(_, file)| file.eq_ignore_ascii_case(exe)))
        .or_else(|| apps.iter().find(|(id, _)| id.eq_ignore_ascii_case(&stem)))
        .or_else(only);
    Ok(found.map(|(id, _)| id.clone()).filter(|id| !id.is_empty()))
}

fn family_name(package: &str) -> Option<String> {
    let name = HSTRING::from(package);
    let mut length = 0;
    unsafe {
        let asked = PackageFamilyNameFromFullName(&name, &mut length, PWSTR::null());
        if asked != ERROR_INSUFFICIENT_BUFFER {
            return None;
        }
        let mut family = vec![0u16; length as usize];
        let got = PackageFamilyNameFromFullName(&name, &mut length, PWSTR(family.as_mut_ptr()));
        if got.is_err() {
            log::warn(format!("family name of {package} failed: {got:?}"));
            return None;
        }
        family.truncate((length as usize).saturating_sub(1));
        Some(String::from_utf16_lossy(&family))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pin(target: &str, arguments: Option<&str>) -> Pin {
        Pin {
            id: "p".into(),
            kind: "app".into(),
            target: Some(target.into()),
            arguments: arguments.map(Into::into),
            ..Default::default()
        }
    }

    #[test]
    fn a_squirrel_update_keeps_the_identity() {
        let old = pin(r"C:\Local\Discord\app-1.0.9001\Discord.exe", None);
        let new = r"c:\local\discord\app-1.0.9210\Discord.exe";
        assert!(matches(&old, None, Some(new)));
        assert_eq!(key_for_pin(&old), key_for_window(None, Some(new)));
        let beta = r"C:\Local\Discord\app-beta\Discord.exe";
        assert!(!matches(&old, None, Some(beta)));
    }

    #[test]
    fn an_updater_pin_owns_the_app_below_it() {
        let slack = pin(r"C:\s\Update.exe", Some(r#"--processStart "slack.exe""#));
        assert!(matches(&slack, None, Some(r"C:\s\app-4.1\slack.exe")));
        assert!(!matches(&slack, None, Some(r"C:\other\slack.exe")));
        assert!(!matches(&slack, None, Some(r"C:\s\app-4.1\helper.exe")));
    }

    #[test]
    fn app_ids_win_over_paths() {
        let edge = r"C:\edge\msedge.exe";
        let mut web = pin(edge, None);
        web.aumid = Some("Web.App".into());
        assert!(matches(&web, Some("web.app"), Some(edge)));
        assert!(!matches(&web, Some("MSEdge"), Some(edge)));
        // An exe path is not an id, so this window has none and matches by path.
        assert!(matches(&web, Some(edge), Some(edge)));
    }

    #[test]
    fn explorer_windows_get_explorers_id() {
        let exe = format!(r"{}\Explorer.EXE", std::env::var("SystemRoot").unwrap());
        let key = key_for_window(Some(&exe), Some(&exe));
        assert_eq!(key, "aumid:microsoft.windows.explorer");
    }

    #[test]
    fn the_manifest_entry_is_found_by_exe_then_name_then_alone() {
        let many = r#"<Package xmlns="http://schemas.microsoft.com/appx/manifest/foundation/windows10"><Applications>
            <Application Id="Spotify" Executable="SpotifyMigrator.exe"/>
            <Application Id="Tool" Executable="bin/tool.exe"/></Applications></Package>"#;
        let find = |manifest: &str, exe: &str| application_id(manifest, exe).unwrap();
        assert_eq!(find(many, r"bin\Tool.exe").as_deref(), Some("Tool"));
        assert_eq!(find(many, "Spotify.exe").as_deref(), Some("Spotify"));
        assert_eq!(find(many, "other.exe"), None);
        let one = r#"<Package><Application Id="App" Executable="x.exe"/></Package>"#;
        assert_eq!(find(one, "other.exe").as_deref(), Some("App"));
    }
}

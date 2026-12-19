//! Looks for a newer release on GitHub and puts it in this program's place: Windows lets a running program be
//! renamed, though not overwritten. The new one then waits for this one to end. Port of `UpdateService`.

use crate::json::Value;
use crate::{archive, http, log};
use std::fmt::{Display, Formatter};
use std::path::{Path, PathBuf};
use std::process::Command;
use windows::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};

const LATEST: &str = "https://api.github.com/repos/Mojjiman/GlassDock/releases/latest";
const PAGE: &str = "https://github.com/Mojjiman/GlassDock/releases";
/// Tests point this at a server of their own.
const OTHER_SERVER: &str = "GLASSDOCK_UPDATE_API";
/// What build/publish.ps1 makes.
const ZIP: (&str, &str) = ("GlassDock-", "-win-x64.zip");
const EXE: &str = "GlassDock.exe";
const TIMEOUT_MS: i32 = 120_000;
const ANSWER_MOST: usize = 4 << 20;
const ZIP_MOST: usize = 512 << 20;
pub const WAIT_FOR: &str = "--wait-pid";

/// Set by build/publish.ps1. Any other build looks for updates but neither installs one nor starts with Windows.
pub const PUBLISHED: bool = option_env!("GLASSDOCK_PUBLISHED").is_some();

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version([u32; 3]);

impl Version {
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim_start_matches(['v', 'V']);
        let parts = text.split('.').map(|p| p.parse().ok());
        let parts: Vec<u32> = parts.collect::<Option<_>>()?;
        match parts[..] {
            [major, minor] => Some(Self([major, minor, 0])),
            [major, minor, build] | [major, minor, build, _] => Some(Self([major, minor, build])),
            _ => None,
        }
    }

    pub fn current() -> Self {
        Self::parse(env!("CARGO_PKG_VERSION")).unwrap_or(Self([0; 3]))
    }
}

impl Display for Version {
    fn fmt(&self, f: &mut Formatter) -> std::fmt::Result {
        let [major, minor, build] = self.0;
        write!(f, "{major}.{minor}.{build}")
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: Version,
    /// What changed, for the browser.
    pub page: String,
    zip: String,
    size: u64,
    sha256: Option<String>,
}

impl Release {
    /// For checks.
    pub fn sample() -> Self {
        Self {
            version: Version([9, 9, 9]),
            page: PAGE.into(),
            zip: String::new(),
            size: 0,
            sha256: None,
        }
    }
}

/// The newer release, or none when this one is up to date.
pub fn check() -> Result<Option<Release>, String> {
    let url = std::env::var(OTHER_SERVER).ok().filter(|u| !u.is_empty());
    let url = url.as_deref().unwrap_or(LATEST);
    let headers = "Accept: application/vnd.github+json\r\n";
    let answer = http::get(url, headers, TIMEOUT_MS).map_err(|e| e.to_string())?;
    if answer.status != 200 {
        return Err(format!("the server says {}", answer.status));
    }
    let answer = answer.text(ANSWER_MOST).map_err(|e| e.to_string())?;
    let now = Version::current();
    let (latest, found) = newer(&Value::parse(&answer)?, now)?;
    log::info(match &found {
        Some(_) => format!("there is an update: {now} -> {latest}"),
        None => format!("up to date with {now}; the latest is {latest}"),
    });
    Ok(found)
}

/// The version GitHub tells about, and the release if it is newer than `now`.
fn newer(release: &Value, now: Version) -> Result<(Version, Option<Release>), String> {
    let tag = release.get("tag_name").text().unwrap_or_default();
    let version = Version::parse(tag).ok_or(format!("the tag '{tag}' is no version"))?;
    if version <= now {
        return Ok((version, None));
    }
    let (first, last) = ZIP;
    let mut files = release.get("assets").list().iter();
    let file = files.find(|f| {
        let name = f.get("name").text().unwrap_or_default().to_lowercase();
        name.starts_with(&first.to_lowercase()) && name.ends_with(last)
    });
    let missing = || format!("release {tag} has no {first}*{last}");
    let file = file.ok_or_else(missing)?;
    let zip = file.get("browser_download_url").text();
    let sha256 = file.get("digest").text();
    Ok((
        version,
        Some(Release {
            version,
            page: release.get("html_url").text().unwrap_or(PAGE).into(),
            zip: zip.ok_or_else(missing)?.into(),
            size: file.get("size").number().unwrap_or(0.0) as u64,
            sha256: sha256.and_then(|d| Some(d.strip_prefix("sha256:")?.to_lowercase())),
        }),
    ))
}

/// Puts the release in this program's place and starts it. This one has to end then. `progress` hears 0 to 1.
pub fn install(release: &Release, progress: impl FnMut(f32)) -> Result<(), String> {
    if !PUBLISHED {
        return Err("only a published build can be replaced".into());
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let zip = std::env::temp_dir().join(format!("GlassDock-update-{}.zip", release.version));
    let new = beside(&exe, ".new");
    let done = fetch(release, progress).and_then(|bytes| {
        let text = |e: std::io::Error| e.to_string();
        std::fs::write(&zip, bytes).map_err(text)?;
        archive::unpack(&zip, EXE, &new).map_err(text)?;
        swap(&exe, &new).map_err(text)?;
        let own = std::process::id().to_string();
        let started = Command::new(&exe).args([WAIT_FOR, &own]).spawn();
        started.map(drop).map_err(text)
    });
    for file in [zip, new] {
        if file.exists()
            && let Err(e) = std::fs::remove_file(&file)
        {
            log::debug(format!("{} stays: {e}", file.display()));
        }
    }
    done
}

fn fetch(release: &Release, mut progress: impl FnMut(f32)) -> Result<Vec<u8>, String> {
    log::info(format!("downloading {}", release.zip));
    let answer = http::get(&release.zip, "", TIMEOUT_MS).map_err(|e| e.to_string())?;
    if answer.status != 200 {
        return Err(format!("the server says {}", answer.status));
    }
    let whole = answer.length.unwrap_or(release.size);
    let mut bytes = Vec::with_capacity((whole as usize).min(ZIP_MOST));
    let read = answer.read(|piece| {
        if bytes.len() + piece.len() > ZIP_MOST {
            return Err(std::io::Error::from(std::io::ErrorKind::FileTooLarge).into());
        }
        bytes.extend_from_slice(piece);
        progress((bytes.len() as f32 / whole.max(1) as f32).min(1.0));
        Ok(())
    });
    read.map_err(|e| e.to_string())?;
    match (&release.sha256, sha256(&bytes)?) {
        (None, _) => log::warn("the release has no checksum; it is installed unchecked"),
        (Some(wanted), found) if *wanted != found => {
            return Err(format!("the checksum is {found}, not {wanted}"));
        }
        _ => {}
    }
    Ok(bytes)
}

fn sha256(bytes: &[u8]) -> Result<String, String> {
    let mut hash = [0u8; 32];
    unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, bytes, &mut hash) }
        .ok()
        .map_err(|e| format!("no checksum: {e}"))?;
    Ok(hash.iter().map(|b| format!("{b:02x}")).collect())
}

fn beside(exe: &Path, suffix: &str) -> PathBuf {
    let mut name = exe.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

/// The old program keeps running under another name.
fn swap(exe: &Path, new: &Path) -> std::io::Result<()> {
    let old = beside(exe, ".old");
    if old.exists() {
        std::fs::remove_file(&old)?;
    }
    std::fs::rename(exe, &old)?;
    std::fs::rename(new, exe).inspect_err(|_| {
        if let Err(e) = std::fs::rename(&old, exe) {
            log::error(format!("the program stays at {}: {e}", old.display()));
        }
    })
}

/// The version before this one can be deleted once nothing runs it. False if it is still there.
pub fn clean_up() -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return true;
    };
    let old = beside(&exe, ".old");
    if !old.exists() {
        return true;
    }
    match std::fs::remove_file(&old) {
        Ok(()) => {
            log::info("the previous version is deleted");
            true
        }
        Err(e) => {
            log::warn(format!("{} cannot be deleted yet: {e}", old.display()));
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str, file: &str) -> Value {
        Value::parse(&format!(
            r#"{{ "tag_name": "{tag}", "html_url": "https://x/page", "assets": [
                {{ "name": "notes.txt", "browser_download_url": "https://x/notes", "size": 1 }},
                {{ "name": "{file}", "browser_download_url": "https://x/zip", "size": 7,
                   "digest": "sha256:ABCD" }} ] }}"#
        ))
        .unwrap()
    }

    #[test]
    fn versions_compare_by_number() {
        let v = |t| Version::parse(t).unwrap();
        assert!(v("v0.1.10") > v("0.1.9") && v("1.0") == v("1.0.0.7"));
        assert_eq!(v("V0.2.0").to_string(), "0.2.0");
        assert_eq!(
            (Version::parse("0.2-beta"), Version::parse("7")),
            (None, None)
        );
    }

    #[test]
    fn only_a_newer_release_with_a_zip_counts() {
        let now = Version([0, 1, 5]);
        let file = "GlassDock-0.1.6-win-x64.zip";
        let found = newer(&release("v0.1.6", file), now).unwrap().1.unwrap();
        assert_eq!((found.zip.as_str(), found.size), ("https://x/zip", 7));
        assert_eq!(found.sha256.as_deref(), Some("abcd"));
        assert_eq!(found.page, "https://x/page");
        assert_eq!(newer(&release("v0.1.5", file), now).unwrap().1, None);
        assert!(newer(&release("v0.1.6", "other.zip"), now).is_err());
        assert!(newer(&release("soon", file), now).is_err());
    }

    /// Asks the real server: `cargo test -- --ignored the_server`.
    #[test]
    #[ignore]
    fn the_server_has_a_release_that_can_be_installed() {
        let answer = http::get(LATEST, "", TIMEOUT_MS).unwrap();
        let answer = Value::parse(&answer.text(ANSWER_MOST).unwrap()).unwrap();
        let (latest, found) = newer(&answer, Version([0, 0, 0])).unwrap();
        let found = found.unwrap();
        println!("{latest}: {} bytes, {}", found.size, found.zip);
        assert!(found.sha256.is_some_and(|s| s.len() == 64));
    }

    #[test]
    fn a_checksum_is_the_usual_one() {
        let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(sha256(b"abc").unwrap(), abc);
    }

    #[test]
    fn the_new_program_takes_the_place_or_the_old_one_stays() {
        let folder = std::env::temp_dir().join(format!("glassdock-swap-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let (exe, new) = (folder.join(EXE), folder.join("GlassDock.exe.new"));
        std::fs::write(&exe, "1").unwrap();
        let failed = swap(&exe, &new).is_err();
        let kept = std::fs::read_to_string(&exe).unwrap();
        std::fs::write(&new, "2").unwrap();
        swap(&exe, &new).unwrap();
        let now = std::fs::read_to_string(&exe).unwrap();
        let old = std::fs::read_to_string(beside(&exe, ".old")).unwrap();
        std::fs::remove_dir_all(&folder).unwrap();
        assert!(failed);
        assert_eq!((&*kept, &*now, &*old), ("1", "2", "1"));
    }
}

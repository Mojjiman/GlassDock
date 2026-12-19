//! What a pinned folder shows: its visible entries, sorted as the pin asks, and word when they change.

use crate::{log, when};
use std::cmp::Ordering;
use std::os::windows::fs::MetadataExt;
use std::path::PathBuf;
use std::time::SystemTime;
use windows::Win32::Foundation::*;
use windows::Win32::Globalization::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Threading::*;
use windows::core::{HSTRING, Owned, PCWSTR};

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub path: String,
    pub name: String,
    pub folder: bool,
    pub modified: SystemTime,
}

/// The first `most` entries and how many there are. Newest first, or folders first and then by name.
pub fn read(folder: &str, by_name: bool, most: usize) -> std::io::Result<(Vec<Entry>, usize)> {
    let mut all = Vec::new();
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        // One that vanished meanwhile, such as a finished download's temporary file.
        let Ok(about) = entry.metadata() else {
            continue;
        };
        let hidden = FILE_ATTRIBUTE_HIDDEN.0 | FILE_ATTRIBUTE_SYSTEM.0;
        let attributes = about.file_attributes();
        if attributes & hidden != 0 {
            continue;
        }
        all.push(Entry {
            path: entry.path().to_string_lossy().into_owned(),
            name: entry.file_name().to_string_lossy().into_owned(),
            // Unlike is_dir(), true for a link to a folder too.
            folder: attributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0,
            modified: about.modified()?,
        });
    }
    sort(&mut all, by_name);
    let total = all.len();
    all.truncate(most);
    Ok((all, total))
}

fn sort(all: &mut [Entry], by_name: bool) {
    if by_name {
        let names = |a: &Entry, b: &Entry| compare(&a.name, &b.name);
        all.sort_by(|a, b| b.folder.cmp(&a.folder).then_with(|| names(a, b)));
    } else {
        all.sort_by_key(|e| std::cmp::Reverse(e.modified));
    }
}

/// As the user's language sorts, without regard to case.
fn compare(a: &str, b: &str) -> Ordering {
    let wide = |s: &str| s.encode_utf16().collect::<Vec<_>>();
    let (a, b) = (wide(a), wide(b));
    let answer = unsafe {
        let locale = PCWSTR::null();
        CompareStringEx(locale, LINGUISTIC_IGNORECASE, &a, &b, None, None, LPARAM(0))
    };
    match answer {
        CSTR_LESS_THAN => Ordering::Less,
        CSTR_GREATER_THAN => Ordering::Greater,
        _ => Ordering::Equal,
    }
}

/// Tells once a folder has been quiet for a moment after a change, so that a download that writes for minutes
/// does not say so with every write. Ends when dropped.
pub struct Watcher {
    stop: Owned<HANDLE>,
}

impl Watcher {
    pub fn new(
        folder: &str,
        quiet_ms: u32,
        changed: impl Fn() + Send + 'static,
    ) -> windows::core::Result<Self> {
        struct Shared(HANDLE);
        unsafe impl Send for Shared {}
        let stop = unsafe { Owned::new(CreateEventW(None, true, false, None)?) };
        let what = FILE_NOTIFY_CHANGE_FILE_NAME
            | FILE_NOTIFY_CHANGE_DIR_NAME
            | FILE_NOTIFY_CHANGE_LAST_WRITE;
        let change = unsafe { FindFirstChangeNotificationW(&HSTRING::from(folder), false, what)? };
        let ended = {
            let process = unsafe { GetCurrentProcess() };
            let mut copy = HANDLE::default();
            let access = DUPLICATE_SAME_ACCESS;
            unsafe { DuplicateHandle(process, *stop, process, &mut copy, 0, false, access)? };
            Shared(copy)
        };
        let change = Shared(change);
        std::thread::spawn(move || {
            let (ended, change) = (ended, change);
            let handles = [ended.0, change.0];
            let mut pending = false;
            unsafe {
                loop {
                    let wait = if pending { quiet_ms } else { INFINITE };
                    match WaitForMultipleObjects(&handles, false, wait) {
                        WAIT_TIMEOUT => {
                            pending = false;
                            changed();
                        }
                        answer if answer.0 == WAIT_OBJECT_0.0 + 1 => {
                            pending = true;
                            if let Err(e) = FindNextChangeNotification(change.0) {
                                log::warn(format!("a folder is no longer watched: {e}"));
                                break;
                            }
                        }
                        _ => break,
                    }
                }
                for closed in [FindCloseChangeNotification(change.0), CloseHandle(ended.0)] {
                    if let Err(e) = closed {
                        log::warn(format!("closing a folder watch failed: {e}"));
                    }
                }
            }
        });
        Ok(Self { stop })
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        if let Err(e) = unsafe { SetEvent(*self.stop) } {
            log::warn(format!("a folder watch would not end: {e}"));
        }
    }
}

/// The user's own format for a date and time, such as 2026-12-19 오후 9:08.
pub fn written(time: SystemTime) -> String {
    let local = when::local(when::of(time));
    unsafe {
        let null = PCWSTR::null();
        let (mut date, mut clock) = ([0u16; 64], [0u16; 64]);
        GetDateFormatEx(
            null,
            DATE_SHORTDATE,
            Some(&local),
            null,
            Some(&mut date),
            None,
        );
        GetTimeFormatEx(null, TIME_NOSECONDS, Some(&local), null, Some(&mut clock));
        let text = |b: &[u16]| String::from_utf16_lossy(b.split(|c| *c == 0).next().unwrap_or(&[]));
        format!("{} {}", text(&date), text(&clock))
    }
}

/// The folder of a path.
pub fn parent(path: &str) -> Option<String> {
    let parent = PathBuf::from(path).parent()?.to_string_lossy().into_owned();
    (!parent.is_empty()).then_some(parent)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn newest_first_or_folders_then_names() {
        let entry = |name: &str, folder, age| Entry {
            path: String::new(),
            name: name.into(),
            folder,
            modified: SystemTime::now() - Duration::from_secs(age),
        };
        let mut all = vec![
            entry("나.txt", false, 3),
            entry("b.txt", false, 1),
            entry("A.txt", false, 2),
            entry("z", true, 9),
        ];
        let names = |all: &[Entry]| all.iter().map(|e| e.name.clone()).collect::<Vec<_>>();
        sort(&mut all, false);
        assert_eq!(names(&all), ["b.txt", "A.txt", "나.txt", "z"]);
        sort(&mut all, true);
        assert_eq!(names(&all)[0], "z");
        let at = |name| names(&all).iter().position(|n| n == name);
        assert!(at("A.txt") < at("b.txt"));
    }

    #[test]
    fn a_change_is_told_once_it_is_quiet() {
        let folder = std::env::temp_dir().join(format!("glassdock-watch-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let (tell, heard) = std::sync::mpsc::channel();
        let path = folder.to_string_lossy().into_owned();
        let watcher = Watcher::new(&path, 50, move || tell.send(()).unwrap()).unwrap();
        for i in 0..5 {
            std::fs::write(folder.join(format!("{i}.txt")), "x").unwrap();
        }
        assert!(heard.recv_timeout(Duration::from_secs(5)).is_ok());
        assert_eq!(read(&path, true, 3).unwrap().1, 5);
        drop(watcher);
        std::fs::remove_dir_all(&folder).unwrap();
        // The thread lets go of its end when it is told to stop.
        let end = heard.recv_timeout(Duration::from_secs(5));
        assert_eq!(end, Err(std::sync::mpsc::RecvTimeoutError::Disconnected));
    }
}

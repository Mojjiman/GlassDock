//! One zip on the desktop with the latest logs and the settings, for friends to send when something goes wrong.
//! Port of `ProblemReport`.

use crate::{archive, log, settings, shell};
use std::path::PathBuf;
use std::time::{Duration, SystemTime};
use windows::Win32::System::SystemInformation::GetLocalTime;

const LOGS_OF: Duration = Duration::from_secs(3 * 24 * 60 * 60);

/// Where the zip is; none when it could not be written.
pub fn create() -> Option<PathBuf> {
    log::flush();
    let now = unsafe { GetLocalTime() };
    let name = format!(
        "GlassDock-문제보고-{:04}{:02}{:02}-{:02}{:02}.zip",
        now.wYear, now.wMonth, now.wDay, now.wHour, now.wMinute
    );
    let Some(desktop) = shell::desktop() else {
        log::error("no problem report, as there is no desktop folder");
        return None;
    };
    let file = PathBuf::from(desktop).join(name);
    let files = files();
    if let Err(e) = archive::pack(&settings::root(), &files, &file) {
        log::error(format!("no problem report at {}: {e}", file.display()));
        if let Err(e) = std::fs::remove_file(&file) {
            log::debug(format!("there is no half report to delete: {e}"));
        }
        return None;
    }
    let count = files.len();
    log::info(format!(
        "problem report with {count} files: {}",
        file.display()
    ));
    Some(file)
}

/// From the settings' folder on.
fn files() -> Vec<String> {
    let mut files = Vec::new();
    if settings::root().join("settings.json").is_file() {
        files.push("settings.json".to_string());
    }
    let logs = match std::fs::read_dir(log::folder()) {
        Ok(logs) => logs,
        Err(e) => {
            log::warn(format!("a report without logs: {e}"));
            return files;
        }
    };
    let now = SystemTime::now();
    for log in logs.flatten() {
        let fresh = log.metadata().is_ok_and(|m| {
            let written = m.modified().ok();
            // One from the future, after the clock was set back, is as good as new.
            let age = written.map(|t| now.duration_since(t).unwrap_or_default());
            m.is_file() && age.is_some_and(|age| age < LOGS_OF)
        });
        if fresh {
            files.push(format!("logs/{}", log.file_name().to_string_lossy()));
        }
    }
    files
}

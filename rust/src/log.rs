//! A file per day in the settings folder's `logs`, the same lines as the C# dock's. A thread writes them, so a slow
//! disk never holds up the dock or its keyboard hook.

use crate::settings;
use std::io::Write;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::time::{Duration, SystemTime};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::GetCurrentThreadId;

const RETAIN: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const PREFIX: &str = "glassdock-";

#[derive(Clone, Copy, PartialEq, PartialOrd)]
pub enum Level {
    Debug,
    Info,
    Warning,
    Error,
}

enum Job {
    Line(String),
    Flush(Sender<()>),
}

struct Logger {
    tag: &'static str,
    jobs: Sender<Job>,
}

static LOGGER: OnceLock<Logger> = OnceLock::new();
static LEAST: AtomicU8 = AtomicU8::new(Level::Info as u8);

pub fn folder() -> PathBuf {
    settings::root().join("logs")
}

/// Until this is called, lines go to the console.
pub fn start(tag: &'static str) {
    if let Err(e) = std::fs::create_dir_all(folder()) {
        eprintln!("making the log folder failed: {e}");
    }
    let (jobs, work) = channel::<Job>();
    std::thread::spawn(move || {
        clean_up();
        for job in work {
            match job {
                Job::Line(line) => append(line.as_str()),
                Job::Flush(done) => drop(done),
            }
        }
    });
    if LOGGER.set(Logger { tag, jobs }).is_err() {
        warn("the log was started twice");
    }
}

/// "debug" | "info" | "warning" | "error"
pub fn set_level(name: &str) {
    let level = match name {
        "debug" => Level::Debug,
        "warning" => Level::Warning,
        "error" => Level::Error,
        _ => Level::Info,
    };
    LEAST.store(level as u8, Ordering::Relaxed);
}

pub fn debug(message: impl AsRef<str>) {
    write(Level::Debug, message.as_ref());
}
pub fn info(message: impl AsRef<str>) {
    write(Level::Info, message.as_ref());
}
pub fn warn(message: impl AsRef<str>) {
    write(Level::Warning, message.as_ref());
}
pub fn error(message: impl AsRef<str>) {
    write(Level::Error, message.as_ref());
}

fn write(level: Level, message: &str) {
    if (level as u8) < LEAST.load(Ordering::Relaxed) {
        return;
    }
    let name = match level {
        Level::Debug => "DBG",
        Level::Info => "INF",
        Level::Warning => "WRN",
        Level::Error => "ERR",
    };
    let Some(logger) = LOGGER.get() else {
        eprintln!("{name} {message}");
        return;
    };
    let (now, thread) = unsafe { (GetLocalTime(), GetCurrentThreadId()) };
    let line = format!(
        "{:02}:{:02}:{:02}.{:03} {name} [{}:{thread}] {message}\r\n",
        now.wHour, now.wMinute, now.wSecond, now.wMilliseconds, logger.tag
    );
    // Fails only when the writing thread is gone, and then there is nowhere left to say so.
    let _ = logger.jobs.send(Job::Line(line));
}

/// Waits until everything so far is in the file.
pub fn flush() {
    if let Some(logger) = LOGGER.get() {
        let (done, wait) = channel();
        if logger.jobs.send(Job::Flush(done)).is_ok() {
            let _ = wait.recv_timeout(Duration::from_secs(2));
        }
    }
}

/// The watchdog writes the same file; opening it for every line keeps both safe.
fn append(line: &str) {
    let now = unsafe { GetLocalTime() };
    let name = format!(
        "{PREFIX}{:04}{:02}{:02}.log",
        now.wYear, now.wMonth, now.wDay
    );
    let path = folder().join(name);
    let file = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(path);
    if let Err(e) = file.and_then(|mut f| f.write_all(line.as_bytes())) {
        eprintln!("writing the log failed: {e}\n{line}");
    }
}

fn clean_up() {
    let Ok(files) = std::fs::read_dir(folder()) else {
        return;
    };
    let now = SystemTime::now();
    for file in files.flatten() {
        let name = file.file_name().to_string_lossy().into_owned();
        let old = file
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|t| now.duration_since(t).is_ok_and(|age| age > RETAIN));
        if old
            && name.starts_with(PREFIX)
            && name.ends_with(".log")
            && let Err(e) = std::fs::remove_file(file.path())
        {
            eprintln!("deleting {name} failed: {e}");
        }
    }
}

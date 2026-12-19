//! `--watchdog <process>`: waits for the dock to end, gives the taskbar back if the dock could not, and starts the
//! dock again after a crash. Port of `WatchdogMain`.

use crate::json::Value;
use crate::settings::{root, write_atomic};
use crate::{log, taskbar};
use std::process::{Child, Command};
use std::time::{SystemTime, UNIX_EPOCH};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, Owned, Result, w};

// What the dock's exit code says.
pub const USER_QUIT: i32 = 0;
pub const ALREADY_RUNNING: i32 = 2;
pub const CRASHED: i32 = 3;

/// So many crashes within so many seconds, and the dock stays away.
const MOST_RESTARTS: usize = 3;
const RESTARTS_WITHIN: f64 = 60.0;

pub fn start() -> std::io::Result<Child> {
    let own = std::process::id().to_string();
    Command::new(std::env::current_exe()?)
        .args(["--watchdog", &own])
        .spawn()
}

pub fn run(process: u32) -> Result<()> {
    let code = match wait(process) {
        Ok(code) => code,
        Err(e) => {
            log::error(format!("process {process} cannot be watched: {e}"));
            taskbar::recover("the dock had gone");
            return Err(e);
        }
    };
    log::info(format!("the dock ({process}) ended with code {code}"));
    taskbar::recover("the dock ended without doing it");
    if unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) } != 0 {
        log::info("the session ends; the dock is not started again");
    } else if code != USER_QUIT && code != ALREADY_RUNNING {
        restart();
    }
    Ok(())
}

fn wait(process: u32) -> Result<i32> {
    unsafe {
        let access = PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION;
        let process = Owned::new(OpenProcess(access, false, process)?);
        WaitForSingleObject(*process, INFINITE);
        let mut code = 0;
        GetExitCodeProcess(*process, &mut code)?;
        Ok(code as i32)
    }
}

fn restart() {
    let file = root().join("state").join("restarts.json");
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |t| t.as_secs_f64());
    // No file yet is the usual case, and a broken one counts as none.
    let before = std::fs::read_to_string(&file).unwrap_or_default();
    let before = Value::parse(&before).unwrap_or_default();
    let Some(times) = counted(&before, now) else {
        log::error("the dock crashed too often; it is not started again");
        return explain();
    };
    if let Err(e) = write_atomic(&file, &times.pretty(), false) {
        log::warn(format!("counting the restarts failed: {e}"));
    }
    log::info("starting the dock again");
    let started =
        std::env::current_exe().and_then(|exe| Command::new(exe).arg("--relaunched").spawn());
    if let Err(e) = started {
        log::error(format!("starting the dock again failed: {e}"));
    }
}

/// The restarts of the last while and this one; none when they are too many.
fn counted(before: &Value, now: f64) -> Option<Value> {
    let recent = |t: &&Value| t.number().is_some_and(|t| now - t < RESTARTS_WITHIN);
    let mut times: Vec<Value> = before.list().iter().filter(recent).cloned().collect();
    if times.len() >= MOST_RESTARTS {
        return None;
    }
    times.push(now.into());
    Some(Value::List(times))
}

fn explain() {
    let text = format!(
        "GlassDock이 짧은 시간에 여러 번 종료되어 다시 시작하지 않았습니다.\n작업 표시줄은 원래대로 복원했습니다.\n\n로그: {}",
        log::folder().display()
    );
    unsafe { MessageBoxW(None, &HSTRING::from(text), w!("GlassDock"), MB_ICONWARNING) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gives_up_after_three_crashes_in_a_minute() {
        let mut times = Value::default();
        for now in [0.0, 10.0, 20.0] {
            times = counted(&times, now).unwrap();
        }
        assert!(counted(&times, 30.0).is_none());
        assert_eq!(counted(&times, 65.0).unwrap().list().len(), 3);
    }

    #[test]
    fn the_other_docks_times_do_not_count() {
        let written = Value::parse(r#"["2026-12-19T01:02:03Z"]"#).unwrap();
        assert_eq!(counted(&written, 5.0).unwrap().list().len(), 1);
    }
}

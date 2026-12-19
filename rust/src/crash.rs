//! What a panic does. In the dock's own work it counts as one more failure and the dock goes on; anywhere else it
//! ends the program, with the taskbar given back first, and the watchdog starts the dock again.

use crate::{log, taskbar, watchdog};
use std::cell::Cell;
use std::panic::{AssertUnwindSafe, PanicHookInfo, catch_unwind};
use windows::Win32::Foundation::E_UNEXPECTED;
use windows::core::{Error, Result};

thread_local! {
    /// How many `guard`s the thread is in.
    static GUARDED: Cell<u32> = const { Cell::new(0) };
}

/// From now on panics are logged.
pub fn watch() {
    std::panic::set_hook(Box::new(fell));
}

/// Turns a panic into an error.
pub fn guard<T>(work: impl FnOnce() -> Result<T>) -> Result<T> {
    GUARDED.set(GUARDED.get() + 1);
    let done = catch_unwind(AssertUnwindSafe(work));
    GUARDED.set(GUARDED.get() - 1);
    done.unwrap_or_else(|_| Err(Error::new(E_UNEXPECTED, "a panic")))
}

fn fell(info: &PanicHookInfo) {
    let what = info.payload_as_str().unwrap_or("?");
    let at = info
        .location()
        .map(|l| format!("{}:{}", l.file(), l.line()));
    let thread = std::thread::current();
    log::error(format!(
        "panic in thread {}, {}: {what}",
        thread.name().unwrap_or("?"),
        at.unwrap_or_default()
    ));
    // A panic cannot leave a function that Windows calls; Rust then panics once more with these words.
    if GUARDED.get() > 0 && !what.contains("cannot unwind") {
        return;
    }
    taskbar::restore_own("a crash");
    log::flush();
    std::process::exit(watchdog::CRASHED);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panic_becomes_an_error() {
        assert_eq!(guard(|| Ok(1)).unwrap(), 1);
        let fallen = guard(|| -> Result<()> { panic!("as it should") });
        assert_eq!(fallen.unwrap_err().code(), E_UNEXPECTED);
        assert_eq!(GUARDED.get(), 0);
    }
}

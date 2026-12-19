//! Starting apps. The shell waits for shortcuts, virus scans, sleeping disks and the whole UAC prompt, so one
//! thread starts them in order while the dock goes on.

use crate::identity::{current_squirrel_path, packaged_aumid, real_aumid};
use crate::log;
use crate::pins::Pin;
use crate::settings::root;
use crate::shell::app_item;
use crate::window::LAUNCHED;
use std::path::Path;
use std::sync::mpsc::{Sender, channel};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, SW_SHOW};
use windows::core::{HSTRING, PCWSTR, w};

#[derive(Clone, Debug)]
pub enum Job {
    Pin(Pin),
    /// Another instance of a running app that is not pinned.
    Running {
        aumid: Option<String>,
        exe: Option<String>,
    },
    /// A program, file, folder or address.
    Open(String),
    Program {
        file: String,
        arguments: String,
        folder: String,
    },
    /// Something in a folder, which becomes its working folder.
    File(String),
    /// Shows a file in its folder.
    Locate(String),
}

#[derive(Debug, Default, PartialEq)]
struct Command {
    file: String,
    arguments: Option<String>,
    folder: Option<String>,
}

impl Command {
    fn new(file: impl Into<String>) -> Self {
        Self {
            file: file.into(),
            ..Default::default()
        }
    }
}

pub struct Launcher {
    jobs: Sender<(usize, Job, bool)>,
    last: usize,
}

impl Launcher {
    /// `host` gets `LAUNCHED` with the job's number and whether it worked.
    pub fn start(host: HWND) -> Self {
        let (jobs, work) = channel::<(usize, Job, bool)>();
        let host = host.0 as isize;
        std::thread::spawn(move || {
            let started = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            if started.is_err() {
                log::warn(format!(
                    "starting COM on the launch thread failed: {started:?}"
                ));
            }
            for (number, job, elevated) in work {
                // Explorer's windows have no administrator to run as.
                let folder = matches!(&job, Job::Pin(pin) if pin.is_folder());
                let worked = command(&job).is_some_and(|c| execute(&c, elevated && !folder));
                let (w, l) = (WPARAM(number), LPARAM(worked as isize));
                if let Err(e) = unsafe { PostMessageW(HWND(host as _), LAUNCHED, w, l) } {
                    log::warn(format!("telling the dock about a launch failed: {e}"));
                }
            }
        });
        Self { jobs, last: 0 }
    }

    /// The job's number.
    pub fn run(&mut self, job: Job, elevated: bool) -> usize {
        self.last += 1;
        if self.jobs.send((self.last, job, elevated)).is_err() {
            log::error("the launch thread has ended");
        }
        self.last
    }
}

fn command(job: &Job) -> Option<Command> {
    match job {
        Job::Pin(pin) => of_pin(pin),
        Job::Running { aumid, exe } => {
            let id = real_aumid(aumid.as_deref()).map(String::from);
            let id = id.or_else(|| packaged_aumid(exe.as_deref()?));
            id.map(|id| app_item(&id)).or(exe.clone()).map(Command::new)
        }
        Job::Open(file) => Some(Command::new(file)),
        Job::Program {
            file,
            arguments,
            folder,
        } => {
            let some = |text: &String| (!text.is_empty()).then(|| text.clone());
            Some(Command {
                file: file.clone(),
                arguments: some(arguments),
                folder: some(folder),
            })
        }
        Job::File(path) => Some(Command {
            folder: crate::folder::parent(path),
            ..Command::new(path)
        }),
        Job::Locate(path) => Some(Command {
            arguments: Some(format!("/select,\"{path}\"")),
            ..Command::new("explorer.exe")
        }),
    }
}

fn of_pin(pin: &Pin) -> Option<Command> {
    if let (true, Some(path)) = (pin.is_folder(), &pin.path) {
        return Some(Command::new(path));
    }
    let id = real_aumid(pin.aumid.as_deref());
    if let Some(shortcut) = &pin.shortcut {
        let copy = root().join(shortcut);
        if copy.is_file() {
            return Some(Command::new(copy.to_string_lossy()));
        }
        log::warn(format!("{} is missing; trying its target", copy.display()));
    } else if let Some(packaged) = pin.target.as_deref().and_then(packaged_aumid) {
        return Some(Command::new(app_item(&packaged)));
    }
    let Some(target) = &pin.target else {
        if id.is_none() {
            log::warn(format!("pin {} has nothing to start", pin.id));
        }
        return id.map(|id| Command::new(app_item(id)));
    };
    let current = current_squirrel_path(target);
    // After an update the old version's folder is outdated as the working folder too, or gone.
    let parent = |path: &str| Some(Path::new(path).parent()?.to_string_lossy().into_owned());
    let moved = current != *target
        && pin.working_dir.as_deref().is_some_and(|dir| {
            parent(target).is_some_and(|p| p.eq_ignore_ascii_case(dir.trim_end_matches('\\')))
        });
    Some(Command {
        folder: if moved {
            parent(&current)
        } else {
            pin.working_dir.clone()
        },
        arguments: pin.arguments.clone(),
        file: current,
    })
}

fn execute(command: &Command, elevated: bool) -> bool {
    let file = HSTRING::from(&command.file);
    let text = |t: &Option<String>| t.as_ref().filter(|t| !t.is_empty()).map(HSTRING::from);
    let (arguments, folder) = (text(&command.arguments), text(&command.folder));
    let pointer = |t: &Option<HSTRING>| t.as_ref().map_or(PCWSTR::null(), |t| PCWSTR(t.as_ptr()));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        // Without this the thread could end the shell's own work too early.
        fMask: SEE_MASK_NOASYNC,
        lpVerb: if elevated {
            w!("runas")
        } else {
            PCWSTR::null()
        },
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: pointer(&arguments),
        lpDirectory: pointer(&folder),
        nShow: SW_SHOW.0,
        ..Default::default()
    };
    match unsafe { ShellExecuteExW(&mut info) } {
        Ok(()) => true,
        // The user said no at the UAC prompt.
        Err(e) if e.code() == ERROR_CANCELLED.to_hresult() => false,
        Err(e) => {
            log::warn(format!("starting {} failed: {e}", command.file));
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pin_starts_by_what_it_holds() {
        let file = |pin: Pin| of_pin(&pin).map(|c| c.file);
        let app = || Pin {
            kind: "app".into(),
            ..Default::default()
        };
        let folder = Pin {
            kind: "folder".into(),
            path: Some(r"C:\x".into()),
            ..Default::default()
        };
        assert_eq!(file(folder).as_deref(), Some(r"C:\x"));
        let store = Pin {
            aumid: Some("A!B".into()),
            ..app()
        };
        assert_eq!(file(store).as_deref(), Some(r"shell:AppsFolder\A!B"));
        // The target wins: an app id alone may lead to the browser that hosts a web app.
        let both = Pin {
            aumid: Some("Chrome".into()),
            target: Some(r"C:\c.exe".into()),
            arguments: Some("--app".into()),
            ..app()
        };
        let command = of_pin(&both).unwrap();
        assert_eq!(command.file, r"C:\c.exe");
        assert_eq!(command.arguments.as_deref(), Some("--app"));
        assert_eq!(of_pin(&app()), None);
    }
}

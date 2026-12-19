//! GlassDock in Rust, on its way to replacing the C# dock: the glass, the magnification and the user's own apps.
//!
//! `glassdock`                        shows it in place of the taskbar
//! `glassdock --beside`               shows it next to the bars that are there and leaves Windows as it is
//! `glassdock --quit`                 asks the running dock to end
//! `glassdock --restore-taskbar`      shows Windows' taskbar again, whatever happened before
//! `glassdock --apps`                 lists the buttons it would show
//! `glassdock --bench <seconds>`      moves a pretend pointer in a window outside the screen and prints the cost
//! `glassdock --bench-here <seconds>` the same where the dock would be, so that DWM's share can be measured too
//! `glassdock --shot <file.bmp> <x>`  writes what DWM draws with the pointer at <x> DIP, without showing a window
//! `glassdock --sheet <file.bmp> <app>` the same for what opens from a group or folder, by its name
//! `glassdock --settings <file.bmp> <page> <dark|light>` the same for a page of the settings window, whole
//! `--gpu` uploads the pictures through the graphics driver instead of Windows' software device, which takes
//! more memory and saves no work
//!
//! The dock starts itself with `--watchdog <process>`, `--at-logon`, `--relaunched` and `--wait-pid <process>`.

// The finished dock has no console of its own.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod activate;
mod ai;
mod app;
mod appbar;
mod apps;
mod archive;
mod audio;
mod band;
mod behind;
mod bench;
mod canvas;
mod crash;
mod dock;
mod draw;
mod drop;
mod flyout;
mod folder;
mod fullscreen;
mod hook;
mod hotkeys;
mod http;
mod identity;
mod images;
mod json;
mod keys;
mod label;
mod launch;
mod lens;
mod log;
mod look;
mod media;
mod menu;
mod metrics;
mod motion;
mod mouse;
mod pages;
mod paint;
mod pins;
mod popup;
mod rename;
mod report;
mod sampler;
mod scene;
mod settings;
mod settings_window;
mod shell;
mod startup;
mod system;
mod taskbar;
mod tasks;
mod tiles;
mod tray;
mod update;
mod wallpaper;
mod watchdog;
mod when;
mod widgets;
mod window;

use app::{App, pump};
use dock::Ground;
use pages::UpdateCard;
use settings::{Settings, Store};
use settings_window::Board;
use std::time::{Duration, Instant};
use window::Word;
use windows::System::DispatcherQueueController;
use windows::UI::Composition::Compositor;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::DirectComposition::DCompositionWaitForCompositorClock;
use windows::Win32::System::Threading::*;
use windows::Win32::System::WinRT::*;
use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow, WaitMessage};
use windows::core::*;

/// Outside every screen: the window is real, but nobody sees it.
const BENCH_LEFT: i32 = -30_000;
const BENCH_WARMUP: Duration = Duration::from_secs(1);
/// How long the dock waits for the one before it to end.
const TAKE_OVER_MS: u32 = 15_000;
const EXPLORER_COMES: Duration = Duration::from_secs(60);
const EXPLORER_STEP: Duration = Duration::from_millis(250);

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    crash::watch();
    let code = crash::guard(|| run(args)).unwrap_or_else(|e| {
        log::error(format!("ended by an error: {e}"));
        eprintln!("{e}");
        watchdog::CRASHED
    });
    log::flush();
    std::process::exit(code);
}

/// Takes the flag out of the arguments; true if it was there.
fn take(args: &mut Vec<String>, flag: &str) -> bool {
    let before = args.len();
    args.retain(|a| a != flag);
    args.len() < before
}

/// Ways to run that are not the dock itself. Anything else that is not known changes nothing.
const MODES: [&str; 10] = [
    "--quit",
    "--watchdog",
    "--restore-taskbar",
    "--beside",
    "--apps",
    "--settings",
    "--bench",
    "--bench-here",
    "--shot",
    "--sheet",
];

fn run(mut args: Vec<String>) -> Result<i32> {
    let hardware = take(&mut args, "--gpu");
    let at_logon = take(&mut args, startup::AT_LOGON);
    let relaunched = take(&mut args, "--relaunched");
    if let Some(at) = args.iter().position(|a| a == update::WAIT_FOR) {
        let end = (at + 2).min(args.len());
        let process = args.drain(at..end).nth(1).unwrap_or_default();
        wait_for_end(number(&process)?);
    }
    let mut args: Vec<&str> = args.iter().map(String::as_str).collect();
    if args.first().is_some_and(|mode| !MODES.contains(mode)) {
        args.clear();
    }

    match args[..] {
        ["--quit"] => {
            Word::Quit.call();
            return Ok(watchdog::USER_QUIT);
        }
        ["--watchdog", process] => {
            log::start("watchdog");
            watchdog::run(number(process)?)?;
            return Ok(watchdog::USER_QUIT);
        }
        ["--restore-taskbar"] => {
            log::start("restore");
            taskbar::restore_by_hand();
            return Ok(watchdog::USER_QUIT);
        }
        _ => {}
    }
    let alone = args.is_empty();
    // Held until the process ends.
    let _only = if alone {
        match only_dock()? {
            Some(only) => Some(only),
            None if at_logon => return Ok(watchdog::ALREADY_RUNNING),
            None => {
                // This start has the user's attention, which the running dock needs for its window.
                if let Err(e) = unsafe { AllowSetForegroundWindow(ASFW_ANY) } {
                    log::debug(format!("the settings may open in the background: {e}"));
                }
                Word::OpenSettings.call();
                return Ok(watchdog::ALREADY_RUNNING);
            }
        }
    } else {
        None
    };
    let runs = matches!(args[..], [] | ["--beside"]);
    if runs {
        log::start("main");
        log::info(format!(
            "GlassDock {} starts (at logon: {at_logon}, after a crash: {relaunched})",
            update::Version::current()
        ));
    }
    if alone {
        if at_logon {
            wait_for_explorer();
        }
        taskbar::recover("a dock ended without doing it");
    }
    let (_queue, compositor) = compositor()?;
    window::register()?;
    let store = Store::load();
    log::set_level(&store.now.log_level);
    match args[..] {
        ["--apps"] => {
            list(&store.now)?;
            return Ok(0);
        }
        ["--settings", file, page, theme] => {
            settings_page(store.now, file, number(page)?, theme == "dark")?;
            return Ok(0);
        }
        _ => {}
    }
    let ground = if alone {
        Ground::Screen
    } else {
        Ground::WorkArea
    };
    let mut app = App::new(&compositor, store, ground, hardware)?;

    let done = match args[..] {
        _ if runs => app.start().and_then(|()| app.run()),
        [mode @ ("--bench" | "--bench-here"), seconds] => {
            let seconds = number(seconds)?;
            let aside = if mode == "--bench" { BENCH_LEFT } else { 0 };
            app.dock.show(aside)?;
            wait_for_icons(&mut app)?;
            measure(&mut app, Duration::from_secs_f32(seconds))
        }
        ["--shot", file, pointer] => {
            let pointer = number(pointer)?;
            wait_for_icons(&mut app)?;
            app.sample_widgets()?;
            // With them the row may be too long, and everything is drawn anew at a smaller size.
            wait_for_icons(&mut app)?;
            let inside = (0.0..app.dock.length()).contains(&pointer);
            let step = Duration::from_millis(7);
            while app.dock.step(inside.then_some(pointer), step)? {}
            let (width, height, pixels) = app.dock.snapshot(|| {
                pump();
            })?;
            write_bitmap(file, width, height, &pixels)
        }
        ["--sheet", file, name] => {
            let (width, height, pixels) = app.sheet_picture(name)?;
            write_bitmap(file, width, height, &pixels)
        }
        _ => Err(Error::new(
            E_INVALIDARG,
            "usage: glassdock [--gpu] [--beside | --apps | --bench <seconds> | --bench-here <seconds> | --shot <file.bmp> <x> | --sheet <file.bmp> <app> | --settings <file.bmp> <page> <dark|light> | --quit | --restore-taskbar]",
        )),
    };
    done.map(|()| watchdog::USER_QUIT)
}

/// The mark of the only dock that stands in for the taskbar, also against the C# one; none when there is one.
fn only_dock() -> Result<Option<Owned<HANDLE>>> {
    unsafe {
        let mutex = Owned::new(CreateMutexW(None, true, w!("Local\\GlassDock.Main"))?);
        Ok((GetLastError() != ERROR_ALREADY_EXISTS).then_some(mutex))
    }
}

/// The dock this one takes over from.
fn wait_for_end(process: u32) {
    unsafe {
        // One that cannot be opened has ended already.
        if let Ok(process) = OpenProcess(PROCESS_SYNCHRONIZE, false, process) {
            let process = Owned::new(process);
            if WaitForSingleObject(*process, TAKE_OVER_MS) != WAIT_OBJECT_0 {
                log::warn("the dock before this one has not ended");
            }
        }
    }
}

/// At logon the dock may be faster than Explorer.
fn wait_for_explorer() {
    let since = Instant::now();
    while taskbar::primary().is_none() {
        if since.elapsed() > EXPLORER_COMES {
            return log::warn("Explorer has no taskbar yet; starting without it");
        }
        std::thread::sleep(EXPLORER_STEP);
    }
}

fn number<T: std::str::FromStr>(text: &str) -> Result<T> {
    text.parse()
        .map_err(|_| Error::new(E_INVALIDARG, format!("{text} is not a number")))
}

fn list(settings: &Settings) -> Result<()> {
    let windows = tasks::Tasks::default().list()?;
    for item in apps::build(settings, windows, tasks::foreground(), &[], apps::name_of) {
        let pinned = if item.pin.is_some() { "pin" } else { "   " };
        let active = if item.active { "*" } else { " " };
        let count = item.windows.len();
        println!(
            "{pinned} {active} {count:2} windows  {}  [{}]",
            item.name, item.key
        );
    }
    Ok(())
}

fn settings_page(settings: Settings, file: &str, page: usize, dark: bool) -> Result<()> {
    const SCALE: f32 = 1.5;
    let update = UpdateCard {
        text: format!("지금 버전 {}", update::Version::current()),
        button: "업데이트 확인",
        busy: false,
    };
    let mut board = Board::new(settings, update)?;
    board.turn_to(page, 0.0, dark);
    let px = |dip: f32| (dip * SCALE) as i32;
    let width = px(settings_window::SIZE.0);
    // Drawn once to learn how long the page is.
    board.render(width, px(settings_window::SIZE.1), SCALE)?;
    let height = px(board.content().max(settings_window::SIZE.1));
    let pixels = board.render(width, height, SCALE)?;
    write_bitmap(file, width, height, &pixels)
}

fn wait_for_icons(app: &mut App) -> Result<()> {
    while app.dock.waiting() {
        unsafe { WaitMessage()? };
        pump();
        app.handle_events()?;
    }
    Ok(())
}

fn compositor() -> Result<(DispatcherQueueController, Compositor)> {
    let options = DispatcherQueueOptions {
        dwSize: size_of::<DispatcherQueueOptions>() as u32,
        threadType: DQTYPE_THREAD_CURRENT,
        apartmentType: DQTAT_COM_STA,
    };
    let queue = unsafe { CreateDispatcherQueueController(options)? };
    Ok((queue, Compositor::new()?))
}

fn measure(app: &mut App, length: Duration) -> Result<()> {
    let start = Instant::now();
    let (mut last, mut begun) = (start, None);
    let (mut frames, mut work) = (Vec::new(), Vec::new());
    loop {
        unsafe { DCompositionWaitForCompositorClock(None, app::CLOCK_TIMEOUT_MS) };
        if !pump() {
            return Ok(());
        }
        let now = Instant::now();
        // The same sweep as the C# bench: 10 to 90 % of the dock and back in 1.9 s.
        let share = 0.5 + 0.4 * ((now - start).as_secs_f32() / 0.3).sin();
        let along = share * app.dock.length();
        app.dock.step(Some(along), now - last)?;
        if now - start > BENCH_WARMUP {
            let Some((since, _)) = begun else {
                // Read once: the counter costs more than a frame's work.
                println!("measuring");
                begun = Some((now, bench::cycles()?));
                last = now;
                continue;
            };
            frames.push((now - last).as_secs_f64() * 1000.0);
            work.push(now.elapsed().as_secs_f64() * 1000.0);
            if now - since > length {
                break;
            }
        }
        last = now;
    }
    let Some((since, cpu)) = begun else {
        return Ok(());
    };
    let seconds = since.elapsed().as_secs_f64();
    let now = bench::cycles()?;
    let used = (now.0 - cpu.0) as f64 / (now.1 - cpu.1) as f64;
    let (private, working) = bench::memory()?;
    let rate = frames.len() as f64 / seconds;
    let (median, p95, worst) = bench::spread(frames);
    let (work_median, work_p95, _) = bench::spread(work);
    println!(
        "fps={rate:.1} frame median={median:.2} p95={p95:.2} max={worst:.2} ms | own work median={work_median:.3} p95={work_p95:.3} ms | cpu={:.2}% of a core | private={private:.1} MB working set={working:.1} MB",
        100.0 * used
    );
    Ok(())
}

fn write_bitmap(file: &str, width: i32, height: i32, pixels: &[u32]) -> Result<()> {
    const HEADERS: u32 = 54;
    let mut out = b"BM".to_vec();
    for n in [
        HEADERS + pixels.len() as u32 * 4,
        0,
        HEADERS,
        40,
        width as u32,
        (-height) as u32,
        1 | 32 << 16,
        0,
        0,
        0,
        0,
        0,
        0,
    ] {
        out.extend(n.to_le_bytes());
    }
    out.extend(pixels.iter().flat_map(|p| p.to_le_bytes()));
    std::fs::write(file, out)?;
    Ok(())
}

//! Standing in for the taskbar: hides it, takes its tray icons, badges and shortcuts, and keeps all of that when
//! Explorer starts anew, the screen is locked or the computer sleeps. Only for the dock that is `alone`.

use super::*;
use crate::flyout::Raw;
use crate::hook::WIN_KEY;
use crate::hotkeys::{self, Hotkeys, SLOTS, WIN_B, WIN_T};
use crate::taskbar::{self, Hider};
use crate::tray::{self, Button, IconCopy, Mouse, Tray};
use crate::window::{WATCHDOG_ENDED, Word};
use crate::{startup, watchdog};
use std::collections::HashMap;

/// A new Explorer is left alone for this long, until its taskbar is complete.
const EXPLORER_SETTLES_MS: u32 = 800;
/// Window class of the classic popup menus.
const MENU_CLASS: PCWSTR = w!("#32768");
const MENU_LOOK_MS: u32 = 30;
/// A right click that brought no menu by now brings none.
const MENU_WAIT: Duration = Duration::from_millis(1500);

/// What is taken over; dropped from the top, so that the taskbar comes back last.
#[derive(Default)]
pub(super) struct Desktop {
    hotkeys: Option<Hotkeys>,
    tray: Option<Tray>,
    pub hider: Option<Hider>,
    /// Explorer's tray, to notice a new one.
    explorer: Option<HWND>,
    /// The small pictures programs put on their taskbar buttons, by window.
    badges: HashMap<isize, Rc<IconCopy>>,
    menu: Option<MenuWatch>,
    ended: bool,
}

/// A program shows the menu of its tray icon.
struct MenuWatch {
    since: Instant,
    seen: bool,
    pressed: [bool; 3],
}

fn pressed_buttons() -> [bool; 3] {
    [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON].map(|b| unsafe { GetAsyncKeyState(b.0.into()) < 0 })
}

/// Hidden menu windows can stay around, so this looks past them.
fn menu_shows() -> bool {
    let mut last = HWND::default();
    while let Ok(next) = unsafe { FindWindowExW(None, last, MENU_CLASS, None) } {
        if unsafe { IsWindowVisible(next) }.as_bool() {
            return true;
        }
        last = next;
    }
    false
}

impl App {
    /// Before the dock shows: the taskbar goes first, so that its state is asked from Explorer itself.
    pub(super) fn take_over(&mut self) {
        if !self.alone {
            return;
        }
        self.watch_session();
        if self.store.now.hide_taskbar {
            self.desktop.hider = Hider::new(self.host, [POLL, VERIFY]);
        }
        self.desktop.explorer = taskbar::primary();
        self.desktop.tray = Tray::new(self.dock.screen.scale)
            .inspect_err(|e| log::error(format!("no tray icons: {e}")))
            .ok();
        // After the first frame: it takes a moment, and none of it is needed to see the dock.
        set_timer(self.host, BEGUN, 1);
    }

    fn watch_session(&self) {
        window::set_restores(self.store.now.restore_on_session_end);
        window::watch_session(self.host);
    }

    pub(super) fn begun(&mut self) {
        stop_timer(self.host, BEGUN);
        self.desktop.hotkeys = Some(Hotkeys::new(self.host, &self.store.now.shortcuts));
        let windows = self.items.iter().flat_map(|i| &i.windows);
        tray::greet(windows.map(|w| w.handle));
        self.start_watchdog();
        startup::apply(self.store.now.launch_at_startup);
        self.start_updates();
        if let Some(problem) = self.store.problem.take() {
            // On a thread of its own, as the dock would stand still behind it.
            std::thread::spawn(move || {
                let text = HSTRING::from(problem);
                let look = MB_ICONWARNING | MB_SETFOREGROUND;
                unsafe { MessageBoxW(None, &text, w!("GlassDock"), look) };
            });
        }
        log::info("the dock has started");
    }

    fn start_watchdog(&self) {
        let mut child = match watchdog::start() {
            Ok(child) => child,
            Err(e) => {
                return log::error(format!(
                    "no watchdog; a crash would leave the taskbar hidden until the next start: {e}"
                ));
            }
        };
        let tell = window::caller(self.host, WATCHDOG_ENDED);
        std::thread::spawn(move || {
            if let Err(e) = child.wait() {
                log::warn(format!("waiting for the watchdog failed: {e}"));
            }
            tell();
        });
    }

    pub(super) fn watchdog_ended(&self) {
        if !self.desktop.ended {
            log::warn("the watchdog ended unexpectedly; starting it again");
            self.start_watchdog();
        }
    }

    /// Gives everything back; the dock ends.
    pub(super) fn hand_back(&mut self) -> Result<()> {
        self.close_flyout()?;
        self.desktop.ended = true;
        self.desktop.hotkeys = None;
        self.places.let_go();
        self.desktop = Desktop {
            ended: true,
            ..Default::default()
        };
        Ok(())
    }

    /// The settings are no longer these.
    pub(super) fn desktop_changed(&mut self, before: &Settings) {
        if !self.alone || !self.running {
            return;
        }
        let now = &self.store.now;
        window::set_restores(now.restore_on_session_end);
        if before.shortcuts != now.shortcuts {
            // The old ones first: the new ones may be the same keys.
            self.desktop.hotkeys = None;
            self.desktop.hotkeys = Some(Hotkeys::new(self.host, &now.shortcuts));
        }
        if before.launch_at_startup != now.launch_at_startup {
            startup::apply(now.launch_at_startup);
        }
        if before.hide_taskbar != now.hide_taskbar {
            let hide = || Hider::new(self.host, [POLL, VERIFY]);
            self.desktop.hider = now.hide_taskbar.then(hide).flatten();
        }
    }

    pub(super) fn tell_place(&self) {
        if let Some(tray) = &self.desktop.tray {
            let (screen, edge) = (self.dock.screen.whole, self.dock.metrics.edge);
            let strip = edge.strip(screen, self.dock.reserved());
            tray.set_place(strip, crate::appbar::side(edge));
        }
    }

    // ---- Windows' news ------------------------------------------------------------------------------

    pub(super) fn heard(&mut self, word: Word) {
        match word {
            Word::TaskbarCreated => {
                if let Some(tray) = &self.desktop.tray {
                    tray.attach();
                }
                // The dock announces a taskbar itself; only a new one of Explorer's means that it started anew.
                let now = taskbar::primary();
                if self.alone && now.is_some() && now != self.desktop.explorer {
                    log::info("Explorer has started anew");
                    self.desktop.explorer = now;
                    set_timer(self.host, EXPLORER, EXPLORER_SETTLES_MS);
                }
            }
            Word::Quit if self.alone => unsafe { PostQuitMessage(0) },
            Word::OpenSettings if self.alone => self.open_settings(),
            Word::Quit | Word::OpenSettings => {}
        }
    }

    pub(super) fn explorer_back(&mut self) -> Result<()> {
        stop_timer(self.host, EXPLORER);
        if let Some(hider) = &mut self.desktop.hider {
            hider.explorer_restarted();
        }
        if let Some(tray) = &self.desktop.tray {
            tray.attach();
        }
        self.places.forget_strip();
        self.settle_place()
    }

    pub(super) fn window_shown(&self, window: isize) {
        if let Some(hider) = &self.desktop.hider {
            hider.shown(window);
        }
    }

    pub(super) fn hide_again(&self, why: &str) {
        if let Some(hider) = &self.desktop.hider {
            hider.again(why);
        }
    }

    pub(super) fn tick_hider(&mut self, timer: usize) {
        if let Some(hider) = &mut self.desktop.hider {
            hider.tick(timer);
        }
    }

    /// The lock screen or sleep has ended.
    pub(super) fn awake(&self, why: &str) {
        if let Some(hotkeys) = &self.desktop.hotkeys {
            hotkeys.reset();
        }
        self.hide_again(why);
    }

    /// In a game an idle hook is one more thing that its protection can object to.
    pub(super) fn pause_hook(&mut self, full: bool) {
        let always = self.store.now.shortcuts.suspend_in_fullscreen;
        if let Some(hotkeys) = &mut self.desktop.hotkeys {
            hotkeys.suspend(full && (always || hotkeys.real_slots));
        }
    }

    // ---- shortcuts ----------------------------------------------------------------------------------

    /// From the keyboard hook: the Win key itself, or a shortcut without a key of its own.
    pub(super) fn heard_hook(&mut self, shortcut: usize, value: isize) -> Result<()> {
        if shortcut == WIN_KEY {
            return self.win_key(value != 0);
        }
        self.shortcut(shortcut, value as u32)
    }

    /// WM_HOTKEY's two values.
    pub(super) fn hotkey(&mut self, id: usize, l: isize) -> Result<()> {
        match hotkeys::shortcut_of(id) {
            Some(shortcut) => self.shortcut(shortcut, l as u16 as u32),
            None => Ok(()),
        }
    }

    fn shortcut(&mut self, shortcut: usize, modifiers: u32) -> Result<()> {
        let has = |m: HOT_KEY_MODIFIERS| modifiers & m.0 != 0;
        log::info(format!("shortcut {shortcut} with {modifiers:#x}"));
        match shortcut {
            WIN_T => self.next_focus(!has(MOD_SHIFT)),
            WIN_B => {
                let tray = Kind::System(System::Tray);
                let Some(tile) = self.dock.elements.iter().position(|e| e.kind == tray) else {
                    return Ok(());
                };
                self.focus(tile)?;
                self.toggle_tray(tile)
            }
            slot if slot < SLOTS => {
                let apps = self.dock.elements.iter().enumerate();
                let apps = apps.filter_map(|(tile, e)| match e.kind {
                    Kind::App(app) => Some((tile, app)),
                    _ => None,
                });
                let Some((tile, app)) = apps.skip(slot).next() else {
                    return Ok(());
                };
                if has(MOD_SHIFT) {
                    return self.launch(app, has(MOD_CONTROL));
                }
                if has(MOD_ALT) {
                    self.focus(tile)?;
                    return self.open_menu(Hit::Tile(tile));
                }
                let key = self.items[app].key.clone();
                if self.is_open(&key) {
                    return self.close_flyout().map(drop);
                }
                self.open(app, true)
            }
            _ => Ok(()),
        }
    }

    // ---- badges -------------------------------------------------------------------------------------

    pub(super) fn badge(&mut self, window: isize, badge: Option<Rc<IconCopy>>) -> Result<()> {
        match badge {
            Some(badge) => self.desktop.badges.insert(window, badge),
            None => self.desktop.badges.remove(&window),
        };
        self.show_badges()
    }

    pub(super) fn show_badges(&mut self) -> Result<()> {
        let badges = &mut self.desktop.badges;
        badges.retain(|w, _| unsafe { IsWindow(HWND(*w as _)) }.as_bool());
        let shown = self.store.now.show_badges;
        let of = |item: &Item| {
            let mut windows = item.windows.iter().filter(|_| shown);
            windows.find_map(|w| badges.get(&w.handle).map(|b| b.0))
        };
        self.dock.set_badges(&self.items, of)
    }

    // ---- tray icons ---------------------------------------------------------------------------------

    /// The mouse over the icons in the tray's flyout.
    pub(super) fn tray_mouse(&mut self, all: Vec<Raw>) -> Result<()> {
        for Raw {
            number,
            area,
            mouse,
        } in all
        {
            match mouse {
                Mouse::Enter => {
                    if let Some(place) = self.sheet_place(area) {
                        tray::set_icon_place(number, place);
                    }
                }
                // Its menu opens at the pointer, with some programs already on the press. Without the grid it
                // would float over nothing, so the grid stays until the menu is over.
                Mouse::Down(Button::Right) => {
                    self.desktop.menu = Some(MenuWatch {
                        since: Instant::now(),
                        seen: false,
                        pressed: pressed_buttons(),
                    });
                    set_timer(self.host, MENU, MENU_LOOK_MS);
                }
                // A click usually opens a window, which the grid must not cover.
                Mouse::Up(Button::Left | Button::Middle) => drop(self.close_flyout()?),
                _ => {}
            }
            if tray::tell(number, mouse) {
                keys::open_quick_settings();
            }
        }
        Ok(())
    }

    pub(super) fn menu_watched(&self) -> bool {
        self.desktop.menu.is_some()
    }

    pub(super) fn end_menu_watch(&mut self) {
        stop_timer(self.host, MENU);
        self.desktop.menu = None;
    }

    /// Which window is the menu cannot be told for sure: Steam's belongs to another process than its icon. So the
    /// grid stays until a menu that was seen is gone, or the user clicks somewhere else, which ends any menu.
    pub(super) fn look_at_menu(&mut self) -> Result<()> {
        let grid = self.flyout_window();
        let (Some(watch), Some(grid)) = (&mut self.desktop.menu, grid) else {
            self.end_menu_watch();
            return Ok(());
        };
        if menu_shows() {
            watch.seen = true;
            return Ok(());
        }
        let now = pressed_buttons();
        let before = std::mem::replace(&mut watch.pressed, now);
        let pressed = now.iter().zip(before).any(|(now, before)| *now && !before);
        // By window, not by place: a menu often lies over the grid, and a click on it counts.
        let outside = || unsafe {
            let mut at = POINT::default();
            GetCursorPos(&mut at).is_ok() && GetAncestor(WindowFromPoint(at), GA_ROOT) != grid
        };
        if watch.seen || (pressed && outside()) {
            return self.close_flyout().map(drop);
        }
        if front() == grid && watch.since.elapsed() > MENU_WAIT {
            self.end_menu_watch();
        }
        Ok(())
    }
}

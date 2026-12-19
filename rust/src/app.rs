//! What the dock does: it follows the open windows, answers clicks, and keeps the settings.

use crate::activate::{Activator, front};
use crate::apps::{self, Item};
use crate::crash::guard;
use crate::dock::{Dock, Ground, Hit, Kind};
use crate::images::Images;
use crate::json::Value;
use crate::launch::{Job, Launcher};
use crate::lens::Rect;
use crate::look::Look;
use crate::media::Command;
use crate::menu::{self, Anchor, Entry};
use crate::metrics::Edge;
use crate::paint::Painter;
use crate::pins;
use crate::popup::Popup;
use crate::settings::{Settings, Store};
use crate::settings_window::{Ask, News, SettingsWindow};
use crate::shell::{self, Source};
use crate::tasks::{self, Tasks};
use crate::tiles::{self, System};
use crate::update::PUBLISHED;
use crate::widgets::Widget;
use crate::window::{
    self, Event, HOTKEY_DIRECT, ICONS_READY, IMAGES_READY, LAUNCHED, MEDIA_CHANGED, PEEKED, Role,
    SETTINGS_ASKED, SPEAKER_CHANGED, STACK_READ, UPDATE_NEWS, VOLUME_CHANGED, WATCHDOG_ENDED,
    WIDGET_IMAGES, WIDGET_READ, set_timer, stop_timer,
};
use crate::{keys, log};
use desktop::Desktop;
use drag::Drag;
use flyouts::{Folders, Shown};
use keyboard::Focus;
use places::Places;
use std::path::Path;
use std::rc::Rc;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};
use updates::Updates;
use widgets::Widgets;
use windows::UI::Composition::Compositor;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::DirectComposition::DCompositionWaitForCompositorClock;
use windows::Win32::System::Ole::OleInitialize;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::ABN_FULLSCREENAPP;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

mod desktop;
mod drag;
mod flyouts;
mod keyboard;
mod places;
mod sheets;
mod updates;
mod widget_sheets;
mod widgets;

pub const CLOCK_TIMEOUT_MS: u32 = 100;
/// Windows come and go in bursts, and a new one gets its title and app id a moment later.
const SETTLE_MS: u32 = 50;
const SAVE_MS: u32 = 500;
/// An app that shows no window stops bouncing after this time.
const LAUNCH_BOUNCE: Duration = Duration::from_millis(6000);
/// Icons in menus, in DIP.
const MENU_ICON: f32 = 16.0;
/// More failures than this within the time mean that the dock is broken; starting anew is the way out.
const FAULTS: (usize, Duration) = (3, Duration::from_secs(60));

/// Documented, but missing from the headers: a redraw with the high bit set.
const HSHELL_FLASH: u32 = HSHELL_REDRAW | HSHELL_HIGHBIT;

const SETTLE: usize = 1;
const ACTIVATE: usize = 2;
const SAVE: usize = 3;
const CLOCK: usize = 4;
const BOUNCE: usize = 5;
/// The pointer rests over something with an app or a file.
const REST: usize = 6;
/// It is held on an app of a group.
const LIFT: usize = 7;
const TIP: usize = 8;
/// For where the dock is and whether it shows; see `places`.
const LOOK: usize = 9;
const GLASS: usize = 10;
const FULL: usize = 11;
const SLID: usize = 12;
const NEAR: usize = 13;
const SPOT: usize = 14;
const REVEAL: usize = 15;
const RENEW: usize = 16;
/// For standing in for the taskbar; see `desktop`.
const BEGUN: usize = 17;
const EXPLORER: usize = 18;
const POLL: usize = 19;
const VERIFY: usize = 20;
const MENU: usize = 21;
/// Time passes in what is open from a widget.
const SHEET: usize = 22;
/// For newer versions; see `updates`.
const UPDATE: usize = 23;
const CLEAN_UP: usize = 24;

/// The built-in tiles that can be hidden, and their names in the menu.
const SYSTEM_TILES: [(&str, &str); 6] = [
    ("start", "시작 버튼"),
    ("tray", "숨겨진 아이콘"),
    ("quickSettings", "빠른 설정"),
    ("clock", "시계"),
    ("notifications", "알림"),
    ("showDesktop", "바탕 화면 보기"),
];

const EDGES: [(Edge, &str); 4] = [
    (Edge::Bottom, "아래"),
    (Edge::Top, "위"),
    (Edge::Left, "왼쪽"),
    (Edge::Right, "오른쪽"),
];

/// Everything a menu can do. Texts are app keys, tile ids or paths.
#[derive(Clone, Debug)]
pub enum Action {
    Show(isize),
    /// Opens what belongs to a group or folder.
    Unfold(String),
    Rename(String),
    GroupMenu(String),
    /// An app of a group: the group's key and the app's id.
    OpenChild(String, String),
    ChildMenu(String, String),
    LaunchChild {
        group: String,
        child: String,
        elevated: bool,
    },
    TakeOut(String, String),
    CloseChild(String, String),
    LiftChild(String),
    OpenFile(String),
    FileMenu(String),
    DragFile(String),
    CopyText(String),
    CloseWindow(isize),
    CloseFlyout,
    ChooseFolder,
    Launch {
        key: String,
        elevated: bool,
    },
    Pin(String),
    Unpin(String),
    Ungroup(String),
    Sort(String, &'static str),
    Locate(String),
    CloseWindows(String),
    EndTask(String),
    Open(&'static str),
    PinFolder(String),
    ShowTile(String, bool),
    MoveTile(String, bool),
    MoveDock(Edge),
    AutoHide(bool),
    Lock(bool),
    AddWidget(&'static str),
    RemoveTile(String),
    Media(Command),
    ToggleMute,
    MuteProgram(String),
    RefreshAi,
    AiView(&'static str),
    SignIn,
    Settings,
    Update,
    /// What the update brings.
    Changes,
    SkipUpdate,
    Quit,
}

struct Press {
    hit: Hit,
    at: POINT,
    /// The app or tile whose flyout this press closed: the click does not open it again.
    closed: Option<String>,
}

/// A started app whose icon bounces until it shows a window.
struct Starting {
    job: usize,
    key: String,
    windows: usize,
    since: Instant,
}

pub struct App {
    host: HWND,
    store: Store,
    pub dock: Dock,
    tasks: Tasks,
    pub items: Vec<Item>,
    launcher: Launcher,
    activator: Activator,
    starting: Vec<Starting>,
    /// Windows that want attention.
    flashing: Vec<isize>,
    /// The window in front, or the last one before a window of the dock itself.
    front: isize,
    press: Option<Press>,
    drag: Option<Drag>,
    /// Where the dock would go.
    ghost: Option<Popup>,
    /// The running app that files are held over.
    files_over: Option<String>,
    shown: Option<Shown>,
    folders: Folders,
    images: Rc<Images>,
    painter: Painter,
    /// The pointer moved over the dock or left it, so a frame is due.
    pointed: bool,
    faults: Vec<Instant>,
    places: Places,
    desktop: Desktop,
    widgets: Widgets,
    updates: Updates,
    settings_window: Option<(SettingsWindow, Receiver<Ask>)>,
    /// The tile the keyboard is on.
    focus: Option<Focus>,
    /// The only dock: it keeps the screen's edge free and takes over from the taskbar.
    alone: bool,
    /// Shown, and following what happens on the desktop.
    running: bool,
}

impl App {
    pub fn new(
        compositor: &Compositor,
        mut store: Store,
        ground: Ground,
        hardware: bool,
    ) -> Result<Self> {
        let host = window::create(
            Role::Host,
            "GlassDock Host",
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            None,
        )?;
        if !store.now.first_run_done {
            let found = pins::from_taskbar();
            store.update(|all| {
                for pin in found {
                    pins::insert(all, usize::MAX, pin);
                }
                all.set("general.firstRunDone", true);
            });
        }
        let mut outdated = false;
        store.update(|all| outdated = pins::refresh(all.entry("apps.items").list_mut()));
        if outdated || store.unsaved() {
            set_timer(host, SAVE, SAVE_MS);
        }
        let painter = Painter::new()?;
        let dock = Dock::new(compositor, &painter, host, &store.now, ground, hardware)?;
        let mut app = Self {
            host,
            dock,
            tasks: Tasks::default(),
            items: Vec::new(),
            launcher: Launcher::start(host),
            activator: Activator::new(host, ACTIVATE),
            starting: Vec::new(),
            flashing: Vec::new(),
            front: 0,
            press: None,
            drag: None,
            ghost: None,
            files_over: None,
            shown: None,
            folders: Folders::default(),
            images: Rc::new(Images::new(window::caller(host, IMAGES_READY))),
            painter,
            pointed: false,
            faults: Vec::new(),
            places: Places::default(),
            desktop: Desktop::default(),
            widgets: Widgets::default(),
            updates: Updates::default(),
            settings_window: None,
            focus: None,
            alone: ground == Ground::Screen,
            running: false,
            store,
        };
        app.refresh()?;
        Ok(app)
    }

    /// Shows the dock and keeps up with Windows from now on.
    pub fn start(&mut self) -> Result<()> {
        self.take_over();
        window::watch_windows(self.host)?;
        set_timer(self.host, CLOCK, tiles::clock_wait(&self.store.now.clock));
        self.dock.show(0)?;
        // Nothing but dropping files onto the dock needs it.
        let files =
            unsafe { OleInitialize(None) }.and_then(|()| crate::drop::accept(self.dock.input));
        if let Err(e) = files {
            log::warn(format!("the dock takes no files: {e}"));
        }
        self.running = true;
        self.settle_place()?;
        self.check_full_soon()?;
        self.refresh()
    }

    /// Sleeps in GetMessage while nothing moves; follows DWM's clock while something does.
    pub fn run(&mut self) -> Result<()> {
        let done = self.keep_going();
        self.store.save();
        done.and(self.hand_back())
    }

    fn keep_going(&mut self) -> Result<()> {
        let mut last: Option<Instant> = None;
        loop {
            if last.is_some() {
                unsafe { DCompositionWaitForCompositorClock(None, CLOCK_TIMEOUT_MS) };
                if !pump() {
                    break;
                }
            } else {
                let mut message = MSG::default();
                if !unsafe { GetMessageW(&mut message, None, 0, 0) }.as_bool() {
                    break;
                }
                dispatch(&message);
            }
            self.handle_events()?;
            if last.is_none() && !std::mem::take(&mut self.pointed) {
                continue;
            }
            let now = Instant::now();
            let moving = guard(|| self.dock.follow(now - last.unwrap_or(now)));
            let moving = self.survive(moving)?.unwrap_or(false);
            let gliding = guard(|| self.glide());
            let moving = moving | self.survive(gliding)?.unwrap_or(false);
            last = (moving || std::mem::take(&mut self.pointed)).then_some(now);
        }
        Ok(())
    }

    pub fn handle_events(&mut self) -> Result<()> {
        while let Some(event) = window::next_event() {
            let handled = guard(|| self.handle(event));
            self.survive(handled)?;
        }
        Ok(())
    }

    /// One failure, such as a lost picture, is no reason to take the dock away from the user.
    fn survive<T>(&mut self, result: Result<T>) -> Result<Option<T>> {
        let error = match result {
            Ok(value) => return Ok(Some(value)),
            Err(e) => e,
        };
        log::error(format!("something failed: {error}"));
        let (most, within) = FAULTS;
        self.faults.retain(|t| t.elapsed() < within);
        self.faults.push(Instant::now());
        if self.faults.len() > most {
            return Err(error);
        }
        // A flyout that is only half there is the likeliest thing left broken.
        if self.shown.is_some()
            && let Err(e) = guard(|| self.close_flyout())
        {
            log::error(format!("closing the flyout failed too: {e}"));
        }
        Ok(None)
    }

    fn handle(&mut self, event: Event) -> Result<()> {
        match event {
            Event::Timer(timer) => self.tick(timer),
            Event::Shell(code, window) => {
                if code == HSHELL_FLASH {
                    self.flashing.push(window);
                }
                set_timer(self.host, SETTLE, SETTLE_MS);
                self.shell_said(code, window)
            }
            Event::Window(code, window) => {
                self.look_soon();
                match code {
                    EVENT_OBJECT_SHOW => {
                        self.window_shown(window);
                        Ok(())
                    }
                    EVENT_SYSTEM_FOREGROUND => {
                        set_timer(self.host, SETTLE, SETTLE_MS);
                        self.check_full_soon()
                    }
                    EVENT_OBJECT_CLOAKED | EVENT_OBJECT_UNCLOAKED => {
                        set_timer(self.host, SETTLE, SETTLE_MS);
                        Ok(())
                    }
                    _ => Ok(()),
                }
            }
            Event::Setting(area) => {
                log::debug(format!("Windows' settings changed: {area}"));
                // Explorer arranges its taskbar anew.
                if matches!(area.as_str(), "TraySettings" | "UserInteractionMode") {
                    self.hide_again("a setting changed");
                }
                self.renew_soon();
                Ok(())
            }
            Event::Word(word) => {
                self.heard(word);
                Ok(())
            }
            Event::Tray => self.tray_changed(),
            Event::Badge(window, badge) => self.badge(window, badge),
            Event::Locked(true) => {
                self.widgets.locked = true;
                self.settle_pause();
                Ok(())
            }
            Event::Locked(false) => {
                self.widgets.locked = false;
                self.settle_pause();
                self.awake("unlocked");
                Ok(())
            }
            Event::Resumed => {
                self.awake("back from sleep");
                self.renew_soon();
                Ok(())
            }
            Event::Ending => {
                self.store.save();
                Ok(())
            }
            Event::Ended => {
                self.desktop.hider = None;
                Ok(())
            }
            Event::AppBar(code) => match code {
                ABN_FULLSCREENAPP => self.check_full_soon(),
                _ => Ok(()),
            },
            Event::Held(held) => self.hold_files(held),
            Event::Named(keep) => self.named(keep),
            Event::Message {
                role,
                hwnd,
                id,
                w,
                l,
            } => match (role, id) {
                (Role::Host, ICONS_READY) => self.dock.take_icons(&self.items),
                (Role::Host, IMAGES_READY) => self.images_ready(),
                (Role::Host, WIDGET_READ) => self.widgets_read(),
                (Role::Host, WIDGET_IMAGES) => self.widget_images(),
                (Role::Host, VOLUME_CHANGED) => self.volume_changed(),
                (Role::Host, SPEAKER_CHANGED) => self.speaker_changed(),
                (Role::Host, MEDIA_CHANGED) => self.media_changed(),
                (Role::Host, UPDATE_NEWS) => self.update_news(),
                (Role::Host, SETTINGS_ASKED) => self.settings_asked(),
                (Role::Host, PEEKED) => self.peeked(),
                (Role::Host, STACK_READ) => self.stack_read(),
                (Role::Host, WATCHDOG_ENDED) => {
                    self.watchdog_ended();
                    Ok(())
                }
                (Role::Host, HOTKEY_DIRECT) => self.heard_hook(w, l),
                (Role::Host, WM_HOTKEY) => self.hotkey(w, l),
                (Role::Flyout | Role::Edit, _) => self.in_flyout(hwnd, id, w, l),
                (Role::Host, LAUNCHED) => {
                    if l == 0 {
                        self.starting.retain(|s| s.job != w);
                        self.refresh()?;
                    }
                    Ok(())
                }
                (Role::Sensor, _) => {
                    self.at_edge(id);
                    Ok(())
                }
                (Role::Host, WM_DISPLAYCHANGE) | (Role::View, WM_DPICHANGED) => {
                    self.hide_again("the screen changed");
                    self.renew_soon();
                    Ok(())
                }
                (Role::Input, WM_MOUSEWHEEL) => {
                    let mut at = POINT::default();
                    unsafe { GetCursorPos(&mut at)? };
                    self.wheel_on_dock(w, at)
                }
                (Role::Input, _) => match self.typed(id, w)? {
                    true => Ok(()),
                    false => self.point(id),
                },
                _ => Ok(()),
            },
        }
    }

    fn tick(&mut self, timer: usize) -> Result<()> {
        match timer {
            ACTIVATE => self.activator.tick(),
            SETTLE => {
                stop_timer(self.host, SETTLE);
                return self.refresh();
            }
            SAVE => {
                stop_timer(self.host, SAVE);
                self.store.save();
            }
            CLOCK => {
                set_timer(self.host, CLOCK, tiles::clock_wait(&self.store.now.clock));
                return self.dock.tick_clock(&self.store.now, &self.items);
            }
            BOUNCE => {
                self.starting.retain(|s| s.since.elapsed() < LAUNCH_BOUNCE);
                return self.refresh();
            }
            REST => return self.rested(),
            LIFT => return self.held_still(),
            TIP => return self.show_tip(),
            LOOK => {
                // A window may have grown over the whole screen where it is.
                self.check_full_soon()?;
                return self.look(false);
            }
            GLASS => {
                stop_timer(self.host, GLASS);
                return self.dock.settled();
            }
            FULL => return self.check_full(),
            SLID => {
                stop_timer(self.host, SLID);
                self.dock.slid();
            }
            NEAR => return self.check_near(),
            SPOT => return self.check_spot(),
            REVEAL => return self.waited_at_edge(),
            RENEW => return self.renew(),
            BEGUN => self.begun(),
            EXPLORER => return self.explorer_back(),
            POLL | VERIFY => self.tick_hider(timer),
            MENU => return self.look_at_menu(),
            SHEET => return self.tick_sheet(),
            UPDATE | CLEAN_UP => self.tick_updates(timer),
            other => log::warn(format!("unknown timer {other}")),
        }
        Ok(())
    }

    /// Looks at the open windows again.
    fn refresh(&mut self) -> Result<()> {
        // The tiles stay as they are until the dragged one is let go.
        if self.drag.is_some() {
            return Ok(());
        }
        let windows = self.tasks.list()?;
        let front = tasks::foreground();
        // An open flyout or menu is in front of the app the user works in, not instead of it.
        if process_of(front) != std::process::id() {
            self.front = front;
        }
        let front = self.front;
        self.flashing
            .retain(|h| *h != front && windows.iter().any(|w| w.handle == *h));
        let settings = &self.store.now;
        self.items = apps::build(settings, windows, front, &self.items, apps::name_of);
        let items = &mut self.items;
        self.starting.retain(|s| {
            let item = items.iter().find(|i| i.key == s.key);
            item.is_some_and(|i| i.windows.len() <= s.windows)
        });
        for item in items {
            item.bouncing = self.starting.iter().any(|s| s.key == item.key)
                || item
                    .windows
                    .iter()
                    .any(|w| self.flashing.contains(&w.handle));
        }
        if self.starting.is_empty() {
            stop_timer(self.host, BOUNCE);
        }
        self.peek();
        self.dock.update = self.pending().map(|release| release.version);
        self.dock.sync(&self.store.now, &self.items, true)?;
        self.show_badges()?;
        self.settle_widgets()?;
        self.keep_focus()?;
        self.follow_flyout()
    }

    /// Changes the settings, shows what they change and saves them a little later.
    fn change(&mut self, edit: impl FnOnce(&mut Value)) -> Result<()> {
        let before = self.store.now.clone();
        self.store.update(edit);
        set_timer(self.host, SAVE, SAVE_MS);
        self.desktop_changed(&before);
        self.tell_settings(|app| News::Settings(Box::new(app.store.now.clone())));
        let viewed = before.ai_view != self.store.now.ai_view;
        // Pins and tiles only change the row.
        let now = &self.store.now;
        let same = Settings {
            pins: now.pins.clone(),
            tiles: now.tiles.clone(),
            ai_view: now.ai_view.clone(),
            ..before
        };
        if same != *now {
            self.dock.rebuild(now, &self.items)?;
            self.settle_place()?;
        }
        self.refresh()?;
        if viewed {
            self.show_widget(Widget::Ai)?;
        }
        Ok(())
    }

    // ---- the pointer --------------------------------------------------------------------------------

    fn point(&mut self, id: u32) -> Result<()> {
        let mut at = POINT::default();
        unsafe { GetCursorPos(&mut at)? };
        self.point_at(id, at)
    }

    /// A mouse message with the pointer at this place.
    fn point_at(&mut self, id: u32, at: POINT) -> Result<()> {
        self.pointed = true;
        match id {
            WM_LBUTTONDOWN if self.dock.media_button(at).is_some() => {
                // The button takes the click; the tile below does nothing.
                self.widgets.pressed = self.dock.media_button(at);
            }
            WM_LBUTTONUP if self.widgets.pressed.is_some() => {
                let pressed = self.widgets.pressed.take();
                if let Some(command) = pressed.filter(|_| self.dock.media_button(at) == pressed) {
                    self.command(command);
                }
            }
            WM_LBUTTONDOWN => {
                self.widgets.pressed = None;
                // Start or search is open: closing it on the press lets it fade while the button is still held.
                self.places.held = self.activator.dismiss_launcher();
                let closed = self.close_flyout()?;
                self.leave_focus(false)?;
                let hit = self.dock.hit(at);
                if let Hit::Tile(tile) = hit {
                    self.dock.scene.press(tile, true)?;
                }
                self.press = Some(Press { hit, at, closed });
                unsafe { SetCapture(self.dock.input) };
            }
            WM_LBUTTONUP => {
                if let Err(e) = unsafe { ReleaseCapture() } {
                    log::warn(format!("letting go of the pointer failed: {e}"));
                }
                if std::mem::take(&mut self.places.held) {
                    // Once the click has opened what it opens, which keeps the dock there by itself.
                    set_timer(self.host, FULL, 1);
                }
                if self.drag.is_some() {
                    return self.let_go(at);
                }
                let Some(press) = self.press.take() else {
                    return Ok(());
                };
                if let Hit::Tile(tile) = press.hit {
                    self.dock.scene.press(tile, false)?;
                    let again = match self.dock.elements[tile].kind {
                        Kind::App(app) => press.closed.as_ref() == Some(&self.items[app].key),
                        _ => press.closed.as_ref() == Some(&self.dock.elements[tile].key),
                    };
                    if self.dock.hit(at) == press.hit && !again {
                        return self.click(tile);
                    }
                }
            }
            // Alt+Tab or a lock screen can take the pointer away in the middle of a press.
            WM_CAPTURECHANGED => {
                if let Some(Press {
                    hit: Hit::Tile(tile),
                    ..
                }) = self.press
                {
                    self.dock.scene.press(tile, false)?;
                }
                self.cancel_drag()?;
            }
            WM_MBUTTONUP => {
                if let Hit::Tile(tile) = self.dock.hit(at)
                    && let Kind::App(app) = self.dock.elements[tile].kind
                {
                    self.launch(app, false)?;
                }
            }
            WM_RBUTTONUP => return self.open_menu(self.dock.hit(at)),
            WM_MOUSEMOVE => return self.pull(at),
            _ => {}
        }
        Ok(())
    }

    fn click(&mut self, tile: usize) -> Result<()> {
        match self.dock.elements[tile].kind {
            Kind::App(app) => return self.open(app, false),
            Kind::System(system) => match system {
                System::Start => keys::open_start(),
                System::QuickSettings => keys::open_quick_settings(),
                System::Clock | System::Notifications => keys::open_notifications(),
                System::ShowDesktop => keys::show_desktop(),
                System::Tray => return self.toggle_tray(tile),
                System::Update => return self.toggle_update(),
            },
            Kind::Widget(widget) => return self.click_widget(tile, widget),
            Kind::Divider => {}
        }
        Ok(())
    }

    /// A click on an app, or Win and its number, which always goes on to the next window.
    fn open(&mut self, app: usize, cycle: bool) -> Result<()> {
        let item = &self.items[app];
        if item.is_group() || item.is_folder() {
            return self.unfold(app);
        }
        let front = front();
        // A window can stay the active one after it was minimised.
        let front = (!unsafe { IsIconic(front) }.as_bool()).then_some(front.0 as isize);
        let windows: Vec<_> = item.windows.iter().map(|w| w.handle).collect();
        match answer(&windows, front, cycle || self.store.now.cycle_windows) {
            Answer::Launch => return self.launch(app, false),
            Answer::Minimize(window) => minimize(window),
            Answer::Activate(window) => self.activator.activate(window),
            Answer::Preview => return self.unfold(app),
        }
        Ok(())
    }

    fn launch(&mut self, app: usize, elevated: bool) -> Result<()> {
        let item = &self.items[app];
        let job = match &item.pin {
            // Its apps are started from its flyout.
            Some(pin) if pin.is_group() => return Ok(()),
            Some(pin) => Job::Pin(pin.clone()),
            None => {
                let window = item.windows.first();
                Job::Running {
                    aumid: window.and_then(|w| w.aumid.clone()),
                    exe: window.and_then(|w| w.exe.clone()),
                }
            }
        };
        let (key, windows) = (item.key.clone(), item.windows.len());
        let bounces = !item.is_folder();
        let job = self.launcher.run(job, elevated);
        if bounces {
            self.bounce(job, key, windows);
        }
        self.refresh()
    }

    fn bounce(&mut self, job: usize, key: String, windows: usize) {
        self.starting.push(Starting {
            job,
            key,
            windows,
            since: Instant::now(),
        });
        set_timer(self.host, BOUNCE, LAUNCH_BOUNCE.as_millis() as u32 + 1);
    }

    // ---- menus --------------------------------------------------------------------------------------

    fn open_menu(&mut self, hit: Hit) -> Result<()> {
        self.close_flyout()?;
        let edge = self.dock.metrics.edge;
        let (entries, anchor) = match hit {
            Hit::Tile(tile) => {
                let anchor = Anchor::Tile(self.dock.tile(tile), edge);
                let element = &self.dock.elements[tile];
                match element.kind {
                    Kind::App(app) => (self.app_menu(app), anchor),
                    Kind::System(System::Start) => {
                        keys::open_power_menu();
                        return Ok(());
                    }
                    Kind::System(System::Update) => (self.update_menu(), anchor),
                    Kind::Widget(widget) => (self.widget_menu(widget, &element.key), anchor),
                    _ => (self.tile_menu(&element.key), anchor),
                }
            }
            _ => (self.dock_menu(), Anchor::Pointer(edge)),
        };
        self.dock.set_still(true)?;
        let chosen = menu::show(self.dock.input, entries, anchor, self.dock.look.dark);
        self.dock.set_still(false)?;
        self.pointed = true;
        self.keep_after_use();
        match chosen? {
            Some(action) => self.act(action),
            None => Ok(()),
        }
    }

    fn app_menu(&self, app: usize) -> Vec<Entry<Action>> {
        let item = &self.items[app];
        let key = || item.key.clone();
        let mut menu = Vec::new();
        let icon = (MENU_ICON * self.dock.screen.scale).round() as i32;
        for w in &item.windows {
            let title = if w.title.trim().is_empty() {
                &item.name
            } else {
                &w.title
            };
            let image = shell::load(&Source::Window(w.handle), icon);
            let image = image.inspect_err(|e| log::debug(format!("{title}: {e}")));
            menu.push(Entry::new(title, Action::Show(w.handle)).icon(image.ok()));
        }
        if !item.windows.is_empty() {
            menu.push(Entry::Line);
        }
        let launch = |label: &str, elevated| {
            let key = key();
            Entry::new(label, Action::Launch { key, elevated })
        };
        if item.is_group() {
            menu.push(Entry::new("펼쳐 보기", Action::Unfold(key())));
            menu.push(Entry::new("이름 바꾸기", Action::Rename(key())));
            menu.push(Entry::new("묶음 풀기", Action::Ungroup(key())));
            menu.push(Entry::new("묶음을 도크에서 제거", Action::Unpin(key())));
        } else if let Some(folder) = item.pin.as_ref().filter(|p| p.is_folder()) {
            menu.push(Entry::new("펼쳐 보기", Action::Unfold(key())));
            menu.push(launch("탐색기에서 열기", false));
            let sort = |label, by, on| Entry::new(label, Action::Sort(key(), by)).checked(on);
            let orders = vec![
                sort("최신순", "date", !folder.by_name),
                sort("이름순", "name", folder.by_name),
            ];
            menu.push(Entry::sub("정렬", orders));
            menu.push(Entry::new("도크에서 고정 해제", Action::Unpin(key())));
        } else {
            let running = !item.windows.is_empty();
            menu.push(launch(if running { "새 창" } else { "열기" }, false));
            menu.push(launch("관리자 권한으로 실행", true));
            menu.push(match item.pin {
                Some(_) => Entry::new("도크에서 고정 해제", Action::Unpin(key())),
                None => Entry::new("도크에 고정", Action::Pin(key())),
            });
        }
        if let Some(file) = item.file().filter(|f| Path::new(f).exists()) {
            menu.push(Entry::new("파일 위치 열기", Action::Locate(file)));
        }
        if !item.windows.is_empty() {
            let close = match item.windows.len() {
                1 => "창 닫기",
                _ => "모든 창 닫기",
            };
            menu.push(Entry::Line);
            menu.push(Entry::new(close, Action::CloseWindows(key())));
            menu.push(Entry::new("작업 끝내기", Action::EndTask(key())));
        }
        menu
    }

    fn dock_menu(&self) -> Vec<Entry<Action>> {
        let s = &self.store.now;
        let edge = |(edge, label): (Edge, &str)| {
            Entry::new(label, Action::MoveDock(edge)).checked(edge == s.metrics.edge)
        };
        let auto_hide = s.auto_hide.enabled;
        let mut menu = Vec::new();
        if let Some(release) = self.pending().filter(|_| PUBLISHED) {
            let label = format!("GlassDock {}로 업데이트", release.version);
            menu.extend([Entry::new(label, Action::Update), Entry::Line]);
        }
        menu.extend([
            settings_entry(),
            Entry::new("작업 관리자", Action::Open("taskmgr.exe")),
            Entry::new(
                "Windows 작업 표시줄 설정",
                Action::Open("ms-settings:taskbar"),
            ),
            Entry::Line,
            self.add_widget_menu(),
            self.system_tiles_menu(),
            self.folder_menu(),
            Entry::sub("도크 위치", EDGES.map(edge).into()),
            Entry::new("자동 숨기기", Action::AutoHide(!auto_hide)).checked(auto_hide),
            Entry::new("도크 잠그기", Action::Lock(!s.locked)).checked(s.locked),
            Entry::Line,
            Entry::new("GlassDock 종료", Action::Quit),
        ]);
        menu
    }

    fn tile_menu(&self, id: &str) -> Vec<Entry<Action>> {
        if self.store.now.locked {
            return vec![settings_entry()];
        }
        let mut menu: Vec<_> = self.move_entries(id).into();
        menu.extend([
            Entry::new("도크에서 숨기기", Action::ShowTile(id.into(), false)),
            Entry::Line,
            self.system_tiles_menu(),
            settings_entry(),
        ]);
        menu
    }

    fn move_entries(&self, id: &str) -> [Entry<Action>; 2] {
        let (back, forward) = if self.dock.metrics.edge.vertical() {
            ("위로 옮기기", "아래로 옮기기")
        } else {
            ("왼쪽으로 옮기기", "오른쪽으로 옮기기")
        };
        [
            Entry::new(back, Action::MoveTile(id.into(), false)),
            Entry::new(forward, Action::MoveTile(id.into(), true)),
        ]
    }

    /// The built-in tiles with check marks, so a hidden one can be brought back.
    fn system_tiles_menu(&self) -> Entry<Action> {
        let s = &self.store.now;
        let entries = SYSTEM_TILES.map(|(kind, label)| {
            let shown = s.tiles.iter().any(|t| t.kind == kind && t.enabled);
            Entry::new(label, Action::ShowTile(kind.into(), !shown))
                .checked(shown)
                .enabled(!s.locked)
        });
        Entry::sub("기본 칸 표시", entries.into())
    }

    fn folder_menu(&self) -> Entry<Action> {
        let known = shell::known_folders().into_iter().map(|(label, path)| {
            let free = !self.folder_pinned(&path);
            Entry::new(label, Action::PinFolder(path)).enabled(free)
        });
        let mut entries: Vec<_> = known.collect();
        entries.push(Entry::Line);
        entries.push(Entry::new("다른 폴더 선택…", Action::ChooseFolder));
        Entry::sub("폴더 고정", entries).enabled(!self.store.now.locked)
    }

    fn folder_pinned(&self, path: &str) -> bool {
        let mut folders = self.store.now.pins.iter().filter_map(|p| p.path.as_deref());
        folders.any(|p| p.eq_ignore_ascii_case(path))
    }

    fn find(&self, key: &str) -> Option<&Item> {
        self.items.iter().find(|i| i.key == key)
    }

    fn pin_id(&self, key: &str) -> Option<String> {
        Some(self.find(key)?.pin.as_ref()?.id.clone())
    }

    fn act(&mut self, action: Action) -> Result<()> {
        match action {
            Action::Show(window) => {
                self.close_flyout()?;
                self.activator.activate(window);
            }
            Action::Unfold(key) => {
                if let Some(app) = self.items.iter().position(|i| i.key == key) {
                    self.unfold(app)?;
                }
            }
            Action::Rename(key) => self.rename(&key)?,
            Action::GroupMenu(key) => {
                let entries = vec![
                    Entry::new("이름 바꾸기", Action::Rename(key.clone())),
                    Entry::new("묶음 풀기", Action::Ungroup(key)),
                ];
                self.flyout_menu(entries)?;
            }
            Action::OpenChild(group, child) => self.open_child(&group, &child)?,
            Action::ChildMenu(group, child) => self.flyout_menu(self.child_menu(&group, &child))?,
            Action::LaunchChild {
                group,
                child,
                elevated,
            } => self.launch_child(&group, &child, elevated)?,
            Action::TakeOut(group, child) => {
                if let Some(id) = self.pin_id(&group) {
                    self.change(|all| pins::take_out(all, &id, &child))?;
                }
            }
            Action::CloseChild(group, child) => self.close_child(&group, &child),
            Action::LiftChild(child) => self.lift(&child)?,
            Action::OpenFile(path) => {
                self.close_flyout()?;
                self.launcher.run(Job::File(path), false);
            }
            Action::FileMenu(path) => {
                let entries = vec![
                    Entry::new("열기", Action::OpenFile(path.clone())),
                    Entry::new("파일 위치 열기", Action::Locate(path.clone())),
                    Entry::new("경로 복사", Action::CopyText(path)),
                ];
                self.flyout_menu(entries)?;
            }
            Action::DragFile(path) => self.drag_file(&path)?,
            Action::CopyText(text) => {
                if let Err(e) = shell::copy_text(self.host, &text) {
                    log::warn(format!("copying to the clipboard failed: {e}"));
                }
            }
            Action::CloseWindow(window) => {
                command(window, SC_CLOSE);
                self.close_flyout()?;
            }
            Action::CloseFlyout => drop(self.close_flyout()?),
            Action::ChooseFolder => {
                if let Some(path) = shell::pick_folder(self.dock.input)? {
                    self.act(Action::PinFolder(path))?;
                }
            }
            Action::Launch { key, elevated } => {
                if let Some(app) = self.items.iter().position(|i| i.key == key) {
                    self.launch(app, elevated)?;
                }
            }
            Action::Pin(key) => {
                let Some(item) = self.find(&key) else {
                    return Ok(());
                };
                let pin = item.to_pin();
                self.change(|all| pins::insert(all, usize::MAX, pin))?;
            }
            Action::Unpin(key) => {
                if let Some(pin) = self.find(&key).and_then(|i| i.pin.clone()) {
                    self.change(|all| drop(pins::remove(all, &pin.id)))?;
                    pins::delete_files(&pin);
                }
            }
            Action::Ungroup(key) => {
                if let Some(id) = self.pin_id(&key) {
                    self.change(|all| pins::ungroup(all, &id))?;
                }
            }
            Action::Sort(key, by) => {
                if let Some(id) = self.pin_id(&key) {
                    self.change(|all| pins::set(all, &id, "sort", by))?;
                }
            }
            Action::Locate(path) => {
                self.close_flyout()?;
                self.launcher.run(Job::Locate(path), false);
            }
            Action::Open(what) => {
                self.close_flyout()?;
                self.launcher.run(Job::Open(what.into()), false);
            }
            Action::CloseWindows(key) => {
                let windows = self.find(&key).map(|i| i.windows.clone());
                for w in windows.unwrap_or_default() {
                    command(w.handle, SC_CLOSE);
                }
            }
            Action::EndTask(key) => self.end_task(&key),
            // The dialog offers every folder, the pinned ones too.
            Action::PinFolder(path) if self.folder_pinned(&path) => {}
            Action::PinFolder(path) => match pins::from_path(Path::new(&path)) {
                Some(pin) => self.change(|all| pins::insert(all, usize::MAX, pin))?,
                None => log::warn(format!("{path} cannot be pinned")),
            },
            Action::ShowTile(which, shown) => {
                self.change(|all| pins::show_tile(all, &which, shown))?
            }
            Action::MoveTile(id, right) => self.change(|all| pins::nudge_tile(all, &id, right))?,
            Action::MoveDock(edge) => self.change(|all| all.set("dock.edge", edge.name()))?,
            Action::AutoHide(on) => self.change(|all| all.set("autoHide.enabled", on))?,
            Action::Lock(on) => self.change(|all| all.set("dock.locked", on))?,
            Action::AddWidget(kind) => self.change(|all| pins::add_widget(all, kind))?,
            Action::RemoveTile(id) => self.change(|all| pins::remove_tile(all, &id))?,
            Action::Media(command) => self.command(command),
            Action::ToggleMute => self.toggle_mute(),
            Action::MuteProgram(key) => self.mute_program(&key)?,
            Action::RefreshAi => self.refresh_ai(),
            Action::AiView(view) => self.change(|all| all.set("aiUsage.view", view))?,
            Action::SignIn => self.sign_in()?,
            Action::Settings => self.open_settings(),
            Action::Update => self.update_now()?,
            Action::Changes => self.show_changes(),
            Action::SkipUpdate => self.skip_update()?,
            Action::Quit => unsafe { PostQuitMessage(0) },
        }
        Ok(())
    }

    fn end_task(&self, key: &str) {
        let Some(item) = self.find(key) else { return };
        let question = format!(
            "'{}'을(를) 강제로 끝낼까요? 저장하지 않은 내용은 사라집니다.",
            item.name
        );
        if !ask(self.dock.input, "작업 끝내기", &question) {
            return;
        }
        let mut processes: Vec<u32> = item.windows.iter().map(|w| process_of(w.handle)).collect();
        processes.sort();
        processes.dedup();
        for id in processes.into_iter().filter(|id| *id != 0) {
            let ended = unsafe {
                OpenProcess(PROCESS_TERMINATE, false, id)
                    .and_then(|process| TerminateProcess(*Owned::new(process), 1))
            };
            match ended {
                Ok(()) => log::info(format!("ended process {id} ({})", item.name)),
                Err(e) => log::warn(format!("ending process {id} failed: {e}")),
            }
        }
    }
}

fn settings_entry() -> Entry<Action> {
    Entry::new("GlassDock 설정", Action::Settings)
}

fn process_of(window: isize) -> u32 {
    let mut id = 0;
    unsafe { GetWindowThreadProcessId(HWND(window as _), Some(&mut id)) };
    id
}

pub fn ask(owner: HWND, title: &str, question: &str) -> bool {
    let buttons = MB_YESNO | MB_ICONWARNING | MB_TOPMOST | MB_SETFOREGROUND;
    let (title, question) = (HSTRING::from(title), HSTRING::from(question));
    unsafe { MessageBoxW(owner, &question, &title, buttons) == IDYES }
}

/// Does to a window what its title bar would.
fn command(window: isize, command: u32) {
    let w = WPARAM(command as usize);
    if let Err(e) = unsafe { PostMessageW(HWND(window as _), WM_SYSCOMMAND, w, LPARAM(0)) } {
        log::warn(format!("a window did not take command {command:#x}: {e}"));
    }
}

/// What a click on an app does, by its windows and the one in front.
#[derive(Debug, PartialEq)]
enum Answer {
    Launch,
    Minimize(isize),
    Activate(isize),
    Preview,
}

fn answer(windows: &[isize], front: Option<isize>, cycle: bool) -> Answer {
    match windows {
        [] => Answer::Launch,
        [only] if front == Some(*only) => Answer::Minimize(*only),
        [only] => Answer::Activate(*only),
        _ if !cycle => Answer::Preview,
        _ => {
            let now = windows.iter().position(|w| front == Some(*w));
            Answer::Activate(windows[now.map_or(0, |i| (i + 1) % windows.len())])
        }
    }
}

fn minimize(window: isize) {
    let style = unsafe { GetWindowLongPtrW(HWND(window as _), GWL_STYLE) };
    if WINDOW_STYLE(style as u32).contains(WS_MINIMIZEBOX) {
        command(window, SC_MINIMIZE);
    }
}

pub fn dispatch(message: &MSG) {
    if window::ends_name(message) {
        return;
    }
    unsafe {
        let _ = TranslateMessage(message);
        DispatchMessageW(message);
    }
}

/// Handles what is waiting; false once the program should end.
pub fn pump() -> bool {
    let mut message = MSG::default();
    while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
        if message.message == WM_QUIT {
            return false;
        }
        dispatch(&message);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_goes_by_the_windows() {
        use Answer::*;
        assert_eq!(answer(&[], None, false), Launch);
        for cycle in [false, true] {
            assert_eq!(answer(&[1], Some(1), cycle), Minimize(1));
            assert_eq!(answer(&[1], Some(9), cycle), Activate(1));
            assert_eq!(answer(&[1], None, cycle), Activate(1));
        }
        assert_eq!(answer(&[1, 2], Some(1), false), Preview);
        assert_eq!(answer(&[1, 2], Some(9), true), Activate(1));
        assert_eq!(answer(&[1, 2], Some(1), true), Activate(2));
        assert_eq!(answer(&[1, 2], Some(2), true), Activate(1));
    }
}

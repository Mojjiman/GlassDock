//! Opening, following and closing what opens from the dock's icons.

use super::menus::MenuSheet;
use super::sheets::{
    Child, Group, Open, Preview, STACK_MOST, Stack, TRAY_ICON, TrayCell, TrayGrid,
};
use super::*;
use crate::flyout::{Flyout, Place, Said};
use crate::folder::{self, Watcher};
use crate::label::Label;
use crate::paint::Area;
use crate::pins::Pin;
use crate::rename::NameBox;
use crate::shell::Picture;
use crate::tray;
use crate::window::{PEEKED, STACK_READ};
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, channel};

/// Holding the pointer still on an app of a group for so long picks it up.
const LIFT_MS: u32 = 350;
/// The pointer rests for so long before a tip shows.
const TIP_MS: u32 = 500;
/// A folder's icon may lag behind more than the open flyout.
const PEEK_QUIET_MS: u32 = 1500;
const STACK_QUIET_MS: u32 = 300;
/// The flyout opens with its files if they come this soon, and without them otherwise.
const STACK_WAIT: Duration = Duration::from_millis(150);
/// The title's text in the name box.
const NAME_SIZE: f32 = 20.0;

type Files = std::io::Result<(Vec<folder::Entry>, usize)>;

/// The open flyout. Pictures of other windows go before the window that shows them.
pub(super) struct Shown {
    pub open: Open,
    /// A menu over it, whose window goes before its own.
    pub menu: Option<Over>,
    name: Option<NameBox>,
    tip: Option<Label>,
    flyout: Flyout,
    /// The files of the shown folder.
    files: Option<Reading>,
    glides: bool,
}

pub(super) struct Over {
    pub sheet: MenuSheet,
    flyout: Flyout,
}

impl Shown {
    /// The open menu and its window.
    pub fn menu(&mut self) -> Option<(&MenuSheet, &mut Flyout)> {
        match (&mut self.menu, &self.open) {
            (Some(over), _) => Some((&over.sheet, &mut over.flyout)),
            (None, Open::Menu(sheet)) => Some((sheet, &mut self.flyout)),
            _ => None,
        }
    }

    fn draw(&mut self) -> Result<()> {
        self.flyout.draw(self.open.sheet())?;
        match &mut self.menu {
            Some(over) => over.flyout.draw(&over.sheet),
            None => Ok(()),
        }
    }
}

pub(super) struct Reading {
    _watcher: Option<Watcher>,
    found: Receiver<Files>,
}

/// The first files of a pinned folder, for its icon.
struct Peeked {
    path: String,
    by_name: bool,
    inside: Vec<String>,
    _watcher: Option<Watcher>,
}

pub(super) struct Folders {
    known: HashMap<String, Peeked>,
    tell: Sender<(String, Vec<String>)>,
    found: Receiver<(String, Vec<String>)>,
}

impl Default for Folders {
    fn default() -> Self {
        let (tell, found) = channel();
        Self {
            known: HashMap::new(),
            tell,
            found,
        }
    }
}

/// Reads a folder on another thread, now and after every change. A sleeping disk must not hold the dock up.
fn watch(folder: &str, quiet: u32, read: impl Fn() + Clone + Send + 'static) -> Option<Watcher> {
    std::thread::spawn(read.clone());
    Watcher::new(folder, quiet, read)
        .inspect_err(|e| log::warn(format!("{folder} is not watched: {e}")))
        .ok()
}

impl App {
    // ---- folders' icons -----------------------------------------------------------------------------

    /// Tells the items what their folders hold, and starts watching new ones.
    pub(super) fn peek(&mut self) {
        let pins = || self.items.iter().filter_map(|i| i.pin.as_ref());
        let folders: Vec<&Pin> = pins().filter(|p| p.is_folder()).collect();
        let same = |id: &String, known: &mut Peeked| {
            let pin = folders.iter().find(|p| p.id == *id);
            pin.is_some_and(|p| p.path.as_ref() == Some(&known.path) && p.by_name == known.by_name)
        };
        self.folders.known.retain(same);
        for pin in folders {
            let Some(path) = &pin.path else { continue };
            if self.folders.known.contains_key(&pin.id) {
                continue;
            }
            let call = window::caller(self.host, PEEKED);
            let (tell, id) = (self.folders.tell.clone(), pin.id.clone());
            let (folder, by_name) = (path.clone(), pin.by_name);
            let read = move || {
                let found = folder::read(&folder, by_name, apps::COLLAGE_ITEMS);
                let found = found
                    .inspect_err(|e| log::debug(format!("no look into {folder}: {e}")))
                    .unwrap_or_default();
                let files = found.0.into_iter().map(|e| e.path).collect();
                if tell.send((id.clone(), files)).is_ok() {
                    call();
                }
            };
            let peeked = Peeked {
                path: path.clone(),
                by_name,
                inside: Vec::new(),
                _watcher: watch(path, PEEK_QUIET_MS, read),
            };
            self.folders.known.insert(pin.id.clone(), peeked);
        }
        for item in &mut self.items {
            let known = item
                .pin
                .as_ref()
                .and_then(|p| self.folders.known.get(&p.id));
            item.inside = known.map(|k| k.inside.clone()).unwrap_or_default();
        }
    }

    pub(super) fn peeked(&mut self) -> Result<()> {
        while let Ok((id, files)) = self.folders.found.try_recv() {
            if let Some(known) = self.folders.known.get_mut(&id) {
                known.inside = files;
            }
        }
        self.refresh()
    }

    // ---- opening ------------------------------------------------------------------------------------

    /// Where an app is on the screen.
    fn app_at(&self, app: usize) -> Rect {
        self.first_app()
            .map_or(self.dock.pill(), |first| self.dock.tile(first + app))
    }

    fn place(&self, anchor: Rect) -> Place {
        Place {
            anchor,
            pill: self.dock.pill(),
            screen: self.dock.screen.whole,
            scale: self.dock.screen.scale,
            edge: self.dock.metrics.edge,
            animate: self.dock.animations,
        }
    }

    /// The sheet for a group, a folder or an app with several windows.
    fn sheet(&self, app: usize, flyout: &Flyout) -> (Open, Option<Reading>) {
        let item = &self.items[app];
        let (key, images) = (item.key.clone(), self.images.clone());
        let scale = self.dock.screen.scale;
        match &item.pin {
            Some(pin) if pin.is_group() => {
                let children = self.children(item, pin);
                let group = Group::new(key, item.name.clone(), children, images, scale);
                (Open::Group(group), None)
            }
            Some(pin) if pin.is_folder() => {
                let folder = pin.path.clone().unwrap_or_default();
                let reading = self.read_stack(&folder, pin.by_name);
                let name = item.name.clone();
                let mut stack = Stack::new(key, folder, name, pin.by_name, images, scale);
                if let Ok(files) = reading.found.recv_timeout(STACK_WAIT) {
                    stack.fill(files);
                }
                (Open::Stack(stack), Some(reading))
            }
            _ => (Open::Preview(key, self.preview(item, flyout.hwnd())), None),
        }
    }

    fn preview(&self, item: &Item, on: HWND) -> Preview {
        let scale = self.dock.screen.scale;
        let windows = item.windows.iter().map(|w| (w.handle, w.title.clone()));
        let widest = self.dock.screen.whole.width() as f32 / scale;
        Preview::new(on, windows.collect(), self.images.clone(), scale, widest)
    }

    fn children(&self, item: &Item, group: &Pin) -> Vec<Child> {
        let child = |pin: &Pin| {
            let windows = item.windows_of(pin);
            let active = windows.iter().any(|w| w.handle == self.front);
            let picture = Picture::Single(apps::pin_sources(pin));
            let (id, name) = (pin.id.clone(), pin.label().into());
            Child::new(id, name, picture, !windows.is_empty(), active)
        };
        group.children.iter().map(child).collect()
    }

    fn read_stack(&self, path: &str, by_name: bool) -> Reading {
        let (tell, found) = channel();
        let call = window::caller(self.host, STACK_READ);
        let folder = path.to_string();
        let read = move || {
            if tell
                .send(folder::read(&folder, by_name, STACK_MOST))
                .is_ok()
            {
                call();
            }
        };
        Reading {
            _watcher: watch(path, STACK_QUIET_MS, read),
            found,
        }
    }

    pub(super) fn unfold(&mut self, app: usize) -> Result<()> {
        self.open_at(self.app_at(app), |dock, flyout| dock.sheet(app, flyout))
    }

    pub(super) fn toggle_tray(&mut self, tile: usize) -> Result<()> {
        let key = self.dock.elements[tile].key.clone();
        if self.is_open(&key) {
            return self.close_flyout().map(drop);
        }
        let grid = TrayGrid::new(key, self.tray_cells());
        self.open_at(self.dock.tile(tile), |_, _| (Open::Tray(grid), None))
    }

    fn tray_cells(&self) -> Vec<TrayCell> {
        let size = (TRAY_ICON * self.dock.screen.scale).round() as i32;
        let cell = |icon: tray::TrayIcon| TrayCell {
            number: icon.number,
            image: icon.image.as_ref().and_then(|image| {
                shell::from_icon(image.0, size)
                    .inspect_err(|e| log::debug(format!("{}'s icon: {e}", icon.title)))
                    .ok()
            }),
            title: icon.title,
        };
        tray::icons().into_iter().map(cell).collect()
    }

    pub(super) fn tray_changed(&mut self) -> Result<()> {
        if !matches!(&self.shown, Some(s) if matches!(s.open, Open::Tray(_))) {
            return Ok(());
        }
        let cells = self.tray_cells();
        if let Some(shown) = &mut self.shown
            && let Open::Tray(grid) = &mut shown.open
        {
            grid.cells = cells;
        }
        self.redraw()
    }

    pub(super) fn is_open(&self, key: &str) -> bool {
        self.shown.as_ref().is_some_and(|s| s.open.key() == key)
    }

    pub(super) fn flyout_window(&self) -> Option<HWND> {
        self.shown.as_ref().map(|s| s.flyout.hwnd())
    }

    /// An area of the open sheet on the screen.
    pub(super) fn sheet_place(&self, area: Area) -> Option<Rect> {
        self.shown.as_ref().map(|s| s.flyout.on_screen(area))
    }

    /// Opens a flyout and gives it the keyboard.
    pub(super) fn open_at(
        &mut self,
        anchor: Rect,
        make: impl FnOnce(&Self, &Flyout) -> (Open, Option<Reading>),
    ) -> Result<()> {
        self.put_up(anchor, make)?;
        if let Some(flyout) = self.flyout_window() {
            self.activator.activate(flyout.0 as isize);
        }
        Ok(())
    }

    pub(super) fn put_up(
        &mut self,
        anchor: Rect,
        make: impl FnOnce(&Self, &Flyout) -> (Open, Option<Reading>),
    ) -> Result<()> {
        self.close_flyout()?;
        let flyout = self.dock.flyout(self.place(anchor), None)?;
        let (open, files) = make(self, &flyout);
        self.dock.set_unfolded()?;
        let shown = self.shown.insert(Shown {
            open,
            menu: None,
            name: None,
            tip: None,
            flyout,
            files,
            glides: false,
        });
        shown.flyout.draw(shown.open.sheet())
    }

    /// The app it belonged to.
    pub(super) fn close_flyout(&mut self) -> Result<Option<String>> {
        if self.shown.as_ref().is_some_and(|s| s.name.is_some()) {
            self.named(true)?;
        }
        let Some(shown) = self.shown.take() else {
            return Ok(None);
        };
        for timer in [LIFT, TIP, SHEET] {
            stop_timer(self.host, timer);
        }
        self.end_menu_watch();
        let key = shown.open.key().to_string();
        std::mem::drop(shown);
        window::set_pointer(PCWSTR::null());
        self.images.clear();
        self.dock.set_still(false)?;
        self.pointed = true;
        self.keep_after_use();
        set_timer(self.host, FULL, 1);
        Ok(Some(key))
    }

    /// What opens from an app, drawn without a window, for checks.
    pub fn sheet_picture(&mut self, name: &str) -> Result<(i32, i32, Vec<u32>)> {
        let app = self.items.iter().position(|i| i.name == name);
        let at = app.map_or(self.dock.pill(), |app| self.app_at(app));
        let mut flyout = self.dock.flyout(self.place(at), None)?;
        let open = match (name, app) {
            (_, None) if name.starts_with("menu") => {
                let what = name["menu".len()..].trim_start_matches(':');
                let menu = self.sample_menu(what).map(Open::Menu);
                menu.ok_or_else(|| Error::new(E_INVALIDARG, format!("no menu {what}")))?
            }
            ("tray", None) => Open::Tray(TrayGrid::sample(self.dock.screen.scale)?),
            (_, Some(app)) => self.sheet(app, &flyout).0,
            _ => self
                .sample_sheet(name)
                .ok_or_else(|| Error::new(E_INVALIDARG, format!("no app {name}")))?,
        };
        flyout.render(open.sheet())?;
        while self.images.waiting() {
            unsafe { WaitMessage()? };
            pump();
            while window::next_event().is_some() {}
            self.images.take();
        }
        flyout.render(open.sheet())
    }

    // ---- while it is open ---------------------------------------------------------------------------

    pub(super) fn redraw(&mut self) -> Result<()> {
        match &mut self.shown {
            Some(shown) => shown.draw(),
            None => Ok(()),
        }
    }

    /// One frame of what glides in the flyout; true while it does.
    pub(super) fn glide(&mut self) -> Result<bool> {
        let Some(shown) = &mut self.shown else {
            return Ok(false);
        };
        let moving = shown.open.sheet().moving();
        if moving || std::mem::replace(&mut shown.glides, moving) {
            shown.flyout.draw(shown.open.sheet())?;
        }
        shown.glides = moving;
        Ok(moving)
    }

    /// The open windows or the settings changed.
    pub(super) fn follow_flyout(&mut self) -> Result<()> {
        self.follow_sheet()?;
        let menu = self.shown.as_mut().and_then(Shown::menu);
        match menu.map(|(sheet, _)| (sheet.of.clone(), sheet.page)) {
            Some((of, page)) => self.renew_menu(&of, page),
            None => Ok(()),
        }
    }

    fn follow_sheet(&mut self) -> Result<()> {
        let Some(shown) = &self.shown else {
            return Ok(());
        };
        if matches!(
            shown.open,
            Open::Menu(_)
                | Open::Tray(_)
                | Open::Volume(_)
                | Open::Media(_)
                | Open::Ai(_)
                | Open::Update(_)
        ) {
            return Ok(());
        }
        let Some(item) = self.find(shown.open.key()) else {
            return self.close_flyout().map(drop);
        };
        let fresh = match (&shown.open, &item.pin) {
            (Open::Preview(_, preview), _) => {
                if item.windows.is_empty() {
                    return self.close_flyout().map(drop);
                }
                let gone = |w: &isize| !item.windows.iter().any(|i| i.handle == *w);
                if !preview.windows().any(|w| gone(&w)) {
                    return Ok(());
                }
                let preview = self.preview(item, shown.flyout.hwnd());
                Some(Open::Preview(item.key.clone(), preview))
            }
            (Open::Group(_), Some(pin)) if pin.is_group() => {
                let (name, children) = (item.name.clone(), self.children(item, pin));
                if let Some(Shown {
                    open: Open::Group(group),
                    ..
                }) = &mut self.shown
                {
                    group.refresh(name, children);
                }
                None
            }
            (Open::Stack(stack), Some(pin)) if pin.is_folder() => {
                if stack.by_name() == pin.by_name {
                    return Ok(());
                }
                let (by_name, reading) = (pin.by_name, self.read_stack(&stack.folder, pin.by_name));
                if let Some(shown) = &mut self.shown
                    && let Open::Stack(stack) = &mut shown.open
                {
                    stack.sort(by_name);
                    shown.files = Some(reading);
                }
                None
            }
            _ => return self.close_flyout().map(drop),
        };
        if let (Some(fresh), Some(shown)) = (fresh, &mut self.shown) {
            shown.open = fresh;
        }
        self.redraw()
    }

    pub(super) fn stack_read(&mut self) -> Result<()> {
        let Some(shown) = &mut self.shown else {
            return Ok(());
        };
        let (Open::Stack(stack), Some(reading)) = (&mut shown.open, &shown.files) else {
            return Ok(());
        };
        let Some(files) = reading.found.try_iter().last() else {
            return Ok(());
        };
        stack.fill(files);
        self.redraw()
    }

    pub(super) fn images_ready(&mut self) -> Result<()> {
        if self.images.take() {
            return self.redraw();
        }
        Ok(())
    }

    /// A message for the flyout's window or the name box's.
    pub(super) fn in_flyout(&mut self, hwnd: HWND, id: u32, w: usize, l: isize) -> Result<()> {
        let Some(shown) = &mut self.shown else {
            return Ok(());
        };
        if let Some(over) = shown.menu.as_mut().filter(|o| o.flyout.hwnd() == hwnd) {
            if id == WM_ACTIVATE {
                let front = front();
                if w as u16 as u32 == WA_INACTIVE && front != hwnd {
                    shown.menu = None;
                    if front != shown.flyout.hwnd() {
                        self.close_flyout()?;
                    }
                }
                return Ok(());
            }
            return match over.flyout.on(id, w, l) {
                Said::Redraw => over.flyout.draw(&over.sheet),
                Said::Act(action) => self.chosen(action),
                _ => Ok(()),
            };
        }
        let boxed = shown.name.as_ref().map(|n| n.frame);
        // One that has closed meanwhile.
        if hwnd != shown.flyout.hwnd() && Some(hwnd) != boxed {
            return Ok(());
        }
        if id == WM_ACTIVATE {
            if w as u16 as u32 != WA_INACTIVE {
                return Ok(());
            }
            // The menu of a tray icon is open. An update is offered while the user works in another program, so only
            // its own buttons close that.
            if self.menu_watched() || self.update_open() {
                return Ok(());
            }
            let front = front();
            if Some(hwnd) == boxed && front != hwnd {
                self.named(true)?;
            }
            let ours = self.shown.as_ref().is_some_and(|s| {
                s.flyout.hwnd() == front
                    || s.name.as_ref().is_some_and(|n| n.frame == front)
                    || s.menu.as_ref().is_some_and(|m| m.flyout.hwnd() == front)
            });
            if !ours {
                self.close_flyout()?;
            }
            return Ok(());
        }
        if Some(hwnd) == boxed {
            return Ok(());
        }
        let said = shown.flyout.on(id, w, l);
        if id == WM_LBUTTONDOWN && shown.flyout.can_hold() {
            set_timer(self.host, LIFT, LIFT_MS);
        }
        if matches!(said, Said::Redraw) || id == WM_LBUTTONDOWN {
            if let Some(tip) = &mut shown.tip {
                tip.hide();
            }
            match shown.flyout.tip() {
                Some(_) if id == WM_MOUSEMOVE => set_timer(self.host, TIP, TIP_MS),
                _ => stop_timer(self.host, TIP),
            }
        }
        let raw = shown.flyout.take_raw();
        if !raw.is_empty() {
            self.tray_mouse(raw)?;
            return match said {
                Said::Redraw => self.redraw(),
                _ => Ok(()),
            };
        }
        match said {
            Said::Nothing => Ok(()),
            Said::Redraw => self.redraw(),
            Said::Act(action) if matches!(shown.open, Open::Menu(_)) => self.chosen(action),
            Said::Act(action) => self.act(action),
            Said::Slide(slider, value, done) => self.slide(slider, value, done),
            Said::Wheel(slider, turns) => self.wheel(slider, turns),
            Said::Carry(x, y) => {
                if let Open::Group(group) = &mut shown.open {
                    group.carry(x, y);
                }
                self.pointed = true;
                self.redraw()
            }
            Said::PutDown => {
                self.pointed = true;
                let Open::Group(group) = &mut shown.open else {
                    return Ok(());
                };
                let key = group.key.clone();
                match group.put_down() {
                    Some((child, to)) => {
                        let Some(id) = self.pin_id(&key) else {
                            return Ok(());
                        };
                        self.change(|all| pins::move_in_group(all, &id, &child, to))
                    }
                    None => self.redraw(),
                }
            }
        }
    }

    pub(super) fn held_still(&mut self) -> Result<()> {
        stop_timer(self.host, LIFT);
        let Some(action) = self.shown.as_mut().and_then(|s| s.flyout.held()) else {
            return Ok(());
        };
        self.act(action)
    }

    pub(super) fn lift(&mut self, child: &str) -> Result<()> {
        if let Some(shown) = &mut self.shown
            && let Open::Group(group) = &mut shown.open
        {
            group.lift(child);
        }
        self.redraw()
    }

    pub(super) fn show_tip(&mut self) -> Result<()> {
        stop_timer(self.host, TIP);
        let Some(shown) = &mut self.shown else {
            return Ok(());
        };
        let Some((text, beside)) = shown.flyout.tip() else {
            return Ok(());
        };
        let tip = match &mut shown.tip {
            Some(tip) => tip,
            none => none.insert(self.dock.tip(shown.flyout.hwnd())?),
        };
        let screen = self.dock.screen;
        tip.draw(&self.painter, self.dock.look.dark, &text, screen.scale)?;
        tip.show(beside, Edge::Bottom, screen.whole, screen.scale)
    }

    // ---- its actions --------------------------------------------------------------------------------

    pub(super) fn rename(&mut self, key: &str) -> Result<()> {
        if !self.is_open(key) {
            let Some(app) = self.items.iter().position(|i| i.key == key) else {
                return Ok(());
            };
            self.unfold(app)?;
        }
        let Some(name) = self.find(key).map(|i| i.name.clone()) else {
            return Ok(());
        };
        let scale = self.dock.screen.scale;
        if let Some(shown) = &mut self.shown
            && let Open::Group(group) = &shown.open
        {
            let (owner, at) = (shown.flyout.hwnd(), shown.flyout.on_screen(group.title()));
            let size = NAME_SIZE * scale;
            shown.name = Some(NameBox::new(
                owner,
                at,
                &name,
                size,
                &self.dock.look,
                scale,
            )?);
        }
        Ok(())
    }

    /// The name box is done; its text counts unless the user pressed Esc.
    pub(super) fn named(&mut self, keep: bool) -> Result<()> {
        let Some(shown) = &mut self.shown else {
            return Ok(());
        };
        let Some(name) = shown.name.take() else {
            return Ok(());
        };
        let (text, key) = (name.text(), shown.open.key().to_string());
        std::mem::drop(name);
        if keep
            && !text.is_empty()
            && let Some(id) = self.pin_id(&key)
        {
            self.change(|all| pins::set(all, &id, "displayName", &text))?;
        }
        Ok(())
    }

    pub(super) fn child(&self, group: &str, child: &str) -> Option<(&Item, Pin)> {
        let item = self.find(group)?;
        let children = &item.pin.as_ref()?.children;
        Some((item, children.iter().find(|c| c.id == child)?.clone()))
    }

    /// Starts an app of a group, or brings its windows forward one by one.
    pub(super) fn open_child(&mut self, group: &str, child: &str) -> Result<()> {
        let Some((item, pin)) = self.child(group, child) else {
            return Ok(());
        };
        let windows = item.windows_of(&pin);
        let next = match windows.iter().position(|w| w.handle == self.front) {
            Some(now) => windows.get((now + 1) % windows.len()),
            None => windows.first(),
        };
        let next = next.map(|w| w.handle);
        self.close_flyout()?;
        match next {
            Some(window) => self.activator.activate(window),
            None => return self.launch_child(group, child, false),
        }
        Ok(())
    }

    /// The group's icon bounces for it.
    pub(super) fn launch_child(&mut self, group: &str, child: &str, elevated: bool) -> Result<()> {
        let Some((item, pin)) = self.child(group, child) else {
            return Ok(());
        };
        let (key, windows) = (item.key.clone(), item.windows.len());
        self.close_flyout()?;
        let job = self.launcher.run(Job::Pin(pin), elevated);
        self.bounce(job, key, windows);
        self.refresh()
    }

    pub(super) fn close_child(&self, group: &str, child: &str) {
        if let Some((item, pin)) = self.child(group, child) {
            for w in item.windows_of(&pin) {
                command(w.handle, SC_CLOSE);
            }
        }
    }

    /// A menu over the open flyout, below what was clicked, whatever the dock's edge.
    pub(super) fn flyout_menu(&mut self, of: Of) -> Result<()> {
        let Some(shown) = &mut self.shown else {
            return Ok(());
        };
        if let Some(tip) = &mut shown.tip {
            tip.hide();
        }
        stop_timer(self.host, TIP);
        let (owner, spot) = (shown.flyout.hwnd(), shown.flyout.spot());
        let anchor = match spot {
            Some(spot) => spot,
            None => menus::pointer()?,
        };
        let Some(sheet) = self.menu(&of, None) else {
            return Ok(());
        };
        let place = Place {
            pill: anchor,
            edge: Edge::Top,
            ..self.place(anchor)
        };
        let flyout = self.dock.flyout(place, Some(owner))?;
        if let Some(shown) = &mut self.shown {
            let over = shown.menu.insert(Over { sheet, flyout });
            over.flyout.draw(&over.sheet)?;
            self.activator.activate(over.flyout.hwnd().0 as isize);
        }
        Ok(())
    }

    /// Hands a file to whatever the user drags it to; that program decides whether to copy, move or link it.
    pub(super) fn drag_file(&mut self, path: &str) -> Result<()> {
        let Some(shown) = &self.shown else {
            return Ok(());
        };
        if let Err(e) = crate::drop::drag_out(shown.flyout.hwnd(), path) {
            log::warn(format!("dragging {path} failed: {e}"));
        }
        self.close_flyout().map(drop)
    }
}

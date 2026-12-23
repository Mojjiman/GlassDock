//! When the dock is there: it gives way to full-screen programs, slides off its edge when it should hide, and
//! changes its glass when a window lies behind it.

use super::*;
use crate::appbar::AppBar;
use crate::behind::{self, Behind};
use crate::dock::Presence;
use crate::fullscreen::{Fullscreen, HSHELL_ENTERS, HSHELL_LEAVES};
use crate::tasks::class;
use crate::window::{PICTURE, unwatch, watch_events};
use windows::Win32::UI::Accessibility::HWINEVENTHOOK;

/// How soon a change behind the dock is looked at; windows that move say so all the time.
const LOOK_MS: u32 = 100;
/// The lens comes back once windows have stayed away this long, so one dragged along the edge does not flicker.
const RELEASE: Duration = Duration::from_millis(500);
/// A starting game switches modes a few times; the dock waits that out.
const ENTER_MS: u32 = 50;
/// A program that leaves full-screen without closing or giving way tells nobody for sure.
const LEAVE_CHECK_MS: u32 = 1000;
const NEAR_MS: u32 = 100;
const SPOT_MS: u32 = 40;
/// The pointer this near (DIP) the pill is still at the dock.
const NEAR_DIP: f32 = 12.0;
/// Room for a label over the pill, which belongs to the dock too.
const LABEL_DIP: f32 = 34.0;
const SENSOR_PX: i32 = 2;
/// Explorer's window behind Alt+Tab and Win+Tab.
const SWITCHER: &str = "XamlExplorerHostIslandWindow";
/// Several messages come with one change of the screen or the colours.
const RENEW_MS: u32 = 200;

#[derive(Default)]
pub(super) struct Places {
    appbar: Option<AppBar>,
    /// While windows may come to lie behind the dock.
    hooks: Vec<HWINEVENTHOOK>,
    look_due: bool,
    behind: Behind,
    /// A window lies where the dock belongs, so a dock that hides only then may go.
    in_the_way: bool,
    /// Since when no window covers the glass any more.
    free_since: Option<Instant>,
    fullscreen: Fullscreen,
    /// A full-screen program has the screen.
    pub full: bool,
    sensor: Option<HWND>,
    slid: bool,
    keep_until: Option<Instant>,
    /// Since when the pointer rests where the hidden dock belongs.
    in_spot: Option<Instant>,
    /// The pointer is on the strip at the edge, and `REVEAL` runs or has run for it.
    on_strip: bool,
    pub win_held: bool,
    /// Files are held over the dock.
    pub files: bool,
}

/// The pill with its surroundings that count as the dock: `far` on the side of the screen's middle.
fn around(edge: Edge, pill: Rect, margin: i32, far: i32) -> Rect {
    let mut near = Rect {
        left: pill.left - margin,
        top: pill.top - margin,
        right: pill.right + margin,
        bottom: pill.bottom + margin,
    };
    match edge {
        Edge::Bottom => near.top -= far,
        Edge::Top => near.bottom += far,
        Edge::Left => near.right += far,
        Edge::Right => near.left -= far,
    }
    near
}

/// The pill and what lies between it and the screen's edge.
fn spot(edge: Edge, pill: Rect, screen: Rect) -> Rect {
    match edge {
        Edge::Bottom => Rect {
            bottom: screen.bottom,
            ..pill
        },
        Edge::Top => Rect {
            top: screen.top,
            ..pill
        },
        Edge::Left => Rect {
            left: screen.left,
            ..pill
        },
        Edge::Right => Rect {
            right: screen.right,
            ..pill
        },
    }
}

fn pointer() -> Option<POINT> {
    let mut at = POINT::default();
    // There is no pointer to ask for while the screen is locked.
    unsafe { GetCursorPos(&mut at) }.is_ok().then_some(at)
}

fn ms(ms: u32) -> Duration {
    Duration::from_millis(ms.into())
}

impl Places {
    /// A new Explorer knows nothing of the strip.
    pub fn forget_strip(&mut self) {
        if let Some(bar) = &mut self.appbar {
            bar.forget();
        }
    }

    pub fn let_go(&mut self) {
        self.appbar = None;
    }
}

impl App {
    /// Keeps the screen's edge free and hides the dock if it should. Also after settings or the screen changed.
    pub(super) fn settle_place(&mut self) -> Result<()> {
        let hides = self.store.now.auto_hide.enabled;
        let (screen, edge) = (self.dock.screen.whole, self.dock.metrics.edge);
        if self.alone {
            let view = self.dock.view();
            let bar = self.places.appbar.get_or_insert_with(|| AppBar::new(view));
            // A dock that hides lies over the windows instead.
            if self.store.now.reserve_space && !hides {
                bar.reserve(screen, edge, self.dock.reserved());
                bar.moved();
            } else {
                bar.release();
            }
            self.tell_place();
        }
        if hides {
            if !self.places.slid {
                self.keep(self.store.now.auto_hide.hide_ms);
            }
        } else {
            self.places.slid = false;
        }
        self.settle_presence()?;
        self.look(true)
    }

    /// Full-screen programs and the hiding decide together.
    fn settle_presence(&mut self) -> Result<()> {
        let hides = self.store.now.auto_hide;
        let gone = self.places.full && self.store.now.hide_in_fullscreen;
        let to = match (gone, self.places.slid) {
            (true, _) => Presence::Gone,
            (false, true) => Presence::Slid,
            (false, false) => Presence::Shown,
        };
        let changes = self.dock.presence != to;
        if let Some(wait) = self.dock.set_presence(to)? {
            set_timer(self.host, SLID, wait);
        }
        let timer = |host, id, on: bool, ms| {
            if on {
                set_timer(host, id, ms)
            } else {
                stop_timer(host, id)
            }
        };
        let shown = to == Presence::Shown;
        timer(self.host, NEAR, hides.enabled && shown, NEAR_MS);
        let slid = to == Presence::Slid;
        // Where a window lies, the pointer is there for the window.
        let waits = slid && hides.on_dock_area && !hides.only_covered;
        timer(self.host, SPOT, waits, SPOT_MS);
        if !slid {
            stop_timer(self.host, REVEAL);
            self.places.in_spot = None;
            self.places.on_strip = false;
        }
        self.settle_sensor(slid)?;
        self.settle_pause();
        self.watch_behind();
        if changes && shown {
            self.pointed = true;
            return self.look(true);
        }
        Ok(())
    }

    /// The strip at the screen's edge that brings the hidden dock back.
    fn settle_sensor(&mut self, on: bool) -> Result<()> {
        let sensor = match self.places.sensor {
            Some(sensor) => sensor,
            None if !on => return Ok(()),
            None => {
                let sensor = window::create(Role::Sensor, "GlassDock Edge", PICTURE, None)?;
                if let Err(e) = crate::drop::accept(sensor) {
                    log::warn(format!("files do not bring the hidden dock back: {e}"));
                }
                *self.places.sensor.insert(sensor)
            }
        };
        if !on {
            let _ = unsafe { ShowWindow(sensor, SW_HIDE) };
            return Ok(());
        }
        let at = self.sensor_at();
        let (w, h) = (at.width(), at.height());
        let flags = SWP_NOACTIVATE | SWP_SHOWWINDOW;
        unsafe { SetWindowPos(sensor, HWND_TOPMOST, at.left, at.top, w, h, flags) }
    }

    fn sensor_at(&self) -> Rect {
        let edge = self.dock.metrics.edge;
        edge.strip(self.dock.screen.whole, SENSOR_PX)
    }

    // ---- what lies behind ---------------------------------------------------------------------------

    fn wants_band(&self) -> bool {
        let s = &self.store.now;
        s.fill_band && s.reserve_space && !s.auto_hide.enabled
    }

    /// The dock stays until a window needs its place.
    fn dodges(&self) -> bool {
        let hides = self.store.now.auto_hide;
        hides.enabled && hides.only_covered
    }

    /// Every window on the desktop tells when it moves, so nobody listens while it does not matter.
    fn watch_behind(&mut self) {
        let shown = self.dock.presence == Presence::Shown;
        let dodges = self.dodges() && self.dock.presence != Presence::Gone;
        let glass = shown && (self.dock.look.lens || self.wants_band());
        let wanted = self.running && (glass || dodges);
        let hooks = &mut self.places.hooks;
        if wanted && hooks.is_empty() {
            let events = [
                (EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE),
                (EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE),
                (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
            ];
            hooks.extend(events.iter().filter_map(|e| watch_events(e.0, e.1)));
        } else if !wanted {
            hooks.drain(..).for_each(unwatch);
        }
    }

    pub(super) fn look_soon(&mut self) {
        if !self.places.hooks.is_empty() && !std::mem::replace(&mut self.places.look_due, true) {
            set_timer(self.host, LOOK, LOOK_MS);
        }
    }

    /// Looks behind the dock. `at_once` brings the lens back without waiting.
    pub(super) fn look(&mut self, at_once: bool) -> Result<()> {
        self.places.look_due = false;
        stop_timer(self.host, LOOK);
        let dodges = self.dodges();
        let seen = match self.dock.presence {
            Presence::Shown => true,
            Presence::Slid => dodges,
            Presence::Gone => false,
        };
        if !self.running || !seen {
            return self.dock.set_band(false);
        }
        let now = behind::look(self.dock.pill(), self.dock.screen.monitor);
        // Start, the search and Alt+Tab lie over the dock's place too, but nobody needs it for them.
        let passing = || {
            let front = front();
            crate::activate::is_launcher(front) || class(front) == SWITCHER
        };
        self.places.in_the_way = dodges && now.covered && !passing();
        if self.dock.presence == Presence::Slid {
            if self.places.in_the_way {
                self.places.free_since = None;
            } else if !self.waits_until_free() {
                self.places.slid = false;
                return self.settle_presence();
            }
            return Ok(());
        }
        let band = now.maximized && self.wants_band();
        if band != self.places.behind.maximized || band {
            self.dock.set_band(band)?;
        }
        // Over the band the lens would show the sharp wallpaper like a hole.
        let covered = now.covered || band;
        if now.covered {
            self.places.free_since = None;
        } else if self.places.behind.covered && !at_once && self.waits_until_free() {
            self.places.behind.maximized = band;
            return Ok(());
        }
        self.places.behind = Behind {
            covered: now.covered,
            maximized: band,
        };
        if self.dock.look.lens
            && let Some(wait) = self.dock.set_clear(!covered)?
        {
            set_timer(self.host, GLASS, wait);
        }
        Ok(())
    }

    /// Nothing lies behind the dock, but not for long enough yet; it is looked at again in time.
    fn waits_until_free(&mut self) -> bool {
        let since = *self.places.free_since.get_or_insert_with(Instant::now);
        let Some(rest) = RELEASE.checked_sub(since.elapsed()) else {
            self.places.free_since = None;
            return false;
        };
        self.places.look_due = true;
        set_timer(self.host, LOOK, rest.as_millis() as u32 + 1);
        true
    }

    // ---- full-screen programs -----------------------------------------------------------------------

    pub(super) fn shell_said(&mut self, code: u32, window: isize) -> Result<()> {
        match code {
            HSHELL_ENTERS => self.places.fullscreen.named(window, true),
            HSHELL_LEAVES => self.places.fullscreen.named(window, false),
            _ => return Ok(()),
        }
        self.check_full_soon()
    }

    /// Something may have gone full-screen, which waits a little, or left it, which shows the dock at once.
    pub(super) fn check_full_soon(&mut self) -> Result<()> {
        if self.places.full {
            return self.check_full();
        }
        set_timer(self.host, FULL, ENTER_MS);
        Ok(())
    }

    pub(super) fn check_full(&mut self) -> Result<()> {
        stop_timer(self.host, FULL);
        // What a press closes can bring the game behind it to the front; a dock that hid then would lose the click.
        let held = self.press.is_some() || self.drag.is_some();
        let in_use = held || (self.shown.is_some() && !self.update_open());
        let screen = self.dock.screen;
        let full = self
            .places
            .fullscreen
            .check(screen.monitor, screen.whole, in_use);
        if full {
            set_timer(self.host, FULL, LEAVE_CHECK_MS);
        }
        if std::mem::replace(&mut self.places.full, full) == full {
            // Also after a flyout has closed, which may have been in the way.
            return self.offer_update();
        }
        if full {
            self.withdraw_update()?;
        }
        log::info(if full {
            "a full-screen program has the dock's screen"
        } else {
            "the dock's screen is free again"
        });
        if self.store.now.hide_in_fullscreen {
            self.pause_hook(full);
        }
        self.settle_presence()?;
        // Win was pressed in the game, where nobody listened for it.
        if !full && crate::activate::is_launcher(front()) {
            self.reveal(self.store.now.auto_hide.win_key_ms)?;
        }
        self.offer_update()
    }

    // ---- hiding -------------------------------------------------------------------------------------

    fn keep(&mut self, time: u32) {
        let until = Instant::now() + ms(time);
        self.places.keep_until = self.places.keep_until.max(Some(until));
    }

    /// A menu or flyout has closed; the dock stays as if the pointer had just left it.
    pub(super) fn keep_after_use(&mut self) {
        self.keep(self.store.now.auto_hide.hide_ms);
    }

    /// Brings a hidden dock out for at least this long.
    pub(super) fn reveal(&mut self, time: u32) -> Result<()> {
        if !self.store.now.auto_hide.enabled || self.dock.presence == Presence::Gone {
            return Ok(());
        }
        self.keep(time);
        self.places.slid = false;
        self.settle_presence()
    }

    /// The Win key went down or up.
    pub(super) fn win_key(&mut self, down: bool) -> Result<()> {
        let hides = self.store.now.auto_hide;
        if !hides.enabled || !hides.on_win_key {
            return Ok(());
        }
        self.places.win_held = down;
        if down {
            return self.reveal(hides.win_key_ms);
        }
        self.keep(hides.win_key_ms);
        Ok(())
    }

    /// A shown dock looks whether anybody still needs it.
    pub(super) fn check_near(&mut self) -> Result<()> {
        // Win+L and the like swallow the key's release.
        let pressed = |key: VIRTUAL_KEY| unsafe { GetAsyncKeyState(key.0 as i32) } < 0;
        self.places.win_held &= pressed(VK_LWIN) || pressed(VK_RWIN);
        let (m, scale) = (&self.dock.metrics, self.dock.screen.scale);
        let margin = (NEAR_DIP * scale) as i32;
        let far = (m.headroom().max(LABEL_DIP) * scale) as i32;
        let near = around(m.edge, self.dock.pill(), margin, far);
        let busy = (self.dodges() && !self.places.in_the_way)
            || self.places.win_held
            || self.places.files
            || self.shown.is_some()
            || self.focused()
            || self.drag.is_some()
            || self.press.is_some()
            || pointer().is_some_and(|p| near.contains(p.x, p.y));
        if busy {
            self.keep(self.store.now.auto_hide.hide_ms);
        } else if self.places.keep_until.is_none_or(|t| Instant::now() >= t) {
            self.places.slid = true;
            return self.settle_presence();
        }
        Ok(())
    }

    /// The pointer rests where the hidden dock belongs. Nothing lies there that could tell, as it would take the
    /// clicks meant for the window below.
    pub(super) fn check_spot(&mut self) -> Result<()> {
        let hides = self.store.now.auto_hide;
        let spot = spot(
            self.dock.metrics.edge,
            self.dock.pill(),
            self.dock.screen.whole,
        );
        if !pointer().is_some_and(|p| spot.contains(p.x, p.y)) {
            self.places.in_spot = None;
            return Ok(());
        }
        // A pointer that only crosses the place does not pull the dock out.
        let since = *self.places.in_spot.get_or_insert_with(Instant::now);
        if since.elapsed() >= ms(hides.dock_area_ms) {
            return self.reveal(hides.hide_ms);
        }
        Ok(())
    }

    pub(super) fn at_edge(&mut self, id: u32) {
        match id {
            WM_MOUSEMOVE if !self.places.on_strip => {
                self.places.on_strip = true;
                set_timer(self.host, REVEAL, self.store.now.auto_hide.reveal_ms);
            }
            WM_MOUSELEAVE => {
                self.places.on_strip = false;
                stop_timer(self.host, REVEAL);
            }
            _ => {}
        }
    }

    /// The pointer has waited at the edge.
    pub(super) fn waited_at_edge(&mut self) -> Result<()> {
        stop_timer(self.host, REVEAL);
        let edge = self.sensor_at();
        if pointer().is_some_and(|p| edge.contains(p.x, p.y)) {
            return self.reveal(self.store.now.auto_hide.hide_ms);
        }
        Ok(())
    }

    /// Files held over the hidden dock's edge bring it out. True if it was hidden.
    pub(super) fn files_at_edge(&mut self) -> Result<bool> {
        let hidden = self.dock.presence == Presence::Slid;
        if hidden {
            self.reveal(self.store.now.auto_hide.hide_ms)?;
        }
        Ok(hidden)
    }

    // ---- the screen ---------------------------------------------------------------------------------

    pub(super) fn renew_soon(&self) {
        set_timer(self.host, RENEW, RENEW_MS);
    }

    /// The screen, its wallpaper or Windows' colours changed.
    pub(super) fn renew(&mut self) -> Result<()> {
        stop_timer(self.host, RENEW);
        if self.dock.outdated(&self.store.now)? {
            self.close_flyout()?;
            self.dock.forget_wallpaper();
            self.dock.rebuild(&self.store.now, &self.items)?;
            self.show_badges()?;
        } else {
            self.dock.load_wallpaper()?;
        }
        // The form of the date and time may be another one.
        self.dock.tick_clock(&self.store.now, &self.items)?;
        self.settle_place()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PILL: Rect = Rect {
        left: 100,
        top: 900,
        right: 500,
        bottom: 1000,
    };

    #[test]
    fn the_dock_owns_more_room_towards_the_middle_of_the_screen() {
        let near = around(Edge::Bottom, PILL, 10, 50);
        assert!(near.contains(95, 850) && !near.contains(95, 830));
        assert!(near.contains(300, 1005) && !near.contains(300, 1015));
        let near = around(Edge::Left, PILL, 10, 50);
        assert!(near.contains(555, 950) && !near.contains(85, 950));
    }

    #[test]
    fn the_hidden_dock_waits_between_its_place_and_the_edge() {
        let screen = Rect::sized(1920, 1080);
        let spot = spot(Edge::Bottom, PILL, screen);
        assert!(spot.contains(300, 1079) && spot.contains(300, 900));
        assert!(!spot.contains(300, 899) && !spot.contains(50, 1079));
    }
}

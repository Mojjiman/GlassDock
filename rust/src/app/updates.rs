//! Offers a newer release and installs it when the user says so, and opens the settings window, which shows both.

use super::sheets::Open;
use super::*;
use crate::flyout::{LINK_GAP, MUTED, Sheet, Touch, Ui};
use crate::pages::UpdateCard;
use crate::paint::{Area, Painter, Text, Wrap, bold, plain};
use crate::settings_window::{Ask, News, SettingsWindow};
use crate::update::{self, PUBLISHED, Release, Version};
use crate::window::{SETTINGS_ASKED, UPDATE_NEWS};
use std::sync::mpsc::{Receiver, Sender, channel};

/// The computer has enough to do right after logon.
const FIRST_CHECK_MS: u32 = 60_000;
const CHECK_MS: u32 = 6 * 60 * 60 * 1000;
/// Right after an update the old watchdog may still run the old program.
const CLEAN_UP_MS: u32 = 15_000;

/// What the threads tell.
enum Heard {
    Checked {
        by_hand: bool,
        found: std::result::Result<Option<Release>, String>,
    },
    Percent(u32),
    Installed(std::result::Result<(), String>),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Stage {
    #[default]
    Idle,
    Checking,
    Loading(u32),
}

pub(super) struct Updates {
    found: Option<Release>,
    stage: Stage,
    /// What came of the last thing the user asked for, for the settings window.
    note: Option<&'static str>,
    /// Installing went wrong.
    failed: bool,
    offered: Option<Version>,
    tell: Sender<Heard>,
    heard: Receiver<Heard>,
}

impl Default for Updates {
    fn default() -> Self {
        let (tell, heard) = channel();
        Self {
            found: None,
            stage: Stage::default(),
            note: None,
            failed: false,
            offered: None,
            tell,
            heard,
        }
    }
}

impl Updates {
    fn card(&self) -> UpdateCard {
        let now = format!("지금 버전 {}", Version::current());
        let text = match (self.stage, &self.found) {
            (Stage::Checking, _) => "확인하는 중…".into(),
            (Stage::Loading(percent), _) => format!("내려받는 중… {percent}%"),
            _ if self.failed => "업데이트하지 못했어요. 잠시 뒤 다시 해 보세요. 계속 안 되면 고급 페이지에서 문제 보고 파일을 만들어 보내 주세요.".into(),
            (_, Some(release)) => {
                let only = if PUBLISHED {
                    ""
                } else {
                    " (개발 빌드라 설치는 안 돼요)"
                };
                format!("{now} · 새 버전 {}가 나왔어요{only}", release.version)
            }
            _ => match self.note {
                Some(note) => format!("{now} · {note}"),
                None => now,
            },
        };
        UpdateCard {
            text,
            button: if self.found.is_some() && PUBLISHED {
                "지금 업데이트"
            } else {
                "업데이트 확인"
            },
            busy: self.stage != Stage::Idle,
        }
    }

    fn sheet(&self, release: &Release) -> UpdateSheet {
        let now = Version::current();
        let text = match self.stage {
            Stage::Loading(percent) => format!("받는 중… {percent}%"),
            _ if self.failed => "업데이트하지 못했어요. 잠시 뒤 다시 해 보거나, 변경 내용 페이지에서 zip을 받아 주세요.".into(),
            _ => format!("새 버전이 나왔어요. 지금은 {now}이에요. 업데이트하면 도크가 잠깐 꺼졌다 다시 켜져요."),
        };
        UpdateSheet {
            title: format!("GlassDock {} 업데이트", release.version),
            text,
            busy: matches!(self.stage, Stage::Loading(_)),
        }
    }
}

// ---- what opens from the update button ------------------------------------------------------------------

const WIDTH: f32 = 320.0;
/// Left, top, right, bottom.
const MARGIN: (f32, f32, f32, f32) = (16.0, 14.0, 12.0, 12.0);
const TITLE_GAP: f32 = 4.0;
const LINKS_GAP: f32 = 12.0;
const LINKS: f32 = 24.0;

/// Offers the release once per version: install it now, see what changed, or later.
pub struct UpdateSheet {
    title: String,
    text: String,
    busy: bool,
}

impl UpdateSheet {
    fn texts(&self, painter: &Painter) -> Result<(Text, Text)> {
        Ok((
            painter.line(&self.title, bold(15.0))?,
            painter.text(&self.text, plain(12.0), WIDTH, Wrap::Lines)?,
        ))
    }
}

impl Sheet for UpdateSheet {
    fn size(&self, painter: &Painter) -> Result<(f32, f32)> {
        let (title, text) = self.texts(painter)?;
        let (left, top, right, bottom) = MARGIN;
        let inner = title.height + TITLE_GAP + text.height + LINKS_GAP + LINKS;
        Ok((left + WIDTH + right, top + inner + bottom))
    }

    fn paint(&self, ui: &Ui) -> Result<()> {
        let (title, text) = self.texts(ui.painter)?;
        let (x, mut y) = (MARGIN.0, MARGIN.1);
        ui.page.text(&title, x, y, ui.look.text)?;
        y += title.height + TITLE_GAP;
        ui.page.text(&text, x, y, ui.ink(MUTED))?;
        y += text.height + LINKS_GAP;

        let middle = y + LINKS / 2.0;
        let click = |action| (!self.busy).then(|| Touch::click(action));
        let right = x + WIDTH;
        let now = click(Action::Update).filter(|_| PUBLISHED);
        let left = ui.link(right, middle, "지금 업데이트", true, now)?;
        if !PUBLISHED {
            let tip = Touch::default().tip("개발 빌드에서는 설치할 수 없어요");
            ui.touch(Area::new(left, y, right - left, LINKS), tip);
        }
        let later = click(Action::CloseFlyout);
        let left = ui.link(left - LINK_GAP, middle, "나중에", false, later)?;
        let changes = click(Action::Changes);
        ui.link(left - LINK_GAP, middle, "변경 내용", false, changes)?;
        Ok(())
    }
}

// ---- the dock's part ------------------------------------------------------------------------------------

impl App {
    pub(super) fn start_updates(&self) {
        if !update::clean_up() {
            set_timer(self.host, CLEAN_UP, CLEAN_UP_MS);
        }
        set_timer(self.host, UPDATE, FIRST_CHECK_MS);
    }

    pub(super) fn tick_updates(&mut self, timer: usize) {
        if timer == CLEAN_UP {
            stop_timer(self.host, CLEAN_UP);
            update::clean_up();
            return;
        }
        set_timer(self.host, UPDATE, CHECK_MS);
        if self.store.now.check_for_updates {
            self.check_update(false);
        }
    }

    /// A newer release that the user has not skipped; the dock shows its button while there is one.
    pub(super) fn pending(&self) -> Option<&Release> {
        let skipped = self.store.now.skipped_update.as_deref();
        let found = self.updates.found.as_ref();
        found.filter(|r| Some(r.version.to_string().as_str()) != skipped)
    }

    fn check_update(&mut self, by_hand: bool) {
        if self.updates.stage != Stage::Idle {
            return;
        }
        self.updates.stage = Stage::Checking;
        let tell = self.updates.tell.clone();
        let call = window::caller(self.host, UPDATE_NEWS);
        std::thread::spawn(move || {
            let found = update::check();
            if tell.send(Heard::Checked { by_hand, found }).is_ok() {
                call();
            }
        });
    }

    fn install_update(&mut self) {
        let Some(release) = self.updates.found.clone() else {
            return;
        };
        if !PUBLISHED || self.updates.stage != Stage::Idle {
            return;
        }
        self.updates.stage = Stage::Loading(0);
        self.updates.failed = false;
        let tell = self.updates.tell.clone();
        let call = window::caller(self.host, UPDATE_NEWS);
        std::thread::spawn(move || {
            let say = |heard| {
                if tell.send(heard).is_ok() {
                    call();
                }
            };
            let mut last = 0;
            let done = update::install(&release, |share| {
                let percent = (share * 100.0).round() as u32;
                if std::mem::replace(&mut last, percent) != percent {
                    say(Heard::Percent(percent));
                }
            });
            say(Heard::Installed(done));
        });
    }

    /// News from the threads.
    pub(super) fn update_news(&mut self) -> Result<()> {
        while let Ok(heard) = self.updates.heard.try_recv() {
            let updates = &mut self.updates;
            match heard {
                Heard::Percent(percent) => {
                    updates.stage = Stage::Loading(percent);
                    continue;
                }
                Heard::Checked { by_hand, found } => {
                    updates.note = match &found {
                        Ok(None) if by_hand => Some("최신 버전이에요"),
                        Err(_) if by_hand => {
                            Some("새 버전을 확인하지 못했어요. 잠시 뒤 다시 해 보세요.")
                        }
                        _ => None,
                    };
                    match found {
                        Ok(found) => {
                            if updates.found != found {
                                updates.failed = false;
                            }
                            updates.found = found;
                        }
                        // Without a connection there is nothing to tell.
                        Err(e) => log::warn(format!("looking for updates failed: {e}")),
                    }
                }
                Heard::Installed(Ok(())) => {
                    log::info("the new version takes over");
                    unsafe { PostQuitMessage(0) };
                    return Ok(());
                }
                Heard::Installed(Err(e)) => {
                    log::error(format!("the update failed: {e}"));
                    updates.failed = true;
                }
            }
            updates.stage = Stage::Idle;
            self.refresh()?;
        }
        self.show_update()?;
        self.offer_update()
    }

    /// The flyout and the settings window follow.
    fn show_update(&mut self) -> Result<()> {
        self.tell_settings(|app| News::Update(app.updates.card()));
        if !self.update_open() {
            return Ok(());
        }
        let Some(sheet) = self.pending().map(|r| self.updates.sheet(r)) else {
            return self.close_flyout().map(drop);
        };
        if let Some(shown) = &mut self.shown {
            shown.open = Open::Update(sheet);
        }
        self.redraw()
    }

    pub(super) fn update_open(&self) -> bool {
        let open = self.shown.as_ref().map(|s| &s.open);
        matches!(open, Some(Open::Update(_)))
    }

    fn open_update(&mut self) -> Result<()> {
        let Some(sheet) = self.pending().map(|r| self.updates.sheet(r)) else {
            return Ok(());
        };
        self.put_up(self.dock.pill(), |_, _| (Open::Update(sheet), None))
    }

    pub(super) fn toggle_update(&mut self) -> Result<()> {
        if self.update_open() {
            return self.close_flyout().map(drop);
        }
        self.open_update()
    }

    /// Shows the flyout by itself, once per version, but never over a game or anything else the user has open.
    pub(super) fn offer_update(&mut self) -> Result<()> {
        let Some(version) = self.pending().map(|r| r.version) else {
            return Ok(());
        };
        let busy = self.places.full
            || self.shown.is_some()
            || self.press.is_some()
            || self.focused()
            // Opening a flyout would close Start or search.
            || crate::activate::is_launcher(front());
        if !self.running || busy || self.updates.offered == Some(version) {
            return Ok(());
        }
        log::info(format!("offering {version}"));
        self.updates.offered = Some(version);
        self.reveal(self.store.now.auto_hide.win_key_ms)?;
        self.open_update()
    }

    /// It stays until it is answered, so it would lie over a game; it comes back afterwards.
    pub(super) fn withdraw_update(&mut self) -> Result<()> {
        if self.update_open() {
            self.close_flyout()?;
            self.updates.offered = None;
        }
        Ok(())
    }

    pub(super) fn update_menu(&self) -> Vec<Entry<Action>> {
        let mut menu = Vec::new();
        if PUBLISHED {
            menu.push(Entry::new("지금 업데이트", Action::Update));
        }
        menu.push(Entry::new("변경 내용 보기", Action::Changes));
        menu.push(Entry::new("이 버전 건너뛰기", Action::SkipUpdate));
        menu
    }

    /// Installs, with the flyout showing how far it is.
    pub(super) fn update_now(&mut self) -> Result<()> {
        if !self.update_open() {
            self.open_update()?;
        }
        self.install_update();
        self.show_update()
    }

    pub(super) fn show_changes(&mut self) {
        if let Some(page) = self.pending().map(|r| r.page.clone()) {
            self.launcher.run(Job::Open(page), false);
        }
    }

    pub(super) fn skip_update(&mut self) -> Result<()> {
        if let Some(version) = self.pending().map(|r| r.version.to_string()) {
            self.change(|all| all.set("general.skippedUpdate", version))?;
        }
        Ok(())
    }

    /// A made-up release, for checks.
    pub(super) fn sample_update(&mut self) -> Option<Open> {
        let release = self.updates.found.insert(Release::sample()).clone();
        Some(Open::Update(self.updates.sheet(&release)))
    }

    // ---- the settings window ------------------------------------------------------------------------

    pub(super) fn open_settings(&mut self) {
        if let Some((window, _)) = &self.settings_window
            && unsafe { IsWindow(HWND(window.hwnd() as _)) }.as_bool()
        {
            return self.activator.activate(window.hwnd());
        }
        let (ask, asks) = channel();
        let call = window::caller(self.host, SETTINGS_ASKED);
        let (settings, card) = (self.store.now.clone(), self.updates.card());
        match SettingsWindow::open(settings, card, ask, call) {
            Some(window) => {
                self.activator.activate(window.hwnd());
                self.settings_window = Some((window, asks));
            }
            None => log::error("the settings window did not open"),
        }
    }

    /// Only while the window is open is there anybody to tell.
    pub(super) fn tell_settings(&self, news: impl FnOnce(&Self) -> News) {
        if let Some((window, _)) = &self.settings_window {
            window.tell(news(self));
        }
    }

    pub(super) fn settings_asked(&mut self) -> Result<()> {
        while let Some((_, asks)) = &self.settings_window
            && let Ok(ask) = asks.try_recv()
        {
            match ask {
                Ask::Set(path, value) => self.change(|all| all.set(path, value))?,
                Ask::Widget(kind, true) => self.change(|all| pins::add_widget(all, kind))?,
                Ask::Widget(kind, false) => self.change(|all| pins::remove_tile(all, kind))?,
                Ask::Update => {
                    if PUBLISHED && self.updates.found.is_some() {
                        self.install_update();
                    } else {
                        self.check_update(true);
                    }
                    self.show_update()?;
                }
                Ask::Open(path) => drop(self.launcher.run(Job::Open(path), false)),
                Ask::Locate(path) => drop(self.launcher.run(Job::Locate(path), false)),
                Ask::Quit => unsafe { PostQuitMessage(0) },
                Ask::Closed => self.settings_window = None,
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_card_says_what_happens() {
        let mut updates = Updates::default();
        let now = format!("지금 버전 {}", Version::current());
        assert_eq!(updates.card().text, now);
        updates.note = Some("최신 버전이에요");
        assert_eq!(updates.card().text, format!("{now} · 최신 버전이에요"));
        updates.stage = Stage::Checking;
        assert!(updates.card().busy);
        updates.stage = Stage::Idle;
        updates.found = Some(Release::sample());
        assert!(updates.card().text.contains("새 버전 9.9.9가 나왔어요"));
        updates.stage = Stage::Loading(40);
        assert!(updates.card().text.ends_with("40%"));
        updates.stage = Stage::Idle;
        updates.failed = true;
        assert!(updates.card().text.starts_with("업데이트하지 못했어요"));
    }
}

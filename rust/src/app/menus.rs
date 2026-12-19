//! What opens on a right click: menus, drawn like every other flyout. One stays open while what it
//! says is switched, and shows how things are then.

use super::sheets::Open;
use super::*;
use crate::flyout::{FAINT, MUTED, PILL, SCROLL_GUTTER, Sheet, Touch, Ui};
use crate::paint::{Area, bold, icons, plain};
use crate::shell::Picture;
use crate::update::Version;
use crate::widgets::{MUTE, NEXT, PAUSE, PLAY, PREVIOUS};
use crate::{ai, shell};

const WIDTH: f32 = 284.0;
/// Around the rows, whose own corners then follow those of the glass.
const PADDING: f32 = 6.0;
const INNER: f32 = WIDTH - 2.0 * PADDING;
/// Above it, itself and below it.
const HEAD: (f32, f32, f32) = (6.0, 32.0, 5.0);
const HEAD_GAP: f32 = 10.0;
const TITLE: f32 = 14.0;
const SUB: f32 = 12.0;
const ROW: f32 = 34.0;
const ROW_RADIUS: f32 = 8.0;
const ROW_PADDING: f32 = 10.0;
const ROW_GLYPH: f32 = 16.0;
const ROW_ICON: f32 = 18.0;
const ROW_TEXT: f32 = 13.5;
/// Where the text starts.
const ROW_INDENT: f32 = 37.0;
/// Room for a mark at the end, and for a switch.
const ROW_END: f32 = 32.0;
const ROW_SWITCH: f32 = 34.0;
const ROW_HOVER: u8 = 0x1C;
/// More rows than this scroll.
const ROWS_MOST: usize = 9;
/// The room with a line between two groups of rows.
const LINE: f32 = 11.0;
const DISABLED: u8 = 0x60;
const OFF_OPACITY: f32 = 0.42;
/// In dark and in light.
const DANGER: (Color, Color) = (rgb(0xFF, 0x7A, 0x7F), rgb(0xC4, 0x2B, 0x1C));
const EDGE: (f32, f32) = (28.0, 20.0);
const EDGE_RADIUS: f32 = 5.0;
const EDGE_GAP: f32 = 4.0;
/// The dock in the picture of a screen: its length, its thickness and how far it is from the edge.
const EDGE_DOCK: (f32, f32, f32) = (12.0, 2.5, 3.5);

const BACK: &str = "\u{E72B}";
const FORWARD: &str = "\u{E76C}";
const CHECK: &str = "\u{E73E}";
const SETTINGS: &str = "\u{E713}";
const OPEN: &str = "\u{E8A7}";
const FOLDER: &str = "\u{E8B7}";
const CLOSE: &str = "\u{E711}";
const NEW_WINDOW: &str = "\u{E78B}";
const ADMIN: &str = "\u{E7EF}";
const PIN: &str = "\u{E718}";
const UNPIN: &str = "\u{E77A}";
const PLACE: &str = "\u{E838}";
const RENAME: &str = "\u{E8AC}";
const UNGROUP: &str = "\u{E8C6}";
const REMOVE: &str = "\u{E738}";
const ADD: &str = "\u{E710}";
const TILES: &str = "\u{E8A9}";
const SORT: &str = "\u{E8CB}";
const DOWNLOAD: &str = "\u{E896}";
const HIDE: &str = "\u{ED1A}";

/// The built-in tiles that can be hidden, with their names and glyphs.
const SYSTEM_TILES: [(&str, &str, &str); 6] = [
    ("start", "시작 버튼", "\u{E71D}"),
    ("tray", "숨겨진 아이콘", "\u{E70E}"),
    ("quickSettings", "빠른 설정", "\u{E9E9}"),
    ("clock", "시계", "\u{E823}"),
    ("notifications", "알림", "\u{EA8F}"),
    ("showDesktop", "바탕 화면 보기", "\u{E7F4}"),
];

const EDGES: [(Edge, &str); 4] = [
    (Edge::Bottom, "아래"),
    (Edge::Left, "왼쪽"),
    (Edge::Top, "위"),
    (Edge::Right, "오른쪽"),
];

const LOCKED: &str = "도크가 잠겨 있어요. 잠금을 풀면 바꿀 수 있어요.";

/// What a menu belongs to; texts are the keys and ids that actions take.
#[derive(Clone, Debug)]
pub enum Of {
    Dock,
    App(String),
    /// A built-in tile.
    Tile(String),
    Widget(Widget, String),
    Update,
    Group(String),
    /// An app of a group.
    Child(String, String),
    File(String),
}

/// What opens inside a menu.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Page {
    Widgets,
    Tiles,
    Folders,
    Order,
}

impl Page {
    fn title(self) -> &'static str {
        match self {
            Self::Widgets => "위젯 추가",
            Self::Tiles => "기본 칸 표시",
            Self::Folders => "폴더 고정",
            Self::Order => "정렬",
        }
    }

    fn entry(self, glyph: &'static str) -> Entry {
        Entry::new(glyph, self.title(), Action::MenuPage(Some(self)))
    }
}

enum Mark {
    Glyph(&'static str),
    Picture(Picture),
}

struct Item {
    mark: Mark,
    label: String,
    action: Action,
    /// It is switched on, or chosen.
    on: bool,
    /// It shows a switch.
    switch: bool,
    works: bool,
    danger: bool,
}

enum Entry {
    Item(Item),
    /// Between two groups of rows.
    Line,
    /// The dock's place.
    Edges(Edge),
    Note(&'static str),
}

impl Item {
    fn new(mark: Mark, label: impl Into<String>, action: Action) -> Self {
        Self {
            mark,
            label: label.into(),
            action,
            on: false,
            switch: false,
            works: true,
            danger: false,
        }
    }
}

impl Entry {
    fn new(glyph: &'static str, label: impl Into<String>, action: Action) -> Self {
        Self::Item(Item::new(Mark::Glyph(glyph), label, action))
    }

    fn picture(picture: Picture, label: impl Into<String>, action: Action) -> Self {
        Self::Item(Item::new(Mark::Picture(picture), label, action))
    }

    fn switch(glyph: &'static str, label: &str, action: Action, on: bool) -> Self {
        Self::new(glyph, label, action).with(|item| (item.on, item.switch) = (on, true))
    }

    fn with(mut self, change: impl FnOnce(&mut Item)) -> Self {
        if let Self::Item(item) = &mut self {
            change(item);
        }
        self
    }
}

struct Head {
    mark: Mark,
    title: String,
    sub: String,
    /// With the button for the settings.
    settings: bool,
}

impl Head {
    fn new(mark: Mark, title: impl Into<String>, sub: impl Into<String>) -> Self {
        Self {
            mark,
            title: title.into(),
            sub: sub.into(),
            settings: false,
        }
    }
}

type Menu = (Head, Vec<Entry>);

pub struct MenuSheet {
    pub of: Of,
    pub page: Option<Page>,
    head: Head,
    entries: Vec<Entry>,
    images: Rc<Images>,
    scale: f32,
}

impl MenuSheet {
    /// The rows between two lines.
    fn groups(&self) -> impl Iterator<Item = &[Entry]> {
        let groups = self.entries.split(|e| matches!(e, Entry::Line));
        groups.filter(|rows| !rows.is_empty())
    }

    fn paint_head(&self, ui: &Ui) -> Result<()> {
        let x = PADDING + ROW_PADDING;
        let wide = INNER - 2.0 * ROW_PADDING;
        let row = Area::new(x, PADDING + HEAD.0, wide, HEAD.1);
        let mark = Area { w: row.h, ..row };
        let x = mark.right() + HEAD_GAP;
        if let Some(page) = self.page {
            // In line with the rows' glyphs and names.
            let glyph = Area {
                w: ROW_GLYPH,
                ..row
            };
            let touch = Touch::click(Action::MenuPage(None)).tip("뒤로");
            ui.round_button(glyph.middle(28.0, 28.0), BACK, 13.0, false, touch)?;
            let x = PADDING + ROW_INDENT;
            let title = Area::new(x, row.y, row.right() - x, row.h);
            ui.label(page.title(), bold(TITLE), title, ui.look.text)?;
            return Ok(());
        }
        match &self.head.mark {
            Mark::Glyph(glyph) => ui.badge(mark, glyph)?,
            Mark::Picture(picture) => {
                if let Some(icon) = self.images.get(picture, mark.h * self.scale) {
                    ui.page.image(&icon, mark, 1.0)?;
                }
            }
        }
        let mut right = row.right();
        if self.head.settings {
            let wide = ui.pill_width("설정", Some(SETTINGS))?;
            let button = Area::new(right - wide, row.y, wide, row.h).middle(wide, PILL);
            let touch = Touch::click(Action::Settings);
            ui.pill(button, Some(SETTINGS), "설정", false, Some(touch))?;
            right = button.x - HEAD_GAP;
        }
        let texts = Area::new(x, row.y, right - x, row.h);
        ui.titles(texts, (&self.head.title, TITLE), (&self.head.sub, SUB))
    }

    fn paint_rows(&self, ui: &Ui, area: Area, rows: &[Entry]) -> Result<()> {
        let paint = |wide: f32| {
            for (i, entry) in rows.iter().enumerate() {
                let row = Area::new(area.x, area.y + i as f32 * ROW, wide, ROW);
                match entry {
                    Entry::Item(item) => self.paint_row(ui, row, item)?,
                    Entry::Edges(now) => paint_edges(ui, row, *now)?,
                    Entry::Note(text) => {
                        let (x, wide) = (row.x + ROW_PADDING, row.w - 2.0 * ROW_PADDING);
                        let line = Area { x, w: wide, ..row };
                        ui.label(text, plain(SUB), line, ui.ink(MUTED))?;
                    }
                    Entry::Line => {}
                }
            }
            Ok(())
        };
        if rows.len() > ROWS_MOST {
            let wide = area.w + PADDING - SCROLL_GUTTER;
            let view = Area { w: wide, ..area };
            return ui.scrolled(view, rows.len() as f32 * ROW, || paint(wide));
        }
        paint(area.w)
    }

    fn paint_row(&self, ui: &Ui, row: Area, item: &Item) -> Result<()> {
        let leads = matches!(item.action, Action::MenuPage(Some(_)));
        let end = if item.switch {
            ROW_PADDING + ROW_SWITCH + ROW_PADDING
        } else if leads || item.on {
            ROW_END
        } else {
            ROW_PADDING
        };
        let x = row.x + ROW_INDENT;
        let text = Area::new(x, row.y, row.right() - end - x, row.h);
        let font = plain(ROW_TEXT);
        if item.works {
            let mut touch = Touch::click(item.action.clone());
            if ui.painter.line(&item.label, font)?.width > text.w {
                touch = touch.tip(&item.label);
            }
            if ui.touch(row, touch) {
                ui.page.fill(row, ROW_RADIUS, ui.ink(ROW_HOVER))?;
            }
        }
        let ink = match (item.works, item.danger) {
            (false, _) => ui.ink(DISABLED),
            (_, true) if ui.look.dark => DANGER.0,
            (_, true) => DANGER.1,
            _ => ui.look.text,
        };
        let mark = Area::new(row.x + ROW_PADDING, row.y, ROW_GLYPH, row.h);
        match &item.mark {
            Mark::Glyph(glyph) => ui.page.centred(glyph, icons(ROW_GLYPH), mark, ink)?,
            Mark::Picture(picture) => {
                if let Some(icon) = self.images.get(picture, ROW_ICON * self.scale) {
                    let place = mark.middle(ROW_ICON, ROW_ICON);
                    ui.page.image(&icon, place, 1.0)?;
                }
            }
        }
        ui.label(&item.label, font, text, ink)?;
        if item.switch {
            let x = row.right() - ROW_PADDING - ROW_SWITCH;
            let place = Area::new(x, row.y, ROW_SWITCH, row.h);
            let draw = || ui.switch(place, item.on);
            return if item.works {
                draw()
            } else {
                ui.page.faded(place, OFF_OPACITY, draw)
            };
        }
        let end = Area::new(row.right() - ROW_PADDING - 12.0, row.y, 12.0, row.h);
        if leads {
            ui.page.centred(FORWARD, icons(10.0), end, ui.ink(FAINT))?;
        } else if item.on {
            ui.page.centred(CHECK, icons(12.0), end, ink)?;
        }
        Ok(())
    }
}

/// The dock's place, as pictures of a screen.
fn paint_edges(ui: &Ui, row: Area, now: Edge) -> Result<()> {
    let mark = Area::new(row.x + ROW_PADDING, row.y, ROW_GLYPH, row.h);
    ui.page
        .centred("\u{E90C}", icons(ROW_GLYPH), mark, ui.look.text)?;
    let (w, h) = EDGE;
    let mut x = row.right() - ROW_PADDING + EDGE_GAP - EDGES.len() as f32 * (w + EDGE_GAP);
    let from = row.x + ROW_INDENT;
    let text = Area::new(from, row.y, x - from, row.h);
    ui.label("도크 위치", plain(ROW_TEXT), text, ui.look.text)?;
    for (edge, name) in EDGES {
        let screen = Area::new(x, row.y + (row.h - h) / 2.0, w, h);
        let hot = ui.touch(screen, Touch::click(Action::MoveDock(edge)).tip(name));
        let mut ink = ui.ink(0xB8);
        if edge == now {
            ui.page.fill(screen, EDGE_RADIUS, ui.look.accent)?;
            ink = ui.on_accent();
        } else {
            let plate = ui.ink(if hot { 0x2C } else { 0x17 });
            ui.page.fill(screen, EDGE_RADIUS, plate)?;
        }
        let (long, thick, away) = EDGE_DOCK;
        let middle = screen.middle(long, long);
        let dock = match edge {
            Edge::Bottom => Area::new(middle.x, screen.bottom() - away - thick, long, thick),
            Edge::Top => Area::new(middle.x, screen.y + away, long, thick),
            Edge::Left => Area::new(screen.x + away, middle.y, thick, long),
            Edge::Right => Area::new(screen.right() - away - thick, middle.y, thick, long),
        };
        ui.page.fill(dock, thick / 2.0, ink)?;
        x += w + EDGE_GAP;
    }
    Ok(())
}

impl Sheet for MenuSheet {
    fn size(&self, _: &Painter) -> Result<(f32, f32)> {
        let (above, high, below) = HEAD;
        let rows: f32 = self.groups().map(|rows| LINE + height(rows)).sum();
        Ok((WIDTH, 2.0 * PADDING + above + high + below + rows))
    }

    fn back(&self) -> Option<Action> {
        self.page.map(|_| Action::MenuPage(None))
    }

    fn paint(&self, ui: &Ui) -> Result<()> {
        self.paint_head(ui)?;
        let (above, high, below) = HEAD;
        let mut y = PADDING + above + high + below;
        for rows in self.groups() {
            let (x, wide) = (PADDING + ROW_PADDING, INNER - 2.0 * ROW_PADDING);
            ui.rule(Area::new(x, y, wide, LINE))?;
            let area = Area::new(PADDING, y + LINE, INNER, height(rows));
            self.paint_rows(ui, area, rows)?;
            y = area.bottom();
        }
        Ok(())
    }
}

fn height(rows: &[Entry]) -> f32 {
    rows.len().min(ROWS_MOST) as f32 * ROW
}

fn settings_entry() -> Entry {
    Entry::new(SETTINGS, "GlassDock 설정", Action::Settings)
}

fn open_windows(count: usize) -> String {
    match count {
        0 => "열린 창 없음".into(),
        count => format!("창 {count}개 열림"),
    }
}

/// A row for a window, which has no title of its own at times.
fn window_entry(window: &tasks::Window, app: &str) -> Entry {
    let title = if window.title.trim().is_empty() {
        app
    } else {
        &window.title
    };
    let picture = Picture::Single(vec![Source::Window(window.handle)]);
    Entry::picture(picture, title, Action::Show(window.handle))
}

fn close_entry(windows: usize, action: Action) -> Entry {
    let label = if windows > 1 {
        "모든 창 닫기"
    } else {
        "창 닫기"
    };
    Entry::new(CLOSE, label, action)
}

/// Switching these leaves the menu open.
fn stays(action: &Action) -> bool {
    matches!(
        action,
        Action::AutoHide(_)
            | Action::Lock(_)
            | Action::ShowTile(..)
            | Action::AddWidget(_)
            | Action::RemoveTile(_)
            | Action::MoveTile(..)
            | Action::Sort(..)
    )
}

impl App {
    pub(super) fn open_menu(&mut self, hit: Hit) -> Result<()> {
        self.close_flyout()?;
        let (of, anchor) = match hit {
            Hit::Tile(tile) => {
                let element = &self.dock.elements[tile];
                let key = element.key.clone();
                let of = match element.kind {
                    Kind::App(app) => Of::App(self.items[app].key.clone()),
                    Kind::System(System::Start) => {
                        keys::open_power_menu();
                        return Ok(());
                    }
                    Kind::System(System::Update) => Of::Update,
                    Kind::Widget(widget) => Of::Widget(widget, key),
                    _ => Of::Tile(key),
                };
                (of, self.dock.tile(tile))
            }
            _ => (Of::Dock, pointer()?),
        };
        match self.menu(&of, None) {
            Some(sheet) => self.open_at(anchor, |_, _| (Open::Menu(sheet), None)),
            None => Ok(()),
        }
    }

    /// None once what it belongs to is gone.
    pub(super) fn menu(&self, of: &Of, page: Option<Page>) -> Option<MenuSheet> {
        let (head, entries) = match of {
            Of::Dock => self.dock_menu(),
            Of::App(key) => self.app_menu(self.find(key)?),
            Of::Tile(id) => self.tile_menu(id)?,
            Of::Widget(widget, id) => self.widget_menu(*widget, id)?,
            Of::Update => self.update_menu()?,
            Of::Group(key) => group_menu(self.find(key)?),
            Of::Child(group, child) => self.child_menu(group, child)?,
            Of::File(path) => file_menu(path),
        };
        let entries = match (page, of) {
            (None, _) => entries,
            (Some(Page::Widgets), _) => self.widget_tiles(),
            (Some(Page::Tiles), _) => self.system_tiles(),
            (Some(Page::Folders), _) => self.folder_entries(),
            (Some(Page::Order), Of::App(key)) => {
                order_entries(key, self.find(key)?.pin.as_ref()?.by_name)
            }
            (Some(Page::Order), _) => return None,
        };
        Some(MenuSheet {
            of: of.clone(),
            page,
            head,
            entries,
            images: self.images.clone(),
            scale: self.dock.screen.scale,
        })
    }

    /// Something was chosen in a menu: the one that is open, or the one over an open flyout.
    pub(super) fn chosen(&mut self, action: Action) -> Result<()> {
        if let Action::MenuPage(page) = action {
            let Some((sheet, flyout)) = self.shown.as_mut().and_then(Shown::menu) else {
                return Ok(());
            };
            let of = sheet.of.clone();
            flyout.turn();
            return self.renew_menu(&of, page);
        }
        if stays(&action) {
            return self.act(action);
        }
        let over = self.shown.as_mut().and_then(|s| s.menu.take());
        if over.is_none() {
            self.close_flyout()?;
        } else if matches!(action, Action::CloseFlyout) {
            return Ok(());
        }
        self.act(action)
    }

    /// The same menu as things are now, or another page of it; closes it when there is none any more.
    pub(super) fn renew_menu(&mut self, of: &Of, page: Option<Page>) -> Result<()> {
        let fresh = self.menu(of, page);
        let Some(shown) = &mut self.shown else {
            return Ok(());
        };
        let Some(fresh) = fresh else {
            if shown.menu.take().is_none() {
                self.close_flyout()?;
            }
            return Ok(());
        };
        match &mut shown.menu {
            Some(over) => over.sheet = fresh,
            None => shown.open = Open::Menu(fresh),
        }
        self.redraw()
    }

    fn dock_menu(&self) -> Menu {
        let s = &self.store.now;
        let now = Version::current();
        let pending = self.pending().filter(|_| PUBLISHED);
        let sub = match pending {
            Some(release) => format!("{now} → {}", release.version),
            None => format!("버전 {now}"),
        };
        let head = Head {
            settings: true,
            ..Head::new(Mark::Picture(shell::logo()), "GlassDock", sub)
        };
        let mut menu = Vec::new();
        if let Some(release) = pending {
            let label = format!("{}로 업데이트", release.version);
            menu.push(Entry::new(DOWNLOAD, label, Action::Update));
        }
        let (hides, locked) = (s.auto_hide.enabled, s.locked);
        let manager = Action::Open("taskmgr.exe");
        let taskbar = Action::Open("ms-settings:taskbar");
        menu.extend([
            Entry::switch(HIDE, "자동 숨기기", Action::AutoHide(!hides), hides),
            Entry::switch("\u{E72E}", "도크 잠그기", Action::Lock(!locked), locked),
            Entry::Edges(s.metrics.edge),
            Entry::Line,
            Page::Widgets.entry(ADD),
            Page::Tiles.entry(TILES),
            Page::Folders.entry(FOLDER).with(|i| i.works = !locked),
            Entry::Line,
            Entry::new("\u{E9D9}", "작업 관리자", manager),
            Entry::new(OPEN, "Windows 작업 표시줄 설정", taskbar),
            Entry::Line,
            Entry::new("\u{E7E8}", "GlassDock 종료", Action::Quit),
        ]);
        (head, menu)
    }

    fn app_menu(&self, item: &apps::Item) -> Menu {
        let key = || item.key.clone();
        let windows = item.windows.len();
        let rows = item.windows.iter().map(|w| window_entry(w, &item.name));
        let mut menu: Vec<_> = rows.collect();
        menu.push(Entry::Line);
        let launch = |glyph, label: &str, elevated| {
            let key = key();
            Entry::new(glyph, label, Action::Launch { key, elevated })
        };
        let unpin = |label: &str| Entry::new(UNPIN, label, Action::Unpin(key()));
        let unfold = || Entry::new(TILES, "펼쳐 보기", Action::Unfold(key()));
        let mut sub = open_windows(windows);
        if let Some(group) = item.pin.as_ref().filter(|p| p.is_group()) {
            sub = format!("앱 {}개 · {sub}", group.children.len());
            menu.push(unfold());
            menu.extend(group_entries(item));
            menu.push(unpin("묶음을 도크에서 제거"));
        } else if let Some(folder) = item.pin.as_ref().filter(|p| p.is_folder()) {
            sub = folder.path.clone().unwrap_or_default();
            menu.push(unfold());
            menu.push(launch(OPEN, "탐색기에서 열기", false));
            menu.push(Page::Order.entry(SORT));
            menu.push(unpin("도크에서 고정 해제"));
        } else {
            menu.push(match windows {
                0 => launch(OPEN, "열기", false),
                _ => launch(NEW_WINDOW, "새 창", false),
            });
            menu.push(launch(ADMIN, "관리자 권한으로 실행", true));
            menu.push(match item.pin {
                Some(_) => unpin("도크에서 고정 해제"),
                None => Entry::new(PIN, "도크에 고정", Action::Pin(key())),
            });
        }
        if let Some(file) = item.file().filter(|f| Path::new(f).exists()) {
            menu.push(Entry::new(PLACE, "파일 위치 열기", Action::Locate(file)));
        }
        if windows > 0 {
            menu.push(Entry::Line);
            menu.push(close_entry(windows, Action::CloseWindows(key())));
            let end = Entry::new("\u{E74D}", "작업 끝내기", Action::EndTask(key()));
            menu.push(end.with(|item| item.danger = true));
        }
        let head = Head::new(Mark::Picture(item.picture()), &item.name, sub);
        (head, menu)
    }

    fn child_menu(&self, group: &str, child: &str) -> Option<Menu> {
        let (item, pin) = self.child(group, child)?;
        let windows = item.windows_of(&pin);
        let ids = || (group.to_string(), child.to_string());
        let launch = |glyph, label: &str, elevated| {
            let (group, child) = ids();
            let action = Action::LaunchChild {
                group,
                child,
                elevated,
            };
            Entry::new(glyph, label, action)
        };
        let rows = windows.iter().map(|w| window_entry(w, pin.label()));
        let mut menu: Vec<_> = rows.collect();
        let first = if windows.is_empty() {
            launch(OPEN, "열기", false)
        } else {
            launch(NEW_WINDOW, "새 창", false)
        };
        let (g, c) = ids();
        menu.extend([
            Entry::Line,
            first,
            launch(ADMIN, "관리자 권한으로 실행", true),
            Entry::new(REMOVE, "묶음에서 빼기", Action::TakeOut(g, c)),
        ]);
        if !windows.is_empty() {
            let (g, c) = ids();
            menu.push(Entry::Line);
            menu.push(close_entry(windows.len(), Action::CloseChild(g, c)));
        }
        let picture = Picture::Single(apps::pin_sources(&pin));
        let sub = open_windows(windows.len());
        Some((Head::new(Mark::Picture(picture), pin.label(), sub), menu))
    }

    fn update_menu(&self) -> Option<Menu> {
        let release = self.pending()?;
        let sub = format!("{} → {}", Version::current(), release.version);
        let mut menu = Vec::new();
        if PUBLISHED {
            menu.push(Entry::new(DOWNLOAD, "지금 업데이트", Action::Update));
        }
        let skip = Entry::new("\u{E893}", "이 버전 건너뛰기", Action::SkipUpdate);
        menu.push(Entry::new(OPEN, "변경 내용 보기", Action::Changes));
        menu.push(skip);
        let head = Head::new(Mark::Picture(shell::logo()), "새 버전이 나왔어요", sub);
        Some((head, menu))
    }

    fn tile_menu(&self, id: &str) -> Option<Menu> {
        let element = &self.dock.elements[self.dock.index_of(id)?];
        let of_kind = |system| {
            let is = |(kind, ..): &&(&str, _, _)| System::parse(kind) == Some(system);
            SYSTEM_TILES.iter().find(is)
        };
        let (title, glyph) = match element.kind {
            Kind::System(system) => of_kind(system).map_or(("", TILES), |t| (t.1, t.2)),
            _ => ("구분선", TILES),
        };
        let head = Head::new(Mark::Glyph(glyph), title, "");
        if self.store.now.locked {
            return Some((head, vec![settings_entry()]));
        }
        let mut menu: Vec<_> = self.move_entries(id).into();
        let hide = Action::ShowTile(id.into(), false);
        menu.extend([
            Entry::new(HIDE, "도크에서 숨기기", hide),
            Entry::Line,
            Page::Tiles.entry(TILES),
            settings_entry(),
        ]);
        Some((head, menu))
    }

    fn widget_menu(&self, widget: Widget, id: &str) -> Option<Menu> {
        self.dock.index_of(id)?;
        let mut menu = self.widget_entries(widget);
        menu.push(Entry::Line);
        if self.store.now.locked {
            menu.push(settings_entry());
        } else {
            menu.extend(self.move_entries(id));
            menu.extend([
                Entry::new(REMOVE, "위젯 제거", Action::RemoveTile(id.into())),
                Entry::Line,
                Page::Widgets.entry(ADD),
                settings_entry(),
            ]);
        }
        let mark = Mark::Glyph(widget.glyph());
        Some((Head::new(mark, widget.name(), "위젯"), menu))
    }

    /// What only this kind of widget can do.
    fn widget_entries(&self, widget: Widget) -> Vec<Entry> {
        let r = &self.dock.readings;
        let open = |label: &str, what| Entry::new(OPEN, label, Action::Open(what));
        match (widget, &r.track) {
            (Widget::Volume, _) => {
                let mute = if r.volume.as_ref().is_some_and(|l| l.muted) {
                    Entry::new(widget.glyph(), "음소거 해제", Action::ToggleMute)
                } else {
                    Entry::new(MUTE, "음소거", Action::ToggleMute)
                };
                vec![
                    mute,
                    open("소리 설정 열기", "ms-settings:sound"),
                    open("볼륨 믹서 열기", "ms-settings:apps-volume"),
                ]
            }
            (Widget::Media, Some(track)) => {
                let (glyph, play) = if track.line.playing {
                    (PAUSE, "일시 정지")
                } else {
                    (PLAY, "재생")
                };
                let media =
                    |glyph, label: &str, command| Entry::new(glyph, label, Action::Media(command));
                vec![
                    media(glyph, play, Command::Toggle),
                    media(NEXT, "다음 곡", Command::Next),
                    media(PREVIOUS, "이전 곡", Command::Previous),
                ]
            }
            (Widget::Ai, _) => {
                let fresh = Entry::new("\u{E72C}", "지금 새로 고침", Action::RefreshAi);
                let page = |tool: &ai::Tool| {
                    let label = format!("{} 사용량 페이지 열기", tool.name());
                    open(&label, tool.page())
                };
                let tools = ai::shown(&self.store.now.ai_view, &r.ai);
                let pages = tools.iter().map(page);
                std::iter::once(fresh).chain(pages).collect()
            }
            _ => Vec::new(),
        }
    }

    fn move_entries(&self, id: &str) -> [Entry; 2] {
        let labels = if self.dock.metrics.edge.vertical() {
            [("\u{E74A}", "위로 옮기기"), ("\u{E74B}", "아래로 옮기기")]
        } else {
            [
                ("\u{E72B}", "왼쪽으로 옮기기"),
                ("\u{E72A}", "오른쪽으로 옮기기"),
            ]
        };
        let [(back, to_back), (on, to_on)] = labels;
        [
            Entry::new(back, to_back, Action::MoveTile(id.into(), false)),
            Entry::new(on, to_on, Action::MoveTile(id.into(), true)),
        ]
    }

    fn widget_tiles(&self) -> Vec<Entry> {
        let s = &self.store.now;
        let tile = |w: Widget| {
            let there = s.tiles.iter().any(|t| t.kind == w.kind() && t.enabled);
            let action = if there {
                Action::RemoveTile(w.kind().into())
            } else {
                Action::AddWidget(w.kind())
            };
            let entry = Entry::switch(w.glyph(), w.name(), action, there);
            entry.with(|item| item.works = !s.locked)
        };
        let offered = Widget::ALL.into_iter().filter(|w| w.available());
        noted(offered.map(tile).collect(), s.locked)
    }

    /// The built-in tiles, so that a hidden one can be brought back.
    fn system_tiles(&self) -> Vec<Entry> {
        let s = &self.store.now;
        let tiles = SYSTEM_TILES.map(|(kind, label, glyph)| {
            let shown = s.tiles.iter().any(|t| t.kind == kind && t.enabled);
            let action = Action::ShowTile(kind.into(), !shown);
            let entry = Entry::switch(glyph, label, action, shown);
            entry.with(|item| item.works = !s.locked)
        });
        noted(tiles.into(), s.locked)
    }

    fn folder_entries(&self) -> Vec<Entry> {
        let known = shell::known_folders().into_iter().map(|(label, path)| {
            let there = self.folder_pinned(&path);
            let picture = Picture::Single(vec![Source::Item(path.clone())]);
            let entry = Entry::picture(picture, label, Action::PinFolder(path));
            entry.with(|item| (item.on, item.works) = (there, !there))
        });
        let mut entries: Vec<_> = known.collect();
        entries.push(Entry::Line);
        entries.push(Entry::new(ADD, "다른 폴더 선택…", Action::ChooseFolder));
        entries
    }

    pub(super) fn folder_pinned(&self, path: &str) -> bool {
        let mut folders = self.store.now.pins.iter().filter_map(|p| p.path.as_deref());
        folders.any(|p| p.eq_ignore_ascii_case(path))
    }

    /// A menu for checks: the dock's without a name, then its pages, widgets and tiles by kind, and apps by name.
    pub(super) fn sample_menu(&mut self, what: &str) -> Option<MenuSheet> {
        let page = match what {
            "widgets" => Some(Page::Widgets),
            "tiles" => Some(Page::Tiles),
            "folders" => Some(Page::Folders),
            _ => None,
        };
        if what.is_empty() || page.is_some() {
            return self.menu(&Of::Dock, page);
        }
        if what == "update" {
            self.sample_update()?;
            return self.menu(&Of::Update, None);
        }
        let tile = |kind: &str| {
            let tiles = &self.store.now.tiles;
            Some(tiles.iter().find(|t| t.kind == kind)?.id.clone())
        };
        let of = match (Widget::parse(what), System::parse(what)) {
            (Some(widget), _) => Of::Widget(widget, tile(what)?),
            (_, Some(_)) => Of::Tile(tile(what)?),
            _ => Of::App(self.items.iter().find(|i| i.name == what)?.key.clone()),
        };
        self.menu(&of, None)
    }
}

/// Says why nothing can be switched.
fn noted(mut entries: Vec<Entry>, locked: bool) -> Vec<Entry> {
    if locked {
        entries.extend([Entry::Line, Entry::Note(LOCKED)]);
    }
    entries
}

fn group_entries(item: &apps::Item) -> [Entry; 2] {
    let key = || item.key.clone();
    [
        Entry::new(RENAME, "이름 바꾸기", Action::Rename(key())),
        Entry::new(UNGROUP, "묶음 풀기", Action::Ungroup(key())),
    ]
}

fn group_menu(item: &apps::Item) -> Menu {
    let count = item.pin.as_ref().map_or(0, |p| p.children.len());
    let picture = Mark::Picture(item.picture());
    let head = Head::new(picture, &item.name, format!("앱 {count}개"));
    (head, group_entries(item).into())
}

fn order_entries(key: &str, by_name: bool) -> Vec<Entry> {
    let sort = |label: &str, by, on| {
        let entry = Entry::new(SORT, label, Action::Sort(key.into(), by));
        entry.with(|item| item.on = on)
    };
    vec![
        sort("최신순", "date", !by_name),
        sort("이름순", "name", by_name),
    ]
}

fn file_menu(path: &str) -> Menu {
    let menu = vec![
        Entry::new(OPEN, "열기", Action::OpenFile(path.into())),
        Entry::new(PLACE, "파일 위치 열기", Action::Locate(path.into())),
        Entry::new("\u{E8C8}", "경로 복사", Action::CopyText(path.into())),
    ];
    let file = Path::new(path);
    let name = file.file_name().unwrap_or(file.as_os_str());
    let picture = Picture::Single(vec![Source::Thumbnail(path.into())]);
    let head = Head::new(Mark::Picture(picture), name.to_string_lossy(), "");
    (head, menu)
}

/// Where the pointer is on the screen, as a place to open something from.
pub(super) fn pointer() -> Result<Rect> {
    let mut p = POINT::default();
    unsafe { GetCursorPos(&mut p)? };
    Ok(Rect::sized(1, 1).moved(p.x, p.y))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sheet(entries: Vec<Entry>) -> MenuSheet {
        MenuSheet {
            of: Of::Dock,
            page: None,
            head: Head::new(Mark::Glyph(TILES), "", ""),
            entries,
            images: Rc::new(Images::new(|| {})),
            scale: 1.0,
        }
    }

    fn row() -> Entry {
        Entry::new(OPEN, "", Action::Quit)
    }

    #[test]
    fn lines_without_rows_between_them_are_one() {
        let edges = Entry::Edges(Edge::Top);
        let menu = sheet(vec![
            Entry::Line,
            row(),
            edges,
            Entry::Line,
            Entry::Line,
            row(),
        ]);
        let shape: Vec<_> = menu.groups().map(<[Entry]>::len).collect();
        assert_eq!(shape, [2, 1]);
    }

    #[test]
    fn many_windows_do_not_make_the_menu_longer() {
        let high = |n: usize| height(&(0..n).map(|_| row()).collect::<Vec<_>>());
        assert_eq!(high(ROWS_MOST), high(40));
        assert!(high(2) < high(3));
    }
}

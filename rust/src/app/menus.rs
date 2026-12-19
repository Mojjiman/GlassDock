//! What opens on a right click: menus of cards and tiles, drawn like every other flyout. One stays open while what it
//! says is switched, and shows how things are then.

use super::sheets::Open;
use super::*;
use crate::flyout::{CARD_GAP, CARD_RADIUS, FAINT, MUTED, PADDING, PILL, Sheet, Touch, Ui};
use crate::paint::{Area, bold, icons, plain};
use crate::shell::Picture;
use crate::update::Version;
use crate::widgets::{MUTE, NEXT, PAUSE, PLAY, PREVIOUS};
use crate::{ai, shell};

const WIDTH: f32 = 316.0;
const INNER: f32 = WIDTH - 2.0 * PADDING;
/// Left of the head and of notes, so that they stand in line with the round corners.
const INDENT: f32 = 4.0;
/// Above it, itself and below it.
const HEAD: (f32, f32, f32) = (3.0, 36.0, 12.0);
const HEAD_GAP: f32 = 11.0;
const TITLE: f32 = 15.5;
const SUB: f32 = 12.0;
const PAGE_HEAD: f32 = 30.0;
const PAGE_HEAD_BELOW: f32 = 10.0;
const ROW: f32 = 38.0;
const ROW_PADDING: f32 = 13.0;
const ROW_GLYPH: f32 = 16.0;
const ROW_ICON: f32 = 20.0;
const ROW_TEXT: f32 = 14.0;
/// Where the text starts, and the line between two rows.
const ROW_INDENT: f32 = 41.0;
/// Room for a mark at the end.
const ROW_END: f32 = 34.0;
const ROW_LINE: u8 = 0x12;
const ROW_HOVER: u8 = 0x21;
/// More rows than this scroll.
const ROWS_MOST: usize = 9;
const DISABLED: u8 = 0x60;
/// In dark and in light.
const DANGER: (Color, Color) = (rgb(0xFF, 0x7A, 0x7F), rgb(0xC4, 0x2B, 0x1C));
const COLUMNS: usize = 3;
const TILE_WIDE: f32 = (INNER - (COLUMNS - 1) as f32 * CARD_GAP) / COLUMNS as f32;
const TILE_HIGH: f32 = 66.0;
const TILE_GLYPH: f32 = 19.0;
const TILE_TEXT: f32 = 12.5;
const EDGES_HIGH: f32 = 46.0;
const EDGE: (f32, f32) = (34.0, 25.0);
const EDGE_RADIUS: f32 = 7.0;
const EDGE_GAP: f32 = 6.0;
/// The dock in the picture of a screen: its length, its thickness and how far it is from the edge.
const EDGE_DOCK: (f32, f32, f32) = (14.0, 3.0, 5.0);
const NOTE_ABOVE: f32 = 11.0;
const NOTE_HIGH: f32 = 17.0;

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
    works: bool,
    danger: bool,
}

enum Entry {
    Item(Item),
    /// What follows gets a card of its own.
    Line,
    Tiles(Vec<Item>),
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
            works: true,
            danger: false,
        }
    }

    fn tile(glyph: &'static str, label: &str, action: Action, on: bool, works: bool) -> Self {
        Self {
            on,
            works,
            ..Self::new(Mark::Glyph(glyph), label, action)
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

/// Entries that are drawn as one.
enum Block<'a> {
    Card(Vec<&'a Item>),
    Tiles(&'a [Item]),
    Edges(Edge),
    Note(&'a str),
}

impl Block<'_> {
    fn height(&self) -> f32 {
        match self {
            Self::Card(rows) => rows.len().min(ROWS_MOST) as f32 * ROW,
            Self::Tiles(tiles) => {
                let rows = tiles.len().div_ceil(COLUMNS) as f32;
                rows * (TILE_HIGH + CARD_GAP) - CARD_GAP
            }
            Self::Edges(_) => EDGES_HIGH,
            Self::Note(_) => NOTE_ABOVE - CARD_GAP + NOTE_HIGH,
        }
    }
}

impl MenuSheet {
    fn blocks(&self) -> Vec<Block<'_>> {
        let mut blocks = Vec::new();
        let mut card = Vec::new();
        for entry in &self.entries {
            if let Entry::Item(item) = entry {
                card.push(item);
                continue;
            }
            if !card.is_empty() {
                blocks.push(Block::Card(std::mem::take(&mut card)));
            }
            match entry {
                Entry::Tiles(tiles) => blocks.push(Block::Tiles(tiles)),
                Entry::Edges(edge) => blocks.push(Block::Edges(*edge)),
                Entry::Note(text) => blocks.push(Block::Note(text)),
                Entry::Item(_) | Entry::Line => {}
            }
        }
        if !card.is_empty() {
            blocks.push(Block::Card(card));
        }
        blocks
    }

    fn head_height(&self) -> f32 {
        let (above, high, below) = HEAD;
        match self.page {
            Some(_) => above + PAGE_HEAD + PAGE_HEAD_BELOW,
            None => above + high + below,
        }
    }

    fn paint_page_head(&self, ui: &Ui, row: Area, page: Page) -> Result<()> {
        let back = Area { w: row.h, ..row };
        let touch = Touch::click(Action::MenuPage(None)).tip("뒤로");
        ui.round_button(back, BACK, 12.0, true, touch)?;
        let x = back.right() + HEAD_GAP;
        let title = Area::new(x, row.y, row.right() - x, row.h);
        ui.label(page.title(), bold(TITLE), title, ui.look.text)?;
        Ok(())
    }

    fn paint_head(&self, ui: &Ui) -> Result<()> {
        let (x, y) = (PADDING + INDENT, PADDING + HEAD.0);
        let wide = INNER - 2.0 * INDENT;
        if let Some(page) = self.page {
            return self.paint_page_head(ui, Area::new(x, y, wide, PAGE_HEAD), page);
        }
        let row = Area::new(x, y, wide, HEAD.1);
        let mark = Area { w: row.h, ..row };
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
            ui.pill(button, Some(SETTINGS), "설정", true, Some(touch))?;
            right = button.x - HEAD_GAP;
        }
        let x = mark.right() + HEAD_GAP;
        let texts = Area::new(x, row.y, right - x, row.h);
        ui.titles(texts, (&self.head.title, TITLE), (&self.head.sub, SUB))
    }

    fn paint_card(&self, ui: &Ui, card: Area, rows: &[&Item]) -> Result<()> {
        ui.card(card)?;
        let paint = || {
            for (i, item) in rows.iter().enumerate() {
                let row = Area::new(card.x, card.y + i as f32 * ROW, card.w, ROW);
                self.paint_row(ui, row, item, i > 0)?;
            }
            Ok(())
        };
        if rows.len() > ROWS_MOST {
            return ui.scrolled(card, rows.len() as f32 * ROW, paint);
        }
        ui.page.rounded(card, CARD_RADIUS, paint)
    }

    fn paint_row(&self, ui: &Ui, row: Area, item: &Item, line: bool) -> Result<()> {
        let leads = matches!(item.action, Action::MenuPage(Some(_)));
        let end = if leads || item.on {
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
                ui.page.fill(row, 0.0, ui.ink(ROW_HOVER))?;
            }
        }
        if line {
            let line = Area::new(x, row.y, row.right() - x, 1.0);
            ui.page.fill(line, 0.0, ui.ink(ROW_LINE))?;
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
        let end = Area::new(row.right() - ROW_PADDING - 12.0, row.y, 12.0, row.h);
        if leads {
            ui.page.centred(FORWARD, icons(10.0), end, ui.ink(FAINT))?;
        } else if item.on {
            ui.page.centred(CHECK, icons(12.0), end, ink)?;
        }
        Ok(())
    }

    fn paint_tile(&self, ui: &Ui, tile: Area, item: &Item) -> Result<()> {
        let hot = item.works && ui.touch(tile, Touch::click(item.action.clone()));
        let mut ink = ui.look.text;
        if item.on {
            ui.page.fill(tile, CARD_RADIUS, ui.accent(tile))?;
            ink = ui.on_accent();
        } else {
            ui.card(tile)?;
        }
        if hot {
            ui.page.fill(tile, CARD_RADIUS, fade(ink, 0x18))?;
        }
        if !item.works {
            ink = fade(ink, if item.on { 0xA0 } else { DISABLED });
        }
        let glyph = Area::new(tile.x, tile.y + 11.0, tile.w, TILE_GLYPH);
        if let Mark::Glyph(text) = &item.mark {
            ui.page.centred(text, icons(TILE_GLYPH), glyph, ink)?;
        }
        let font = if item.on {
            bold(TILE_TEXT)
        } else {
            plain(TILE_TEXT)
        };
        let text = Area::new(tile.x, glyph.bottom() + 7.0, tile.w, 18.0);
        ui.page.centred(&item.label, font, text, ink)
    }

    fn paint_edges(&self, ui: &Ui, card: Area, now: Edge) -> Result<()> {
        ui.card(card)?;
        let mark = Area::new(card.x + ROW_PADDING, card.y, ROW_GLYPH, card.h);
        ui.page
            .centred("\u{E90C}", icons(ROW_GLYPH), mark, ui.look.text)?;
        let (w, h) = EDGE;
        let mut x = card.right() - ROW_PADDING + EDGE_GAP - EDGES.len() as f32 * (w + EDGE_GAP);
        let from = card.x + ROW_INDENT;
        let text = Area::new(from, card.y, x - from, card.h);
        ui.label("도크 위치", plain(ROW_TEXT), text, ui.look.text)?;
        for (edge, name) in EDGES {
            let screen = Area::new(x, card.y + (card.h - h) / 2.0, w, h);
            let hot = ui.touch(screen, Touch::click(Action::MoveDock(edge)).tip(name));
            let mut ink = ui.ink(0xB8);
            if edge == now {
                ui.page.fill(screen, EDGE_RADIUS, ui.accent(screen))?;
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
}

impl Sheet for MenuSheet {
    fn size(&self, _: &Painter) -> Result<(f32, f32)> {
        let blocks = self.blocks();
        let gaps = blocks.len().saturating_sub(1) as f32 * CARD_GAP;
        let inner: f32 = blocks.iter().map(Block::height).sum();
        Ok((WIDTH, 2.0 * PADDING + self.head_height() + inner + gaps))
    }

    fn back(&self) -> Option<Action> {
        self.page.map(|_| Action::MenuPage(None))
    }

    fn paint(&self, ui: &Ui) -> Result<()> {
        self.paint_head(ui)?;
        let mut y = PADDING + self.head_height();
        for block in self.blocks() {
            let area = Area::new(PADDING, y, INNER, block.height());
            match &block {
                Block::Card(rows) => self.paint_card(ui, area, rows)?,
                Block::Tiles(tiles) => {
                    for (i, item) in tiles.iter().enumerate() {
                        let x = area.x + (i % COLUMNS) as f32 * (TILE_WIDE + CARD_GAP);
                        let y = area.y + (i / COLUMNS) as f32 * (TILE_HIGH + CARD_GAP);
                        self.paint_tile(ui, Area::new(x, y, TILE_WIDE, TILE_HIGH), item)?;
                    }
                }
                Block::Edges(now) => self.paint_edges(ui, area, *now)?,
                Block::Note(text) => {
                    let y = area.bottom() - NOTE_HIGH;
                    let line = Area::new(area.x + INDENT, y, area.w - 2.0 * INDENT, NOTE_HIGH);
                    ui.label(text, plain(SUB), line, ui.ink(MUTED))?;
                }
            }
            y = area.bottom() + CARD_GAP;
        }
        Ok(())
    }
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
        let tile = |glyph, label, action, on| Item::tile(glyph, label, action, on, true);
        let manager = Action::Open("taskmgr.exe");
        let taskbar = Action::Open("ms-settings:taskbar");
        menu.extend([
            Entry::Tiles(vec![
                tile(HIDE, "자동 숨기기", Action::AutoHide(!hides), hides),
                tile("\u{E72E}", "도크 잠그기", Action::Lock(!locked), locked),
                tile("\u{E9D9}", "작업 관리자", manager, false),
            ]),
            Entry::Edges(s.metrics.edge),
            Page::Widgets.entry(ADD),
            Page::Tiles.entry(TILES),
            Page::Folders.entry(FOLDER).with(|i| i.works = !locked),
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
            Item::tile(w.glyph(), w.name(), action, there, !s.locked)
        };
        let offered = Widget::ALL.into_iter().filter(|w| w.available());
        let note = if s.locked {
            LOCKED
        } else {
            "색칠된 칸은 지금 도크에 있는 위젯이에요."
        };
        vec![Entry::Tiles(offered.map(tile).collect()), Entry::Note(note)]
    }

    /// The built-in tiles, so that a hidden one can be brought back.
    fn system_tiles(&self) -> Vec<Entry> {
        let s = &self.store.now;
        let tiles = SYSTEM_TILES.map(|(kind, label, glyph)| {
            let shown = s.tiles.iter().any(|t| t.kind == kind && t.enabled);
            let action = Action::ShowTile(kind.into(), !shown);
            Item::tile(glyph, label, action, shown, !s.locked)
        });
        let note = if s.locked {
            LOCKED
        } else {
            "색칠된 칸이 도크에 보여요. 눌러서 켜고 꺼요."
        };
        vec![Entry::Tiles(tiles.into()), Entry::Note(note)]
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
    fn rows_between_lines_share_a_card() {
        let edges = Entry::Edges(Edge::Top);
        let menu = sheet(vec![
            Entry::Line,
            row(),
            row(),
            Entry::Line,
            row(),
            edges,
            row(),
        ]);
        let rows = |b: &Block| match b {
            Block::Card(rows) => rows.len(),
            _ => 0,
        };
        let shape: Vec<_> = menu.blocks().iter().map(rows).collect();
        assert_eq!(shape, [2, 1, 0, 1]);
    }

    #[test]
    fn many_windows_do_not_make_the_menu_longer() {
        let high = |n: usize| sheet((0..n).map(|_| row()).collect()).blocks()[0].height();
        assert_eq!(high(ROWS_MOST), high(40));
        assert!(high(2) < high(3));
    }
}

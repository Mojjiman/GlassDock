//! What opens from the dock's icons: the windows of an app, the apps of a group, the files of a folder.

use super::Action;
use super::menus::MenuSheet;
use super::updates::UpdateSheet;
use super::widget_sheets::{AiSheet, MediaSheet, VolumeSheet};
use crate::dock::UPDATE_KEY;
use crate::flyout::{LINK_GAP, SCROLL_GUTTER, Sheet, Thumb, Touch, Ui, icon_button_area};
use crate::folder::{Entry, written};
use crate::images::Images;
use crate::paint::{Area, Painter, Text, Wrap, bold, plain};
use crate::scene::{
    INDICATOR_ACTIVE_DIP, INDICATOR_HEIGHT_DIP, INDICATOR_RUNNING_DIP, RUNNING_ALPHA,
};
use crate::shell::{Icon, Picture, Source};
use std::rc::Rc;
use std::time::{Duration, Instant};
use windows::Win32::UI::WindowsAndMessaging::{
    IDI_APPLICATION, IDI_INFORMATION, IDI_SHIELD, IDI_WARNING, LoadIconW,
};
use windows::core::Result;

const CLOSE: &str = "\u{E8BB}";
const MORE: &str = "\u{E712}";

// ---- the windows of an app ------------------------------------------------------------------------------

const PREVIEW_MOST: (f32, f32) = (240.0, 135.0);
const PREVIEW_LEAST: (f32, f32) = (60.0, 40.0);
const PREVIEW_MARGIN: f32 = 6.0;
const CARD_MARGIN: f32 = 2.0;
const CARD_PADDING: (f32, f32, f32) = (8.0, 4.0, 8.0);
const CARD_HEADER: f32 = 26.0;
const CARD_CLOSE: f32 = 24.0;
const CARD_ICON: f32 = 16.0;

struct Card {
    window: isize,
    title: String,
    thumb: Option<Thumb>,
    /// The live picture's size.
    size: (f32, f32),
}

pub struct Preview {
    cards: Vec<Card>,
    images: Rc<Images>,
    scale: f32,
    /// Cards beyond it go to the next row.
    widest: f32,
}

impl Preview {
    /// `windows` are handles and titles; the live pictures are shown in the window `on`.
    pub fn new(
        on: windows::Win32::Foundation::HWND,
        windows: Vec<(isize, String)>,
        images: Rc<Images>,
        scale: f32,
        widest: f32,
    ) -> Self {
        let card = |(window, title)| {
            let thumb = Thumb::new(on, window);
            let size = thumb.as_ref().and_then(Thumb::size);
            let size = size.map_or(PREVIEW_MOST, |(w, h)| {
                let k = (PREVIEW_MOST.0 / w).min(PREVIEW_MOST.1 / h);
                ((w * k).max(PREVIEW_LEAST.0), (h * k).max(PREVIEW_LEAST.1))
            });
            Card {
                window,
                title,
                thumb,
                size,
            }
        };
        Self {
            cards: windows.into_iter().map(card).collect(),
            images,
            scale,
            widest,
        }
    }

    pub fn windows(&self) -> impl Iterator<Item = isize> {
        self.cards.iter().map(|c| c.window)
    }

    /// Each card's place, and the whole size.
    fn places(&self) -> (Vec<Area>, (f32, f32)) {
        let (side, top, bottom) = CARD_PADDING;
        let (mut x, mut y, mut high) = (PREVIEW_MARGIN, PREVIEW_MARGIN, 0f32);
        let mut wide = 0f32;
        let mut places = Vec::new();
        for card in &self.cards {
            let w = card.size.0 + 2.0 * side;
            let h = card.size.1 + top + CARD_HEADER + bottom;
            if x > PREVIEW_MARGIN && x + w + 2.0 * CARD_MARGIN + PREVIEW_MARGIN > self.widest {
                (x, y, high) = (PREVIEW_MARGIN, y + high, 0.0);
            }
            places.push(Area::new(x + CARD_MARGIN, y + CARD_MARGIN, w, h));
            x += w + 2.0 * CARD_MARGIN;
            high = high.max(h + 2.0 * CARD_MARGIN);
            wide = wide.max(x);
        }
        (places, (wide + PREVIEW_MARGIN, y + high + PREVIEW_MARGIN))
    }
}

impl Sheet for Preview {
    fn size(&self, _: &Painter) -> Result<(f32, f32)> {
        Ok(self.places().1)
    }

    /// The live pictures lie behind everything drawn here.
    fn glass(&self) -> bool {
        false
    }

    fn paint(&self, ui: &Ui) -> Result<()> {
        let (side, top, _) = CARD_PADDING;
        for (card, area) in self.cards.iter().zip(self.places().0) {
            if ui.touch(area, Touch::click(Action::Show(card.window))) {
                ui.page.fill(area, 8.0, ui.hover())?;
            }
            let header = Area::new(area.x + side, area.y + top, card.size.0, CARD_HEADER);
            let mut text = header;
            let picture = Picture::Single(vec![Source::Window(card.window)]);
            if let Some(icon) = self.images.get(&picture, CARD_ICON * self.scale) {
                let place = Area {
                    w: CARD_ICON,
                    ..header
                };
                ui.page
                    .image(&icon, place.middle(CARD_ICON, CARD_ICON), 1.0)?;
                text.x += CARD_ICON;
                text.w -= CARD_ICON;
            }
            let close = Area::new(
                header.right() - CARD_CLOSE,
                header.y,
                CARD_CLOSE,
                CARD_HEADER,
            );
            let close = close.middle(CARD_CLOSE, CARD_CLOSE);
            text.x += 6.0;
            text.w -= 6.0 + 4.0 + CARD_CLOSE;
            ui.label(&card.title, plain(12.0), text, ui.look.text)?;
            let touch = Touch::click(Action::CloseWindow(card.window)).tip("창 닫기");
            ui.round_button(close, CLOSE, 10.0, false, touch)?;
            if let Some(thumb) = &card.thumb {
                let (w, h) = card.size;
                thumb.place(Area::new(header.x, header.bottom(), w, h), self.scale);
            }
        }
        Ok(())
    }
}

/// A card shows so much around the cells on it.
const CARD_RIM: f32 = 4.0;
const CELL_RADIUS: f32 = 11.0;

// ---- an icon over its name ------------------------------------------------------------------------------

struct Cell {
    icon: f32,
    w: f32,
    h: f32,
    font: f32,
}

impl Cell {
    /// The bar is the one below a running app on the dock.
    fn paint(
        &self,
        ui: &Ui,
        area: Area,
        images: &Images,
        picture: &Picture,
        name: &str,
        bar: Option<bool>,
        scale: f32,
    ) -> Result<()> {
        let icon = Area::new(
            area.x + (self.w - self.icon) / 2.0,
            area.y + 8.0,
            self.icon,
            self.icon,
        );
        if let Some(image) = images.get(picture, self.icon * scale) {
            ui.page.image(&image, icon, 1.0)?;
        }
        let mut y = icon.bottom() + 4.0;
        if let Some(active) = bar {
            let (long, colour) = if active {
                (INDICATOR_ACTIVE_DIP, ui.look.active)
            } else {
                (INDICATOR_RUNNING_DIP, ui.ink(RUNNING_ALPHA))
            };
            let line = Area::new(area.x, icon.bottom() + 1.0, area.w, INDICATOR_HEIGHT_DIP);
            let mark = line.middle(long, INDICATOR_HEIGHT_DIP);
            ui.page.fill(mark, INDICATOR_HEIGHT_DIP / 2.0, colour)?;
        }
        if self.icon == GROUP_CELL.icon {
            y += INDICATOR_HEIGHT_DIP;
        }
        let text = Area::new(area.x + 4.0, y, area.w - 8.0, area.bottom() - y);
        ui.name(name, self.font, text)
    }
}

// ---- the apps of a group --------------------------------------------------------------------------------

const GROUP_COLUMNS: usize = 3;
const GROUP_CELL: Cell = Cell {
    icon: 64.0,
    w: 128.0,
    h: 122.0,
    font: 13.0,
};
const GROUP_MARGIN: (f32, f32) = (16.0, 12.0);
const GROUP_HEADER: f32 = 30.0;
const GROUP_HEADER_GAP: f32 = 10.0;
const GROUP_TITLE: f32 = 20.0;
const GROUP_COUNT: f32 = 13.0;
const GROUP_GLIDE: Duration = Duration::from_millis(180);
const GROUP_LIFT: f32 = 1.12;
const GROUP_LIFT_OPACITY: f32 = 0.9;
const VISIBLE_ROWS: usize = 4;

pub struct Child {
    pub id: String,
    pub name: String,
    pub picture: Picture,
    pub running: bool,
    pub active: bool,
    /// Where it glides from, and since when.
    from: Option<((f32, f32), Instant)>,
}

impl Child {
    pub fn new(id: String, name: String, picture: Picture, running: bool, active: bool) -> Self {
        Self {
            id,
            name,
            picture,
            running,
            active,
            from: None,
        }
    }
}

struct Lifted {
    id: String,
    /// Where it lay in the list, and where in the cell it was taken.
    home: usize,
    grab: Option<(f32, f32)>,
    at: (f32, f32),
}

pub struct Group {
    pub key: String,
    name: String,
    children: Vec<Child>,
    lifted: Option<Lifted>,
    images: Rc<Images>,
    scale: f32,
}

impl Group {
    pub fn new(
        key: String,
        name: String,
        children: Vec<Child>,
        images: Rc<Images>,
        scale: f32,
    ) -> Self {
        Self {
            key,
            name,
            children,
            lifted: None,
            images,
            scale,
        }
    }

    /// Follows the group's apps; their order stays while one is held.
    pub fn refresh(&mut self, name: String, children: Vec<Child>) {
        self.name = name;
        if self.lifted.is_none() {
            let glide = |id: &str| self.children.iter().find(|c| c.id == id)?.from;
            let from: Vec<_> = children.iter().map(|c| glide(&c.id)).collect();
            self.children = children;
            for (child, from) in self.children.iter_mut().zip(from) {
                child.from = from;
            }
            return;
        }
        for child in children {
            if let Some(known) = self.children.iter_mut().find(|c| c.id == child.id) {
                (known.running, known.active) = (child.running, child.active);
            }
        }
    }

    fn columns(&self) -> usize {
        self.children.len().clamp(1, GROUP_COLUMNS)
    }

    fn rows(&self) -> usize {
        self.children.len().div_ceil(self.columns())
    }

    fn slot(&self, index: usize) -> (f32, f32) {
        let (column, row) = (index % self.columns(), index / self.columns());
        (column as f32 * GROUP_CELL.w, row as f32 * GROUP_CELL.h)
    }

    fn grid(&self) -> (f32, f32) {
        (
            GROUP_MARGIN.0,
            GROUP_MARGIN.1 + GROUP_HEADER + GROUP_HEADER_GAP,
        )
    }

    /// Where the name is, for the box that edits it.
    pub fn title(&self) -> Area {
        let w = self.columns() as f32 * GROUP_CELL.w;
        let (x, y) = GROUP_MARGIN;
        Area::new(x + 10.0, y, w - 10.0 - GROUP_HEADER - 4.0, GROUP_HEADER)
    }

    pub fn lift(&mut self, id: &str) {
        let Some(home) = self.children.iter().position(|c| c.id == id) else {
            return;
        };
        self.lifted = Some(Lifted {
            id: id.into(),
            home,
            grab: None,
            at: self.slot(home),
        });
    }

    /// The pointer moved with an app; the others make room.
    pub fn carry(&mut self, x: f32, y: f32) {
        let (left, top) = self.grid();
        let (columns, count) = (self.columns(), self.children.len());
        let pointer = (x - left, y - top);
        let Some(lifted) = &mut self.lifted else {
            return;
        };
        let start = lifted.at;
        let (gx, gy) = *lifted
            .grab
            .get_or_insert((pointer.0 - start.0, pointer.1 - start.1));
        lifted.at = (pointer.0 - gx, pointer.1 - gy);
        let id = lifted.id.clone();
        let place = |v: f32, cell: f32, most: usize| {
            (((v + cell / 2.0) / cell).max(0.0) as usize).min(most)
        };
        let column = place(lifted.at.0, GROUP_CELL.w, columns - 1);
        let row = place(lifted.at.1, GROUP_CELL.h, (count - 1) / columns);
        let to = (row * columns + column).min(count - 1);
        self.reorder(&id, to);
    }

    fn reorder(&mut self, id: &str, to: usize) {
        let Some(now) = self.children.iter().position(|c| c.id == id) else {
            return;
        };
        if now == to {
            return;
        }
        let before: Vec<_> = (0..self.children.len()).map(|i| self.place(i)).collect();
        let mut order: Vec<usize> = (0..self.children.len()).collect();
        let held = order.remove(now);
        order.insert(to, held);
        let child = self.children.remove(now);
        self.children.insert(to, child);
        let since = Instant::now();
        for (i, was) in order.into_iter().enumerate() {
            if i != was && i != to {
                self.children[i].from = Some((before[was], since));
            }
        }
    }

    /// The app is let go: which one it is and its new place, if that changed.
    pub fn put_down(&mut self) -> Option<(String, usize)> {
        let lifted = self.lifted.take()?;
        let now = self.children.iter().position(|c| c.id == lifted.id)?;
        self.children[now].from = Some((lifted.at, Instant::now()));
        (now != lifted.home).then_some((lifted.id, now))
    }

    /// Where a cell is drawn now, from the grid's corner.
    fn place(&self, index: usize) -> (f32, f32) {
        let (child, to) = (&self.children[index], self.slot(index));
        if let Some(lifted) = self.lifted.as_ref().filter(|l| l.id == child.id) {
            return lifted.at;
        }
        let Some((from, since)) = child.from else {
            return to;
        };
        let share = since.elapsed().as_secs_f32() / GROUP_GLIDE.as_secs_f32();
        let rest = (1.0 - share.min(1.0)).powi(3);
        (to.0 + (from.0 - to.0) * rest, to.1 + (from.1 - to.1) * rest)
    }

    fn paint_child(&self, ui: &Ui, index: usize) -> Result<()> {
        let child = &self.children[index];
        let ((x, y), (left, top)) = (self.place(index), self.grid());
        let area = Area::new(left + x, top + y, GROUP_CELL.w, GROUP_CELL.h);
        let act = |make: fn(String, String) -> Action| make(self.key.clone(), child.id.clone());
        let touch = Touch {
            click: Some(act(Action::OpenChild)),
            menu: Some(act(Action::ChildMenu)),
            hold: Some(Action::LiftChild(child.id.clone())),
            ..Default::default()
        }
        .tip(&child.name);
        let held = self.lifted.as_ref().is_some_and(|l| l.id == child.id);
        if ui.touch(area, touch) || held {
            ui.page.fill(area, CELL_RADIUS, ui.hover())?;
        }
        let bar = child.running.then_some(child.active);
        let (images, picture) = (&self.images, &child.picture);
        GROUP_CELL.paint(ui, area, images, picture, &child.name, bar, self.scale)
    }
}

impl Sheet for Group {
    fn size(&self, _: &Painter) -> Result<(f32, f32)> {
        let w = self.columns() as f32 * GROUP_CELL.w + 2.0 * GROUP_MARGIN.0;
        let h = self.rows().min(VISIBLE_ROWS) as f32 * GROUP_CELL.h;
        Ok((w, self.grid().1 + h + GROUP_MARGIN.0))
    }

    fn moving(&self) -> bool {
        let gliding = |c: &Child| {
            c.from
                .is_some_and(|(_, since)| since.elapsed() < GROUP_GLIDE)
        };
        self.children.iter().any(gliding)
    }

    fn paint(&self, ui: &Ui) -> Result<()> {
        let title = self.title();
        let count = format!("앱 {}개", self.children.len());
        let count = ui.painter.line(&count, plain(GROUP_COUNT))?;
        let room = title.w - count.width - 10.0;
        let name = ui
            .painter
            .text(&self.name, bold(GROUP_TITLE), room.max(40.0), Wrap::Cut)?;
        let y = title.y + (title.h - name.height) / 2.0;
        ui.page.text(&name, title.x, y, ui.look.text)?;
        let edit = Area {
            w: name.width,
            ..title
        };
        ui.touch(
            edit,
            Touch::click(Action::Rename(self.key.clone())).tip("눌러서 이름 바꾸기"),
        );
        let x = title.x + name.width + 10.0;
        let y = title.y + (title.h - count.height) / 2.0;
        ui.page.text(&count, x, y, ui.ink(0x8C))?;

        let grid = Area::new(
            GROUP_MARGIN.0,
            self.grid().1,
            self.columns() as f32 * GROUP_CELL.w,
            self.rows().min(VISIBLE_ROWS) as f32 * GROUP_CELL.h,
        );
        let more = icon_button_area(grid.right(), title.y + title.h / 2.0);
        let touch = Touch::click(Action::GroupMenu(self.key.clone())).tip("묶음 메뉴");
        ui.icon_button(more, MORE, touch)?;

        ui.card(grid.inset(-CARD_RIM))?;
        ui.scrolled(grid, self.rows() as f32 * GROUP_CELL.h, || {
            let held = |i: &usize| {
                let lifted = self.lifted.as_ref();
                lifted.is_some_and(|l| l.id == self.children[*i].id)
            };
            let (held, resting): (Vec<_>, Vec<_>) = (0..self.children.len()).partition(held);
            for i in resting {
                self.paint_child(ui, i)?;
            }
            for i in held {
                let ((x, y), (left, top)) = (self.place(i), self.grid());
                let area = Area::new(left + x, top + y, GROUP_CELL.w, GROUP_CELL.h);
                ui.page.faded(area, GROUP_LIFT_OPACITY, || {
                    ui.page.scaled(area, GROUP_LIFT, || self.paint_child(ui, i))
                })?;
            }
            Ok(())
        })
    }
}

// ---- the files of a folder ------------------------------------------------------------------------------

pub const STACK_MOST: usize = 80;
const STACK_COLUMNS: usize = 5;
const STACK_CELL: Cell = Cell {
    icon: 48.0,
    w: 96.0,
    h: 104.0,
    font: 11.5,
};
const STACK_MARGIN: (f32, f32) = (16.0, 12.0);
const STACK_HEADER: f32 = 24.0;
const STACK_HEADER_GAP: f32 = 8.0;
const STACK_FOOTER: f32 = 11.5;
const STACK_FOOTER_HIGH: f32 = 28.0;

pub struct Stack {
    pub key: String,
    pub folder: String,
    name: String,
    by_name: bool,
    entries: Vec<Entry>,
    footer: String,
    images: Rc<Images>,
    scale: f32,
}

impl Stack {
    pub fn new(
        key: String,
        folder: String,
        name: String,
        by_name: bool,
        images: Rc<Images>,
        scale: f32,
    ) -> Self {
        Self {
            key,
            folder,
            name,
            by_name,
            entries: Vec::new(),
            footer: String::new(),
            images,
            scale,
        }
    }

    pub fn by_name(&self) -> bool {
        self.by_name
    }

    pub fn sort(&mut self, by_name: bool) {
        self.by_name = by_name;
    }

    pub fn fill(&mut self, read: std::io::Result<(Vec<Entry>, usize)>) {
        (self.entries, self.footer) = match read {
            Ok((_, 0)) => (Vec::new(), "폴더가 비어 있습니다.".into()),
            Ok((entries, total)) if total > entries.len() => {
                let shown = entries.len();
                let text = format!(
                    "항목 {total}개 중 {shown}개 표시 · 나머지는 탐색기에서 볼 수 있습니다."
                );
                (entries, text)
            }
            Ok((entries, total)) => (entries, format!("항목 {total}개")),
            Err(e) => {
                crate::log::warn(format!("cannot read folder {}: {e}", self.folder));
                let text = if std::path::Path::new(&self.folder).is_dir() {
                    "폴더를 읽을 수 없습니다."
                } else {
                    "폴더를 찾을 수 없습니다."
                };
                (Vec::new(), text.into())
            }
        };
    }

    fn rows(&self) -> usize {
        self.entries.len().div_ceil(STACK_COLUMNS)
    }
}

impl Sheet for Stack {
    fn size(&self, _: &Painter) -> Result<(f32, f32)> {
        let (x, y) = STACK_MARGIN;
        let w = STACK_COLUMNS as f32 * STACK_CELL.w + x + SCROLL_GUTTER.max(x);
        let grid = self.rows().min(VISIBLE_ROWS) as f32 * STACK_CELL.h;
        let h = y + STACK_HEADER + STACK_HEADER_GAP + grid + STACK_FOOTER_HIGH + y;
        Ok((w, h))
    }

    fn paint(&self, ui: &Ui) -> Result<()> {
        let (x, y) = STACK_MARGIN;
        let (right, middle) = (
            x + STACK_COLUMNS as f32 * STACK_CELL.w,
            y + STACK_HEADER / 2.0,
        );
        let open = Touch::click(Action::OpenFile(self.folder.clone()));
        let left = ui.link(right, middle, "탐색기에서 열기", open)?;
        let (label, next) = if self.by_name {
            ("이름순 ▾", "date")
        } else {
            ("최신순 ▾", "name")
        };
        let sort = Touch::click(Action::Sort(self.key.clone(), next));
        let left = ui.link(left - LINK_GAP, middle, label, sort)?;
        let title = Area::new(x + 4.0, y, left - LINK_GAP - x - 4.0, STACK_HEADER);
        ui.label(&self.name, bold(15.0), title, ui.look.text)?;

        let grid = Area::new(
            x,
            y + STACK_HEADER + STACK_HEADER_GAP,
            STACK_COLUMNS as f32 * STACK_CELL.w,
            self.rows().min(VISIBLE_ROWS) as f32 * STACK_CELL.h,
        );
        if !self.entries.is_empty() {
            ui.card(grid.inset(-CARD_RIM))?;
        }
        ui.scrolled(grid, self.rows() as f32 * STACK_CELL.h, || {
            for (i, entry) in self.entries.iter().enumerate() {
                let (column, row) = (i % STACK_COLUMNS, i / STACK_COLUMNS);
                let area = Area::new(
                    grid.x + column as f32 * STACK_CELL.w,
                    grid.y + row as f32 * STACK_CELL.h,
                    STACK_CELL.w,
                    STACK_CELL.h,
                );
                let path = || entry.path.clone();
                let touch = Touch {
                    click: Some(Action::OpenFile(path())),
                    menu: Some(Action::FileMenu(path())),
                    drag: Some(Action::DragFile(path())),
                    ..Default::default()
                };
                let modified = written(entry.modified);
                if ui.touch(
                    area,
                    touch.tip(format!("{}\n수정한 날짜: {modified}", entry.name)),
                ) {
                    ui.page.fill(area, CELL_RADIUS, ui.hover())?;
                }
                let picture = Picture::Single(vec![Source::Thumbnail(path())]);
                let (images, name) = (&self.images, &entry.name);
                STACK_CELL.paint(ui, area, images, &picture, name, None, self.scale)?;
            }
            Ok(())
        })?;
        let footer = Area::new(x + 4.0, grid.bottom() + 12.0, grid.w - 8.0, 16.0);
        ui.label(&self.footer, plain(STACK_FOOTER), footer, ui.ink(0xA6))?;
        Ok(())
    }
}

// ---- the tray's icons -----------------------------------------------------------------------------------

const TRAY_COLUMNS: usize = 6;
const TRAY_CELL: f32 = 40.0;
pub const TRAY_ICON: f32 = 20.0;
const TRAY_MARGIN: f32 = 16.0;
/// Around the texts.
const TRAY_INDENT: f32 = 4.0;
const TRAY_GAP: f32 = 12.0;
const TRAY_FOOTER: &str = "시스템 아이콘(네트워크·소리·배터리)은 빠른 설정 타일에 있습니다.";
const TRAY_EMPTY: &str = "표시할 아이콘이 없습니다.";

pub struct TrayCell {
    pub number: u32,
    pub title: String,
    pub image: Option<Icon>,
}

pub struct TrayGrid {
    key: String,
    pub cells: Vec<TrayCell>,
}

impl TrayGrid {
    pub fn new(key: String, cells: Vec<TrayCell>) -> Self {
        Self { key, cells }
    }

    /// Windows' own icons, for checks.
    pub fn sample(scale: f32) -> Result<Self> {
        let size = (TRAY_ICON * scale).round() as i32;
        let kinds = [IDI_APPLICATION, IDI_WARNING, IDI_INFORMATION, IDI_SHIELD];
        let cell = |i: usize| -> Result<TrayCell> {
            let icon = unsafe { LoadIconW(None, kinds[i % kinds.len()])? };
            Ok(TrayCell {
                number: i as u32,
                title: format!("{i}"),
                image: Some(crate::shell::from_icon(icon, size)?),
            })
        };
        let cells = (0..9).map(cell).collect::<Result<_>>()?;
        Ok(Self::new(String::new(), cells))
    }

    fn width() -> f32 {
        TRAY_COLUMNS as f32 * TRAY_CELL
    }

    fn rows(&self) -> f32 {
        self.cells.len().div_ceil(TRAY_COLUMNS).max(1) as f32 * TRAY_CELL
    }

    fn footer(painter: &Painter) -> Result<Text> {
        let width = Self::width() - 2.0 * TRAY_INDENT;
        painter.text(TRAY_FOOTER, plain(11.0), width, Wrap::Two)
    }
}

impl Sheet for TrayGrid {
    fn size(&self, painter: &Painter) -> Result<(f32, f32)> {
        let footer = Self::footer(painter)?.height;
        let height = self.rows() + TRAY_GAP + footer + 2.0 * TRAY_MARGIN;
        Ok((Self::width() + 2.0 * TRAY_MARGIN, height))
    }

    fn paint(&self, ui: &Ui) -> Result<()> {
        let grid = Area::new(TRAY_MARGIN, TRAY_MARGIN, Self::width(), self.rows());
        ui.card(grid.inset(-CARD_RIM))?;
        for (i, cell) in self.cells.iter().enumerate() {
            let (column, row) = (i % TRAY_COLUMNS, i / TRAY_COLUMNS);
            let x = TRAY_MARGIN + column as f32 * TRAY_CELL;
            let y = TRAY_MARGIN + row as f32 * TRAY_CELL;
            let area = Area::new(x, y, TRAY_CELL, TRAY_CELL);
            let title = cell.title.trim();
            let touch = Touch {
                raw: Some(cell.number),
                tip: (!title.is_empty()).then(|| title.into()),
                ..Default::default()
            };
            if ui.touch(area, touch) {
                ui.page.fill(area, CELL_RADIUS, ui.hover())?;
            }
            if let Some(image) = &cell.image {
                ui.page
                    .image(image, area.middle(TRAY_ICON, TRAY_ICON), 1.0)?;
            }
        }
        let x = TRAY_MARGIN + TRAY_INDENT;
        if self.cells.is_empty() {
            let area = Area::new(x, TRAY_MARGIN, Self::width(), TRAY_CELL);
            ui.label(TRAY_EMPTY, plain(12.0), area, ui.ink(0xB3))?;
        }
        let y = TRAY_MARGIN + self.rows() + TRAY_GAP;
        ui.page.text(&Self::footer(ui.painter)?, x, y, ui.ink(0xA6))
    }
}

// ---- which of them is open ------------------------------------------------------------------------------

pub enum Open {
    Menu(MenuSheet),
    Preview(String, Preview),
    Group(Group),
    Stack(Stack),
    Tray(TrayGrid),
    Volume(VolumeSheet),
    Media(Box<MediaSheet>),
    Ai(AiSheet),
    Update(UpdateSheet),
}

impl Open {
    pub fn sheet(&self) -> &dyn Sheet {
        match self {
            Self::Menu(sheet) => sheet,
            Self::Preview(_, sheet) => sheet,
            Self::Group(sheet) => sheet,
            Self::Stack(sheet) => sheet,
            Self::Tray(sheet) => sheet,
            Self::Volume(sheet) => sheet,
            Self::Media(sheet) => &**sheet,
            Self::Ai(sheet) => sheet,
            Self::Update(sheet) => sheet,
        }
    }

    /// The app or tile on the dock it belongs to. A click there opens what it opens even over its menu.
    pub fn key(&self) -> &str {
        match self {
            Self::Menu(_) => "",
            Self::Preview(key, _) => key,
            Self::Group(sheet) => &sheet.key,
            Self::Stack(sheet) => &sheet.key,
            Self::Tray(sheet) => &sheet.key,
            Self::Volume(sheet) => &sheet.key,
            Self::Media(sheet) => &sheet.key,
            Self::Ai(sheet) => &sheet.key,
            Self::Update(_) => UPDATE_KEY,
        }
    }
}

//! What opens from the widgets: the volume mixer, the player and the AI usage.

use super::Action;
use crate::ai::{self, Limit, Tool, Usage};
use crate::audio::{Level, Program};
use crate::flyout::{
    CARD_GAP, CARD_RADIUS, FAINT, MUTED, PADDING, Sheet, Slider, Touch, Ui, icon_button_area,
};
use crate::images::Images;
use crate::look::fade;
use crate::media::{Command, Line, Track};
use crate::paint::{Area, Fill, Font, Painter, Wrap, bold, icons, plain};
use crate::shell::{Icon, Picture, Source};
use crate::widgets::{self, NEXT, NOTE, PAUSE, PLAY, PREVIOUS, VOLUME_FULL, ai_badge, percent};
use crate::{log, when};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::UI::Color;
use windows::core::Result;

const REFRESH: &str = "\u{E72C}";
const OPEN: &str = "\u{E8A7}";

/// A slider that is muted still shows its level.
const MUTED_FILL: u8 = 0x60;
const LINE: u8 = 0x26;

/// A program's icon beside its slider.
const APP_ICON: f32 = 22.0;
const APP_BAR: f32 = 8.0;
const APP_HIT: f32 = 24.0;
const APP_TEXT: f32 = 12.0;
const APP_TEXT_HIGH: f32 = 16.0;
const APP_PERCENT: f32 = 34.0;
/// "음소거" is wider than any percent.
const APP_PERCENT_GAP: f32 = 4.0;

/// The slider, and the level or "음소거" to its right, in one line.
fn level_line(ui: &Ui, line: Area, level: &Level, shown: f32, slider: Slider) -> Result<()> {
    let text = if level.muted {
        "음소거".into()
    } else {
        percent(shown)
    };
    let text = ui.painter.line(&text, plain(APP_TEXT).digits())?;
    let y = line.y + (line.h - text.height) / 2.0;
    ui.page
        .text(&text, line.right() - text.width, y, ui.ink(MUTED))?;
    let bar = Area {
        w: line.w - (text.width + APP_PERCENT_GAP).max(APP_PERCENT),
        ..line
    };
    ui.slider(bar, APP_BAR, shown, level_fill(ui, level), slider)
}

fn level_fill(ui: &Ui, level: &Level) -> Color {
    if level.muted {
        ui.ink(MUTED_FILL)
    } else {
        ui.look.accent
    }
}

// ---- the volume -----------------------------------------------------------------------------------------

/// Between a card's edge and what is on it.
const INSET: f32 = 14.0;
const VOLUME_WIDTH: f32 = 304.0;
const VOLUME_BUTTON: f32 = 36.0;
const VOLUME_GLYPH: f32 = 15.0;
const VOLUME_TEXT: f32 = 15.0;
const VOLUME_BAR: f32 = 32.0;
const VOLUME_HIT: f32 = 40.0;
const VOLUME_GAP: f32 = 8.0;
const OUTPUT: f32 = 12.0 + VOLUME_BUTTON + VOLUME_GAP + VOLUME_HIT + 8.0;
const MIXER_ABOVE: f32 = 12.0 + APP_TEXT_HIGH + 4.0;
const MIXER_BELOW: f32 = 6.0;
const MIXER_MOST: f32 = 320.0;
const MIXER_ROW: f32 = 4.0 + APP_TEXT_HIGH + 2.0 + APP_HIT + 4.0;
const MIXER_MUTED: f32 = 0.45;

struct Row {
    program: Program,
    level: Level,
}

pub struct VolumeSheet {
    pub key: String,
    /// The output's name and level; no level without an output.
    name: String,
    level: Option<Level>,
    rows: Vec<Row>,
    /// The slider that is held, and where: what Windows says about it comes late.
    held: Option<(Slider, f32)>,
    images: Rc<Images>,
    scale: f32,
}

impl VolumeSheet {
    pub fn new(key: String, images: Rc<Images>, scale: f32) -> Self {
        Self {
            key,
            name: String::new(),
            level: None,
            rows: Vec::new(),
            held: None,
            images,
            scale,
        }
    }

    pub fn sample(images: Rc<Images>, scale: f32) -> Self {
        let mut sheet = Self::new(String::new(), images, scale);
        let level = |volume, muted| Level { volume, muted };
        sheet.follow("스피커(Realtek(R) Audio)".into(), Some(level(0.42, false)));
        let row = |exe: Option<&str>, name: &str, volume, muted| Row {
            program: Program::named(exe.map(Into::into), name),
            level: level(volume, muted),
        };
        sheet.rows = vec![
            row(
                Some(r"C:\Windows\explorer.exe"),
                "Windows 탐색기",
                1.0,
                false,
            ),
            row(
                Some(r"C:\Windows\System32\mspaint.exe"),
                "아주 긴 이름을 가진 프로그램은 끝이 잘려서 보입니다 정말로",
                0.3,
                true,
            ),
            row(None, "시스템 소리", 0.65, false),
        ];
        sheet
    }

    pub fn follow(&mut self, name: String, level: Option<Level>) {
        (self.name, self.level) = (name, level);
    }

    /// The programs as they are now. The same ones keep their order, so that no row jumps while a sound comes and goes.
    pub fn mix(&mut self, programs: Vec<Program>) {
        let same = programs.len() == self.rows.len()
            && programs.iter().all(|p| self.row(&p.key()).is_some());
        if !same && matches!(self.held, Some((Slider::AppVolume(_), _))) {
            return;
        }
        let mut rows: Vec<Row> = programs
            .into_iter()
            .filter_map(|program| {
                let level = program.level()?;
                Some(Row { program, level })
            })
            .collect();
        if same {
            let place = |row: &Row| {
                let key = row.program.key();
                self.rows.iter().position(|r| r.program.key() == key)
            };
            rows.sort_by_cached_key(place);
        }
        self.rows = rows;
    }

    fn row(&self, key: &str) -> Option<usize> {
        self.rows.iter().position(|r| r.program.key() == key)
    }

    /// A slider is at this value; none once it is let go.
    pub fn hold(&mut self, held: Option<(Slider, f32)>) {
        self.held = held;
    }

    pub fn change(&mut self, key: &str, change: impl FnOnce(&Program)) {
        let Some(at) = self.row(key) else { return };
        let row = &mut self.rows[at];
        change(&row.program);
        if let Some(level) = row.program.level() {
            row.level = level;
        }
    }

    fn shown(&self, slider: &Slider, level: &Level) -> f32 {
        match &self.held {
            Some((held, value)) if held == slider => *value,
            _ => level.volume,
        }
    }

    fn list(&self) -> f32 {
        self.rows.len() as f32 * MIXER_ROW
    }

    fn paint_row(&self, ui: &Ui, row: &Row, area: Area) -> Result<()> {
        let button = Area::new(area.x - 4.0, area.y, 30.0, area.h).middle(30.0, 30.0);
        let tip = if row.level.muted {
            "음소거 해제"
        } else {
            "음소거"
        };
        let mute = Touch::click(Action::MuteProgram(row.program.key())).tip(tip);
        if ui.touch(button, mute) {
            ui.page.fill(button, button.h / 2.0, ui.ink(0x1A))?;
        }
        let opacity = if row.level.muted { MIXER_MUTED } else { 1.0 };
        match &row.program.exe {
            Some(exe) => {
                let picture = Picture::Single(vec![Source::Item(exe.clone())]);
                if let Some(icon) = self.images.get(&picture, APP_ICON * self.scale) {
                    let place = button.middle(APP_ICON, APP_ICON);
                    ui.page.image(&icon, place, opacity)?;
                }
            }
            None => {
                let ink = ui.ink((255.0 * opacity) as u8);
                ui.page
                    .centred(VOLUME_FULL, icons(VOLUME_GLYPH), button, ink)?;
            }
        }
        let x = button.right() + 6.0;
        let name = Area::new(x, area.y + 4.0, area.right() - x, APP_TEXT_HIGH);
        ui.touch(name, Touch::default().tip(row.program.name.clone()));
        ui.label(&row.program.name, plain(APP_TEXT), name, ui.look.text)?;
        let line = Area::new(x, name.bottom() + 2.0, name.w, APP_HIT);
        let slider = Slider::AppVolume(row.program.key());
        let shown = self.shown(&slider, &row.level);
        level_line(ui, line, &row.level, shown, slider)
    }
}

impl Sheet for VolumeSheet {
    fn size(&self, _: &Painter) -> Result<(f32, f32)> {
        let mixer = if self.rows.is_empty() {
            0.0
        } else {
            CARD_GAP + MIXER_ABOVE + self.list().min(MIXER_MOST) + MIXER_BELOW
        };
        let width = VOLUME_WIDTH + 2.0 * (INSET + PADDING);
        Ok((width, 2.0 * PADDING + OUTPUT + mixer))
    }

    fn paint(&self, ui: &Ui) -> Result<()> {
        let x = PADDING + INSET;
        let output = Area::new(PADDING, PADDING, VOLUME_WIDTH + 2.0 * INSET, OUTPUT);
        ui.card(output)?;
        let head = Area::new(x, output.y + 12.0, VOLUME_WIDTH, VOLUME_BUTTON);
        let button = Area {
            w: VOLUME_BUTTON,
            ..head
        };
        let silent = Level {
            volume: 0.0,
            muted: true,
        };
        let level = self.level.as_ref().unwrap_or(&silent);
        let tip = if level.muted {
            "음소거 해제"
        } else {
            "음소거"
        };
        let touch = Touch::click(Action::ToggleMute).tip(tip);
        let glyph = widgets::volume_glyph(self.level.as_ref());
        if self.level.is_some() {
            ui.round_button(button, glyph, VOLUME_GLYPH, true, touch)?;
        } else {
            let font = icons(VOLUME_GLYPH);
            ui.page.centred(glyph, font, button, ui.ink(DISABLED))?;
        }

        let shown = self.shown(&Slider::Volume, level);
        let text = match self.level {
            Some(_) => percent(shown),
            None => "–".into(),
        };
        let text = ui.painter.line(&text, plain(VOLUME_TEXT).digits())?;
        let left = head.right() - 2.0 - text.width;
        let top = head.y + (head.h - text.height) / 2.0;
        ui.page.text(&text, left, top, ui.look.text)?;
        let name = match self.level {
            Some(_) => self.name.as_str(),
            None => "출력 장치 없음",
        };
        let from = button.right() + 12.0;
        let area = Area::new(from, head.y, left - 10.0 - from, head.h);
        ui.touch(area, Touch::default().tip(name));
        ui.label(name, bold(VOLUME_TEXT), area, ui.look.text)?;

        let bar = Area::new(x, head.bottom() + VOLUME_GAP, VOLUME_WIDTH, VOLUME_HIT);
        let fill = level_fill(ui, level);
        if self.level.is_some() {
            ui.slider(bar, VOLUME_BAR, shown, fill, Slider::Volume)?;
        } else {
            ui.bar(bar, VOLUME_BAR, 0.0, fill)?;
        }
        if self.rows.is_empty() {
            return Ok(());
        }
        let shown = self.list().min(MIXER_MOST);
        let mixer = Area {
            y: output.bottom() + CARD_GAP,
            h: MIXER_ABOVE + shown + MIXER_BELOW,
            ..output
        };
        ui.card(mixer)?;
        let title = Area::new(x, mixer.y + 12.0, VOLUME_WIDTH, APP_TEXT_HIGH);
        ui.label("앱 볼륨", plain(APP_TEXT), title, ui.ink(MUTED))?;
        let list = self.list();
        let view = Area::new(x, title.bottom() + 4.0, VOLUME_WIDTH, shown);
        // The icons' plates reach a little over the text's edge.
        let view = Area::new(view.x - 4.0, view.y, view.w + 4.0, view.h);
        ui.scrolled(view, list, || {
            for (i, row) in self.rows.iter().enumerate() {
                let y = view.y + i as f32 * MIXER_ROW;
                self.paint_row(ui, row, Area::new(x, y, VOLUME_WIDTH, MIXER_ROW))?;
            }
            Ok(())
        })
    }
}

// ---- what plays -----------------------------------------------------------------------------------------

const MEDIA_MARGIN: (f32, f32, f32) = (16.0, 16.0, 14.0);
pub const MEDIA_ART: f32 = 288.0;
const MEDIA_CORNER: f32 = CARD_RADIUS;
/// The card with the app's volume; its content is narrower than the picture.
const MEDIA_CARD: f32 = 2.0 * 16.0 + MEDIA_ART - 2.0 * PADDING;
const MEDIA_VOLUME: f32 = MEDIA_CARD - 2.0 * INSET;
const MEDIA_NOTE: f32 = 72.0;
const MEDIA_PLATE: u8 = 0x1F;
const MEDIA_TITLE: (f32, f32) = (17.0, 23.0);
const MEDIA_ARTIST: (f32, f32) = (13.0, 18.0);
const MEDIA_SEEK_BAR: f32 = 4.0;
const MEDIA_SEEK_HIT: f32 = 16.0;
const MEDIA_TIMES: (f32, f32) = (11.0, 15.0);
const MEDIA_PLAY: (f32, f32) = (48.0, 20.0);
const MEDIA_SKIP: (f32, f32) = (40.0, 16.0);
const MEDIA_BUTTON_GAP: f32 = 18.0;
const DISABLED: u8 = 0x50;
const HOSTED: &str = "웹 앱은 브라우저 안에서 소리가 나서, 브라우저 전체 소리가 함께 바뀌어요.";

/// The playing app's own volume.
pub struct AppVolume {
    pub program: Program,
    level: Level,
    /// The app's name, and where its icon comes from.
    name: String,
    icon: Source,
}

impl AppVolume {
    pub fn new(program: Program, name: String, icon: Source) -> Option<Self> {
        let level = program.level()?;
        Some(Self {
            program,
            level,
            name,
            icon,
        })
    }
}

pub struct MediaSheet {
    pub key: String,
    pub track: Track,
    large: Option<Icon>,
    pub volume: Option<AppVolume>,
    held: Option<(Slider, f32)>,
    images: Rc<Images>,
    scale: f32,
}

impl MediaSheet {
    pub fn new(key: String, track: Track, images: Rc<Images>, scale: f32) -> Self {
        let mut sheet = Self {
            key,
            track,
            large: None,
            volume: None,
            held: None,
            images,
            scale,
        };
        sheet.load();
        sheet
    }

    pub fn sample(images: Rc<Images>, scale: f32) -> Self {
        let mut sheet = Self::new(String::new(), Track::sample(), images, scale);
        sheet.volume = Some(AppVolume {
            program: Program::named(Some(r"C:\Windows\explorer.exe".into()), "Edge"),
            level: Level {
                volume: 0.8,
                muted: false,
            },
            name: "Microsoft Edge".into(),
            icon: Source::Item(r"C:\Windows\explorer.exe".into()),
        });
        if let Some(volume) = &mut sheet.volume {
            volume.program.hosted = true;
        }
        sheet
    }

    fn load(&mut self) {
        let size = (MEDIA_ART * self.scale).round() as i32;
        let art = self.track.art.as_ref().map(|art| art.large(size));
        self.large = art.and_then(|art| {
            art.inspect_err(|e| log::warn(format!("the album art is unreadable: {e}")))
                .ok()
        });
    }

    pub fn follow(&mut self, track: Track) {
        if track.app != self.track.app {
            self.volume = None;
        }
        let same = match (&track.art, &self.track.art) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        self.track = track;
        if !same {
            self.load();
        }
    }

    /// Reads the app's level again. False when it is not known any more.
    pub fn listen(&mut self) -> bool {
        let Some(volume) = &mut self.volume else {
            return false;
        };
        match volume.program.level() {
            Some(level) => volume.level = level,
            None => self.volume = None,
        }
        self.volume.is_some()
    }

    pub fn hold(&mut self, held: Option<(Slider, f32)>) {
        self.held = held;
    }

    fn held(&self, slider: &Slider) -> Option<f32> {
        let (held, value) = self.held.as_ref()?;
        (held == slider).then_some(*value)
    }

    fn note(&self, painter: &Painter) -> Result<Option<crate::paint::Text>> {
        let hosted = self.volume.as_ref().is_some_and(|v| v.program.hosted);
        let text = || painter.text(HOSTED, plain(11.0), MEDIA_VOLUME, Wrap::Lines);
        hosted.then(text).transpose()
    }

    fn volume_card(&self, painter: &Painter) -> Result<f32> {
        let note = self.note(painter)?.map_or(0.0, |n| 2.0 + n.height);
        Ok(10.0 + APP_TEXT_HIGH + 4.0 + APP_HIT + note + 10.0)
    }

    fn paint_line(&self, ui: &Ui, line: &Line, x: f32, y: f32) -> Result<()> {
        let Some((at, length)) = line.now() else {
            return Ok(());
        };
        let held = self.held(&Slider::Position);
        let share = held.unwrap_or((at / length) as f32);
        let bar = Area::new(x, y, MEDIA_ART, MEDIA_SEEK_HIT);
        if line.can_seek {
            let ink = ui.look.text;
            ui.slider(bar, MEDIA_SEEK_BAR, share, ink, Slider::Position)?;
        } else {
            let track = bar.middle(bar.w, MEDIA_SEEK_BAR);
            let radius = MEDIA_SEEK_BAR / 2.0;
            ui.page.fill(track, radius, ui.ink(LINE))?;
            let part = Area {
                w: track.w * share,
                ..track
            };
            ui.page.inside(part, (0.0, 0.0), || {
                ui.page.fill(track, radius, ui.look.text)
            })?;
        }
        let at = held.map_or(at, |share| share as f64 * length);
        let font = plain(MEDIA_TIMES.0).digits();
        let (at, all) = (
            ui.painter.line(&clock(at), font)?,
            ui.painter.line(&clock(length), font)?,
        );
        ui.page.text(&at, x, bar.bottom(), ui.ink(FAINT))?;
        ui.page
            .text(&all, bar.right() - all.width, bar.bottom(), ui.ink(FAINT))
    }
}

/// "3:07", "1:02:03".
fn clock(seconds: f64) -> String {
    let s = seconds as u64;
    match s / 3600 {
        0 => format!("{}:{:02}", s / 60, s % 60),
        hours => format!("{hours}:{:02}:{:02}", s / 60 % 60, s % 60),
    }
}

impl Sheet for MediaSheet {
    fn size(&self, painter: &Painter) -> Result<(f32, f32)> {
        let (side, top, bottom) = MEDIA_MARGIN;
        let mut height = top + MEDIA_ART + 14.0 + MEDIA_TITLE.1 + 2.0 + MEDIA_ARTIST.1;
        if self.track.line.now().is_some() {
            height += 10.0 + MEDIA_SEEK_HIT + MEDIA_TIMES.1;
        }
        height += 4.0 + MEDIA_PLAY.0;
        if self.volume.is_some() {
            let card = self.volume_card(painter)?;
            return Ok((MEDIA_ART + 2.0 * side, height + 12.0 + card + PADDING));
        }
        Ok((MEDIA_ART + 2.0 * side, height + bottom))
    }

    fn paint(&self, ui: &Ui) -> Result<()> {
        let (x, top, _) = MEDIA_MARGIN;
        let track = &self.track;
        let art = Area::new(x, top, MEDIA_ART, MEDIA_ART);
        match &self.large {
            Some(picture) => ui
                .page
                .rounded(art, MEDIA_CORNER, || ui.page.image(picture, art, 1.0))?,
            None => {
                ui.page.fill(art, MEDIA_CORNER, ui.ink(MEDIA_PLATE))?;
                ui.page
                    .centred(NOTE, icons(MEDIA_NOTE), art, ui.ink(FAINT))?;
            }
        }
        let title = Area::new(x, art.bottom() + 14.0, MEDIA_ART, MEDIA_TITLE.1);
        ui.touch(title, Touch::default().tip(track.title.clone()));
        ui.label(&track.title, bold(MEDIA_TITLE.0), title, ui.look.text)?;
        let artist = Area::new(x, title.bottom() + 2.0, MEDIA_ART, MEDIA_ARTIST.1);
        ui.label(&track.artist, plain(MEDIA_ARTIST.0), artist, ui.ink(MUTED))?;
        let mut y = artist.bottom();
        if track.line.now().is_some() {
            y += 10.0;
            self.paint_line(ui, &track.line, x, y)?;
            y += MEDIA_SEEK_HIT + MEDIA_TIMES.1;
        }

        let row = Area::new(x, y + 4.0, MEDIA_ART, MEDIA_PLAY.0);
        let play = row.middle(MEDIA_PLAY.0, MEDIA_PLAY.0);
        let glyph = if track.line.playing { PAUSE } else { PLAY };
        let touch = Touch::click(Action::Media(Command::Toggle)).tip("재생/일시 정지");
        ui.round_button(play, glyph, MEDIA_PLAY.1, true, touch)?;
        let side = MEDIA_SKIP.0;
        let y = row.y + (row.h - side) / 2.0;
        let before = Area::new(play.x - MEDIA_BUTTON_GAP - side, y, side, side);
        let after = Area::new(play.right() + MEDIA_BUTTON_GAP, y, side, side);
        for (area, glyph, command, works, tip) in [
            (
                before,
                PREVIOUS,
                Command::Previous,
                track.can_previous,
                "이전 곡",
            ),
            (after, NEXT, Command::Next, track.can_next, "다음 곡"),
        ] {
            if works {
                let touch = Touch::click(Action::Media(command)).tip(tip);
                ui.round_button(area, glyph, MEDIA_SKIP.1, false, touch)?;
            } else {
                ui.page
                    .centred(glyph, icons(MEDIA_SKIP.1), area, ui.ink(DISABLED))?;
            }
        }

        let Some(volume) = &self.volume else {
            return Ok(());
        };
        let high = self.volume_card(ui.painter)?;
        let card = Area::new(PADDING, row.bottom() + 12.0, MEDIA_CARD, high);
        ui.card(card)?;
        let x = card.x + INSET;
        let name = Area::new(x, card.y + 10.0, MEDIA_VOLUME, APP_TEXT_HIGH);
        let text = format!("{} 볼륨", volume.name);
        ui.label(&text, plain(APP_TEXT), name, ui.ink(MUTED))?;
        let line = Area::new(x, name.bottom() + 4.0, MEDIA_VOLUME, APP_HIT);
        let picture = Picture::Single(vec![volume.icon.clone()]);
        if let Some(icon) = self.images.get(&picture, APP_ICON * self.scale) {
            let place = Area {
                w: APP_ICON,
                ..line
            };
            ui.page
                .image(&icon, place.middle(APP_ICON, APP_ICON), 1.0)?;
        }
        let from = APP_ICON + 10.0;
        let rest = Area::new(line.x + from, line.y, line.w - from, line.h);
        let shown = self.held(&Slider::Player).unwrap_or(volume.level.volume);
        level_line(ui, rest, &volume.level, shown, Slider::Player)?;
        if let Some(note) = self.note(ui.painter)? {
            ui.page.text(&note, x, line.bottom() + 2.0, ui.ink(FAINT))?;
        }
        Ok(())
    }
}

// ---- AI usage -------------------------------------------------------------------------------------------

const AI_MARGIN: (f32, f32, f32) = (PADDING, PADDING, PADDING);
const AI_WIDTH: f32 = 344.0;
const AI_TITLE: (f32, f32) = (17.0, 23.0);
const AI_TIME: (f32, f32) = (11.0, 15.0);
const AI_HEAD: f32 = 2.0 + AI_TITLE.1 + 1.0 + AI_TIME.1 + 12.0;
const AI_TAB: (f32, f32) = (12.5, 5.0 + 17.0 + 6.0);
const AI_TABS_PADDING: f32 = 3.0;
const AI_TABS_BELOW: f32 = CARD_GAP;
const AI_CARD_GAP: f32 = CARD_GAP;
/// Around a card's content: left, top, right and bottom.
const AI_CARD: (f32, f32, f32, f32) = (14.0, 12.0, 14.0, 14.0);
const AI_CARD_HEAD: f32 = 30.0;
const AI_CARD_ICON: f32 = 26.0;
const RING: f32 = 96.0;
const RING_STROKE: f32 = 9.0;
const RING_SWEEP: Duration = Duration::from_millis(700);
const AI_LEFT: (f32, f32) = (12.5, 17.0);
const AI_SIGN_IN: f32 = 6.0 + 17.0 + 7.0;
const AI_CHIP: f32 = 6.0 + 15.0 + 6.0;
const PANEL: u8 = 0x0E;
const SIGN_IN: &str = "다시 로그인";

const VIEWS: [(&str, &str, &[Tool]); 3] = [
    ("claude", "Claude", &[Tool::Claude]),
    ("codex", "GPT", &[Tool::Codex]),
    ("both", "나눔", &[Tool::Claude, Tool::Codex]),
];

/// A ring on its way from one value to another.
struct Sweep {
    ring: (Tool, usize),
    from: f64,
    to: f64,
    since: Instant,
}

impl Sweep {
    fn now(&self) -> f64 {
        let share = self.since.elapsed().as_secs_f64() / RING_SWEEP.as_secs_f64();
        let rest = (1.0 - share.min(1.0)).powi(3);
        self.to + (self.from - self.to) * rest
    }
}

pub struct AiSheet {
    pub key: String,
    usage: Usage,
    view: String,
    sweeps: Vec<Sweep>,
    images: Rc<Images>,
}

impl AiSheet {
    pub fn new(key: String, usage: Usage, view: String, images: Rc<Images>) -> Self {
        let mut sheet = Self {
            key,
            usage: Usage::default(),
            view: String::new(),
            sweeps: Vec::new(),
            images,
        };
        sheet.follow(usage, view);
        sheet
    }

    /// All rings where they belong.
    pub fn settle(&mut self) {
        for sweep in &mut self.sweeps {
            sweep.from = sweep.to;
        }
    }

    pub fn follow(&mut self, usage: Usage, view: String) {
        let shape = |s: &Self| {
            let claude = &s.usage.claude;
            let rings: Vec<_> = s.rings().map(|(ring, ..)| ring).collect();
            (rings, claude.note, claude.sign_in)
        };
        let before = shape(self);
        (self.usage, self.view) = (usage, view);
        // With other rings everything starts anew, as if it had just opened.
        let anew = before != shape(self);
        let sweep = |(ring, _, limit): ((Tool, usize), &str, Limit)| {
            let known = self.sweeps.iter().find(|s| s.ring == ring);
            let to = limit.percent();
            match known.filter(|_| !anew) {
                Some(s) if s.to == to => (ring, s.from, to, s.since),
                Some(s) => (ring, s.now(), to, Instant::now()),
                None => (ring, 0.0, to, Instant::now()),
            }
        };
        let sweeps: Vec<_> = self.rings().map(sweep).collect();
        self.sweeps = sweeps
            .into_iter()
            .map(|(ring, from, to, since)| Sweep {
                ring,
                from,
                to,
                since,
            })
            .collect();
    }

    fn tools(&self) -> &'static [Tool] {
        ai::shown(&self.view, &self.usage)
    }

    fn limits(&self, tool: Tool) -> [(&'static str, Option<Limit>); 2] {
        let (session, week) = match tool {
            Tool::Claude => (self.usage.claude.session, self.usage.claude.week),
            Tool::Codex => (self.usage.codex.session, self.usage.codex.week),
        };
        [("5시간", session), ("주간", week)]
    }

    /// Every ring that is shown.
    fn rings(&self) -> impl Iterator<Item = ((Tool, usize), &'static str, Limit)> {
        self.tools().iter().flat_map(|&tool| self.rings_of(tool))
    }

    fn rings_of(&self, tool: Tool) -> Vec<((Tool, usize), &'static str, Limit)> {
        if self.note(tool).is_some() {
            return Vec::new();
        }
        let limits = self.limits(tool).into_iter().enumerate();
        limits
            .filter_map(|(i, (name, limit))| Some(((tool, i), name, limit?)))
            .collect()
    }

    /// In place of the rings.
    fn note(&self, tool: Tool) -> Option<&'static str> {
        let said = match tool {
            Tool::Claude => self.usage.claude.note,
            Tool::Codex => None,
        };
        let none = self.limits(tool).iter().all(|(_, limit)| limit.is_none());
        said.or(none.then_some("사용 한도 정보가 아직 없습니다"))
    }

    fn signs_in(&self, tool: Tool) -> bool {
        tool == Tool::Claude && self.usage.claude.sign_in
    }

    fn chip(&self, tool: Tool) -> String {
        match tool {
            Tool::Claude => format!(
                "Claude Code 토큰   5시간 {}   ·   오늘 {}",
                ai::tokens(self.usage.claude.tokens_session),
                ai::tokens(self.usage.claude.tokens_today)
            ),
            Tool::Codex => match self.usage.codex.seen {
                Some(at) => format!("Codex 기준   ·   마지막 사용 {}", when::dated(at)),
                None => "Codex 사용 기록이 없습니다".into(),
            },
        }
    }

    fn note_text(&self, painter: &Painter, tool: Tool) -> Result<Option<crate::paint::Text>> {
        let width = AI_WIDTH - AI_CARD.0 - AI_CARD.2;
        let text = |note| painter.text(note, plain(11.5), width, Wrap::Two);
        self.note(tool).map(text).transpose()
    }

    /// The height of the rings with what is below them.
    fn gauges(&self, tool: Tool) -> f32 {
        let rings = self.rings_of(tool);
        let has = |text: fn(&Limit) -> Option<String>| rings.iter().any(|r| text(&r.2).is_some());
        let mut height = 2.0 + RING;
        if has(Limit::long) {
            height += 10.0 + AI_LEFT.1;
        }
        if has(Limit::at) {
            height += 1.0 + AI_TIME.1;
        }
        height
    }

    fn card(&self, painter: &Painter, tool: Tool) -> Result<f32> {
        let (_, top, _, bottom) = AI_CARD;
        let body = match self.note_text(painter, tool)? {
            Some(note) => 4.0 + note.height + 4.0,
            None => self.gauges(tool),
        };
        let button = if self.signs_in(tool) {
            6.0 + AI_SIGN_IN
        } else {
            0.0
        };
        Ok(top + AI_CARD_HEAD + 10.0 + body + button + 12.0 + AI_CHIP + bottom)
    }

    fn paint_tabs(&self, ui: &Ui, area: Area) -> Result<()> {
        ui.page.fill(area, 11.0, ui.ink(PANEL))?;
        let row = area.inset(AI_TABS_PADDING);
        let wide = row.w / VIEWS.len() as f32;
        for (i, (view, text, tools)) in VIEWS.into_iter().enumerate() {
            let tab = Area::new(row.x + i as f32 * wide, row.y, wide, row.h);
            ui.touch(tab, Touch::click(Action::AiView(view)));
            if tools == self.tools() {
                ui.page.fill(tab, 8.0, ui.chosen())?;
            }
            ui.page.centred(text, bold(AI_TAB.0), tab, ui.look.text)?;
        }
        Ok(())
    }

    fn paint_card(&self, ui: &Ui, area: Area, tool: Tool) -> Result<()> {
        ui.card(area)?;
        let (left, top, right, _) = AI_CARD;
        let (x, width) = (area.x + left, area.w - left - right);

        let head = Area::new(x, area.y + top, width, AI_CARD_HEAD);
        let icon = Area {
            w: AI_CARD_ICON,
            ..head
        };
        let icon = icon.middle(AI_CARD_ICON, AI_CARD_ICON);
        ai_badge(ui.page, icon, tool, &self.images, ui.look)?;
        let open = icon_button_area(head.right(), head.y + head.h / 2.0);
        let from = icon.right() + 10.0;
        let name = Area::new(from, head.y, open.x - from, head.h);
        ui.label(tool.name(), bold(15.5), name, ui.look.text)?;
        let tip = format!("{} 사용량 페이지", tool.name());
        ui.icon_button(open, OPEN, Touch::click(Action::Open(tool.page())).tip(tip))?;

        let mut y = head.bottom() + 10.0;
        match self.note_text(ui.painter, tool)? {
            Some(note) => {
                ui.page.text(&note, x, y + 4.0, ui.ink(MUTED))?;
                y += 4.0 + note.height + 4.0;
            }
            None => {
                self.paint_rings(ui, Area::new(x, y + 2.0, width, RING), tool)?;
                y += self.gauges(tool);
            }
        }
        if self.signs_in(tool) {
            let row = Area::new(x, y + 6.0, width, AI_SIGN_IN);
            let button = row.middle(ui.pill_width(SIGN_IN, None)?, AI_SIGN_IN);
            let touch = Some(Touch::click(Action::SignIn));
            ui.pill(button, None, SIGN_IN, true, touch)?;
            y = row.bottom();
        }
        let chip = Area::new(x, y + 12.0, width, AI_CHIP);
        ui.page.fill(chip, 9.0, ui.ink(PANEL))?;
        let text = chip.inset(10.0);
        let font = plain(11.0).digits();
        let text = ui.painter.text(&self.chip(tool), font, text.w, Wrap::Cut)?;
        let at = chip.middle(text.width, text.height);
        ui.page.text(&text, at.x, at.y, ui.ink(MUTED))
    }

    fn paint_rings(&self, ui: &Ui, row: Area, tool: Tool) -> Result<()> {
        let rings = self.rings_of(tool);
        let wide = row.w / rings.len().max(1) as f32;
        for (i, (ring, name, limit)) in rings.into_iter().enumerate() {
            let column = Area::new(row.x + i as f32 * wide, row.y, wide, row.h);
            let dial = column.middle(RING, RING);
            let sweep = self.sweeps.iter().find(|s| s.ring == ring);
            let share = sweep.map_or(limit.percent(), Sweep::now) as f32 / 100.0;
            ui.page.arc(dial, RING_STROKE, 1.0, ui.ink(0x22))?;
            if share > 0.0 {
                let ends = [(dial.x, dial.y), (dial.right(), dial.bottom())];
                let colours = widgets::colours(ai::fullness(limit.percent()));
                let fill = Fill::Blend(colours, ends);
                ui.page.arc(dial, RING_STROKE, share, fill)?;
            }
            let number = ui.painter.line(&limit.text(), bold(24.0).digits())?;
            let caption = ui.painter.line(name, plain(11.5))?;
            let text = dial.middle(number.width, number.height + caption.height - 3.0);
            ui.page.text(&number, text.x, text.y, ui.look.text)?;
            let x = dial.x + (dial.w - caption.width) / 2.0;
            let y = text.y + number.height - 3.0;
            ui.page.text(&caption, x, y, ui.ink(MUTED))?;

            let below = |text: Option<String>, y: f32, high: f32, font: Font, ink: Color| {
                let Some(text) = text else { return Ok(()) };
                let area = Area::new(column.x, y, column.w, high);
                ui.page.centred(&text, font, area, ink)
            };
            let y = dial.bottom() + 10.0;
            below(limit.long(), y, AI_LEFT.1, bold(AI_LEFT.0), ui.look.text)?;
            let y = y + AI_LEFT.1 + 1.0;
            below(
                limit.at(),
                y,
                AI_TIME.1,
                plain(AI_TIME.0),
                fade(ui.look.text, FAINT),
            )?;
        }
        Ok(())
    }
}

impl Sheet for AiSheet {
    fn size(&self, painter: &Painter) -> Result<(f32, f32)> {
        let (side, top, bottom) = AI_MARGIN;
        let mut height = top + AI_HEAD + AI_TAB.1 + 2.0 * AI_TABS_PADDING + AI_TABS_BELOW;
        for (i, &tool) in self.tools().iter().enumerate() {
            let gap = if i > 0 { AI_CARD_GAP } else { 0.0 };
            height += gap + self.card(painter, tool)?;
        }
        Ok((AI_WIDTH + 2.0 * side, height + bottom))
    }

    fn moving(&self) -> bool {
        let moves = |s: &Sweep| s.from != s.to && s.since.elapsed() < RING_SWEEP;
        self.sweeps.iter().any(moves)
    }

    fn paint(&self, ui: &Ui) -> Result<()> {
        let (x, y, _) = AI_MARGIN;
        let title = Area::new(x + 6.0, y + 2.0, AI_WIDTH / 2.0, AI_TITLE.1);
        ui.label("AI 사용량", bold(AI_TITLE.0), title, ui.look.text)?;
        let time = Area::new(title.x, title.bottom() + 1.0, title.w, AI_TIME.1);
        if self.usage.read > 0 {
            let text = format!("{} 기준", when::clock(self.usage.read));
            ui.label(&text, plain(AI_TIME.0), time, ui.ink(FAINT))?;
        }
        let middle = (title.y + time.bottom()) / 2.0;
        let refresh = icon_button_area(x + AI_WIDTH - 2.0, middle);
        let touch = Touch::click(Action::RefreshAi).tip("새로 고침");
        ui.icon_button(refresh, REFRESH, touch)?;

        let high = AI_TAB.1 + 2.0 * AI_TABS_PADDING;
        let tabs = Area::new(x, y + AI_HEAD, AI_WIDTH, high);
        self.paint_tabs(ui, tabs)?;
        let mut y = tabs.bottom() + AI_TABS_BELOW;
        for &tool in self.tools() {
            let card = Area::new(x, y, AI_WIDTH, self.card(ui.painter, tool)?);
            self.paint_card(ui, card, tool)?;
            y = card.bottom() + AI_CARD_GAP;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_have_hours_only_when_needed() {
        assert_eq!([7.9, 187.0, 3723.0].map(clock), ["0:07", "3:07", "1:02:03"]);
    }

    #[test]
    fn rings_go_on_from_where_they_are() {
        let images = Rc::new(Images::new(|| {}));
        let usage = Usage::sample();
        let mut sheet = AiSheet::new(String::new(), usage.clone(), "both".into(), images);
        assert_eq!(sheet.sweeps.len(), 4);
        assert!(sheet.sweeps.iter().all(|s| s.from == 0.0));
        sheet.settle();
        let mut more = usage.clone();
        more.codex.week = usage.codex.session;
        sheet.follow(more.clone(), "both".into());
        assert_eq!(sheet.sweeps.len(), 4);
        assert!(sheet.sweeps.iter().all(|s| s.from > 0.0));
        sheet.follow(more, "codex".into());
        assert!(sheet.sweeps.len() == 2 && sheet.sweeps.iter().all(|s| s.from == 0.0));
    }
}

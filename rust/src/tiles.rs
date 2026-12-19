//! The dock's built-in tiles: Start, the tray's arrow, quick settings, clock, notifications, show desktop, and the
//! update button. Port of `SystemTiles`. Lengths are DIP.

use crate::look::{Look, WHITE, rgb};
use crate::metrics::{Edge, Metrics};
use crate::paint::{Area, Fill, Page, Painter, bold, icons, plain};
use crate::settings::Clock;
use windows::UI::Color;
use windows::Win32::Globalization::*;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::core::{HSTRING, PCWSTR, Result};

const CHEVRON_UP: &str = "\u{E70E}";
const CHEVRON_DOWN: &str = "\u{E70D}";
const CHEVRON_LEFT: &str = "\u{E76B}";
const CHEVRON_RIGHT: &str = "\u{E76C}";
const WIFI: &str = "\u{E701}";
const VOLUME: &str = "\u{E767}";
const BELL: &str = "\u{EA8F}";
const DESKTOP: &str = "\u{E7F4}";
const DOWNLOAD: &str = "\u{E896}";

const LOGO_SCALE: f32 = 0.66;
const LOGO_GAP: f32 = 0.06;
const LOGO_CORNER: f32 = 0.035;
const LOGO_LIGHT: Color = rgb(0x86, 0xE0, 0xFF);
const LOGO_DEEP: Color = rgb(0x00, 0x48, 0xC0);

/// Room on each side of a glyph, in icon sizes.
const GLYPH_PADDING: f32 = 0.1;
const TRAY_LENGTH: f32 = 0.7;

// The clock, in icon sizes.
const CLOCK_TIME: f32 = 0.42;
const CLOCK_DATE: f32 = 0.34;
const CLOCK_MARGIN: f32 = 0.25;
const CLOCK_MARGIN_VERTICAL: f32 = 0.2;
const CLOCK_DATE_OPACITY: f32 = 0.9;

/// The update button's height in icon sizes; the rest is in shares of that height.
const UPDATE_HEIGHT: f32 = 0.72;
const UPDATE_ARROW: f32 = 0.5;
const UPDATE_TEXT: f32 = 0.42;
const UPDATE_GAP: f32 = 0.22;
const UPDATE_PADDING: (f32, f32) = (0.45, 0.55);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum System {
    Start,
    Tray,
    QuickSettings,
    Clock,
    Notifications,
    ShowDesktop,
    Update,
}

impl System {
    pub fn parse(kind: &str) -> Option<Self> {
        Some(match kind {
            "start" => Self::Start,
            "tray" => Self::Tray,
            "quickSettings" => Self::QuickSettings,
            "clock" => Self::Clock,
            "notifications" => Self::Notifications,
            "showDesktop" => Self::ShowDesktop,
            _ => return None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Start => "시작",
            Self::Tray => "숨겨진 아이콘 표시",
            Self::QuickSettings => "빠른 설정",
            Self::Clock => "알림 센터 및 달력",
            Self::Notifications => "알림",
            Self::ShowDesktop => "바탕 화면 보기",
            // Its own says the version.
            Self::Update => "",
        }
    }

    /// The glyphs and their size in icon sizes.
    fn glyphs(self, edge: Edge) -> (&'static [&'static str], f32) {
        match self {
            // It points into the screen, where the hidden icons open.
            Self::Tray => {
                let chevron = match edge {
                    Edge::Top => &CHEVRON_DOWN,
                    Edge::Left => &CHEVRON_RIGHT,
                    Edge::Right => &CHEVRON_LEFT,
                    Edge::Bottom => &CHEVRON_UP,
                };
                (std::slice::from_ref(chevron), 0.36)
            }
            Self::QuickSettings => (&[WIFI, VOLUME], 0.4),
            Self::Notifications => (&[BELL], 0.42),
            Self::ShowDesktop => (&[DESKTOP], 0.42),
            _ => (&[], 0.0),
        }
    }

    pub fn length(self, m: &Metrics, painter: &Painter, clock: &Clock) -> Result<f32> {
        Ok(match self {
            Self::Start | Self::Notifications | Self::ShowDesktop => m.tile,
            Self::Tray => m.tile * TRAY_LENGTH,
            Self::QuickSettings => m.tile * 1.5,
            Self::Clock => {
                let (width, height, _) = clock_size(m, painter, clock)?;
                let wanted = if m.edge.vertical() {
                    height + 2.0 * CLOCK_MARGIN_VERTICAL * m.icon
                } else {
                    width + 2.0 * CLOCK_MARGIN * m.icon
                };
                wanted.ceil().max(m.tile)
            }
            Self::Update if m.edge.vertical() => m.tile,
            Self::Update => update_width(m, painter)?.ceil().max(m.tile),
        })
    }

    /// `whole` is the tile.
    pub fn paint(
        self,
        page: &Page,
        whole: Area,
        m: &Metrics,
        look: &Look,
        clock: &Clock,
    ) -> Result<()> {
        match self {
            Self::Start => paint_logo(page, whole, m),
            Self::Clock => paint_clock(page, whole, m, look, clock),
            Self::Update => paint_update(page, whole, m, look),
            _ => {
                let (glyphs, scale) = self.glyphs(m.edge);
                let side = m.icon * scale;
                let step = side + 2.0 * GLYPH_PADDING * m.icon;
                let (w, h) = m.edge.point(step * glyphs.len() as f32, side);
                let row = whole.middle(w, h);
                for (i, glyph) in glyphs.iter().enumerate() {
                    let (x, y) = m.edge.point(step * i as f32, 0.0);
                    let (w, h) = m.edge.point(step, side);
                    let cell = Area::new(row.x + x, row.y + y, w, h);
                    page.centred(glyph, icons(side), cell, look.text)?;
                }
                Ok(())
            }
        }
    }
}

fn paint_logo(page: &Page, whole: Area, m: &Metrics) -> Result<()> {
    let side = (m.icon * LOGO_SCALE).round();
    let gap = (side * LOGO_GAP).max(1.0);
    let pane = (side - gap) / 2.0;
    let logo = whole.middle(side, side);
    // One gradient over the whole mark, lit from the top left.
    let ends = [(logo.x, logo.y), (logo.right(), logo.bottom())];
    let fill = Fill::Blend([LOGO_LIGHT, LOGO_DEEP], ends);
    for i in 0..4 {
        let place = |n: i32| n as f32 * (pane + gap);
        let (x, y) = (logo.x + place(i % 2), logo.y + place(i / 2));
        page.fill(Area::new(x, y, pane, pane), side * LOGO_CORNER, fill)?;
    }
    Ok(())
}

fn clock_lines(m: &Metrics, clock: &Clock) -> (String, String) {
    let now = unsafe { GetLocalTime() };
    let text = |written: &dyn Fn(&mut [u16]) -> i32| {
        let mut buffer = [0u16; 64];
        let length = (written(&mut buffer) as usize).saturating_sub(1);
        String::from_utf16_lossy(&buffer[..length])
    };
    let pattern = match (clock.hour12, clock.seconds) {
        (true, true) => "h:mm:ss tt",
        (true, false) => "h:mm tt",
        (false, true) => "HH:mm:ss",
        (false, false) => "HH:mm",
    };
    let pattern = HSTRING::from(pattern);
    let flags = TIME_FORMAT_FLAGS(0);
    let time = text(&|buffer| unsafe {
        GetTimeFormatEx(PCWSTR::null(), flags, Some(&now), &pattern, Some(buffer))
    });
    let mut date = text(&|buffer| unsafe {
        let pattern = PCWSTR::null();
        let locale = PCWSTR::null();
        GetDateFormatEx(
            locale,
            DATE_SHORTDATE,
            Some(&now),
            pattern,
            Some(buffer),
            None,
        )
    });
    if m.edge.vertical() {
        // No room for the year; the separator is the one the user's own format has.
        let separator = date.chars().find(|c| !c.is_ascii_digit()).unwrap_or('/');
        date = format!("{}{separator}{}", now.wMonth, now.wDay);
    }
    (time, date)
}

/// Width and height of the clock's text, and the widest digits' measure left out.
fn clock_size(m: &Metrics, painter: &Painter, clock: &Clock) -> Result<(f32, f32, f32)> {
    let (time, date) = clock_lines(m, clock);
    let time = painter.line(&time, bold(m.icon * CLOCK_TIME))?;
    if !clock.date {
        return Ok((time.width, time.height, time.height));
    }
    let date = painter.line(&date, plain(m.icon * CLOCK_DATE))?;
    let height = time.height + date.height;
    Ok((time.width.max(date.width), height, time.height))
}

fn paint_clock(page: &Page, whole: Area, m: &Metrics, look: &Look, clock: &Clock) -> Result<()> {
    let (time, date) = clock_lines(m, clock);
    let (width, height, first) = clock_size(m, page.painter, clock)?;
    // One tile wide on a vertical dock: a long time or date shrinks instead of widening the dock.
    let scale = if m.edge.vertical() {
        (m.cell() / width).min(1.0)
    } else {
        1.0
    };
    page.scaled(whole, scale, || {
        let text = whole.middle(width.max(whole.w), height);
        let upper = Area { h: first, ..text };
        page.centred(&time, bold(m.icon * CLOCK_TIME), upper, look.text)?;
        if !clock.date {
            return Ok(());
        }
        let lower = Area {
            y: text.y + first,
            h: height - first,
            ..text
        };
        let colour = Color {
            A: (255.0 * CLOCK_DATE_OPACITY) as u8,
            ..look.text
        };
        page.centred(&date, plain(m.icon * CLOCK_DATE), lower, colour)
    })
}

fn update_width(m: &Metrics, painter: &Painter) -> Result<f32> {
    let h = m.icon * UPDATE_HEIGHT;
    let text = painter.line("업데이트", bold(h * UPDATE_TEXT))?;
    Ok(h * (UPDATE_PADDING.0 + UPDATE_ARROW + UPDATE_GAP + UPDATE_PADDING.1) + text.width)
}

fn paint_update(page: &Page, whole: Area, m: &Metrics, look: &Look) -> Result<()> {
    let h = m.icon * UPDATE_HEIGHT;
    let arrow = icons(h * UPDATE_ARROW);
    if m.edge.vertical() {
        let disc = whole.middle(h, h);
        page.fill(disc, h / 2.0, look.accent)?;
        return page.centred(DOWNLOAD, arrow, disc, WHITE);
    }
    let pill = whole.middle(update_width(m, page.painter)?, h);
    page.fill(pill, h / 2.0, look.accent)?;
    let start = Area::new(pill.x + h * UPDATE_PADDING.0, pill.y, h * UPDATE_ARROW, h);
    page.centred(DOWNLOAD, arrow, start, WHITE)?;
    let text = page.painter.line("업데이트", bold(h * UPDATE_TEXT))?;
    let y = pill.y + (h - text.height) / 2.0;
    page.text(&text, start.right() + h * UPDATE_GAP, y, WHITE)
}

/// Until the clock's text changes, in milliseconds.
pub fn clock_wait(clock: &Clock) -> u32 {
    const MARGIN_MS: u32 = 5;
    let now = unsafe { GetLocalTime() };
    let seconds = if clock.seconds {
        1
    } else {
        60 - now.wSecond.min(59) as u32
    };
    seconds * 1000 - now.wMilliseconds as u32 + MARGIN_MS
}

//! The widgets that can be added to the dock: what they show and how. Lengths are DIP, shares are of an icon's size.
//! What a click does is up to `app`.

use crate::ai::{self, Fullness, Limit, Tool};
use crate::audio::Level;
use crate::images::Images;
use crate::look::{Look, fade, rgb};
use crate::media::{Command, Track};
use crate::metrics::Metrics;
use crate::mouse;
use crate::paint::{Area, Font, Page, Painter, Text, Wrap, bold, icons, plain};
use crate::shell::{Picture, Source};
use crate::system::{self, Battery, Memory, Traffic, rate};
use windows::UI::Color;
use windows::core::Result;

const CPU: &str = "\u{EEA1}";
const RAM: &str = "\u{EEA0}";
const NETWORK: &str = "\u{E968}";
pub const MUTE: &str = "\u{E74F}";
const VOLUMES: [&str; 4] = ["\u{E992}", "\u{E993}", "\u{E994}", "\u{E995}"];
pub const VOLUME_FULL: &str = VOLUMES[3];
pub const PLAY: &str = "\u{E768}";
pub const PAUSE: &str = "\u{E769}";
pub const PREVIOUS: &str = "\u{E892}";
pub const NEXT: &str = "\u{E893}";
pub const NOTE: &str = "\u{EC4F}";
const BATTERY_UNKNOWN: &str = "\u{E996}";

/// Not read yet, or not known.
const NOTHING: &str = "–";

// A glyph beside a value over its caption.
const METRIC_LEFT: f32 = 0.12;
const METRIC_RIGHT: f32 = 0.16;
const METRIC_ENDS: f32 = 0.14;
const METRIC_GLYPH: f32 = 0.42;
const METRIC_GAP: f32 = 0.1;
const METRIC_GAP_VERTICAL: f32 = 0.06;
const VALUE: f32 = 0.32;
const CAPTION: f32 = 0.24;
const CAPTION_ALPHA: u8 = 0xB8;

const MEDIA_SIDE: f32 = 0.12;
const MEDIA_ENDS: f32 = 0.14;
const MEDIA_ART: f32 = 0.86;
const MEDIA_ART_CORNER: f32 = 0.16;
const MEDIA_ART_PLATE: u8 = 0x26;
const MEDIA_NOTE: f32 = 0.38;
const MEDIA_NOTE_ALPHA: u8 = 0xCC;
const MEDIA_TEXT: f32 = 2.8;
const MEDIA_TEXT_LEFT: f32 = 0.18;
const MEDIA_TEXT_RIGHT: f32 = 0.1;
const MEDIA_TITLE: f32 = 0.29;
const MEDIA_BUTTON: f32 = 0.62;
const MEDIA_BUTTON_GLYPH: f32 = 0.3;
const MEDIA_BUTTON_HOVER: u8 = 0x30;
const MEDIA_BUTTONS_ABOVE: f32 = 0.08;

const AI_SIDE: f32 = 0.2;
const AI_BADGE: f32 = 0.4;
const AI_TEXT: f32 = 0.3;
const AI_VALUE: f32 = 0.33;
const AI_GAP: f32 = 0.18;
const AI_ROW_GAP: f32 = 0.08;
const AI_BAR: f32 = 1.7;
const AI_BAR_THICK: f32 = 0.12;
const AI_TRACK_ALPHA: u8 = 0x33;
const AI_TIME_ALPHA: u8 = 0xA6;
/// The letter that stands for a missing icon, in badge sizes.
const AI_LETTER: f32 = 0.7;
const AI_LETTER_ALPHA: u8 = 0xE6;
const AI_COLUMN_GAP: f32 = 0.12;

const MOUSE_HEIGHT: f32 = 0.66;
const MOUSE_MARGIN: f32 = 0.14;
/// The rest in shares of its height.
const MOUSE_ASPECT: f32 = 0.64;
const MOUSE_LINE: f32 = 0.06;
const MOUSE_WHEEL_TOP: f32 = 0.2;
const MOUSE_WHEEL: f32 = 0.17;
const MOUSE_BOLT: f32 = 0.22;
/// An almost empty tank still shows its colour.
const MOUSE_LEAST: i32 = 12;
const MOUSE_GREEN: i32 = 50;
const MOUSE_YELLOW: i32 = 20;
const MOUSE_UNKNOWN_ALPHA: u8 = 0x73;

/// Two hues for each state: the bars use the first, the rings run from one to the other.
pub fn colours(fullness: Fullness) -> [Color; 2] {
    match fullness {
        Fullness::Fine => [rgb(0x34, 0xC7, 0x59), rgb(0x30, 0xD5, 0xC8)],
        Fullness::Warn => [rgb(0xFF, 0xB0, 0x20), rgb(0xFF, 0x7A, 0x00)],
        Fullness::Danger => [rgb(0xFF, 0x45, 0x3A), rgb(0xFF, 0x2D, 0x78)],
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Widget {
    Media,
    Volume,
    Cpu,
    Memory,
    Network,
    Ai,
    Battery,
    Mouse,
}

/// What the widgets know, as it was last read.
pub struct Readings {
    pub cpu: Option<i32>,
    pub memory: Option<Memory>,
    pub network: Option<Traffic>,
    pub battery: Option<Battery>,
    pub mouse: Option<mouse::Reading>,
    pub ai: ai::Usage,
    /// The tools to show, as the settings have it.
    pub ai_view: String,
    /// None without a sound output.
    pub volume: Option<Level>,
    pub track: Option<Track>,
    /// The media button under the pointer.
    pub button: Option<Command>,
    /// The AI tools' icons.
    pub images: Images,
}

impl Readings {
    pub fn new(images: Images) -> Self {
        Self {
            cpu: None,
            memory: None,
            network: None,
            battery: None,
            mouse: None,
            ai: ai::Usage::default(),
            ai_view: String::new(),
            volume: None,
            track: None,
            button: None,
            images,
        }
    }
}

impl Widget {
    /// In the order in which they are offered.
    pub const ALL: [Self; 8] = [
        Self::Media,
        Self::Volume,
        Self::Cpu,
        Self::Memory,
        Self::Network,
        Self::Ai,
        Self::Battery,
        Self::Mouse,
    ];

    /// The tile's type in the settings.
    pub fn kind(self) -> &'static str {
        match self {
            Self::Media => "media",
            Self::Volume => "volume",
            Self::Cpu => "cpu",
            Self::Memory => "memory",
            Self::Network => "network",
            Self::Ai => "ai",
            Self::Battery => "battery",
            Self::Mouse => "mouse",
        }
    }

    pub fn parse(kind: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|w| w.kind() == kind)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Media => "지금 재생 중",
            Self::Volume => "볼륨",
            Self::Cpu => "CPU",
            Self::Memory => "메모리",
            Self::Network => "인터넷 속도",
            Self::Ai => "AI 사용량",
            Self::Battery => "배터리",
            Self::Mouse => "마우스 배터리",
        }
    }

    pub fn glyph(self) -> &'static str {
        match self {
            Self::Media => "\u{E8D6}",
            Self::Volume => "\u{E767}",
            Self::Cpu => "\u{E950}",
            Self::Memory => "\u{E964}",
            Self::Network => NETWORK,
            Self::Ai => "\u{E99A}",
            Self::Battery => "\u{E83F}",
            Self::Mouse => "\u{E962}",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Media => {
                "재생 중인 음악·영상을 보여 주고 바로 넘길 수 있어요. 누르면 크게 보이고 앱별 소리도 맞춰요."
            }
            Self::Volume => "소리 크기를 보여 줘요. 누르면 조절 창이 열리고, 휠을 굴려도 바뀌어요.",
            Self::Cpu => "컴퓨터가 얼마나 바쁜지 %로 보여 줘요.",
            Self::Memory => "메모리(RAM)를 얼마나 쓰고 있는지 보여 줘요.",
            Self::Network => "지금 내려받고 올리는 속도를 보여 줘요.",
            Self::Ai => {
                "Claude·ChatGPT(Codex)의 5시간·주간 사용 한도를 보여 줘요. 눌러서 하나만 볼지 둘 다 볼지 골라요."
            }
            Self::Battery => "남은 배터리와 충전 중인지 보여 줘요.",
            Self::Mouse => {
                "마우스 모양이 배터리만큼 차 있어요. 로지텍·레이저 무선 마우스를 지원해요."
            }
        }
    }

    /// Whether this computer has something to show in it.
    pub fn available(self) -> bool {
        match self {
            Self::Battery => system::has_battery(),
            Self::Mouse => mouse::available(),
            _ => true,
        }
    }

    pub fn label(self, r: &Readings) -> String {
        match self {
            Self::Media => r
                .track
                .as_ref()
                .map_or("재생 중인 미디어 없음".into(), Track::label),
            Self::Volume => match &r.volume {
                None => "출력 장치 없음".into(),
                Some(level) if level.muted => "볼륨 음소거됨".into(),
                Some(level) => format!("볼륨 {}", percent(level.volume)),
            },
            Self::Cpu => r
                .cpu
                .map_or("CPU".into(), |used| format!("CPU 사용률 {used}%")),
            Self::Memory => r.memory.map_or("메모리".into(), |m| {
                format!("메모리 {:.1} / {:.1} GB 사용 중", m.used_gb, m.all_gb)
            }),
            Self::Network => r.network.map_or("네트워크".into(), |n| {
                format!("네트워크  ↓ {}  ↑ {}", rate(n.down), rate(n.up))
            }),
            // Its rows already say it all, and a click opens the rest.
            Self::Ai => String::new(),
            Self::Battery => r.battery.map_or("배터리".into(), |b| {
                format!("배터리 {}% · {}", b.percent, b.state())
            }),
            Self::Mouse => match &r.mouse {
                None => "마우스 배터리를 아직 못 읽었어요".into(),
                Some(m) => {
                    let charging = if m.charging { " · 충전 중" } else { "" };
                    format!("{} {}%{charging}", m.name, m.percent)
                }
            },
        }
    }

    pub fn length(self, m: &Metrics, painter: &Painter, r: &Readings) -> Result<f32> {
        let wanted = match (self, self.metric(r)) {
            (Self::Media, _) => media_length(m, r.track.is_some()),
            (Self::Ai, _) => ai_size(m, painter, r)?,
            (Self::Mouse, _) if m.edge.vertical() => (MOUSE_HEIGHT + 2.0 * MOUSE_MARGIN) * m.icon,
            (Self::Mouse, _) => (MOUSE_HEIGHT * MOUSE_ASPECT + 2.0 * MOUSE_MARGIN) * m.icon,
            (_, Some(metric)) => metric.lay(m, painter)?.length,
            (_, None) => m.tile,
        };
        Ok(wanted.ceil().max(m.tile))
    }

    /// `whole` is the tile.
    pub fn paint(
        self,
        page: &Page,
        whole: Area,
        m: &Metrics,
        look: &Look,
        r: &Readings,
    ) -> Result<()> {
        match self {
            Self::Media => paint_media(page, whole, m, look, r),
            Self::Ai => paint_ai(page, whole, m, look, r),
            Self::Mouse => paint_mouse(page, whole, m, look, r.mouse.as_ref()),
            _ => match self.metric(r) {
                Some(metric) => metric.paint(page, whole, m, look),
                None => Ok(()),
            },
        }
    }

    fn metric(self, r: &Readings) -> Option<Metric> {
        let share = |percent: Option<i32>| percent.map_or(NOTHING.into(), |p| format!("{p}%"));
        Some(match self {
            Self::Volume => Metric {
                glyph: volume_glyph(r.volume.as_ref()).into(),
                value: r
                    .volume
                    .as_ref()
                    .map_or(NOTHING.into(), |l| percent(l.volume)),
                caption: if r.volume.as_ref().is_some_and(|l| l.muted) {
                    "음소거".into()
                } else {
                    "볼륨".into()
                },
                widest: "100%",
            },
            Self::Cpu => Metric {
                glyph: CPU.into(),
                value: share(r.cpu),
                caption: "CPU".into(),
                widest: "100%",
            },
            Self::Memory => Metric {
                glyph: RAM.into(),
                value: share(r.memory.map(|m| m.percent)),
                caption: "메모리".into(),
                widest: "100%",
            },
            Self::Network => Metric {
                glyph: NETWORK.into(),
                value: r
                    .network
                    .map_or(NOTHING.into(), |n| format!("↓ {}", rate(n.down))),
                caption: r
                    .network
                    .map_or(NOTHING.into(), |n| format!("↑ {}", rate(n.up))),
                widest: "↓ 999.9 KB/s",
            },
            Self::Battery => Metric {
                glyph: battery_glyph(r.battery.as_ref()),
                value: share(r.battery.map(|b| b.percent)),
                caption: match r.battery {
                    Some(b) if b.charging => "충전 중",
                    Some(b) if b.plugged => "전원 연결",
                    _ => "배터리",
                }
                .into(),
                widest: "100%",
            },
            Self::Media | Self::Ai | Self::Mouse => return None,
        })
    }
}

pub fn percent(share: f32) -> String {
    format!("{}%", (share * 100.0).round())
}

pub fn volume_glyph(level: Option<&Level>) -> &'static str {
    match level {
        Some(l) if !l.muted => match l.volume {
            ..=0.001 => VOLUMES[0],
            ..0.34 => VOLUMES[1],
            ..0.67 => VOLUMES[2],
            _ => VOLUMES[3],
        },
        _ => MUTE,
    }
}

fn battery_glyph(battery: Option<&Battery>) -> String {
    let Some(b) = battery else {
        return BATTERY_UNKNOWN.into();
    };
    let step = (b.percent as f32 / 10.0).round().clamp(0.0, 10.0) as u32;
    // The font has the last ones elsewhere.
    let code = match (b.charging, step) {
        (true, 9) => 0xE83E,
        (true, 10) => 0xEA93,
        (true, _) => 0xE85A + step,
        (false, 10) => 0xE83F,
        (false, _) => 0xE850 + step,
    };
    char::from_u32(code).map_or(BATTERY_UNKNOWN.into(), String::from)
}

// ---- a glyph and a number -------------------------------------------------------------------------------

struct Metric {
    glyph: String,
    value: String,
    caption: String,
    /// The value's room, so that a changing number does not move the dock.
    widest: &'static str,
}

struct Laid {
    value: Text,
    caption: Text,
    /// The width of both.
    column: f32,
    /// Along the dock, with its margins.
    length: f32,
}

impl Metric {
    fn lay(&self, m: &Metrics, painter: &Painter) -> Result<Laid> {
        let strong = bold(m.icon * VALUE).digits();
        let value = painter.line(&self.value, strong)?;
        let caption = painter.line(&self.caption, plain(m.icon * CAPTION).digits())?;
        let widest = painter.line(self.widest, strong)?.width.ceil();
        let column = widest.max(value.width).max(caption.width);
        let length = if m.edge.vertical() {
            let shares = 2.0 * METRIC_ENDS + METRIC_GLYPH + METRIC_GAP_VERTICAL;
            m.icon * shares + value.height + caption.height
        } else {
            m.icon * (METRIC_LEFT + METRIC_GLYPH + METRIC_GAP + METRIC_RIGHT) + column
        };
        Ok(Laid {
            value,
            caption,
            column,
            length,
        })
    }

    fn paint(&self, page: &Page, whole: Area, m: &Metrics, look: &Look) -> Result<()> {
        let laid = self.lay(m, page.painter)?;
        let (value, caption) = (&laid.value, &laid.caption);
        let side = m.icon * METRIC_GLYPH;
        let quiet = fade(look.text, CAPTION_ALPHA);
        if m.edge.vertical() {
            // One tile wide: what is wider shrinks instead of widening the dock.
            let scale = (m.cell() / laid.column).min(1.0);
            return page.scaled(whole, scale, || {
                let top = whole.y + (whole.h - laid.length) / 2.0 + m.icon * METRIC_ENDS;
                let glyph = Area::new(whole.x, top, whole.w, side);
                page.centred(&self.glyph, icons(side), glyph, look.text)?;
                let middle = whole.x + whole.w / 2.0;
                let y = glyph.bottom() + m.icon * METRIC_GAP_VERTICAL;
                page.text(value, middle - value.width / 2.0, y, look.text)?;
                page.text(
                    caption,
                    middle - caption.width / 2.0,
                    y + value.height,
                    quiet,
                )
            });
        }
        let left = whole.x + (whole.w - laid.length) / 2.0 + m.icon * METRIC_LEFT;
        let glyph = Area::new(left, whole.y, side, whole.h);
        page.centred(&self.glyph, icons(side), glyph, look.text)?;
        let x = glyph.right() + m.icon * METRIC_GAP;
        let y = whole.y + (whole.h - value.height - caption.height) / 2.0;
        page.text(value, x, y, look.text)?;
        page.text(caption, x, y + value.height, quiet)
    }
}

// ---- what plays -----------------------------------------------------------------------------------------

const BUTTONS: [Command; 3] = [Command::Previous, Command::Toggle, Command::Next];

fn media_length(m: &Metrics, playing: bool) -> f32 {
    let buttons = MEDIA_BUTTON * BUTTONS.len() as f32;
    m.icon
        * if m.edge.vertical() {
            let below = if playing {
                MEDIA_BUTTONS_ABOVE + buttons
            } else {
                0.0
            };
            2.0 * MEDIA_ENDS + MEDIA_ART + below
        } else {
            let text = MEDIA_TEXT_LEFT + MEDIA_TEXT + MEDIA_TEXT_RIGHT;
            let beside = if playing { buttons } else { 0.0 };
            2.0 * MEDIA_SIDE + MEDIA_ART + text + beside
        }
}

/// The art, and the buttons in order.
fn media_places(whole: Area, m: &Metrics) -> (Area, [Area; 3]) {
    let (art, button) = (m.icon * MEDIA_ART, m.icon * MEDIA_BUTTON);
    if m.edge.vertical() {
        let art = Area::new(
            whole.x + (whole.w - art) / 2.0,
            whole.y + m.icon * MEDIA_ENDS,
            art,
            art,
        );
        let top = art.bottom() + m.icon * MEDIA_BUTTONS_ABOVE;
        let x = whole.x + (whole.w - button) / 2.0;
        let buttons = [0.0, 1.0, 2.0].map(|i| Area::new(x, top + i * button, button, button));
        return (art, buttons);
    }
    let art = Area::new(
        whole.x + m.icon * MEDIA_SIDE,
        whole.y + (whole.h - art) / 2.0,
        art,
        art,
    );
    let left = art.right() + m.icon * (MEDIA_TEXT_LEFT + MEDIA_TEXT + MEDIA_TEXT_RIGHT);
    let y = whole.y + (whole.h - button) / 2.0;
    let buttons = [0.0, 1.0, 2.0].map(|i| Area::new(left + i * button, y, button, button));
    (art, buttons)
}

/// The button at this place of the media tile.
pub fn media_button(whole: Area, m: &Metrics, (x, y): (f32, f32)) -> Option<Command> {
    let (_, places) = media_places(whole, m);
    let at = places.iter().position(|p| p.contains(x, y))?;
    Some(BUTTONS[at])
}

fn paint_media(page: &Page, whole: Area, m: &Metrics, look: &Look, r: &Readings) -> Result<()> {
    let (art, buttons) = media_places(whole, m);
    let track = r.track.as_ref();
    let corner = m.icon * MEDIA_ART_CORNER;
    match track.and_then(|t| t.art.as_ref()) {
        Some(picture) => {
            page.rounded(art, corner, || page.image(&picture.small, art, 1.0))?;
        }
        None => {
            page.fill(art, corner, fade(look.text, MEDIA_ART_PLATE))?;
            let ink = fade(look.text, MEDIA_NOTE_ALPHA);
            page.centred(NOTE, icons(m.icon * MEDIA_NOTE), art, ink)?;
        }
    }
    if !m.edge.vertical() {
        let (title, artist) = match track {
            Some(track) => (track.title.as_str(), track.artist.as_str()),
            None => ("재생 중 아님", "미디어"),
        };
        let width = m.icon * MEDIA_TEXT;
        let cut = |text: &str, font: Font| page.painter.text(text, font, width, Wrap::Cut);
        let title = cut(title, bold(m.icon * MEDIA_TITLE))?;
        let artist = cut(artist, plain(m.icon * CAPTION))?;
        let x = art.right() + m.icon * MEDIA_TEXT_LEFT;
        let y = whole.y + (whole.h - title.height - artist.height) / 2.0;
        page.text(&title, x, y, look.text)?;
        page.text(&artist, x, y + title.height, fade(look.text, CAPTION_ALPHA))?;
    }
    let Some(track) = track else { return Ok(()) };
    for (command, place) in BUTTONS.into_iter().zip(buttons) {
        if r.button == Some(command) {
            page.fill(place, place.h / 2.0, fade(look.text, MEDIA_BUTTON_HOVER))?;
        }
        let glyph = match command {
            Command::Previous => PREVIOUS,
            Command::Next => NEXT,
            _ if track.line.playing => PAUSE,
            _ => PLAY,
        };
        page.centred(glyph, icons(m.icon * MEDIA_BUTTON_GLYPH), place, look.text)?;
    }
    Ok(())
}

// ---- AI usage -------------------------------------------------------------------------------------------

struct AiRow {
    tool: Tool,
    caption: &'static str,
    limit: Option<Limit>,
    /// In place of the percent while the limit is unknown.
    unknown: String,
    sign_in: bool,
}

impl AiRow {
    fn value(&self) -> String {
        self.limit.map_or(self.unknown.clone(), |l| l.text())
    }

    fn time(&self) -> String {
        match self.limit {
            Some(limit) => limit.short(),
            // Its flyout has the button.
            None if self.sign_in => "로그인".into(),
            None => String::new(),
        }
    }
}

/// Both tools' short windows, or both windows of the only tool.
fn ai_rows(r: &Readings) -> [AiRow; 2] {
    let (claude, codex) = (&r.ai.claude, &r.ai.codex);
    let session = |caption| AiRow {
        tool: Tool::Claude,
        caption,
        limit: claude.session,
        unknown: ai::tokens(claude.tokens_session),
        sign_in: claude.sign_in,
    };
    let row = |tool, caption, limit| AiRow {
        tool,
        caption,
        limit,
        unknown: NOTHING.into(),
        sign_in: false,
    };
    match ai::shown(&r.ai_view, &r.ai) {
        [Tool::Claude] => [session("5시간"), row(Tool::Claude, "주간", claude.week)],
        [Tool::Codex] => [
            row(Tool::Codex, "5시간", codex.session),
            row(Tool::Codex, "주간", codex.week),
        ],
        _ => [
            session(Tool::Claude.name()),
            row(Tool::Codex, Tool::Codex.name(), codex.session),
        ],
    }
}

/// The widths of the caption, time and value columns, and a row's height.
fn ai_columns(m: &Metrics, painter: &Painter, rows: &[AiRow; 2]) -> Result<([f32; 3], f32)> {
    let text = m.icon * AI_TEXT;
    let widest = |font: Font, texts: &[&str]| -> Result<(f32, f32)> {
        let mut most = (0f32, 0f32);
        for t in texts {
            let line = painter.line(t, font)?;
            most = (most.0.max(line.width.ceil()), most.1.max(line.height));
        }
        Ok(most)
    };
    let [a, b] = rows;
    let caption = widest(bold(text), &[a.caption, b.caption])?;
    let times = [a.time(), b.time()];
    let time = widest(plain(text).digits(), &["4h 59m", &times[0], &times[1]])?;
    let values = [a.value(), b.value()];
    let font = bold(m.icon * AI_VALUE).digits();
    let value = widest(font, &["100%", "99.9M", &values[0], &values[1]])?;
    let height = caption.1.max(value.1).max(m.icon * AI_BADGE);
    Ok(([caption.0, time.0, value.0], height))
}

/// Along the dock.
fn ai_size(m: &Metrics, painter: &Painter, r: &Readings) -> Result<f32> {
    let rows = ai_rows(r);
    if m.edge.vertical() {
        let value = painter.line(NOTHING, bold(m.icon * VALUE))?.height;
        let caption = painter
            .line(rows[0].caption, plain(m.icon * CAPTION))?
            .height;
        return Ok(m.icon * (2.0 * METRIC_ENDS + AI_COLUMN_GAP) + 2.0 * (value + caption));
    }
    let ([caption, time, value], _) = ai_columns(m, painter, &rows)?;
    let shares = 2.0 * AI_SIDE + AI_BADGE + 4.0 * AI_GAP + AI_BAR;
    Ok(m.icon * shares + caption + time + value)
}

/// A tool's icon, or its first letter until there is one.
pub fn ai_badge(page: &Page, place: Area, tool: Tool, images: &Images, look: &Look) -> Result<()> {
    let picture = Picture::Single(vec![Source::app(tool.app())]);
    match images.get(&picture, place.w * page.scale) {
        Some(icon) => page.image(&icon, place, 1.0),
        None => {
            let letter = &tool.name()[..1];
            let ink = fade(look.text, AI_LETTER_ALPHA);
            page.centred(letter, bold(place.h * AI_LETTER), place, ink)
        }
    }
}

fn paint_ai(page: &Page, whole: Area, m: &Metrics, look: &Look, r: &Readings) -> Result<()> {
    let rows = ai_rows(r);
    if m.edge.vertical() {
        return paint_ai_columns(page, whole, m, look, r, &rows);
    }
    let ([caption, time, value], height) = ai_columns(m, page.painter, &rows)?;
    let (text, gap) = (m.icon * AI_TEXT, m.icon * AI_GAP);
    let all = 2.0 * height + m.icon * AI_ROW_GAP;
    let left = whole.x + (whole.w - ai_size(m, page.painter, r)?) / 2.0 + m.icon * AI_SIDE;
    for (i, row) in rows.iter().enumerate() {
        let y = whole.y + (whole.h - all) / 2.0 + i as f32 * (height + m.icon * AI_ROW_GAP);
        let line = Area::new(left, y, 0.0, height);
        let badge = m.icon * AI_BADGE;
        let place = Area { w: badge, ..line };
        ai_badge(page, place.middle(badge, badge), row.tool, &r.images, look)?;

        let put = |x: f32, text: &str, font: Font, right: Option<f32>, ink: Color| -> Result<()> {
            let text = page.painter.line(text, font)?;
            let x = right.map_or(x, |width| x + width - text.width);
            page.text(&text, x, y + (height - text.height) / 2.0, ink)
        };
        let x = place.right() + gap;
        put(x, row.caption, bold(text), None, look.text)?;

        let x = x + caption + gap;
        let thick = m.icon * AI_BAR_THICK;
        let bar = Area::new(x, y, m.icon * AI_BAR, height).middle(m.icon * AI_BAR, thick);
        page.fill(bar, thick / 2.0, fade(look.text, AI_TRACK_ALPHA))?;
        let used = row.limit.map_or(0.0, |l| l.percent());
        if used > 0.0 {
            let part = Area {
                w: bar.w * used as f32 / 100.0,
                ..bar
            };
            let [colour, _] = colours(ai::fullness(used));
            page.fill(part, thick.min(part.w) / 2.0, colour)?;
        }

        let x = bar.right() + gap;
        let quiet = fade(look.text, AI_TIME_ALPHA);
        put(x, &row.time(), plain(text).digits(), Some(time), quiet)?;
        let font = bold(m.icon * AI_VALUE).digits();
        put(x + time + gap, &row.value(), font, Some(value), look.text)?;
    }
    Ok(())
}

fn paint_ai_columns(
    page: &Page,
    whole: Area,
    m: &Metrics,
    look: &Look,
    r: &Readings,
    rows: &[AiRow; 2],
) -> Result<()> {
    let mut lines = Vec::new();
    for row in rows {
        let value = bold(m.icon * VALUE).digits();
        let value = page.painter.line(&row.value(), value)?;
        let caption = page.painter.line(row.caption, plain(m.icon * CAPTION))?;
        lines.push((value, caption));
    }
    let width = |(a, b): &(Text, Text)| a.width.max(b.width);
    let widest = lines.iter().map(width).fold(0.0, f32::max);
    let scale = (m.cell() / widest).min(1.0);
    let length = ai_size(m, page.painter, r)?;
    page.scaled(whole, scale, || {
        let middle = whole.x + whole.w / 2.0;
        let mut y = whole.y + (whole.h - length) / 2.0 + m.icon * METRIC_ENDS;
        for (value, caption) in &lines {
            page.text(value, middle - value.width / 2.0, y, look.text)?;
            y += value.height;
            let quiet = fade(look.text, CAPTION_ALPHA);
            page.text(caption, middle - caption.width / 2.0, y, quiet)?;
            y += caption.height + m.icon * AI_COLUMN_GAP;
        }
        Ok(())
    })
}

// ---- the mouse ------------------------------------------------------------------------------------------

/// A small mouse that fills up like a tank.
fn paint_mouse(
    page: &Page,
    whole: Area,
    m: &Metrics,
    look: &Look,
    reading: Option<&mouse::Reading>,
) -> Result<()> {
    let h = m.icon * MOUSE_HEIGHT;
    let line = h * MOUSE_LINE;
    let body = whole.middle(h * MOUSE_ASPECT, h);
    let alpha = if reading.is_some() {
        0xFF
    } else {
        MOUSE_UNKNOWN_ALPHA
    };
    let ink = fade(look.text, alpha);
    if let Some(reading) = reading {
        // A gap inside the outline keeps the level readable on any wallpaper.
        let tank = body.inset(2.0 * line);
        let level = tank.h * reading.percent.max(MOUSE_LEAST) as f32 / 100.0;
        let [colour, _] = colours(match reading.percent {
            MOUSE_GREEN.. => Fullness::Fine,
            MOUSE_YELLOW.. => Fullness::Warn,
            _ => Fullness::Danger,
        });
        page.rounded(tank, tank.w / 2.0, || {
            let part = Area::new(tank.x, tank.bottom() - level, tank.w, level);
            page.fill(part, 0.0, colour)
        })?;
    }
    page.outline(body, body.w / 2.0, line, ink)?;
    if reading.is_some_and(|r| r.charging) {
        let u = h * MOUSE_BOLT;
        let (x, y) = (body.x + body.w / 2.0, body.y + body.h / 2.0);
        let corners = [
            (0.15, -1.0),
            (-0.55, 0.15),
            (-0.05, 0.15),
            (-0.15, 1.0),
            (0.55, -0.15),
            (0.05, -0.15),
        ];
        return page.polygon(&corners.map(|(dx, dy)| (x + u * dx, y + u * dy)), ink);
    }
    let wide = 1.5 * line;
    let wheel = Area::new(
        body.x + (body.w - wide) / 2.0,
        body.y + h * MOUSE_WHEEL_TOP,
        wide,
        h * MOUSE_WHEEL,
    );
    page.fill(wheel, wide / 2.0, ink)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn readings() -> Readings {
        Readings::new(Images::new(|| {}))
    }

    #[test]
    fn every_kind_is_known() {
        for widget in Widget::ALL {
            assert_eq!(Widget::parse(widget.kind()), Some(widget));
        }
        assert_eq!(Widget::parse("clock"), None);
    }

    #[test]
    fn battery_glyphs_come_from_three_places() {
        let glyph = |percent, charging| {
            let b = Battery {
                percent,
                charging,
                plugged: charging,
                saver: false,
                seconds_left: None,
            };
            battery_glyph(Some(&b))
        };
        assert_eq!(glyph(0, false), "\u{E850}");
        assert_eq!(glyph(96, false), "\u{E83F}");
        assert_eq!(glyph(44, true), "\u{E85E}");
        assert_eq!(glyph(90, true), "\u{E83E}");
        assert_eq!(glyph(100, true), "\u{EA93}");
    }

    #[test]
    fn the_rows_follow_the_view() {
        let mut r = readings();
        r.ai.claude.tokens_session = 1500;
        r.ai_view = "both".into();
        let [first, second] = ai_rows(&r);
        assert_eq!((first.caption, first.value()), ("Claude", "1.5K".into()));
        assert_eq!((second.caption, second.value()), ("ChatGPT", "–".into()));
        r.ai.claude.sign_in = true;
        assert_eq!(ai_rows(&r)[0].time(), "로그인");
        r.ai_view = "codex".into();
        assert_eq!(ai_rows(&r).map(|row| row.caption), ["5시간", "주간"]);
    }

    #[test]
    fn labels_say_what_is_missing() {
        let mut r = readings();
        assert_eq!(Widget::Volume.label(&r), "출력 장치 없음");
        r.volume = Some(Level {
            volume: 0.256,
            muted: false,
        });
        assert_eq!(Widget::Volume.label(&r), "볼륨 26%");
        assert_eq!(volume_glyph(r.volume.as_ref()), VOLUMES[1]);
        r.cpu = Some(7);
        assert_eq!(Widget::Cpu.label(&r), "CPU 사용률 7%");
    }
}

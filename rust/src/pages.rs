//! What the settings window says and which setting each control changes. Port of `SettingsWindow`'s pages.
//! Wording: 해요체 throughout, and what the user sees or does rather than how it works inside.

use crate::look;
use crate::settings::{Settings, root};
use crate::update::Version;
use crate::widgets::Widget;
use crate::{log, metrics::Edge};
use std::path::PathBuf;
use windows::UI::Color;

/// The pages' names and glyphs.
pub const PAGES: [(&str, &str); 7] = [
    ("모양", "\u{E790}"),
    ("도크", "\u{E90C}"),
    ("앱", "\u{E71D}"),
    ("위젯", "\u{F246}"),
    ("단축키", "\u{E765}"),
    ("일반", "\u{E713}"),
    ("고급", "\u{E90F}"),
];

/// How much icons can be set to grow.
const SCALES: (f64, f64) = (1.1, 2.0);
const GAPS: (f64, f64) = (0.0, 40.0);
const SPACINGS: (f64, f64) = (0.0, 24.0);
const PERCENT: (f64, f64) = (0.0, 100.0);
/// Accent colours to choose from, between Windows' own and the user's.
pub const ACCENTS: [&str; 5] = ["#8B5CF6", "#EC4899", "#EF4444", "#F59E0B", "#22C55E"];
pub const ACCENT_PATH: &str = "appearance.accentColor";
pub const STYLE_PATH: &str = "appearance.style";
pub const STYLES: [(&str, &str); 6] = [
    ("liquidGlass", "리퀴드"),
    ("frosted", "프로스트"),
    ("clear", "클리어"),
    ("midnight", "미드나이트"),
    ("black", "블랙"),
    ("white", "화이트"),
];

/// The update card's text and button, as the dock knows them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UpdateCard {
    pub text: String,
    pub button: &'static str,
    pub busy: bool,
}

/// What a button does.
#[derive(Clone, Debug, PartialEq)]
pub enum Does {
    Update,
    Report,
    Folder(PathBuf),
    Quit,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Control {
    /// The setting's path, its value, and the values with their names.
    Choice(
        &'static str,
        String,
        &'static [(&'static str, &'static str)],
    ),
    Switch(&'static str, bool),
    Number {
        path: &'static str,
        value: f64,
        range: (f64, f64),
        step: f64,
        unit: &'static str,
    },
    /// Pictures of the glass styles.
    Styles(String),
    /// The accent colour's dots: Windows' own, `ACCENTS`, and the one for the user's own. The chosen one's place.
    Accents(usize),
    /// A part of the user's own accent colour.
    Strip(Strip, Color),
    /// It typed in.
    Hex(Color),
    Widget(Widget, bool),
    Button(&'static str, Does),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Strip {
    Hue,
    Light,
}

impl Strip {
    /// The lightness at the strip's ends: past them the hue would get lost.
    const LIGHT: (f32, f32) = (0.15, 0.88);
    /// A grey gets this saturation when it is given a hue.
    const SATURATION: f32 = 0.8;

    /// Where on the strip the colour is, 0 to 1.
    pub fn share(self, colour: Color) -> f32 {
        let [hue, _, light] = look::hsl(colour);
        let (dark, bright) = Self::LIGHT;
        match self {
            Self::Hue => hue,
            Self::Light => ((light - dark) / (bright - dark)).clamp(0.0, 1.0),
        }
    }

    pub fn at(self, colour: Color, share: f32) -> Color {
        let [hue, saturation, light] = look::hsl(colour);
        let share = share.clamp(0.0, 1.0);
        let (dark, bright) = Self::LIGHT;
        match self {
            // The end is red again, like the start.
            Self::Hue => {
                let saturation = if saturation < 0.1 {
                    Self::SATURATION
                } else {
                    saturation
                };
                look::from_hsl([share.min(0.999), saturation, light.clamp(dark, bright)])
            }
            Self::Light => look::from_hsl([hue, saturation, dark + share * (bright - dark)]),
        }
    }
}

impl Control {
    /// How a number is written next to its slider.
    pub fn written(value: f64, step: f64, unit: &str) -> String {
        let digits = usize::from(step < 1.0);
        format!("{value:.digits$}{unit}")
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Knob {
    pub control: Control,
    /// It means something with the other settings as they are.
    pub on: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    pub glyph: Option<&'static str>,
    pub title: &'static str,
    pub text: String,
    pub knobs: Vec<Knob>,
}

impl Card {
    pub fn on(&self) -> bool {
        self.knobs.iter().any(|k| k.on)
    }
}

/// What the pages show besides the settings.
#[derive(Clone, Debug, Default)]
pub struct Facts {
    pub update: UpdateCard,
    /// A problem report is being made.
    pub reporting: bool,
    /// The user is making an accent colour.
    pub own_accent: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    /// The dock on the wallpaper.
    Preview,
    Section(&'static str),
    Card(Card),
    Note(String),
}

fn card(title: &'static str, text: impl Into<String>, control: Control) -> Block {
    card_if(true, title, text, control)
}

fn card_if(on: bool, title: &'static str, text: impl Into<String>, control: Control) -> Block {
    card_of(title, text, vec![Knob { control, on }])
}

fn card_of(title: &'static str, text: impl Into<String>, knobs: Vec<Knob>) -> Block {
    Block::Card(Card {
        glyph: None,
        title,
        text: text.into(),
        knobs,
    })
}

/// What a page shows with these settings.
pub fn page(number: usize, s: &Settings, facts: &Facts) -> Vec<Block> {
    match number {
        0 => appearance(s, facts.own_accent),
        1 => dock(s),
        2 => apps(s),
        3 => widgets(s),
        4 => shortcuts(s),
        5 => general(s, &facts.update),
        _ => advanced(s, facts.reporting),
    }
}

fn appearance(s: &Settings, own: bool) -> Vec<Block> {
    use Control::*;
    let themes = &[("system", "자동"), ("light", "밝게"), ("dark", "어둡게")];
    let accent = s.accent.as_deref().and_then(look::parse_colour);
    let known = |a: &&str| look::parse_colour(a) == accent;
    let place = match ACCENTS.iter().position(known) {
        _ if own => ACCENTS.len() + 1,
        Some(place) => place + 1,
        None if accent.is_none() => 0,
        None => ACCENTS.len() + 1,
    };
    let (clear, glass) = (look::transparency(), look::is_glass(&s.style));
    let why = match (clear, glass) {
        (false, _) => "Windows 설정에서 투명 효과가 꺼져 있어요.",
        (_, false) => "이 스타일은 뒤가 비치지 않아요.",
        _ => "높일수록 도크 뒤가 더 잘 비쳐요.",
    };
    let always = |control| Knob { control, on: true };
    let mut page = vec![
        Block::Preview,
        Block::Section("유리 스타일"),
        card("유리 스타일", "", Styles(s.style.clone())),
        card_if(
            clear && glass,
            "도크 투명도",
            why,
            Number {
                path: "appearance.glass.transparency",
                value: s.transparency,
                range: PERCENT,
                step: 1.0,
                unit: "%",
            },
        ),
        card_if(
            clear,
            "메뉴와 창 투명도",
            if clear {
                "볼륨이나 AI 같은 세부 창과 이 설정창에도 적용돼요."
            } else {
                why
            },
            Number {
                path: "appearance.glass.windowTransparency",
                value: s.window_transparency,
                range: PERCENT,
                step: 1.0,
                unit: "%",
            },
        ),
        Block::Section("색"),
        card(
            "밝기",
            "",
            Choice("appearance.theme", s.theme.clone(), themes),
        ),
        card(
            "포인트 색",
            "첫 번째는 Windows 색, 마지막은 직접 고르기예요.",
            Accents(place),
        ),
    ];
    if place > ACCENTS.len() {
        let now = accent.unwrap_or_else(look::windows_accent);
        let knobs = [
            Strip(self::Strip::Hue, now),
            Strip(self::Strip::Light, now),
            Hex(now),
        ];
        page.push(card_of("직접 고르기", "", knobs.map(always).into()));
    }
    let grows = Number {
        path: "appearance.magnification.maxScale",
        value: s.magnified,
        range: SCALES,
        step: 0.1,
        unit: "배",
    };
    let grows = Knob {
        control: grows,
        on: s.magnify,
    };
    page.extend([
        Block::Section("움직임"),
        card(
            "움직임 효과",
            "아이콘이 튀고 도크가 부드럽게 움직여요.",
            Switch("appearance.animations", s.animations),
        ),
        card_of(
            "아이콘 확대",
            "마우스를 올린 아이콘과 그 옆이 커져요.",
            vec![
                grows,
                always(Switch("appearance.magnification.enabled", s.magnify)),
            ],
        ),
    ]);
    page
}

fn dock(s: &Settings) -> Vec<Block> {
    use Control::*;
    let edges = &[
        ("bottom", "아래"),
        ("top", "위"),
        ("left", "왼쪽"),
        ("right", "오른쪽"),
    ];
    let shapes = &[("pill", "알약"), ("bar", "막대")];
    let sizes = &[("S", "작게"), ("M", "보통"), ("L", "크게")];
    let edge: Edge = s.metrics.edge;
    let bar = s.metrics.bar;
    let hides = s.auto_hide.enabled;
    let whens = &[("covered", "창이 덮을 때"), ("always", "항상")];
    let when = whens[usize::from(!s.auto_hide.only_covered)].0;
    vec![
        card(
            "도크 위치",
            "도크의 빈 곳을 잡고 끌어도 옮겨져요.",
            Choice("dock.edge", edge.name().into(), edges),
        ),
        card(
            "도크 모양",
            "막대는 화면 끝에서 끝까지 이어져요.",
            Choice(
                "dock.shape",
                if bar { "bar" } else { "pill" }.into(),
                shapes,
            ),
        ),
        card(
            "아이콘 크기",
            "",
            Choice("dock.size", s.size.clone(), sizes),
        ),
        card_if(
            !bar,
            "화면 끝과의 간격",
            if bar {
                "막대는 화면 끝에 붙어 있어요."
            } else {
                ""
            },
            Number {
                path: "dock.edgeGapDip",
                value: s.edge_gap,
                range: GAPS,
                step: 1.0,
                unit: "",
            },
        ),
        card(
            "아이콘 사이 간격",
            "",
            Number {
                path: "dock.itemSpacingDip",
                value: s.metrics.spacing.into(),
                range: SPACINGS,
                step: 1.0,
                unit: "",
            },
        ),
        card(
            "마우스를 올리면 앱 이름 보기",
            "",
            Switch("dock.showLabelsOnHover", s.labels),
        ),
        card(
            "도크 잠그기",
            "아이콘을 실수로 옮기거나 빼지 않게 해요.",
            Switch("dock.locked", s.locked),
        ),
        Block::Section("숨기기"),
        card(
            "도크 자동으로 숨기기",
            "창이 화면 끝까지 꽉 차요. 마우스를 화면 끝에 대거나 Win 키를 누르면 도크가 나와요.",
            Switch("autoHide.enabled", hides),
        ),
        card_if(
            hides,
            "숨는 때",
            "'창이 덮을 때'를 고르면 바탕화면에서는 계속 보여요.",
            Choice("autoHide.when", when.into(), whens),
        ),
        card_if(
            hides && !s.auto_hide.only_covered,
            "도크 자리에 마우스만 가져가도 나오기",
            "화면 끝까지 안 내려도 돼요. 항상 숨길 때만 쓸 수 있어요.",
            Switch("autoHide.revealOnDockArea", s.auto_hide.on_dock_area),
        ),
        card(
            "전체 화면에서 도크 숨기기",
            "게임이나 영상을 볼 때 숨겨요. Win 키를 누르면 나와요.",
            Switch("fullscreen.hideDock", s.hide_in_fullscreen),
        ),
        Block::Section("최대화한 창"),
        card_if(
            !hides,
            "창이 도크를 가리지 않게 하기",
            "최대화한 창이 도크 바로 앞에서 멈춰요. 자동으로 숨기기를 켜면 쓰지 않아요.",
            Switch("dock.reserveSpace", s.reserve_space),
        ),
        card_if(
            s.reserve_space && !hides,
            "최대화했을 때 도크 양옆 채우기",
            "양옆에 보이는 배경화면을 유리 띠로 채워요. 바로 위 설정이 켜져 있어야 해요.",
            Switch("dock.fillMaximizedBand", s.fill_band),
        ),
        Block::Section("시계"),
        card(
            "오전/오후로 보기",
            "끄면 14:30처럼 보여요.",
            Switch("clock.hour12", s.clock.hour12),
        ),
        card(
            "초까지 보기",
            "",
            Switch("clock.showSeconds", s.clock.seconds),
        ),
        card("날짜도 보기", "", Switch("clock.showDate", s.clock.date)),
    ]
}

fn apps(s: &Settings) -> Vec<Block> {
    use Control::*;
    let clicks = &[("preview", "미리보기"), ("cycle", "다음 창으로")];
    let colours = &[
        ("accent", "포인트 색"),
        ("foreground", "글자 색"),
        ("white", "흰색"),
    ];
    let click = if s.cycle_windows { "cycle" } else { "preview" };
    vec![
        card(
            "같은 앱의 창을 아이콘 하나로 모으기",
            "끄면 창마다 아이콘이 따로 생겨요.",
            Switch("apps.groupWindows", s.group_windows),
        ),
        card(
            "창이 여러 개인 앱을 누르면",
            "",
            Choice("apps.multiWindowClick", click.into(), clicks),
        ),
        card(
            "실행 중인 앱 표시",
            "켜져 있는 앱 아래에 점이 보여요.",
            Switch("apps.showRunningIndicator", s.show_indicator),
        ),
        card(
            "지금 쓰는 앱 표시 색",
            "앱 아래 막대가 배경에 묻히면 바꿔 보세요.",
            Choice(
                "apps.activeIndicatorColor",
                s.active_indicator.clone(),
                colours,
            ),
        ),
        card(
            "알림 배지 보기",
            "새 메시지가 오면 아이콘에 숫자나 점이 붙어요.",
            Switch("apps.showBadges", s.show_badges),
        ),
    ]
}

fn widgets(s: &Settings) -> Vec<Block> {
    let of = |widget: Widget| {
        let there = widget.available();
        let missing = if there {
            ""
        } else {
            " (이 PC에는 없어요)"
        };
        let text = format!("{}{missing}", widget.description());
        let on = s.tiles.iter().any(|t| t.kind == widget.kind());
        let knob = Knob {
            control: Control::Widget(widget, on),
            on: there,
        };
        Block::Card(Card {
            glyph: Some(widget.glyph()),
            title: widget.name(),
            text,
            knobs: vec![knob],
        })
    };
    let mut page: Vec<Block> = Widget::ALL.into_iter().map(of).collect();
    page.push(Block::Note(
        "위젯은 도크에서 끌어서 옮길 수 있어요. 오른쪽 클릭하면 뺄 수 있고, 도크 빈 곳을 오른쪽 클릭해도 추가할 수 있어요.".into(),
    ));
    page
}

fn shortcuts(s: &Settings) -> Vec<Block> {
    use Control::*;
    let keys = &s.shortcuts;
    let orders = &[("dock", "도크 순서"), ("native", "Windows 방식")];
    vec![
        card(
            "Win+숫자로 앱 열기",
            "Win+1은 도크의 첫 번째 앱, Win+2는 두 번째 앱을 열거나 그 창으로 가요. Shift를 같이 누르면 새 창, Ctrl+Shift는 관리자 권한, Alt는 메뉴예요.",
            Choice("shortcuts.winNumberMode", keys.win_number.clone(), orders),
        ),
        card(
            "Win+T로 도크를 키보드로 쓰기",
            "Win+T를 누른 뒤 ← →로 고르고 Enter로 열어요. Esc를 누르면 돌아가요.",
            Switch("shortcuts.interceptWinT", keys.win_t),
        ),
        card(
            "Win+B로 숨겨진 아이콘 열기",
            "도크의 트레이 아이콘 창을 키보드로 열어요.",
            Switch("shortcuts.interceptWinB", keys.win_b),
        ),
        Block::Note(
            "Win, Win+X, Win+D, Alt+Tab 같은 다른 단축키는 Windows 그대로예요. 게임 안에서 단축키가 안 되면 고급 페이지를 보세요.".into(),
        ),
    ]
}

fn general(s: &Settings, update: &UpdateCard) -> Vec<Block> {
    use Control::*;
    vec![
        card(
            "컴퓨터를 켜면 자동으로 실행",
            "",
            Switch("general.launchAtStartup", s.launch_at_startup),
        ),
        card(
            "Windows 작업 표시줄 숨기기",
            "끄면 원래 작업 표시줄이 바로 다시 보이고, 도크와 함께 쓰게 돼요.",
            Switch("taskbar.hideNative", s.hide_taskbar),
        ),
        card(
            "업데이트",
            update.text.clone(),
            Button(update.button, Does::Update),
        ),
        card(
            "새 버전 알림 받기",
            "설치는 직접 누를 때만 해요.",
            Switch("general.checkForUpdates", s.check_for_updates),
        ),
    ]
}

fn advanced(s: &Settings, reporting: bool) -> Vec<Block> {
    use Control::*;
    let logs = log::folder();
    let making = if reporting {
        "만드는 중…"
    } else {
        "만들기"
    };
    vec![
        Block::Section("문제가 생겼을 때"),
        card(
            "문제 보고 파일 만들기",
            "최근 기록(로그)과 설정 파일을 바탕 화면에 zip 파일 하나로 모아요. 그 파일을 보내 주시면 돼요.",
            Button(making, Does::Report),
        ),
        card(
            "문제 기록(로그) 폴더",
            logs.to_string_lossy(),
            Button("열기", Does::Folder(logs.clone())),
        ),
        card(
            "설정 파일 폴더",
            "설정이 저장되는 곳이에요. 통째로 복사해 두면 백업이 돼요.",
            Button("열기", Does::Folder(root())),
        ),
        Block::Section("게임과 단축키"),
        card(
            "게임 중에도 단축키 쓰기",
            "관리자 권한으로 켜지는 게임 안에서도 Win+숫자가 되게 Windows에서 단축키를 넘겨받아요. GlassDock을 끈 뒤 Windows 원래 Win+숫자는 다시 로그인하거나 탐색기를 다시 시작해야 돌아와요.",
            Switch("shortcuts.takeOverExplorerHotkeys", s.shortcuts.take_over),
        ),
        card(
            "전체 화면에서는 키 입력 감시 끄기",
            "게임 보안 프로그램이 키보드 감시를 문제 삼을 때만 켜세요. 켜면, 위 설정으로 단축키를 넘겨받지 못한 경우 전체 화면 게임 안에서 Win+숫자가 안 돼요.",
            Switch(
                "shortcuts.suspendHookInFullscreen",
                s.shortcuts.suspend_in_fullscreen,
            ),
        ),
        Block::Section("작업 표시줄"),
        card(
            "컴퓨터를 끌 때 작업 표시줄 되돌려 놓기",
            "다음에 GlassDock이 안 켜져도 작업 표시줄이 보이게 해 두는 안전장치예요. 켜 두는 걸 권해요.",
            Switch("taskbar.restoreOnSessionEnd", s.restore_on_session_end),
        ),
        card(
            "GlassDock 종료",
            "도크를 끄고 원래 작업 표시줄로 돌아가요.",
            Button("종료", Does::Quit),
        ),
        Block::Note(format!(
            "GlassDock {} · 작업 표시줄이 안 돌아오면 명령 프롬프트에서 GlassDock.exe --restore-taskbar 를 실행하세요.",
            Version::current()
        )),
    ]
}

/// What is typed as the accent colour, once it is one.
pub fn colour(typed: &str) -> Option<String> {
    let typed = typed.trim();
    let digits = typed.strip_prefix('#').unwrap_or(typed);
    let ok = digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_hexdigit());
    ok.then(|| format!("#{digits}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::Value;
    use crate::settings::parse;

    fn controls(s: &Settings) -> Vec<Control> {
        let pages = 0..PAGES.len();
        let blocks = pages.flat_map(|n| page(n, s, &Facts::default()));
        let knobs = |block| match block {
            Block::Card(card) => card.knobs,
            _ => Vec::new(),
        };
        blocks.flat_map(knobs).map(|k| k.control).collect()
    }

    /// A path with a typing mistake would change nothing that the dock reads.
    #[test]
    fn every_control_changes_the_setting_it_shows() {
        for (i, control) in controls(&parse("{}")).into_iter().enumerate() {
            let (path, value): (&str, Value) = match control {
                Control::Switch(path, on) => (path, (!on).into()),
                Control::Choice(path, now, all) => {
                    assert!(all.iter().any(|(v, _)| *v == now), "{path} shows {now}");
                    let other = all.iter().find(|(v, _)| *v != now).unwrap();
                    (path, other.0.into())
                }
                Control::Styles(now) => {
                    let other = STYLES.iter().find(|(v, _)| *v != now).unwrap();
                    (STYLE_PATH, other.0.into())
                }
                Control::Accents(0) => (ACCENT_PATH, ACCENTS[2].into()),
                Control::Number { path, value, .. } => (path, (value + 1.0).into()),
                _ => continue,
            };
            let mut all = Value::default();
            all.set("schemaVersion", 3);
            all.set(path, value.clone());
            let shown = match &controls(&parse(&all.pretty()))[i] {
                Control::Switch(_, on) => Value::from(*on),
                Control::Choice(_, now, _) | Control::Styles(now) => now.as_str().into(),
                Control::Accents(place) => ACCENTS[place - 1].into(),
                Control::Number { value, .. } => (*value).into(),
                other => panic!("{path} became {other:?}"),
            };
            assert_eq!(shown, value, "{path}");
        }
    }

    #[test]
    fn cards_wait_for_the_setting_they_belong_to() {
        let on = |json: &str, title: &str| {
            let s = parse(json);
            let mut blocks = (0..2).flat_map(|n| page(n, &s, &Facts::default()));
            blocks.any(|b| matches!(b, Block::Card(c) if c.title == title && c.knobs[0].on))
        };
        assert!(!on("{}", "아이콘 확대"));
        let grows = r#"{ "appearance": { "magnification": { "enabled": true } } }"#;
        assert!(on(grows, "아이콘 확대"));
        assert!(on("{}", "창이 도크를 가리지 않게 하기"));
        let hides = r#"{ "autoHide": { "enabled": true } }"#;
        assert!(!on(hides, "창이 도크를 가리지 않게 하기"));
        let area = "도크 자리에 마우스만 가져가도 나오기";
        assert!(!on(hides, area));
        let always = r#"{ "autoHide": { "enabled": true, "when": "always" } }"#;
        assert!(on(always, area) && on(always, "숨는 때") && !on("{}", "숨는 때"));
        assert!(!on(r#"{ "dock": { "shape": "bar" } }"#, "화면 끝과의 간격"));
        let black = r#"{ "appearance": { "style": "black" } }"#;
        assert!(!on(black, "도크 투명도"));
        assert!(on(black, "메뉴와 창 투명도"));
    }

    #[test]
    fn strips_change_one_side_of_a_colour() {
        let blue = look::rgb(0x2F, 0x80, 0xF0);
        for strip in [Strip::Hue, Strip::Light] {
            let same = strip.at(blue, strip.share(blue));
            assert_eq!(look::hex(same), look::hex(blue), "{strip:?}");
            assert_ne!(strip.at(blue, 0.3), blue);
        }
        // A grey takes on a colour, and the ends keep theirs.
        let grey = look::rgb(0x80, 0x80, 0x80);
        assert!(look::hsl(Strip::Hue.at(grey, 0.5))[1] > 0.5);
        assert!(look::hsl(Strip::Light.at(blue, 1.0))[1] > 0.5);
    }

    #[test]
    fn a_colour_needs_six_digits() {
        assert_eq!(colour(" 3b82F6 "), Some("#3b82F6".into()));
        assert_eq!(colour(""), None);
        assert_eq!((colour("#12345"), colour("blue!!")), (None, None));
    }
}

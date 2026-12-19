//! What the settings window says and which setting each control changes. Port of `SettingsWindow`'s pages.
//! Wording: 해요체 throughout, and what the user sees or does rather than how it works inside.

use crate::json::Value;
use crate::settings::{Settings, root};
use crate::update::Version;
use crate::widgets::Widget;
use crate::{log, metrics::Edge};
use std::path::PathBuf;

/// The pages' names and glyphs.
pub const PAGES: [(&str, &str); 7] = [
    ("모양", "\u{E790}"),
    ("도크", "\u{E8A9}"),
    ("앱", "\u{E71D}"),
    ("위젯", "\u{F034}"),
    ("단축키", "\u{E765}"),
    ("일반", "\u{E713}"),
    ("고급", "\u{E9F5}"),
];

/// How much icons can be set to grow.
const SCALES: (f64, f64) = (1.1, 2.0);
const GAPS: (f64, f64) = (0.0, 40.0);
const SPACINGS: (f64, f64) = (0.0, 24.0);
pub const WRONG_COLOUR: &str = "#3B82F6처럼 # 뒤에 여섯 자리로 써 주세요.";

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
    },
    /// The accent colour, typed in.
    Colour,
    Widget(Widget, bool),
    Button(&'static str, Does),
}

impl Control {
    /// How a number is written next to its slider.
    pub fn written(value: f64, step: f64) -> String {
        if step < 1.0 {
            format!("{value:.1}배")
        } else {
            format!("{value:.0}")
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    pub title: &'static str,
    pub text: String,
    pub control: Control,
    /// It means something with the other settings as they are.
    pub on: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Section(&'static str),
    Card(Card),
    Note(String),
}

fn card(title: &'static str, text: impl Into<String>, control: Control) -> Block {
    card_if(true, title, text, control)
}

fn card_if(on: bool, title: &'static str, text: impl Into<String>, control: Control) -> Block {
    Block::Card(Card {
        title,
        text: text.into(),
        control,
        on,
    })
}

/// What a page shows with these settings. `reporting`: a problem report is being made.
pub fn page(number: usize, s: &Settings, update: &UpdateCard, reporting: bool) -> Vec<Block> {
    match number {
        0 => appearance(s),
        1 => dock(s),
        2 => apps(s),
        3 => widgets(s),
        4 => shortcuts(s),
        5 => general(s, update),
        _ => advanced(s, reporting),
    }
}

fn appearance(s: &Settings) -> Vec<Block> {
    use Control::*;
    let styles = &[
        ("liquidGlass", "리퀴드 글래스 (유리처럼 비쳐요)"),
        ("frosted", "프로스트 (뿌옇게 흐려요)"),
        ("clear", "클리어 (그대로 비쳐요)"),
        ("midnight", "미드나이트 (어두운 남색)"),
        ("black", "블랙 (불투명)"),
        ("white", "화이트 (불투명)"),
    ];
    let themes = &[
        ("system", "Windows 설정 따르기"),
        ("light", "밝게"),
        ("dark", "어둡게"),
    ];
    vec![
        card(
            "유리 스타일",
            "도크가 어떻게 비쳐 보일지 골라요.",
            Choice("appearance.style", s.style.clone(), styles),
        ),
        card(
            "밝게 / 어둡게",
            "도크의 글자와 아이콘 색이에요.",
            Choice("appearance.theme", s.theme.clone(), themes),
        ),
        card(
            "포인트 색",
            "지금 쓰는 앱 표시 같은 곳에 쓰는 색이에요. 비워 두면 Windows 색을 따라가요. 예: #3B82F6",
            Colour,
        ),
        card(
            "움직임 효과",
            "앱을 열 때 아이콘이 통통 튀고, 도크가 부드럽게 움직여요.",
            Switch("appearance.animations", s.animations),
        ),
        card(
            "아이콘 확대",
            "마우스를 올리면 그 아이콘과 옆 아이콘이 커져요.",
            Switch("appearance.magnification.enabled", s.magnify),
        ),
        card_if(
            s.magnify,
            "확대 정도",
            "얼마나 크게 키울지 정해요. 아이콘 확대를 켜야 쓸 수 있어요.",
            Number {
                path: "appearance.magnification.maxScale",
                value: s.magnified,
                range: SCALES,
                step: 0.1,
            },
        ),
    ]
}

fn dock(s: &Settings) -> Vec<Block> {
    use Control::*;
    let edges = &[
        ("bottom", "아래"),
        ("top", "위"),
        ("left", "왼쪽"),
        ("right", "오른쪽"),
    ];
    let shapes = &[("pill", "떠 있는 알약"), ("bar", "꽉 찬 막대")];
    let sizes = &[("S", "작게"), ("M", "보통"), ("L", "크게")];
    let edge: Edge = s.metrics.edge;
    let bar = s.metrics.bar;
    let hides = s.auto_hide.enabled;
    vec![
        card(
            "도크 위치",
            "도크의 빈 곳을 잡고 끌어서 옮길 수도 있어요.",
            Choice("dock.edge", edge.name().into(), edges),
        ),
        card(
            "도크 모양",
            "가운데 떠 있는 알약, 또는 화면 끝에서 끝까지 이어진 막대예요.",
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
            "도크를 화면 끝에서 얼마나 띄울지 정해요. 꽉 찬 막대는 띄우지 않아요.",
            Number {
                path: "dock.edgeGapDip",
                value: s.edge_gap,
                range: GAPS,
                step: 1.0,
            },
        ),
        card(
            "아이콘 사이 간격",
            "아이콘끼리 얼마나 띄울지 정해요.",
            Number {
                path: "dock.itemSpacingDip",
                value: s.metrics.spacing.into(),
                range: SPACINGS,
                step: 1.0,
            },
        ),
        card(
            "마우스를 올리면 앱 이름 보기",
            "아이콘 위에 작은 이름표가 떠요.",
            Switch("dock.showLabelsOnHover", s.labels),
        ),
        card(
            "도크 잠그기",
            "실수로 아이콘을 옮기거나 빼지 않게 막아요.",
            Switch("dock.locked", s.locked),
        ),
        Block::Section("숨기기"),
        card(
            "도크 자동으로 숨기기",
            "안 쓸 때는 화면 밖으로 숨어요. 마우스를 화면 끝에 대거나 Win 키를 누르면 다시 나와요.",
            Switch("autoHide.enabled", hides),
        ),
        card_if(
            hides,
            "도크 자리에 마우스만 가져가도 나오기",
            "화면 끝까지 안 내려도, 도크가 있던 자리에 마우스를 잠깐 두면 나와요. 자동으로 숨기기를 켜야 쓸 수 있어요.",
            Switch("autoHide.revealOnDockArea", s.auto_hide.on_dock_area),
        ),
        card(
            "전체 화면에서 도크 숨기기",
            "게임이나 영상을 전체 화면으로 볼 때 도크를 숨겨요. Win 키를 누르면 다시 나와요.",
            Switch("fullscreen.hideDock", s.hide_in_fullscreen),
        ),
        Block::Section("최대화한 창"),
        card_if(
            !hides,
            "창이 도크를 가리지 않게 하기",
            "켜면 최대화한 창이 도크 바로 위에서 멈춰요. 끄면 창이 도크 뒤까지 꽉 차요. 자동으로 숨기기를 켜면 쓰지 않아요.",
            Switch("dock.reserveSpace", s.reserve_space),
        ),
        card_if(
            s.reserve_space && !hides,
            "최대화했을 때 도크 양옆 채우기",
            "창을 최대화하면 도크 양옆으로 배경화면이 조금 보여요. 그 자리를 유리 띠로 채워서 작업 표시줄처럼 보이게 해요. 바로 위 설정이 켜져 있어야 쓸 수 있어요.",
            Switch("dock.fillMaximizedBand", s.fill_band),
        ),
        Block::Section("시계"),
        card(
            "오전/오후로 보기",
            "끄면 14:30처럼 24시간으로 보여요.",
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
    let clicks = &[
        ("preview", "창 미리보기 보여 주기"),
        ("cycle", "다음 창으로 바로 넘어가기"),
    ];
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
            "예: 브라우저 창이 3개 열려 있을 때",
            Choice("apps.multiWindowClick", click.into(), clicks),
        ),
        card(
            "실행 중인 앱 표시",
            "켜져 있는 앱 아이콘 아래에 작은 표시가 보여요.",
            Switch("apps.showRunningIndicator", s.show_indicator),
        ),
        card(
            "지금 쓰는 앱 표시 색",
            "지금 보고 있는 앱 아래 긴 막대의 색이에요. 배경화면에 묻혀 잘 안 보이면 바꿔 보세요.",
            Choice(
                "apps.activeIndicatorColor",
                s.active_indicator.clone(),
                colours,
            ),
        ),
        card(
            "알림 배지 보기",
            "디스코드·텔레그램처럼 새 메시지가 오면 아이콘에 작은 표시가 붙어요.",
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
        card_if(there, widget.name(), text, Control::Widget(widget, on))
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
    let orders = &[("dock", "도크 순서대로"), ("native", "Windows에 맡기기")];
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
            "Windows에 로그인하면 GlassDock도 같이 켜져요.",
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
            "새 버전이 나오면 도크에 알려 줘요. 설치는 직접 누를 때만 해요.",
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

/// What is typed as the accent colour: none when it is no colour, null when it is empty.
pub fn colour(typed: &str) -> Option<Value> {
    let typed = typed.trim();
    if typed.is_empty() {
        return Some(Value::Null);
    }
    let digits = typed.strip_prefix('#').unwrap_or(typed);
    let ok = digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_hexdigit());
    ok.then(|| format!("#{digits}").into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::parse;

    fn controls(s: &Settings) -> Vec<Control> {
        let pages = 0..PAGES.len();
        let blocks = pages.flat_map(|n| page(n, s, &UpdateCard::default(), false));
        let control = |block| match block {
            Block::Card(card) => Some(card.control),
            _ => None,
        };
        blocks.filter_map(control).collect()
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
                Control::Number { path, value, .. } => (path, (value + 1.0).into()),
                _ => continue,
            };
            let mut all = Value::default();
            all.set("schemaVersion", 3);
            all.set(path, value.clone());
            let shown = match &controls(&parse(&all.pretty()))[i] {
                Control::Switch(_, on) => Value::from(*on),
                Control::Choice(_, now, _) => now.as_str().into(),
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
            let mut blocks = (0..2).flat_map(|n| page(n, &s, &UpdateCard::default(), false));
            blocks.any(|b| matches!(b, Block::Card(c) if c.title == title && c.on))
        };
        assert!(!on("{}", "확대 정도"));
        let grows = r#"{ "appearance": { "magnification": { "enabled": true } } }"#;
        assert!(on(grows, "확대 정도"));
        assert!(on("{}", "창이 도크를 가리지 않게 하기"));
        let hides = r#"{ "autoHide": { "enabled": true } }"#;
        assert!(!on(hides, "창이 도크를 가리지 않게 하기"));
        assert!(!on(r#"{ "dock": { "shape": "bar" } }"#, "화면 끝과의 간격"));
    }

    #[test]
    fn a_colour_needs_six_digits() {
        assert_eq!(colour(" 3b82F6 "), Some("#3b82F6".into()));
        assert_eq!(colour(""), Some(Value::Null));
        assert_eq!((colour("#12345"), colour("blue!!")), (None, None));
    }
}

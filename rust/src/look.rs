//! The dock's appearance for a style and theme (docs/design.md §4.2). Port of `GlassLook`.

use crate::log;
use crate::settings::Settings;
use windows::UI::Color;
use windows::UI::ViewManagement::{UIColorType, UISettings};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::*;
use windows::core::{HSTRING, w};

pub const WHITE: Color = rgb(0xFF, 0xFF, 0xFF);
/// Text on light surfaces.
pub const INK: Color = rgb(0x1A, 0x1A, 0x1A);
const WINDOWS_BLUE: Color = rgb(0x00, 0x78, 0xD4);

pub const fn rgb(r: u8, g: u8, b: u8) -> Color {
    argb(255, r, g, b)
}

pub const fn argb(a: u8, r: u8, g: u8, b: u8) -> Color {
    Color {
        A: a,
        R: r,
        G: g,
        B: b,
    }
}

pub fn fade(colour: Color, alpha: u8) -> Color {
    Color { A: alpha, ..colour }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    /// Blurs what lies behind the dock.
    pub backdrop: bool,
    /// Bends the wallpaper; the backdrop takes over while a window lies behind the dock.
    pub lens: bool,
    pub tint: Color,
    pub rim: Color,
    pub outline: Color,
    pub sheen: Color,
    pub text: Color,
    pub accent: Color,
    /// Below the app in front.
    pub active: Color,
    pub dark: bool,
    /// Windows lets surfaces be seen through.
    pub clear: bool,
    /// Of menus and flyouts, in percent.
    pub window_transparency: f64,
}

/// The styles that can be seen through.
const GLASS: [&str; 4] = ["liquidGlass", "frosted", "clear", "midnight"];
/// The dock's tint where everything and where little shows through.
const DOCK_TINTS: [u8; 2] = [0, 0xC8];
/// That of menus and windows, which have small writing on them.
const WINDOW_TINTS: [u8; 2] = [0x48, 0xF0];

pub fn is_glass(style: &str) -> bool {
    GLASS.contains(&style)
}

impl Look {
    pub fn new(settings: &Settings) -> Self {
        // The taskbar follows the system's theme, not the apps'.
        let dark = is_dark(settings, "SystemUsesLightTheme");
        Self::resolve(settings, dark, transparency(), windows_accent)
    }

    fn resolve(
        settings: &Settings,
        dark: bool,
        glass: bool,
        windows_accent: impl Fn() -> Color,
    ) -> Self {
        let own = settings.accent.as_deref().and_then(parse_colour);
        let accent = own.unwrap_or_else(windows_accent);
        let either =
            |when_dark: Color, when_light: Color| if dark { when_dark } else { when_light };
        let text = either(WHITE, INK);
        let white = |alpha| fade(WHITE, alpha);
        let black = |alpha| argb(alpha, 0, 0, 0);
        let opaque = if dark { "black" } else { "white" };
        let style = match settings.style.as_str() {
            // Transparency effects are off in Windows: the user wants plain surfaces.
            style if is_glass(style) && !glass => opaque,
            style => style,
        };
        let plain = Self {
            backdrop: false,
            lens: false,
            tint: argb(0xEE, 0x16, 0x16, 0x18),
            rim: white(0x30),
            outline: black(0x60),
            sheen: white(0),
            text: WHITE,
            accent,
            active: accent,
            dark: true,
            clear: glass,
            window_transparency: settings.window_transparency,
        };
        let mut look = match style {
            "liquidGlass" => Self {
                backdrop: true,
                lens: true,
                tint: either(argb(0x30, 0x10, 0x14, 0x1C), white(0x33)),
                rim: white(0xB0),
                outline: black(0x40),
                sheen: white(0x55),
                text,
                dark,
                ..plain
            },
            "frosted" => Self {
                backdrop: true,
                tint: either(argb(0x70, 0x20, 0x20, 0x24), argb(0x70, 0xF4, 0xF4, 0xF6)),
                rim: white(0x80),
                outline: black(0x30),
                sheen: white(0x30),
                text,
                dark,
                ..plain
            },
            "midnight" => Self {
                backdrop: true,
                tint: argb(0x90, 0x0B, 0x14, 0x2E),
                rim: argb(0x70, 0x9F, 0xB8, 0xFF),
                outline: black(0x50),
                sheen: white(0x28),
                ..plain
            },
            "clear" => Self {
                tint: either(black(0x22), white(0x18)),
                rim: white(0xA0),
                outline: black(0x50),
                sheen: white(0x40),
                text,
                dark,
                ..plain
            },
            "white" => Self {
                tint: argb(0xF2, 0xFA, 0xFA, 0xFA),
                rim: white(0xFF),
                outline: black(0x30),
                text: INK,
                dark: false,
                ..plain
            },
            _ => plain,
        };
        if is_glass(style) {
            look.tint = thinned(look.tint, settings.transparency, DOCK_TINTS);
            let rest = [0, look.sheen.A];
            look.sheen = thinned(look.sheen, settings.transparency, rest);
        }
        look.active = match settings.active_indicator.as_str() {
            "accent" => accent,
            "foreground" => look.text,
            "white" => WHITE,
            own => parse_colour(own).unwrap_or(accent),
        };
        look
    }
}

/// A tint by the transparency in percent: as it is at 50, with the first alpha at 100 and the second at 0.
fn thinned(tint: Color, percent: f64, [least, most]: [u8; 2]) -> Color {
    let way = (percent / 50.0 - 1.0).clamp(-1.0, 1.0) as f32;
    let to = if way < 0.0 { most } else { least };
    mix(tint, fade(tint, to), way.abs())
}

/// The tint of a menu or a window over what is blurred behind it.
pub fn window_tint(tint: Color, percent: f64) -> Color {
    thinned(tint, percent, WINDOW_TINTS)
}

/// The settings' own choice, or else that of Windows under this name.
pub fn is_dark(settings: &Settings, windows: &str) -> bool {
    match settings.theme.as_str() {
        "light" => false,
        "dark" => true,
        _ => personalize(windows) == Some(0),
    }
}

/// The switch for transparency effects.
pub fn transparency() -> bool {
    personalize("EnableTransparency") != Some(0)
}

/// Part of the way from one colour to another.
pub fn mix(from: Color, to: Color, share: f32) -> Color {
    let part = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * share).round() as u8;
    argb(
        part(from.A, to.A),
        part(from.R, to.R),
        part(from.G, to.G),
        part(from.B, to.B),
    )
}

/// A colour's hue, saturation and lightness, each from 0 to 1.
pub fn hsl(c: Color) -> [f32; 3] {
    let [r, g, b] = [c.R, c.G, c.B].map(|v| v as f32 / 255.0);
    let (most, least) = (r.max(g).max(b), r.min(g).min(b));
    let (light, span) = ((most + least) / 2.0, most - least);
    if span == 0.0 {
        return [0.0, 0.0, light];
    }
    let sixth = if most == r {
        ((g - b) / span).rem_euclid(6.0)
    } else if most == g {
        (b - r) / span + 2.0
    } else {
        (r - g) / span + 4.0
    };
    [sixth / 6.0, span / (1.0 - (2.0 * light - 1.0).abs()), light]
}

pub fn from_hsl([hue, saturation, light]: [f32; 3]) -> Color {
    let reach = saturation * light.min(1.0 - light);
    let part = |n: f32| {
        let k = (n + hue * 12.0) % 12.0;
        let v = light - reach * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0);
        (v * 255.0).round() as u8
    };
    rgb(part(0.0), part(8.0), part(4.0))
}

pub fn hex(c: Color) -> String {
    format!("#{:02X}{:02X}{:02X}", c.R, c.G, c.B)
}

/// What can be read on this colour.
pub fn ink_on(colour: Color) -> Color {
    const BRIGHT: f32 = 170.0;
    let light = 0.299 * colour.R as f32 + 0.587 * colour.G as f32 + 0.114 * colour.B as f32;
    if light > BRIGHT { INK } else { WHITE }
}

/// A switch on the colours page of Windows' settings.
pub fn personalize(name: &str) -> Option<u32> {
    let (mut value, mut size) = (0u32, 4u32);
    let found = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            &HSTRING::from(name),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&mut size),
        )
    };
    (found == ERROR_SUCCESS).then_some(value)
}

pub fn windows_accent() -> Color {
    windows_colour(UIColorType::Accent)
}

pub fn windows_colour(which: UIColorType) -> Color {
    let colour = UISettings::new().and_then(|s| s.GetColorValue(which));
    colour.unwrap_or_else(|e| {
        log::warn(format!(
            "no accent colour from Windows, taking its blue: {e}"
        ));
        WINDOWS_BLUE
    })
}

/// `#RRGGBB` or `#AARRGGBB`.
pub fn parse_colour(hex: &str) -> Option<Color> {
    let digits = hex.trim().strip_prefix('#')?;
    let [a, r, g, b] = u32::from_str_radix(digits, 16).ok()?.to_be_bytes();
    match digits.len() {
        6 => Some(rgb(r, g, b)),
        8 => Some(argb(a, r, g, b)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::parse;

    #[test]
    fn colours_come_with_and_without_alpha() {
        assert_eq!(parse_colour("#0078D4"), Some(WINDOWS_BLUE));
        assert_eq!(parse_colour("#800078D4"), Some(fade(WINDOWS_BLUE, 0x80)));
        assert_eq!(parse_colour("blue"), None);
        assert_eq!(parse_colour("#12345"), None);
    }

    #[test]
    fn colours_go_by_hue_and_back() {
        for colour in [
            WINDOWS_BLUE,
            rgb(0xEC, 0x48, 0x99),
            rgb(9, 200, 30),
            INK,
            WHITE,
        ] {
            assert_eq!(from_hsl(hsl(colour)), colour);
            assert_eq!(parse_colour(&hex(colour)), Some(colour));
        }
        assert_eq!(hsl(rgb(255, 0, 0)), [0.0, 1.0, 0.5]);
    }

    #[test]
    fn writing_stands_out_from_what_is_below() {
        assert_eq!(ink_on(WINDOWS_BLUE), WHITE);
        assert_eq!(ink_on(rgb(0xFF, 0xD0, 0x40)), INK);
        assert_eq!(mix(INK, WHITE, 0.0), INK);
        assert_eq!(mix(INK, WHITE, 1.0), WHITE);
    }

    #[test]
    fn styles_follow_the_theme_and_the_transparency_switch() {
        let look =
            |json: &str, dark, glass| Look::resolve(&parse(json), dark, glass, || WINDOWS_BLUE);
        let glass = look("{}", false, true);
        assert!(glass.lens && glass.backdrop && glass.text == INK);
        let plain = look("{}", false, false);
        assert!(!plain.lens && !plain.backdrop && plain.tint.A == 0xF2);
        let midnight = look(r#"{ "appearance": { "style": "midnight" } }"#, false, true);
        assert!(midnight.dark && midnight.text == WHITE);
        let thin = |percent: u32| {
            let json =
                format!(r#"{{ "appearance": {{ "glass": {{ "transparency": {percent} }} }} }}"#);
            look(&json, true, true)
        };
        assert_eq!(thin(50), look("{}", true, true));
        assert_eq!(
            (thin(0).tint.A, thin(100).tint.A),
            (DOCK_TINTS[1], DOCK_TINTS[0])
        );
        assert!(thin(80).tint.A < thin(50).tint.A && thin(50).tint.A < thin(20).tint.A);
        let tint = argb(0xA0, 1, 2, 3);
        assert_eq!(window_tint(tint, 50.0), tint);
        let ends = [100.0, 0.0].map(|percent| window_tint(tint, percent).A);
        assert_eq!(ends, WINDOW_TINTS);
        let marks = r##"{ "appearance": { "accentColor": "#FF0000" }, "apps": { "activeIndicatorColor": "foreground" } }"##;
        let marks = look(marks, false, true);
        assert_eq!((marks.accent, marks.active), (rgb(255, 0, 0), INK));
    }
}

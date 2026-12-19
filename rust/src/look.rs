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
}

impl Look {
    pub fn new(settings: &Settings) -> Self {
        let dark = match settings.theme.as_str() {
            "light" => false,
            "dark" => true,
            // The taskbar follows the system's theme, not the apps'.
            _ => personalize("SystemUsesLightTheme") == Some(0),
        };
        let glass = personalize("EnableTransparency") != Some(0);
        Self::resolve(settings, dark, glass, windows_accent)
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
            "liquidGlass" | "frosted" | "clear" | "midnight" if !glass => opaque,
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
        look.active = match settings.active_indicator.as_str() {
            "accent" => accent,
            "foreground" => look.text,
            "white" => WHITE,
            own => parse_colour(own).unwrap_or(accent),
        };
        look
    }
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

fn windows_accent() -> Color {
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
    fn styles_follow_the_theme_and_the_transparency_switch() {
        let look =
            |json: &str, dark, glass| Look::resolve(&parse(json), dark, glass, || WINDOWS_BLUE);
        let glass = look("{}", false, true);
        assert!(glass.lens && glass.backdrop && glass.text == INK);
        let plain = look("{}", false, false);
        assert!(!plain.lens && !plain.backdrop && plain.tint.A == 0xF2);
        let midnight = look(r#"{ "appearance": { "style": "midnight" } }"#, false, true);
        assert!(midnight.dark && midnight.text == WHITE);
        let marks = r##"{ "appearance": { "accentColor": "#FF0000" }, "apps": { "activeIndicatorColor": "foreground" } }"##;
        let marks = look(marks, false, true);
        assert_eq!((marks.accent, marks.active), (rgb(255, 0, 0), INK));
    }
}

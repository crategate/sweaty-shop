//! Themes. Every color and fade duration is a token in a theme file. Widget
//! code never holds a color. [shelf: sweaty-shop/manual/views-and-hotkeys]

use anyhow::{Context, Result};
use ratatui::style::Color;
use serde::Deserialize;
use sweatshop_core::config::Paths;

pub const SOLARIZED_LIGHT: &str = include_str!("../../../config/themes/solarized-light.toml");
pub const SOLARIZED_DARK: &str = include_str!("../../../config/themes/solarized-dark.toml");
pub const DRACULA: &str = include_str!("../../../config/themes/dracula.toml");

/// The slots, by name in the file. Semantic, never a position on screen.
macro_rules! slots {
    ($($field:ident => $key:literal),* $(,)?) => {
        #[derive(Clone, Debug, Default, Deserialize)]
        #[serde(default)]
        pub struct RawTheme {
            $(#[serde(rename = $key)] $field: String,)*
            pub flash_line_ms: u64,
            pub flash_char_ms: u64,
        }

        #[derive(Clone, Copy, Debug, Default, PartialEq)]
        pub struct Theme {
            $(pub $field: Color,)*
            pub flash_line_ms: u64,
            pub flash_char_ms: u64,
        }

        impl RawTheme {
            fn parse(self) -> Theme {
                Theme {
                    $($field: hex(&self.$field, $key),)*
                    flash_line_ms: if self.flash_line_ms == 0 { 600 } else { self.flash_line_ms },
                    flash_char_ms: if self.flash_char_ms == 0 { 400 } else { self.flash_char_ms },
                }
            }
        }
    };
}

slots! {
    bg => "bg",
    text => "text",
    dim => "dim",
    emphasis => "emphasis",
    heading => "heading",
    border => "border",
    border_focus => "border_focus",
    selection => "selection",
    boss => "boss",
    staff => "staff",
    tool => "tool",
    reasoning => "reasoning",
    error => "error",
    warn => "warn",
    wait => "wait",
    ok => "ok",
    running => "running",
    ask => "ask",
    mode_normal_fg => "mode_normal_fg",
    mode_normal_bg => "mode_normal_bg",
    mode_insert_fg => "mode_insert_fg",
    mode_insert_bg => "mode_insert_bg",
    mode_command_fg => "mode_command_fg",
    mode_command_bg => "mode_command_bg",
    flash_line => "flash_line",
    flash_char => "flash_char",
    flash_char_text => "flash_char_text",
    flash_remove => "flash_remove",
    kw => "kw",
    string => "str",
    comment => "comment",
    num => "num",
    func => "fn",
    typ => "typ",
    op => "op",
}

fn hex(text: &str, slot: &str) -> Color {
    let value = text.trim().trim_start_matches('#');
    if value.len() != 6 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        tracing::warn!("theme slot {slot} is not a color, {text:?}. Using magenta so it is obvious.");
        return Color::Magenta;
    }
    let part = |h: &str| u8::from_str_radix(h, 16).unwrap_or(0);
    Color::Rgb(part(&value[0..2]), part(&value[2..4]), part(&value[4..6]))
}

/// A theme and its fade times, blended for fades.
impl Theme {
    /// The embedded theme by name, with the user's file of the same name merged on top.
    pub fn load(paths: &Paths, name: &str) -> Result<Theme> {
        let embedded = match name {
            "solarized-light" => Some(SOLARIZED_LIGHT),
            "solarized-dark" => Some(SOLARIZED_DARK),
            "dracula" => Some(DRACULA),
            _ => None,
        };
        let user = paths.config_dir.join("themes").join(format!("{name}.toml"));
        let mut value: toml::Value = match (embedded, user.exists()) {
            (Some(text), true) => {
                let mut value: toml::Value = toml::from_str(text)?;
                let over: toml::Value = std::fs::read_to_string(&user)
                    .with_context(|| format!("reading {}", user.display()))?
                    .parse()
                    .with_context(|| format!("parsing {}", user.display()))?;
                sweatshop_core::config::merge(&mut value, &over);
                value
            }
            (Some(text), false) => toml::from_str(text)?,
            (None, true) => std::fs::read_to_string(&user)
                .with_context(|| format!("reading {}", user.display()))?
                .parse()
                .with_context(|| format!("parsing {}", user.display()))?,
            (None, false) => anyhow::bail!("no theme named {name}. Put {name}.toml in the themes folder of the config dir"),
        };
        // A custom theme starts from the light one, so every slot has a color.
        if embedded.is_none() {
            let light: toml::Value = toml::from_str(SOLARIZED_LIGHT)?;
            sweatshop_core::config::merge(&mut light.clone(), &value);
            value = light;
        }
        let raw: RawTheme = value.try_into().with_context(|| format!("theme {name}"))?;
        Ok(raw.parse())
    }

    /// `t` runs 0 to 1 across a fade. At 0 the flash color, at 1 the plain one.
    pub fn blend(&self, flash: Color, plain: Color, t: f32) -> Color {
        blend(flash, plain, t)
    }
}

pub fn blend(from: Color, to: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
    match (from, to) {
        (Color::Rgb(r1, g1, b1), Color::Rgb(r2, g2, b2)) => Color::Rgb(mix(r1, r2), mix(g1, g2), mix(b1, b2)),
        _ => to,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_three_shipped_themes_load_with_every_slot() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths { config_dir: dir.path().to_path_buf(), ..Paths::detect() };
        for name in ["solarized-light", "solarized-dark", "dracula"] {
            let theme = Theme::load(&paths, name).unwrap();
            assert_eq!(theme.flash_line_ms, 600);
            assert_eq!(theme.flash_char_ms, 400);
            assert_ne!(theme.bg, theme.text, "{name} would be unreadable");
            assert_ne!(theme.heading, Color::Magenta, "{name} has an unparsed slot");
            assert_ne!(theme.kw, Color::Magenta, "{name} has an unparsed syntax slot");
        }
        let light = Theme::load(&paths, "solarized-light").unwrap();
        assert_eq!(light.bg, Color::Rgb(0xfd, 0xf6, 0xe3));
        assert_eq!(light.string, Color::Rgb(0x2a, 0xa1, 0x98));
    }

    #[test]
    fn a_user_file_overrides_one_slot_and_keeps_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("themes")).unwrap();
        std::fs::write(dir.path().join("themes/solarized-light.toml"), "bg = \"#ffffff\"\nflash_line_ms = 900\n").unwrap();
        let paths = Paths { config_dir: dir.path().to_path_buf(), ..Paths::detect() };
        let theme = Theme::load(&paths, "solarized-light").unwrap();
        assert_eq!(theme.bg, Color::Rgb(0xff, 0xff, 0xff));
        assert_eq!(theme.text, Color::Rgb(0x65, 0x7b, 0x83), "untouched slots survive");
        assert_eq!(theme.flash_line_ms, 900);
    }

    #[test]
    fn a_fade_moves_between_two_colors() {
        let a = Color::Rgb(0, 0, 0);
        let b = Color::Rgb(200, 100, 0);
        assert_eq!(blend(a, b, 0.0), a);
        assert_eq!(blend(a, b, 1.0), b);
        assert_eq!(blend(a, b, 0.5), Color::Rgb(100, 50, 0));
        assert_eq!(blend(a, b, 3.0), b, "past the end stays at the end");
    }

    #[test]
    fn a_theme_that_does_not_exist_is_named() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths { config_dir: dir.path().to_path_buf(), ..Paths::detect() };
        assert!(Theme::load(&paths, "nope").unwrap_err().to_string().contains("nope"));
    }
}

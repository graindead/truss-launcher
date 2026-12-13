//! The themes made in Truss (Tools > Themes), read from Truss's settings so they can be picked
//! here too. Only read: Truss's settings are never written. Each theme's six main colours are
//! used; Truss's per-detail colours and transparency don't apply here.

use iced::theme::Palette;
use iced::{Color, Theme};
use serde::Deserialize;
use std::path::PathBuf;

#[derive(Deserialize)]
struct TrussSettings {
    #[serde(default)]
    custom_themes: Vec<CustomTheme>,
}

#[derive(Deserialize)]
struct CustomTheme {
    name: String,
    #[serde(default)]
    background: String,
    #[serde(default)]
    text: String,
    #[serde(default)]
    primary: String,
    #[serde(default)]
    success: String,
    #[serde(default)]
    warning: String,
    #[serde(default)]
    danger: String,
}

/// Where Truss keeps its settings (TRUSS_CONFIG_DIR moves them, as it does for Truss).
fn settings_file() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("TRUSS_CONFIG_DIR") {
        return Some(PathBuf::from(dir).join("settings.json"));
    }
    directories::ProjectDirs::from("", "", "truss").map(|d| d.config_dir().join("settings.json"))
}

/// "#rrggbb" or "#rgb".
fn parse_hex(s: &str) -> Option<Color> {
    let s = s.trim().trim_start_matches('#');
    let s = match s.len() {
        3 => s.chars().flat_map(|c| [c, c]).collect::<String>(),
        6 => s.to_string(),
        _ => return None,
    };
    let v = u32::from_str_radix(&s, 16).ok()?;
    Some(Color::from_rgb8((v >> 16) as u8, (v >> 8) as u8, v as u8))
}

fn theme_of(t: &CustomTheme) -> Theme {
    // A colour that's missing or unreadable falls back to the Rust theme's, as in Truss.
    let rust = crate::themes::rust_theme().palette();
    let c = |s: &str, fallback: Color| parse_hex(s).unwrap_or(fallback);
    Theme::custom(
        t.name.clone(),
        Palette {
            background: c(&t.background, rust.background),
            text: c(&t.text, rust.text),
            primary: c(&t.primary, rust.primary),
            success: c(&t.success, rust.success),
            warning: c(&t.warning, rust.warning),
            danger: c(&t.danger, rust.danger),
        },
    )
}

fn parse(json: &str) -> Vec<Theme> {
    serde_json::from_str::<TrussSettings>(json).map(|s| s.custom_themes.iter().filter(|t| !t.name.trim().is_empty()).map(theme_of).collect()).unwrap_or_default()
}

/// The themes made in Truss on this PC (none if Truss isn't here or has none).
pub fn load() -> Vec<Theme> {
    settings_file().and_then(|p| std::fs::read_to_string(p).ok()).map(|j| parse(&j)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_trusss_themes() {
        let t = parse(r##"{"theme":"Mine","custom_themes":[{"name":"Mine","background":"#102030","text":"#fff","primary":"#00ff00","success":"","warning":"bad","danger":"#ff0000","details":{"x":"#123456"}},{"name":""}]}"##);
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].to_string(), "Mine");
        let p = t[0].palette();
        assert_eq!(p.background, Color::from_rgb8(0x10, 0x20, 0x30));
        assert_eq!(p.text, Color::WHITE);
        assert_eq!(p.success, crate::themes::rust_theme().palette().success);
        assert!(parse("not json").is_empty());
        assert!(parse("{}").is_empty());
    }
}

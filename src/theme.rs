//! 三套内置主题：aurora（默认）、ember、mono。

use ratatui::style::Color;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeKind {
    Aurora,
    Ember,
    Mono,
}

impl ThemeKind {
    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "ember" => ThemeKind::Ember,
            "mono" => ThemeKind::Mono,
            _ => ThemeKind::Aurora,
        }
    }

    pub fn config_name(self) -> &'static str {
        match self {
            ThemeKind::Aurora => "aurora",
            ThemeKind::Ember => "ember",
            ThemeKind::Mono => "mono",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ThemeKind::Aurora => "极光",
            ThemeKind::Ember => "余烬",
            ThemeKind::Mono => "单色",
        }
    }

    pub fn next(self) -> Self {
        match self {
            ThemeKind::Aurora => ThemeKind::Ember,
            ThemeKind::Ember => ThemeKind::Mono,
            ThemeKind::Mono => ThemeKind::Aurora,
        }
    }

    pub fn palette(self) -> Palette {
        match self {
            ThemeKind::Aurora => Palette {
                bg: Color::Rgb(11, 15, 25),
                panel: Color::Rgb(17, 23, 38),
                panel_alt: Color::Rgb(23, 32, 52),
                border: Color::Rgb(43, 58, 88),
                accent: Color::Rgb(96, 214, 234),
                accent2: Color::Rgb(246, 193, 104),
                text: Color::Rgb(230, 237, 247),
                muted: Color::Rgb(124, 140, 170),
                green: Color::Rgb(122, 225, 170),
                red: Color::Rgb(255, 117, 129),
                purple: Color::Rgb(177, 154, 242),
                user_bg: Color::Rgb(24, 60, 80),
                code: Color::Rgb(157, 222, 238),
                code_bg: Color::Rgb(20, 30, 48),
            },
            ThemeKind::Ember => Palette {
                bg: Color::Rgb(20, 14, 12),
                panel: Color::Rgb(28, 20, 17),
                panel_alt: Color::Rgb(40, 28, 23),
                border: Color::Rgb(86, 59, 45),
                accent: Color::Rgb(255, 170, 92),
                accent2: Color::Rgb(255, 218, 138),
                text: Color::Rgb(247, 236, 224),
                muted: Color::Rgb(166, 140, 122),
                green: Color::Rgb(181, 214, 132),
                red: Color::Rgb(255, 120, 110),
                purple: Color::Rgb(230, 158, 206),
                user_bg: Color::Rgb(74, 43, 28),
                code: Color::Rgb(255, 200, 140),
                code_bg: Color::Rgb(36, 25, 20),
            },
            ThemeKind::Mono => Palette {
                bg: Color::Rgb(10, 10, 10),
                panel: Color::Rgb(18, 18, 18),
                panel_alt: Color::Rgb(28, 28, 28),
                border: Color::Rgb(78, 78, 78),
                accent: Color::Rgb(235, 235, 235),
                accent2: Color::Rgb(190, 190, 190),
                text: Color::Rgb(228, 228, 228),
                muted: Color::Rgb(132, 132, 132),
                green: Color::Rgb(210, 210, 210),
                red: Color::Rgb(255, 255, 255),
                purple: Color::Rgb(180, 180, 180),
                user_bg: Color::Rgb(46, 46, 46),
                code: Color::Rgb(220, 220, 220),
                code_bg: Color::Rgb(26, 26, 26),
            },
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub bg: Color,
    pub panel: Color,
    pub panel_alt: Color,
    pub border: Color,
    pub accent: Color,
    pub accent2: Color,
    pub text: Color,
    pub muted: Color,
    pub green: Color,
    pub red: Color,
    pub purple: Color,
    pub user_bg: Color,
    pub code: Color,
    pub code_bg: Color,
}

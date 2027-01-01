//! 配色和共用的元件樣式。顏色取自 twiliscence.com。

use std::fmt;

use iced::theme::{Mode, Palette};
use iced::widget::container;
use iced::{Border, Color, Theme, color};
use twiliun_core::settings::ThemeChoice;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThemeOption(pub ThemeChoice);

impl ThemeOption {
    pub const ALL: [Self; 3] = [
        Self(ThemeChoice::System),
        Self(ThemeChoice::Light),
        Self(ThemeChoice::Dark),
    ];
}

impl fmt::Display for ThemeOption {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.0 {
            ThemeChoice::System => "跟隨系統",
            ThemeChoice::Light => "淺色",
            ThemeChoice::Dark => "深色",
        })
    }
}

const LIGHT: Palette = Palette {
    background: color!(0xf4f7fd),
    text: color!(0x1a283b),
    primary: color!(0x245bc6),
    success: color!(0x076d32),
    warning: color!(0x725606),
    danger: color!(0xb71727),
};

const DARK: Palette = Palette {
    background: color!(0x0d1117),
    text: color!(0xf0f6fc),
    primary: color!(0x6c9cf5),
    success: color!(0x2fdc6f),
    warning: color!(0xf4bf3b),
    danger: color!(0xff5b5b),
};

/// 系統沒有回報偏好時用深色，和網站的預設相同
pub fn resolve(choice: ThemeChoice, system: Mode) -> Theme {
    let light = match choice {
        ThemeChoice::System => system == Mode::Light,
        ThemeChoice::Light => true,
        ThemeChoice::Dark => false,
    };
    if light {
        Theme::custom("Twiliun 淺色", LIGHT)
    } else {
        Theme::custom("Twiliun 深色", DARK)
    }
}

/// 內容區塊的底板
pub fn panel(theme: &Theme) -> container::Style {
    let (background, border): (Color, Color) = if theme.extended_palette().is_dark {
        (color!(0x151b23), color!(0x30363d))
    } else {
        (color!(0xffffff), color!(0xd8dfe8))
    };
    container::Style {
        background: Some(background.into()),
        border: Border {
            color: border,
            width: 1.0,
            radius: 6.0.into(),
        },
        ..container::Style::default()
    }
}

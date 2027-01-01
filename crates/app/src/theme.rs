//! 配色和共用的元件樣式。顏色取自 twiliscence.com，方塊風格的斜角和像素圖示是自己畫的。

use iced::gradient::Linear;
use iced::theme::{Mode, Palette};
use iced::widget::canvas::{self, Canvas, Frame, Geometry};
use iced::widget::overlay::menu;
use iced::widget::{
    button, container, pick_list, progress_bar, rule, scrollable, text, text_input,
};
use iced::{
    Background, Border, Color, Degrees, Element, Font, Point, Rectangle, Renderer, Shadow, Size,
    Theme, Vector, color, mouse,
};
use twiliun_core::settings::ThemeChoice;

/// 俐方體 11 號，支援繁體中文，授權見 assets/OFL.txt。
pub const FONT: Font = Font::with_name("Cubic 11");
pub const FONT_BYTES: &[u8] = include_bytes!("../assets/Cubic_11.ttf");

// 這個字型一個 em 是 12 格，字級用 12 的倍數時像素邊緣最清楚。
// 內文用兩倍大小，次要說明用原始大小。16 這類非倍數會糊。
pub const TEXT_SMALL: f32 = 12.0;
pub const TEXT_BODY: f32 = 24.0;
pub const TEXT_TITLE: f32 = 36.0;
pub const TEXT_HERO: f32 = 48.0;

struct Colors {
    page_top: Color,
    page_bottom: Color,
    panel: Color,
    /// 日誌、清單的凹槽
    well: Color,
    /// 面板和按鈕的硬邊框
    frame: Color,
    /// 輸入框這類要看得出範圍的邊框
    edge: Color,
    button: Color,
    button_hover: Color,
    selected: Color,
    muted: Color,
    accent: Color,
    accent_hover: Color,
    go: Color,
    go_hover: Color,
    danger: Color,
    danger_hover: Color,
    /// accent、go、danger 底色上的文字
    on_fill: Color,
    disabled: Color,
    disabled_text: Color,
}

const LIGHT_COLORS: Colors = Colors {
    page_top: color!(0xf6faff),
    page_bottom: color!(0xe8eef7),
    panel: color!(0xffffff),
    well: color!(0xf0f4f9),
    frame: color!(0x7d899a),
    edge: color!(0x6b7a90),
    button: color!(0xe9eef7),
    button_hover: color!(0xdbe4f3),
    selected: color!(0xd8e5fb),
    muted: color!(0x526178),
    accent: color!(0x245bc6),
    accent_hover: color!(0x1e4da8),
    go: color!(0xa84a12),
    go_hover: color!(0x8c3c0d),
    danger: color!(0xb71727),
    danger_hover: color!(0x99101f),
    on_fill: color!(0xffffff),
    disabled: color!(0xe2e6ed),
    disabled_text: color!(0x556072),
};

const DARK_COLORS: Colors = Colors {
    page_top: color!(0x111923),
    page_bottom: color!(0x090d12),
    panel: color!(0x1f1d21),
    well: color!(0x121115),
    frame: color!(0x09080a),
    edge: color!(0x6e7681),
    button: color!(0x3a373e),
    button_hover: color!(0x4a4650),
    selected: color!(0x26344d),
    muted: color!(0x9aa3ad),
    accent: color!(0x6c9cf5),
    accent_hover: color!(0x86adf8),
    go: color!(0xf2904e),
    go_hover: color!(0xffa768),
    danger: color!(0xff5b5b),
    danger_hover: color!(0xff7b72),
    on_fill: color!(0x07111f),
    disabled: color!(0x2a282d),
    disabled_text: color!(0x949ca6),
};

fn colors(theme: &Theme) -> &'static Colors {
    if theme.extended_palette().is_dark {
        &DARK_COLORS
    } else {
        &LIGHT_COLORS
    }
}

const LIGHT: Palette = Palette {
    background: color!(0xf0f4f9),
    text: color!(0x1a283b),
    primary: color!(0x245bc6),
    success: color!(0x076d32),
    warning: color!(0x725606),
    danger: color!(0xb71727),
};

const DARK: Palette = Palette {
    background: color!(0x090d12),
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

fn mix(a: Color, b: Color, t: f32) -> Color {
    Color::from_rgb(
        a.r + (b.r - a.r) * t,
        a.g + (b.g - a.g) * t,
        a.b + (b.b - a.b) * t,
    )
}

/// iced 沒有內陰影，用色帶分明的漸層做出上亮下暗的斜角。按下時上下對調。
fn bevel(base: Color, pressed: bool) -> Background {
    let light = mix(base, Color::WHITE, 0.25);
    let dark = mix(base, Color::BLACK, 0.25);
    let (top, bottom) = if pressed {
        (dark, light)
    } else {
        (light, dark)
    };
    Linear::new(Degrees(180.0))
        .add_stop(0.0, top)
        .add_stop(0.08, top)
        .add_stop(0.081, base)
        .add_stop(0.899, base)
        .add_stop(0.9, bottom)
        .add_stop(1.0, bottom)
        .into()
}

fn border(color: Color) -> Border {
    Border {
        color,
        width: 2.0,
        radius: 2.0.into(),
    }
}

/// 不模糊的陰影，像疊起來的方塊
fn drop_shadow(depth: f32) -> Shadow {
    Shadow {
        color: Color::from_rgba(0.0, 0.0, 0.0, 0.25),
        offset: Vector::new(0.0, depth),
        blur_radius: 0.0,
    }
}

fn boxed(background: Color, edge: Color) -> container::Style {
    container::Style {
        background: Some(background.into()),
        border: border(edge),
        ..container::Style::default()
    }
}

/// 轉場時蓋在內容上的底色，`alpha` 從 1 降到 0
pub fn veil(alpha: f32) -> impl Fn(&Theme) -> container::Style {
    move |theme| {
        let c = colors(theme);
        let color = mix(c.page_top, c.page_bottom, 0.5).scale_alpha(alpha);
        container::Style {
            background: Some(color.into()),
            ..container::Style::default()
        }
    }
}

/// 整個視窗的底色
pub fn page(theme: &Theme) -> container::Style {
    let c = colors(theme);
    let gradient = Linear::new(Degrees(180.0))
        .add_stop(0.0, c.page_top)
        .add_stop(1.0, c.page_bottom);
    container::Style {
        background: Some(gradient.into()),
        ..container::Style::default()
    }
}

/// 不畫邊框的色塊，靠底色和留白分區
fn flat(background: Color) -> container::Style {
    container::Style {
        background: Some(background.into()),
        border: Border {
            radius: 4.0.into(),
            ..Border::default()
        },
        ..container::Style::default()
    }
}

/// 標題列直接放在視窗底色上
pub fn header(_theme: &Theme) -> container::Style {
    container::Style::default()
}

/// 內容區塊的底板
pub fn panel(theme: &Theme) -> container::Style {
    flat(colors(theme).panel)
}

/// 清單和日誌的凹槽
pub fn well(theme: &Theme) -> container::Style {
    flat(colors(theme).well)
}

pub fn error_box(theme: &Theme) -> container::Style {
    let c = colors(theme);
    boxed(c.well, c.danger)
}

pub fn warning_box(theme: &Theme) -> container::Style {
    boxed(colors(theme).well, theme.palette().warning)
}

fn block_button(
    theme: &Theme,
    status: button::Status,
    base: Color,
    hover: Color,
    label: Color,
) -> button::Style {
    let c = colors(theme);
    let (background, text_color, depth) = match status {
        button::Status::Active => (bevel(base, false), label, 2.0),
        button::Status::Hovered => (bevel(hover, false), label, 2.0),
        button::Status::Pressed => (bevel(hover, true), label, 0.0),
        button::Status::Disabled => (c.disabled.into(), c.disabled_text, 0.0),
    };
    button::Style {
        background: Some(background),
        text_color,
        border: border(c.frame),
        shadow: drop_shadow(depth),
        ..button::Style::default()
    }
}

/// 建立、登入這類每個畫面的主要動作
pub fn primary_button(theme: &Theme, status: button::Status) -> button::Style {
    let c = colors(theme);
    block_button(theme, status, c.accent, c.accent_hover, c.on_fill)
}

/// 只給啟動按鈕用
pub fn launch_button(theme: &Theme, status: button::Status) -> button::Style {
    let c = colors(theme);
    block_button(theme, status, c.go, c.go_hover, c.on_fill)
}

/// 次要動作不做斜角和陰影，像素立體只留給主要按鈕
pub fn secondary_button(theme: &Theme, status: button::Status) -> button::Style {
    let c = colors(theme);
    let (background, text_color) = match status {
        button::Status::Active => (c.button, theme.palette().text),
        button::Status::Hovered | button::Status::Pressed => (c.button_hover, theme.palette().text),
        button::Status::Disabled => (c.disabled, c.disabled_text),
    };
    button::Style {
        background: Some(background.into()),
        text_color,
        border: Border {
            radius: 4.0.into(),
            ..Border::default()
        },
        ..button::Style::default()
    }
}

/// 疊在主視覺上的低調按鈕，游標移上去才有底色
pub fn ghost_button(theme: &Theme, status: button::Status) -> button::Style {
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    button::Style {
        background: hovered.then(|| Color::from_rgba(1.0, 1.0, 1.0, 0.14).into()),
        text_color: theme.palette().text,
        border: Border {
            radius: 4.0.into(),
            ..Border::default()
        },
        ..button::Style::default()
    }
}

/// 主視覺上下壓暗，讓標題列和操作列的字看得清楚
pub fn scrim(theme: &Theme) -> container::Style {
    let shade = |alpha| colors(theme).page_bottom.scale_alpha(alpha);
    let gradient = Linear::new(Degrees(180.0))
        .add_stop(0.0, shade(0.9))
        .add_stop(0.2, shade(0.0))
        .add_stop(0.6, shade(0.0))
        .add_stop(0.82, shade(0.85))
        .add_stop(1.0, shade(0.96));
    container::Style {
        background: Some(gradient.into()),
        ..container::Style::default()
    }
}

/// 主頁底部的操作列
pub fn bar(theme: &Theme) -> container::Style {
    container::Style {
        background: Some(colors(theme).page_bottom.scale_alpha(0.7).into()),
        border: Border {
            radius: 6.0.into(),
            ..Border::default()
        },
        ..container::Style::default()
    }
}

pub fn danger_button(theme: &Theme, status: button::Status) -> button::Style {
    let c = colors(theme);
    block_button(theme, status, c.danger, c.danger_hover, c.on_fill)
}

/// 網址這類看起來是連結的按鈕
pub fn link_button(theme: &Theme, status: button::Status) -> button::Style {
    let c = colors(theme);
    button::Style {
        text_color: match status {
            button::Status::Active => c.accent,
            button::Status::Hovered | button::Status::Pressed => theme.palette().text,
            button::Status::Disabled => c.disabled_text,
        },
        ..button::Style::default()
    }
}

/// 實例、版本清單的一列
pub fn list_item(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let c = colors(theme);
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        let (background, edge) = if selected {
            (Some(c.selected), c.accent)
        } else if hovered {
            (Some(c.button), c.edge)
        } else {
            (None, Color::TRANSPARENT)
        };
        button::Style {
            background: background.map(Background::Color),
            text_color: theme.palette().text,
            border: border(edge),
            ..button::Style::default()
        }
    }
}

pub fn input(theme: &Theme, status: text_input::Status) -> text_input::Style {
    let c = colors(theme);
    let edge = match status {
        text_input::Status::Focused { .. } => c.accent,
        text_input::Status::Hovered => theme.palette().text,
        text_input::Status::Active => c.edge,
        text_input::Status::Disabled => c.disabled,
    };
    let disabled = status == text_input::Status::Disabled;
    text_input::Style {
        background: if disabled { c.disabled } else { c.well }.into(),
        border: border(edge),
        icon: c.muted,
        placeholder: if disabled { c.disabled_text } else { c.muted },
        value: if disabled {
            c.disabled_text
        } else {
            theme.palette().text
        },
        selection: mix(c.well, c.accent, 0.35),
    }
}

pub fn dropdown(theme: &Theme, status: pick_list::Status) -> pick_list::Style {
    let c = colors(theme);
    let (background, edge) = match status {
        pick_list::Status::Active => (c.button, c.edge),
        pick_list::Status::Hovered => (c.button_hover, c.edge),
        pick_list::Status::Opened { .. } => (c.button_hover, c.accent),
    };
    pick_list::Style {
        text_color: theme.palette().text,
        placeholder_color: theme.palette().text,
        handle_color: theme.palette().text,
        background: background.into(),
        border: border(edge),
    }
}

pub fn dropdown_menu(theme: &Theme) -> menu::Style {
    let c = colors(theme);
    menu::Style {
        background: c.panel.into(),
        border: border(c.edge),
        text_color: theme.palette().text,
        selected_text_color: c.on_fill,
        selected_background: c.accent.into(),
        shadow: drop_shadow(4.0),
    }
}

pub fn progress(theme: &Theme) -> progress_bar::Style {
    let c = colors(theme);
    progress_bar::Style {
        background: c.well.into(),
        bar: bevel(c.go, false),
        border: border(c.edge),
    }
}

pub fn scroll(theme: &Theme, status: scrollable::Status) -> scrollable::Style {
    let c = colors(theme);
    let mut style = scrollable::default(theme, status);
    for rail in [&mut style.vertical_rail, &mut style.horizontal_rail] {
        rail.background = Some(c.well.into());
        rail.border = Border::default();
        rail.scroller.background = c.edge.into();
        rail.scroller.border = Border::default();
    }
    style
}

pub fn divider(theme: &Theme) -> rule::Style {
    rule::Style {
        color: colors(theme).edge,
        ..rule::default(theme)
    }
}

/// 次要說明文字
pub fn muted(theme: &Theme) -> text::Style {
    text::Style {
        color: Some(colors(theme).muted),
    }
}

/// 模組手機的機身
pub fn phone(theme: &Theme) -> container::Style {
    let c = colors(theme);
    container::Style {
        border: Border {
            width: 6.0,
            radius: 12.0.into(),
            ..border(c.edge)
        },
        shadow: drop_shadow(6.0),
        ..boxed(c.panel, c.edge)
    }
}

/// 機身和零件架上的空插槽
pub fn slot(theme: &Theme) -> container::Style {
    let c = colors(theme);
    boxed(c.well, c.edge)
}

/// 拖曳中可以放的地方。`over` 是游標正在上面。
pub fn drop_zone(over: bool) -> impl Fn(&Theme) -> container::Style {
    move |theme| {
        let c = colors(theme);
        let mut style = boxed(if over { c.selected } else { c.well }, c.accent);
        if over {
            style.border.width = 4.0;
        }
        style
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartState {
    Idle,
    Dragging,
    /// 伺服器必要模組，不能拆
    Locked,
}

/// 模組、資源包、世界的零件卡片
pub fn part_card(state: PartState) -> impl Fn(&Theme) -> container::Style {
    move |theme| {
        let c = colors(theme);
        let (base, edge, label, depth) = match state {
            PartState::Idle => (bevel(c.button, false), c.frame, theme.palette().text, 2.0),
            PartState::Dragging => (c.selected.into(), c.accent, theme.palette().text, 8.0),
            PartState::Locked => (c.disabled.into(), c.frame, c.disabled_text, 0.0),
        };
        container::Style {
            text_color: Some(label),
            background: Some(base),
            border: border(edge),
            shadow: drop_shadow(depth),
            ..container::Style::default()
        }
    }
}

/// 圖示顏色。文字色、填色按鈕上的顏色、強調色、危險色。
pub fn ink(theme: &Theme) -> Color {
    theme.palette().text
}

pub fn ink_muted(theme: &Theme) -> Color {
    colors(theme).muted
}

pub fn ink_on_fill(theme: &Theme) -> Color {
    colors(theme).on_fill
}

pub fn ink_accent(theme: &Theme) -> Color {
    colors(theme).accent
}

pub fn ink_danger(theme: &Theme) -> Color {
    colors(theme).danger
}

/// 原創的 8×8 像素圖示
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Block,
    User,
    Plus,
    Play,
    Folder,
    Trash,
    Alert,
    Log,
    Lock,
    Phone,
    Search,
    Gear,
    Fabric,
    Forge,
    NeoForge,
    Picture,
    Globe,
    Sun,
    Stack,
    Reload,
}

impl Icon {
    #[cfg(test)]
    const ALL: [Self; 20] = [
        Self::Block,
        Self::User,
        Self::Plus,
        Self::Play,
        Self::Folder,
        Self::Trash,
        Self::Alert,
        Self::Log,
        Self::Lock,
        Self::Phone,
        Self::Search,
        Self::Gear,
        Self::Fabric,
        Self::Forge,
        Self::NeoForge,
        Self::Picture,
        Self::Globe,
        Self::Sun,
        Self::Stack,
        Self::Reload,
    ];

    /// `#` 是實色，`+` 是半透明
    const fn pixels(self) -> [&'static str; 8] {
        match self {
            Self::Block => [
                "...##...", ".######.", "########", "+######+", "+++##+++", "++++####", ".+++###.",
                "...+#...",
            ],
            Self::User => [
                "..####..", "..####..", "..####..", "..####..", "........", ".######.", "########",
                "########",
            ],
            Self::Plus => [
                "........", "...##...", "...##...", ".######.", ".######.", "...##...", "...##...",
                "........",
            ],
            Self::Play => [
                ".##.....", ".####...", ".#####..", ".######.", ".######.", ".#####..", ".####...",
                ".##.....",
            ],
            Self::Folder => [
                "........", "###.....", "########", "#++++++#", "########", "########", "########",
                "........",
            ],
            Self::Trash => [
                "..####..", "########", "........", ".######.", ".#+##+#.", ".#+##+#.", ".#+##+#.",
                ".######.",
            ],
            Self::Alert => [
                "...##...", "...##...", "..#..#..", "..#..#..", ".##..##.", ".######.", "###..###",
                "########",
            ],
            Self::Log => [
                "########", "#......#", "#.####.#", "#......#", "#.###..#", "#......#", "#......#",
                "########",
            ],
            Self::Lock => [
                "..####..", ".##..##.", ".#....#.", "########", "###..###", "###..###", "########",
                "########",
            ],
            Self::Phone => [
                "..####..", "..#++#..", "..#++#..", "..#++#..", "..#++#..", "..####..", "..#..#..",
                "..####..",
            ],
            Self::Search => [
                ".####...", "#....#..", "#....#..", "#....#..", ".####...", "....##..", ".....##.",
                "......##",
            ],
            Self::Gear => [
                "...##...", ".#.##.#.", "..####..", "###..###", "###..###", "..####..", ".#.##.#.",
                "...##...",
            ],
            Self::Fabric => [
                "##++##++", "##++##++", "++##++##", "++##++##", "##++##++", "##++##++", "++##++##",
                "++##++##",
            ],
            Self::Forge => [
                "........", "########", "########", "..####..", "...##...", "..####..", ".######.",
                "........",
            ],
            Self::NeoForge => [
                "#......#", "##....##", "########", "#+####+#", "########", ".##++##.", "..####..",
                "...##...",
            ],
            Self::Picture => [
                "########", "#....++#", "#....++#", "#..#...#", "#.###..#", "#####.##", "########",
                "########",
            ],
            Self::Globe => [
                "..####..", ".#+##+#.", "#++##++#", "########", "########", "#++##++#", ".#+##+#.",
                "..####..",
            ],
            Self::Sun => [
                "#..##..#", ".#....#.", "..####..", "#.####.#", "#.####.#", "..####..", ".#....#.",
                "#..##..#",
            ],
            Self::Reload => [
                "..####.#", ".#....##", "#....###", "#.......", "#.......", "#......#", ".#....#.",
                "..####..",
            ],
            Self::Stack => [
                "########", "#++++++#", "########", "........", "########", "#++++++#", "########",
                "........",
            ],
        }
    }
}

struct PixelIcon {
    icon: Icon,
    ink: fn(&Theme) -> Color,
}

impl<M> canvas::Program<M> for PixelIcon {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &Renderer,
        theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let cell = bounds.width / 8.0;
        let solid = (self.ink)(theme);
        for (y, line) in self.icon.pixels().iter().enumerate() {
            for (x, pixel) in line.bytes().enumerate() {
                let color = match pixel {
                    b'#' => solid,
                    b'+' => solid.scale_alpha(0.55),
                    _ => continue,
                };
                frame.fill_rectangle(
                    Point::new(x as f32 * cell, y as f32 * cell),
                    Size::new(cell, cell),
                    color,
                );
            }
        }
        vec![frame.into_geometry()]
    }
}

/// `size` 用 8 的倍數，像素邊緣才不會糊
pub fn icon<'a, M: 'a>(icon: Icon, size: f32, ink: fn(&Theme) -> Color) -> Element<'a, M> {
    Canvas::new(PixelIcon { icon, ink })
        .width(size)
        .height(size)
        .into()
}

struct PixelFace([u8; 256]);

impl<M> canvas::Program<M> for PixelFace {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let cell = bounds.width / 8.0;
        for (i, p) in self.0.as_chunks::<4>().0.iter().enumerate() {
            frame.fill_rectangle(
                Point::new((i % 8) as f32 * cell, (i / 8) as f32 * cell),
                Size::new(cell, cell),
                Color::from_rgba8(p[0], p[1], p[2], f32::from(p[3]) / 255.0),
            );
        }
        vec![frame.into_geometry()]
    }
}

/// 玩家頭像，吃 `twiliun_core::avatar::face` 回傳的 8×8 RGBA。
/// 沒有資料或長度不對時畫 `Icon::User`。
pub fn face<'a, M: 'a>(rgba: Option<&[u8]>, size: f32) -> Element<'a, M> {
    match rgba.and_then(|bytes| bytes.try_into().ok()) {
        Some(pixels) => Canvas::new(PixelFace(pixels))
            .width(size)
            .height(size)
            .into(),
        None => icon(Icon::User, size, ink),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contrast(a: Color, b: Color) -> f32 {
        let (a, b) = (a.relative_luminance(), b.relative_luminance());
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn colors_meet_wcag_aa() {
        for (palette, c) in [(LIGHT, &LIGHT_COLORS), (DARK, &DARK_COLORS)] {
            let surfaces = [
                c.page_top,
                c.page_bottom,
                c.panel,
                c.well,
                c.selected,
                c.button,
            ];
            for bg in surfaces {
                for fg in [palette.text, c.muted] {
                    assert!(contrast(fg, bg) >= 4.5, "{fg:?} on {bg:?}");
                }
            }
            for bg in [c.panel, c.well, c.page_top, c.page_bottom] {
                for fg in [c.accent, palette.success, palette.warning, palette.danger] {
                    assert!(contrast(fg, bg) >= 4.5, "{fg:?} on {bg:?}");
                }
                // 非文字的邊界要 3:1
                assert!(contrast(c.edge, bg) >= 3.0, "edge on {bg:?}");
            }
            assert!(contrast(palette.text, c.button_hover) >= 4.5);
            for bg in [
                c.accent,
                c.accent_hover,
                c.go,
                c.go_hover,
                c.danger,
                c.danger_hover,
            ] {
                assert!(contrast(c.on_fill, bg) >= 4.5, "on_fill on {bg:?}");
            }
            assert!(contrast(c.disabled_text, c.disabled) >= 4.5);
        }
    }

    #[test]
    fn icons_are_8_by_8() {
        for icon in Icon::ALL {
            assert!(icon.pixels().iter().all(|line| line.len() == 8), "{icon:?}");
        }
    }
}

//! Modrinth 的圖示和圖庫預覽：背景下載、解碼、縮到顯示大小，存在記憶體裡。

use std::collections::HashMap;
use std::io::Cursor;
use std::sync::LazyLock;

use iced::widget::{container, image};
use iced::{ContentFit, Element, Length, Task};
use image::Handle;
use twiliun_core::loader::Kind;
use twiliun_core::modrinth::Modrinth;

use crate::theme::{self, Icon};
use crate::{Message, blocking};

// 品牌圖已經縮到顯示大小。Handle 只建一次，畫面更新時不用重新上傳
static HEADER: LazyLock<Handle> =
    LazyLock::new(|| Handle::from_bytes(include_bytes!("../assets/brand/header.png").as_slice()));
static HERO: LazyLock<Handle> =
    LazyLock::new(|| Handle::from_bytes(include_bytes!("../assets/brand/hero.jpg").as_slice()));

/// 標題列的伺服器徽記
pub fn header<'a>() -> Element<'a, Message> {
    image(HEADER.clone()).into()
}

/// 鋪滿視窗的主視覺，超出的部分裁掉，不變形
/// 版本格子的伺服器圖
pub fn emblem<'a>() -> Element<'a, Message> {
    image(EMBLEM.clone()).width(48).height(48).into()
}

/// 原版格子的方塊：自己畫的等角立方體，上面綠色、兩側土色
pub fn cube<'a>() -> Element<'a, Message> {
    image(CUBE.clone()).into()
}

/// 載入器自己的標誌，裁成正方形。來源是各專案的 GitHub
pub fn loader<'a>(kind: Kind, size: u32) -> Element<'a, Message> {
    static LOGOS: LazyLock<[Handle; 3]> = LazyLock::new(|| {
        [
            include_bytes!("../assets/loaders/fabric.png").as_slice(),
            include_bytes!("../assets/loaders/neoforge.png").as_slice(),
            include_bytes!("../assets/loaders/forge.png").as_slice(),
        ]
        .map(Handle::from_bytes)
    });
    let logo = match kind {
        Kind::Fabric => &LOGOS[0],
        Kind::NeoForge => &LOGOS[1],
        Kind::Forge => &LOGOS[2],
    };
    image(logo.clone()).width(size).height(size).into()
}

/// 紫水晶方塊，16×16 的紋理自己產生。`lit` 是裝了東西
pub fn block<'a>(lit: bool, size: f32) -> Element<'a, Message> {
    static LIT: LazyLock<Handle> = LazyLock::new(|| amethyst(100));
    static DIM: LazyLock<Handle> = LazyLock::new(|| amethyst(42));
    let handle = if lit { &LIT } else { &DIM };
    image((**handle).clone())
        .filter_method(image::FilterMethod::Nearest)
        .width(size)
        .height(size)
        .into()
}

/// 幾個切面中心把方塊分區，每區一個紫色，邊緣上亮下暗
fn amethyst(percent: u32) -> Handle {
    const SEEDS: [(i32, i32, [u32; 3]); 9] = [
        (3, 2, [166, 120, 226]),
        (11, 1, [132, 88, 196]),
        (7, 6, [190, 150, 242]),
        (14, 7, [110, 70, 170]),
        (1, 9, [122, 80, 186]),
        (10, 11, [150, 104, 214]),
        (4, 13, [98, 60, 156]),
        (14, 14, [134, 90, 198]),
        (7, 10, [176, 132, 232]),
    ];
    let nearest = |x: i32, y: i32| {
        SEEDS
            .iter()
            .enumerate()
            .min_by_key(|(_, s)| (x - s.0).abs() * 2 + (y - s.1).abs() * 3)
            .map_or((0, [0; 3]), |(i, s)| (i, s.2))
    };
    let pixels = (0..256)
        .flat_map(|i| {
            let (x, y) = (i % 16, i / 16);
            let (cell, rgb) = nearest(x, y);
            let light = if y == 0 || x == 0 {
                135
            } else if y == 15 || x == 15 {
                55
            } else if nearest(x, y - 1).0 != cell {
                128
            } else if nearest(x, y + 1).0 != cell {
                78
            } else {
                100
            };
            let [r, g, b] = rgb.map(|v| (v * light * percent / 10_000).min(255) as u8);
            [r, g, b, 255]
        })
        .collect::<Vec<_>>();
    Handle::from_rgba(16, 16, pixels)
}

static EMBLEM: LazyLock<Handle> =
    LazyLock::new(|| Handle::from_bytes(include_bytes!("../assets/brand/window.png").as_slice()));

static CUBE: LazyLock<Handle> = LazyLock::new(|| {
    const SIZE: i32 = 48;
    let pixels = (0..SIZE * SIZE)
        .flat_map(|i| cube_pixel(i % SIZE - SIZE / 2, i / SIZE))
        .collect::<Vec<_>>();
    Handle::from_rgba(SIZE as u32, SIZE as u32, pixels)
});

/// x 從中線算起，y 從上緣算起。菱形頂面高 24，側面高 24
fn cube_pixel(x: i32, y: i32) -> [u8; 4] {
    let half = x.abs() / 2;
    if (y - 12).abs() <= 12 - x.abs() / 2 {
        [0x7c, 0xc2, 0x55, 255]
    } else if x.abs() < 24 && y > 12 && y <= 47 - half {
        let grass = y <= 30 - half;
        match (x < 0, grass) {
            (true, true) => [0x5e, 0x9c, 0x3f, 255],
            (false, true) => [0x48, 0x7c, 0x31, 255],
            (true, false) => [0x9a, 0x6c, 0x47, 255],
            (false, false) => [0x74, 0x50, 0x35, 255],
        }
    } else {
        [0; 4]
    }
}

pub fn background<'a>() -> Element<'a, Message> {
    image(HERO.clone())
        .width(Length::Fill)
        .height(Length::Fill)
        .content_fit(ContentFit::Cover)
        .into()
}

/// 超過這個數量就整個清掉，之後用到再下載
const LIMIT: usize = 120;

/// 預覽圖的顯示範圍
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Size {
    Icon,
    Gallery,
}

impl Size {
    fn pixels(self) -> (u32, u32) {
        match self {
            Self::Icon => (64, 64),
            Self::Gallery => (384, 216),
        }
    }
}

pub type Key = (String, Size);
/// 寬、高、RGBA
pub type Pixels = (u32, u32, Vec<u8>);

enum Picture {
    Loading,
    Ready(Handle),
    Failed,
}

#[derive(Default)]
pub struct Pictures(HashMap<Key, Picture>);

/// 縮到顯示大小再交給介面，畫面上一比一呈現
fn decode(bytes: &[u8], size: Size) -> Result<Pixels, String> {
    let mut reader = ::image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let mut limits = ::image::Limits::default();
    // 小檔案可能展開成很大的圖
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(256 << 20);
    reader.limits(limits);
    let picture = reader.decode().map_err(|e| e.to_string())?;
    let (width, height) = size.pixels();
    let picture = if picture.width() > width || picture.height() > height {
        picture.resize(width, height, ::image::imageops::FilterType::Lanczos3)
    } else {
        picture
    };
    let picture = picture.into_rgba8();
    Ok((picture.width(), picture.height(), picture.into_raw()))
}

impl Pictures {
    /// 下載還沒有的圖。失敗過的不重試
    pub fn load(&mut self, keys: impl IntoIterator<Item = Key>) -> Task<Message> {
        let keys: Vec<Key> = keys.into_iter().collect();
        if self.0.len() + keys.len() > LIMIT {
            self.0.clear();
        }
        let Ok(api) = Modrinth::new() else {
            return Task::none();
        };
        Task::batch(keys.into_iter().filter_map(|key| {
            if self.0.contains_key(&key) {
                return None;
            }
            self.0.insert(key.clone(), Picture::Loading);
            let (url, size) = key.clone();
            let api = api.clone();
            let fetch = async move {
                let bytes = match size {
                    Size::Icon => api.icon(url).await?,
                    Size::Gallery => api.image(url).await?,
                };
                blocking(move || decode(&bytes, size)).await
            };
            Some(Task::perform(fetch, move |result| {
                Message::Picture(key.clone(), result)
            }))
        }))
    }

    pub fn loaded(&mut self, key: Key, result: Result<Pixels, String>) {
        let picture = match result {
            Ok((width, height, pixels)) => Picture::Ready(Handle::from_rgba(width, height, pixels)),
            Err(_) => Picture::Failed,
        };
        self.0.insert(key, picture);
    }

    /// 固定大小的框，載入中和失敗時放替代圖示，版面不會跳動
    pub fn view<'a>(&self, url: Option<&str>, size: Size) -> Element<'a, Message> {
        let (width, height) = size.pixels();
        let picture = url.and_then(|url| self.0.get(&(url.to_owned(), size)));
        let content: Element<_> = match picture {
            Some(Picture::Ready(handle)) => image(handle.clone()).into(),
            Some(Picture::Loading) => theme::icon(Icon::Block, 24.0, theme::ink_muted),
            Some(Picture::Failed) | None => theme::icon(Icon::Alert, 24.0, theme::ink_muted),
        };
        container(content)
            .center_x(width as f32)
            .center_y(height as f32)
            .style(theme::well)
            .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shrinks_to_display_size() {
        let mut png = Cursor::new(Vec::new());
        ::image::RgbaImage::new(1000, 500)
            .write_to(&mut png, ::image::ImageFormat::Png)
            .unwrap();
        let (width, height, pixels) = decode(png.get_ref(), Size::Icon).unwrap();
        assert_eq!((width, height, pixels.len()), (64, 32, 64 * 32 * 4));
        assert!(decode(b"<svg/>", Size::Icon).is_err());
    }
}

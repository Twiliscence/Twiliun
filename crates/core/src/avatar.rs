//! 玩家頭像：正版皮膚的臉部加帽子層。

use std::io::Cursor;
use std::path::PathBuf;
use std::time::Duration;

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use reqwest::{Client, StatusCode, Url, redirect};
use serde_json::Value;

/// 頭像的寬和高 (像素)
pub const FACE_SIZE: u32 = 8;

// 公開的查詢，不需要存取權杖，沒登入的已保存帳號也能用
const PROFILE_URL: &str = "https://sessionserver.mojang.com/session/minecraft/profile/";
const SKIN_HOST: &str = "textures.minecraft.net";
const MAX_BYTES: usize = 64 * 1024;

/// 回傳 `FACE_SIZE` 見方的 RGBA 像素。查不到時用上次的快取。
/// 沒有快取，或帳號用的是預設皮膚時回傳 None。
pub async fn face(data_dir: PathBuf, uuid: String) -> Option<Vec<u8>> {
    // uuid 會放進網址和檔名
    if uuid.len() != 32 || !uuid.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let dir = data_dir.join("avatars");
    let path = dir.join(format!("{uuid}.rgba"));
    match fetch(&uuid).await {
        Ok(Some(face)) => {
            // 快取寫不進去不影響這次顯示
            if tokio::fs::create_dir_all(&dir).await.is_ok() {
                let _ = tokio::fs::write(&path, &face).await;
            }
            Some(face)
        }
        Ok(None) => {
            let _ = tokio::fs::remove_file(&path).await;
            None
        }
        Err(()) => tokio::fs::read(&path)
            .await
            .ok()
            .filter(|face| face.len() == (FACE_SIZE * FACE_SIZE * 4) as usize),
    }
}

/// Ok(None) 代表沒有自訂皮膚，Err 代表這次查不到
async fn fetch(uuid: &str) -> Result<Option<Vec<u8>>, ()> {
    let client = Client::builder()
        .https_only(true)
        .redirect(redirect::Policy::none())
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(drop)?;
    let profile = download(&client, &format!("{PROFILE_URL}{uuid}")).await?;
    let Some(url) = skin_url(&profile)? else {
        return Ok(None);
    };
    let skin = download(&client, url.as_str()).await?;
    face_from_skin(&skin).map(Some).ok_or(())
}

async fn download(client: &Client, url: &str) -> Result<Vec<u8>, ()> {
    let mut response = client.get(url).send().await.map_err(drop)?;
    if response.status() != StatusCode::OK {
        return Err(());
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(drop)? {
        if body.len() + chunk.len() > MAX_BYTES {
            return Err(());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

fn skin_url(profile: &[u8]) -> Result<Option<Url>, ()> {
    let profile: Value = serde_json::from_slice(profile).map_err(drop)?;
    let encoded = profile["properties"]
        .as_array()
        .and_then(|list| list.iter().find(|p| p["name"] == "textures"))
        .and_then(|p| p["value"].as_str())
        .ok_or(())?;
    let decoded = BASE64_STANDARD.decode(encoded).map_err(drop)?;
    let textures: Value = serde_json::from_slice(&decoded).map_err(drop)?;
    match textures
        .pointer("/textures/SKIN/url")
        .and_then(Value::as_str)
    {
        Some(url) => official(url).map(Some).ok_or(()),
        None => Ok(None),
    }
}

/// 只接受 Mojang 的皮膚網址。Mojang 回傳的是 http，一律改用 https 下載。
fn official(url: &str) -> Option<Url> {
    let mut url = Url::parse(url).ok()?;
    let trusted = matches!(url.scheme(), "http" | "https")
        && url.host_str() == Some(SKIN_HOST)
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.path().starts_with("/texture/");
    if !trusted {
        return None;
    }
    url.set_scheme("https").ok()?;
    Some(url)
}

fn face_from_skin(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(
        png::Transformations::normalize_to_color8() | png::Transformations::ALPHA,
    );
    let mut reader = decoder.read_info().ok()?;
    // 解碼前先檢查尺寸，避免小檔案展開成很大的圖
    let (width, height) = (reader.info().width, reader.info().height);
    if width != 64 || !(height == 32 || height == 64) {
        return None;
    }
    let mut buffer = vec![0; reader.output_buffer_size()?];
    let color = reader.next_frame(&mut buffer).ok()?.color_type;
    let rgba: Vec<u8> = match color {
        png::ColorType::Rgba => buffer,
        png::ColorType::GrayscaleAlpha => buffer
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[0], p[0], p[1]])
            .collect(),
        _ => return None,
    };
    let pixel = |x: usize, y: usize| &rgba[(y * 64 + x) * 4..][..4];
    // 和遊戲一樣：舊版 64x32 皮膚的帽子區域完全沒有透明像素時，不畫帽子
    let hat = height == 64 || (0..32).any(|y| (32..64).any(|x| pixel(x, y)[3] < 128));

    let mut face = Vec::with_capacity((FACE_SIZE * FACE_SIZE * 4) as usize);
    for y in 8..16 {
        for x in 8..16 {
            let base = pixel(x, y);
            let top = pixel(x + 32, y);
            let alpha = if hat { u32::from(top[3]) } else { 0 };
            for i in 0..3 {
                let mixed = u32::from(top[i]) * alpha + u32::from(base[i]) * (255 - alpha);
                face.push((mixed / 255) as u8);
            }
            face.push(255);
        }
    }
    Some(face)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skin(height: u32, paint: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, 64, height);
        encoder.set_color(png::ColorType::Rgba);
        let pixels: Vec<u8> = (0..height)
            .flat_map(|y| (0..64).map(move |x| (x, y)))
            .flat_map(|(x, y)| paint(x, y))
            .collect();
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&pixels).unwrap();
        writer.finish().unwrap();
        bytes
    }

    #[test]
    fn hat_is_drawn_over_face() {
        let paint = |x, y| match (x, y) {
            (40, 8) => [0, 255, 0, 255],
            (40..48, 8..16) => [0, 0, 0, 0],
            _ => [255, 0, 0, 255],
        };
        let face = face_from_skin(&skin(64, paint)).unwrap();
        assert_eq!(face.len(), 256);
        assert_eq!(face[..8], [0, 255, 0, 255, 255, 0, 0, 255]);

        // 舊版皮膚的帽子區域全黑不透明
        let legacy = skin(32, |x, _| [if x < 32 { 255 } else { 0 }, 0, 0, 255]);
        assert_eq!(face_from_skin(&legacy).unwrap()[..4], [255, 0, 0, 255]);

        assert_eq!(face_from_skin(&skin(16, paint)), None);
        assert_eq!(face_from_skin(b"not a png"), None);
    }

    #[test]
    fn only_official_skin_urls() {
        assert_eq!(
            official("http://textures.minecraft.net/texture/ab")
                .unwrap()
                .as_str(),
            "https://textures.minecraft.net/texture/ab"
        );
        for url in [
            "https://example.com/texture/ab",
            "https://textures.minecraft.net.example.com/texture/ab",
            "https://textures.minecraft.net@example.com/texture/ab",
            "https://textures.minecraft.net:8443/texture/ab",
            "https://textures.minecraft.net/other",
            "file:///texture/ab",
        ] {
            assert_eq!(official(url), None, "{url}");
        }
    }

    #[tokio::test]
    async fn rejects_unsafe_uuid() {
        let dir = std::env::temp_dir();
        assert_eq!(face(dir, "../../secret".to_owned()).await, None);
    }
}

//! Microsoft 登入 (瀏覽器或裝置代碼) -> Xbox Live -> XSTS -> Minecraft。
//! 啟動器是公開用戶端，不可加入 client secret。

use std::fmt;
use std::time::{Duration, Instant};

use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use reqwest::{Client, RequestBuilder, StatusCode, Url};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const CLIENT_ID: &str = "54bc1b93-2e74-4d8c-be1a-af6e4a4c0e8e";
// offline_access 讓 Microsoft 發更新權杖，重開啟動器不用再登入
const SCOPE: &str = "XboxLive.signin offline_access";
const KEYRING_SERVICE: &str = "Twiliun";
const KEYRING_USER: &str = "microsoft-refresh-token";
const DEVICE_CODE_URL: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0/devicecode";
const AUTHORIZE_URL: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0/authorize";
const TOKEN_URL: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0/token";
const XBOX_URL: &str = "https://user.auth.xboxlive.com/user/authenticate";
const XSTS_URL: &str = "https://xsts.auth.xboxlive.com/xsts/authorize";
const MINECRAFT_LOGIN_URL: &str =
    "https://api.minecraftservices.com/authentication/login_with_xbox";
const PROFILE_URL: &str = "https://api.minecraftservices.com/minecraft/profile";

#[derive(Debug, Clone, Deserialize)]
pub struct DeviceCode {
    pub user_code: String,
    pub verification_uri: String,
    device_code: String,
    expires_in: u64,
    interval: u64,
}

// Debug 手動實作，存取權杖不可出現在日誌
#[derive(Clone)]
pub struct Account {
    pub uuid: String,
    pub name: String,
    pub access_token: String,
    /// 更新權杖是否存進系統的憑證管理員
    pub remembered: bool,
}

impl fmt::Debug for Account {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Account")
            .field("uuid", &self.uuid)
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

fn client() -> Result<Client, String> {
    Client::builder()
        .https_only(true)
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|e| e.to_string())
}

/// 回傳狀態碼和 JSON 內容。錯誤訊息不包含回應全文，避免帶出權杖。
async fn send(request: RequestBuilder) -> Result<(StatusCode, Value), String> {
    let response = request.send().await.map_err(|e| e.to_string())?;
    let status = response.status();
    let body = response.json().await.unwrap_or(Value::Null);
    Ok((status, body))
}

fn field<'a>(body: &'a Value, pointer: &str, step: &str) -> Result<&'a str, String> {
    body.pointer(pointer)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{step}的回應缺少必要欄位"))
}

pub async fn request_device_code() -> Result<DeviceCode, String> {
    let form = [("client_id", CLIENT_ID), ("scope", SCOPE)];
    let (status, body) = send(client()?.post(DEVICE_CODE_URL).form(&form)).await?;
    if !status.is_success() {
        let reason = body["error_description"].as_str().unwrap_or("未知錯誤");
        return Err(format!("Microsoft 拒絕登入要求：{reason}"));
    }
    serde_json::from_value(body).map_err(|e| e.to_string())
}

/// 瀏覽器登入：授權碼流程加 PKCE，Microsoft 把授權碼送回本機的臨時連接埠。
pub async fn browser_login(open_url: impl FnOnce(&str)) -> Result<Account, String> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let redirect_uri = format!("http://localhost:{port}");
    let verifier = random_token()?;
    let state = random_token()?;
    let url = Url::parse_with_params(
        AUTHORIZE_URL,
        [
            ("client_id", CLIENT_ID),
            ("response_type", "code"),
            ("redirect_uri", &redirect_uri),
            ("scope", SCOPE),
            ("state", &state),
            ("code_challenge", &challenge(&verifier)),
            ("code_challenge_method", "S256"),
            ("prompt", "select_account"),
        ],
    )
    .map_err(|e| e.to_string())?;
    open_url(url.as_str());

    let code = tokio::time::timeout(Duration::from_secs(300), wait_for_code(listener, &state))
        .await
        .map_err(|_| "瀏覽器登入逾時，請重新登入".to_owned())??;

    let client = client()?;
    let form = [
        ("client_id", CLIENT_ID),
        ("grant_type", "authorization_code"),
        ("code", &code),
        ("redirect_uri", &redirect_uri),
        ("code_verifier", &verifier),
    ];
    let (status, body) = send(client.post(TOKEN_URL).form(&form)).await?;
    if !status.is_success() {
        return Err(format!("Microsoft 登入失敗 ({status})"));
    }
    sign_in(&client, &body).await
}

fn random_token() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| e.to_string())?;
    Ok(BASE64_URL_SAFE_NO_PAD.encode(bytes))
}

fn challenge(verifier: &str) -> String {
    BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(verifier))
}

/// 從 HTTP 要求行取出授權碼。state 不符的要求回傳 None，繼續等下一個。
fn parse_callback(request: &str, state: &str) -> Option<Result<String, String>> {
    let target = request.split_whitespace().nth(1)?;
    let url = Url::parse(&format!("http://localhost{target}")).ok()?;
    let param = |name: &str| {
        url.query_pairs()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
    };
    if param("state")? != state {
        return None;
    }
    Some(param("code").ok_or_else(|| "Microsoft 登入未完成".to_owned()))
}

async fn read_request_line(stream: &mut TcpStream) -> Option<String> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 1024];
    while buffer.len() < 16 * 1024 {
        let read = stream.read(&mut chunk).await.ok()?;
        if read == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(end) = buffer.iter().position(|&b| b == b'\n') {
            return String::from_utf8(buffer[..end].to_vec()).ok();
        }
    }
    None
}

async fn wait_for_code(listener: TcpListener, state: &str) -> Result<String, String> {
    loop {
        let (mut stream, _) = listener.accept().await.map_err(|e| e.to_string())?;
        // 瀏覽器可能先開一條不送資料的連線，限時讀取以免卡住
        let line = tokio::time::timeout(Duration::from_secs(5), read_request_line(&mut stream))
            .await
            .ok()
            .flatten();
        let result = line.and_then(|line| parse_callback(&line, state));
        let (status, message) = match &result {
            Some(Ok(_)) => ("200 OK", "已收到登入結果，請回到 Twiliun。"),
            Some(Err(_)) => ("200 OK", "登入未完成，請回到 Twiliun。"),
            None => ("404 Not Found", ""),
        };
        let response = format!(
            "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{message}",
            message.len()
        );
        // 授權碼已經拿到，回應頁面送不出去也不影響登入
        let _ = stream.write_all(response.as_bytes()).await;
        if let Some(result) = result {
            return result;
        }
    }
}

/// 等使用者輸入裝置代碼，再換成 Minecraft 帳號。
pub async fn finish_login(code: DeviceCode) -> Result<Account, String> {
    let client = client()?;
    let token = wait_for_token(&client, &code).await?;
    sign_in(&client, &token).await
}

/// 用上次保存的更新權杖登入。沒有保存或已經失效時回傳 None。
pub async fn restore_login() -> Result<Option<Account>, String> {
    let Some(refresh_token) = with_keyring(|entry| match entry.get_secret() {
        Ok(secret) => Ok(String::from_utf8(secret).ok()),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(error),
    })
    .await?
    else {
        return Ok(None);
    };

    let client = client()?;
    let form = [
        ("client_id", CLIENT_ID),
        ("grant_type", "refresh_token"),
        ("refresh_token", &refresh_token),
        ("scope", SCOPE),
    ];
    let (status, body) = send(client.post(TOKEN_URL).form(&form)).await?;
    if body["error"].as_str() == Some("invalid_grant") {
        logout().await?;
        return Ok(None);
    }
    if !status.is_success() {
        return Err(format!("自動登入失敗 ({status})"));
    }
    sign_in(&client, &body).await.map(Some)
}

/// 刪除保存的登入狀態
pub async fn logout() -> Result<(), String> {
    with_keyring(|entry| match entry.delete_credential() {
        Err(keyring::Error::NoEntry) => Ok(()),
        other => other,
    })
    .await
}

// 憑證管理員的呼叫會卡住執行緒，Linux 版還不能在非同步環境裡直接呼叫
async fn with_keyring<T: Send + 'static>(
    action: impl FnOnce(keyring::Entry) -> keyring::Result<T> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(move || {
        keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER).and_then(action)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| format!("無法使用系統的憑證管理員：{e}"))
}

async fn sign_in(client: &Client, token: &Value) -> Result<Account, String> {
    let mut account =
        minecraft_account(client, field(token, "/access_token", "Microsoft")?).await?;
    if let Some(refresh_token) = token["refresh_token"].as_str() {
        let secret = refresh_token.as_bytes().to_vec();
        // 存不進去仍然可以玩，只是下次要重新登入
        account.remembered = with_keyring(move |entry| entry.set_secret(&secret))
            .await
            .is_ok();
    }
    Ok(account)
}

async fn minecraft_account(client: &Client, microsoft: &str) -> Result<Account, String> {
    let (status, xbox) = send(client.post(XBOX_URL).json(&json!({
        "Properties": {
            "AuthMethod": "RPS",
            "SiteName": "user.auth.xboxlive.com",
            "RpsTicket": format!("d={microsoft}"),
        },
        "RelyingParty": "http://auth.xboxlive.com",
        "TokenType": "JWT",
    })))
    .await?;
    if !status.is_success() {
        return Err(format!("Xbox Live 登入失敗 ({status})"));
    }

    let (status, xsts) = send(client.post(XSTS_URL).json(&json!({
        "Properties": { "SandboxId": "RETAIL", "UserTokens": [field(&xbox, "/Token", "Xbox Live")?] },
        "RelyingParty": "rp://api.minecraftservices.com/",
        "TokenType": "JWT",
    })))
    .await?;
    if !status.is_success() {
        return Err(xsts_error(xsts["XErr"].as_u64()).to_owned());
    }

    let identity = format!(
        "XBL3.0 x={};{}",
        field(&xsts, "/DisplayClaims/xui/0/uhs", "XSTS")?,
        field(&xsts, "/Token", "XSTS")?
    );
    let (status, login) = send(
        client
            .post(MINECRAFT_LOGIN_URL)
            .json(&json!({ "identityToken": identity })),
    )
    .await?;
    if status == StatusCode::FORBIDDEN {
        return Err("這個 AppID 尚未取得 Minecraft API 的使用許可".to_owned());
    }
    if !status.is_success() {
        return Err(format!("Minecraft 登入失敗 ({status})"));
    }
    let access_token = field(&login, "/access_token", "Minecraft")?.to_owned();

    let (status, profile) = send(client.get(PROFILE_URL).bearer_auth(&access_token)).await?;
    if status == StatusCode::NOT_FOUND {
        return Err("這個帳號沒有 Minecraft Java 版".to_owned());
    }
    if !status.is_success() {
        return Err(format!("讀取玩家資料失敗 ({status})"));
    }

    Ok(Account {
        uuid: field(&profile, "/id", "玩家資料")?.to_owned(),
        name: field(&profile, "/name", "玩家資料")?.to_owned(),
        access_token,
        remembered: false,
    })
}

async fn wait_for_token(client: &Client, code: &DeviceCode) -> Result<Value, String> {
    let deadline = Instant::now() + Duration::from_secs(code.expires_in);
    let mut interval = code.interval.max(1);
    let form = [
        ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
        ("client_id", CLIENT_ID),
        ("device_code", code.device_code.as_str()),
    ];

    while Instant::now() < deadline {
        tokio::time::sleep(Duration::from_secs(interval)).await;
        let (status, body) = send(client.post(TOKEN_URL).form(&form)).await?;
        if status.is_success() {
            return Ok(body);
        }
        match body["error"].as_str() {
            Some("authorization_pending") => {}
            Some("slow_down") => interval += 5,
            Some("authorization_declined") => return Err("你取消了登入".to_owned()),
            Some("expired_token") => break,
            other => {
                return Err(format!(
                    "Microsoft 登入失敗：{}",
                    other.unwrap_or("未知錯誤")
                ));
            }
        }
    }
    Err("登入代碼已過期，請重新登入".to_owned())
}

fn xsts_error(code: Option<u64>) -> &'static str {
    match code {
        Some(2148916227) => "這個 Xbox 帳號已被停權",
        Some(2148916233) => "這個 Microsoft 帳號還沒有 Xbox 檔案",
        Some(2148916235) => "你所在的地區無法使用 Xbox Live",
        Some(2148916236 | 2148916237) => "需要先在 Xbox 網站完成成人驗證",
        Some(2148916238) => "兒童帳號需要先由大人加入家庭群組",
        _ => "Xbox 授權失敗",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // RFC 7636 附錄 B 的範例
    #[test]
    fn pkce_challenge() {
        assert_eq!(
            challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn callback_requires_matching_state() {
        assert_eq!(
            parse_callback("GET /?code=abc&state=s HTTP/1.1", "s"),
            Some(Ok("abc".to_owned()))
        );
        assert_eq!(parse_callback("GET /?code=abc&state=x HTTP/1.1", "s"), None);
        assert_eq!(parse_callback("GET /favicon.ico HTTP/1.1", "s"), None);
        assert!(matches!(
            parse_callback("GET /?error=access_denied&state=s HTTP/1.1", "s"),
            Some(Err(_))
        ));
    }

    #[test]
    fn debug_output_hides_token() {
        let account = Account {
            uuid: "u".into(),
            name: "n".into(),
            access_token: "top-secret".into(),
            remembered: false,
        };
        assert!(!format!("{account:?}").contains("top-secret"));
    }
}

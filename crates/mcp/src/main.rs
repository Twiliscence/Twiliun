//! stdio 的 MCP 伺服器，讓 AI Agent 管理遊戲內容。不開連接埠，不碰帳號。
//! stdout 只能寫 JSON-RPC 訊息。

mod log;
mod running;
mod tools;

use std::io::{self, BufRead, Write};

use serde_json::{Value, json};

/// 每個請求在 `_meta` 帶版本的新版協定
const MODERN: &str = "2026-07-28";
/// 用 `initialize` 交握的舊版協定，第一個是預設
const LEGACY: [&str; 2] = ["2025-11-25", "2025-06-18"];

fn main() -> io::Result<()> {
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let mut line = Vec::new();
    loop {
        line.clear();
        if input.read_until(b'\n', &mut line)? == 0 {
            return Ok(());
        }
        if line.trim_ascii().is_empty() {
            continue;
        }
        if let Some(response) = handle(&line) {
            writeln!(output, "{response}")?;
            output.flush()?;
        }
    }
}

fn failure(id: Value, code: i32, message: &str, data: Value) -> Value {
    let mut error = json!({"code": code, "message": message});
    if !data.is_null() {
        error["data"] = data;
    }
    json!({"jsonrpc": "2.0", "id": id, "error": error})
}

fn server_info() -> Value {
    json!({"name": "twiliun-mcp", "version": env!("CARGO_PKG_VERSION")})
}

/// 通知和客戶端的回應不用回覆
fn handle(line: &[u8]) -> Option<Value> {
    let Ok(message) = serde_json::from_slice::<Value>(line) else {
        return Some(failure(Value::Null, -32700, "Parse error", Value::Null));
    };
    if !message.is_object() {
        return Some(failure(Value::Null, -32600, "Invalid request", Value::Null));
    }
    let id = message.get("id")?.clone();
    let method = message.get("method")?.as_str().unwrap_or_default();
    let params = &message["params"];

    let meta = &params["_meta"];
    if let Some(version) = meta.get("io.modelcontextprotocol/protocolVersion") {
        if version != MODERN {
            let mut supported = vec![MODERN];
            supported.extend(LEGACY);
            let data = json!({"supported": supported, "requested": version});
            return Some(failure(id, -32022, "Unsupported protocol version", data));
        }
        if !meta["io.modelcontextprotocol/clientCapabilities"].is_object() {
            return Some(failure(
                id,
                -32602,
                "Missing clientCapabilities",
                Value::Null,
            ));
        }
    }

    let mut result = match method {
        "initialize" => {
            let requested = params["protocolVersion"].as_str().unwrap_or_default();
            let version = if LEGACY.contains(&requested) {
                requested
            } else {
                LEGACY[0]
            };
            json!({
                "protocolVersion": version,
                "capabilities": {"tools": {}},
                "serverInfo": server_info(),
                "instructions": tools::INSTRUCTIONS,
            })
        }
        "server/discover" => json!({
            "supportedVersions": [MODERN],
            "capabilities": {"tools": {}},
            "instructions": tools::INSTRUCTIONS,
            "ttlMs": 3_600_000,
            "cacheScope": "public",
        }),
        "ping" => json!({}),
        "tools/list" => {
            json!({"tools": tools::list(), "ttlMs": 3_600_000, "cacheScope": "public"})
        }
        "tools/call" => {
            let name = params["name"].as_str().unwrap_or_default();
            if !tools::exists(name) {
                let message = format!("Unknown tool: {name}");
                return Some(failure(id, -32602, &message, Value::Null));
            }
            match tools::call(name, &params["arguments"]) {
                Ok(value) => json!({
                    "content": [{"type": "text", "text": value.to_string()}],
                    "isError": false,
                }),
                Err(error) => json!({
                    "content": [{"type": "text", "text": error}],
                    "isError": true,
                }),
            }
        }
        _ => return Some(failure(id, -32601, "Method not found", Value::Null)),
    };
    // 舊版客戶端會忽略多出的欄位
    if method != "initialize" && method != "ping" {
        result["resultType"] = json!("complete");
        result["_meta"] = json!({"io.modelcontextprotocol/serverInfo": server_info()});
    }
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

//! 啟動真正的伺服器程式，從 stdin 送訊息。資料放在暫存資料夾。

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::{Value, json};
use twiliun_core::instances;

fn send(data_dir: &Path, messages: &[String]) -> Vec<Value> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_twiliun-mcp"))
        .env("TWILIUN_DATA_DIR", data_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    for message in messages {
        writeln!(input, "{message}").unwrap();
    }
    drop(input);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn request(id: u32, method: &str, params: Value) -> String {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string()
}

fn call(id: u32, name: &str, arguments: Value) -> String {
    request(
        id,
        "tools/call",
        json!({"name": name, "arguments": arguments}),
    )
}

fn payload(response: &Value) -> Value {
    assert_eq!(response["result"]["isError"], false, "{response}");
    serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
}

#[test]
fn serves_tools_over_stdio() {
    let root = std::env::temp_dir().join(format!("twiliun-mcp-{}", std::process::id()));
    let data = root.join("data");
    let instance = instances::twiliscence(&data).unwrap();
    let game = instances::game_dir(&data, &instance.id).unwrap();
    std::fs::create_dir_all(game.join("saves/w")).unwrap();
    std::fs::write(game.join("saves/w/level.dat"), b"").unwrap();
    std::fs::create_dir_all(data.join("logs")).unwrap();
    std::fs::write(
        data.join("logs/game-1.log"),
        "hi\nSession ID is token:SECRET:u\n",
    )
    .unwrap();
    // 空的 zip
    let mut zip = vec![b'P', b'K', 5, 6];
    zip.resize(22, 0);
    let source = root.join("pack.zip");
    std::fs::write(&source, zip).unwrap();

    let legacy = send(
        &data,
        &[
            request(
                1,
                "initialize",
                json!({"protocolVersion": "2025-06-18", "capabilities": {}}),
            ),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string(),
            request(2, "tools/list", json!({})),
            call(
                3,
                "import_content",
                json!({"kind": "resource_pack", "path": source}),
            ),
            call(4, "set_resource_packs", json!({"enabled": ["pack.zip"]})),
            call(5, "list_content", json!({"kind": "resource_packs"})),
            call(
                6,
                "set_enabled",
                json!({"kind": "world", "name": "w", "enabled": false}),
            ),
            call(7, "read_game_log", json!({})),
            call(
                8,
                "import_content",
                json!({"kind": "mod", "path": "relative.jar"}),
            ),
            call(
                9,
                "trash_content",
                json!({"kind": "world", "name": "../..", "enabled": true}),
            ),
            call(10, "login", json!({})),
            "not json".to_owned(),
        ],
    );
    // 通知沒有回應
    assert_eq!(legacy.len(), 11);
    assert_eq!(legacy[0]["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(legacy[1]["result"]["tools"].as_array().unwrap().len(), 12);
    assert_eq!(payload(&legacy[2])["name"], "pack.zip");
    payload(&legacy[3]);
    assert_eq!(
        payload(&legacy[4])["items"],
        json!([{"file": "pack.zip", "enabled": true}])
    );
    payload(&legacy[5]);
    assert!(game.join("saves-disabled/w/level.dat").is_file());
    let log = payload(&legacy[6]).to_string();
    assert!(log.contains("hi") && !log.contains("SECRET"), "{log}");
    assert_eq!(legacy[7]["result"]["isError"], true);
    assert_eq!(legacy[8]["result"]["isError"], true);
    assert_eq!(legacy[9]["error"]["code"], -32602);
    assert_eq!(legacy[10]["error"]["code"], -32700);

    let meta = |version: &str| {
        json!({"_meta": {
            "io.modelcontextprotocol/protocolVersion": version,
            "io.modelcontextprotocol/clientCapabilities": {},
        }})
    };
    let modern = send(
        &data,
        &[
            request(1, "server/discover", meta("2026-07-28")),
            request(2, "tools/list", meta("1900-01-01")),
            request(3, "resources/list", meta("2026-07-28")),
        ],
    );
    assert_eq!(
        modern[0]["result"]["supportedVersions"],
        json!(["2026-07-28"])
    );
    assert_eq!(modern[1]["error"]["code"], -32022);
    assert_eq!(modern[2]["error"]["code"], -32601);

    std::fs::remove_dir_all(root).unwrap();
}

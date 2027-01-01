# 讓 AI Agent 操作啟動器

`twiliun-mcp` 是一個 MCP 伺服器，支援 MCP 的 AI Agent 可以透過它管理啟動器的遊戲內容。它用 stdio 傳訊息，由 AI Agent 啟動和關閉，不開網路連接埠。

## 接上

先建置：

```
cargo build --release -p twiliun-mcp
```

執行檔在 `target/release/twiliun-mcp`，Windows 是 `twiliun-mcp.exe`。遊戲資料夾要由啟動器建立，接上前先開啟一次啟動器。

Claude Code：

```
claude mcp add twiliun -- C:\路徑\twiliun-mcp.exe
```

Claude Desktop 和其他用 JSON 設定的客戶端：

```json
{
  "mcpServers": {
    "twiliun": {
      "command": "C:\\路徑\\twiliun-mcp.exe"
    }
  }
}
```

資料位置和啟動器相同。要指向別的資料夾 (例如測試) 時設定環境變數 `TWILIUN_DATA_DIR`：

```json
{
  "mcpServers": {
    "twiliun": {
      "command": "C:\\路徑\\twiliun-mcp.exe",
      "env": { "TWILIUN_DATA_DIR": "D:\\twiliun-test" }
    }
  }
}
```

支援 MCP 2026-07-28，也支援用 `initialize` 交握的 2025-11-25 和 2025-06-18。

## 工具

回傳值是 JSON，放在 `content` 的文字裡。失敗時 `isError` 是 `true`，文字是錯誤訊息。

以下參數在幾個工具裡意思相同：

- `world`：世界資料夾名稱，操作資料包時必填
- `world_enabled`：那個世界是否啟用中，預設 `true`
- Modrinth 的 `kind`：`mod`、`resource_pack`、`shader` 或 `datapack`

### 讀取

| 工具 | 參數 | 回傳 |
| --- | --- | --- |
| `list_content` | `kind`：`mods`、`resource_packs`、`shaders`、`worlds`、`datapacks`。`datapacks` 另需 `world`、`world_enabled` | `{items}`。模組是 `{file, enabled, source, name, description}`，`source` 是 `required`、`optional` 或 `player`。世界是 `{name, enabled}`。其他是 `{file, enabled}`，資源包啟用中的排在前面，第一個優先度最高 |
| `get_server_pack` | 無 | `{minecraft, loader, pack}`。`pack` 是伺服器設定檔內容，格式見 [pack.example.json](pack.example.json)，還沒取得過時是 `null` |
| `read_game_log` | `source`：`launcher` (預設) 或 `game`。`lines`：1 到 2000，預設 200 | `{source, lines}` |

`launcher` 是啟動器存的 `logs/game-<時間>.log`，包含 Java 的錯誤輸出，沒有時改讀遊戲的 `logs/latest.log`。回傳的 `source` 是實際讀到的那一個。

### 修改

| 工具 | 參數 | 回傳 |
| --- | --- | --- |
| `set_enabled` | `kind`：`mod`、`world`、`datapack`。`name`、`enabled`。資料包另需 `world` | `{ok}`。世界另回傳 `name`，目的地有同名世界時會加上編號 |
| `set_resource_packs` | `enabled`：啟用的資源包檔名陣列，第一個優先度最高，不在裡面的停用 | `{ok}` |
| `set_shader` | `file`：光影檔名，`null` 是關閉光影 | `{ok}` |
| `import_content` | `kind`：`mod`、`resource_pack`、`shader`、`world`、`datapack`。`path`：本機絕對路徑。資料包另需 `world` | `{ok, name}` |
| `trash_content` | `kind`：`mod`、`world`、`datapack`。`name`、`enabled` (項目目前是否啟用)。資料包另需 `world` | `{ok}` |

### Modrinth

| 工具 | 參數 | 回傳 |
| --- | --- | --- |
| `search_modrinth` | `kind`。`query`、`offset`、`limit` (1 到 50，預設 10) 可省略 | `{total_hits, offset, hits}`，每筆是 `{project_id, title, description, author, downloads}` |
| `modrinth_versions` | `kind`、`project_id` | `{total, versions}`，最多 30 個，每個是 `{id, project_id, name, version_number, version_type, loaders, file}` |
| `modrinth_dependencies` | `kind`、`project_id`、`version_id` | `{dependencies}`，每個是 `{title, version}`。`version` 是 `null` 表示要自己處理 |
| `modrinth_install` | `kind`、`project_id`。`version_id` 省略時挑最新的正式版。資料包另需 `world` | `{installed, already_present, failed, missing_dependencies}` |

搜尋和版本只列出符合目前遊戲版本和載入器的結果。`modrinth_install` 會一起裝必要相依，安裝的資源包和光影要再用 `set_resource_packs`、`set_shader` 啟用。

## 限制

- 沒有登入和帳號相關的工具，也不能啟動或關閉遊戲。
- 遊戲執行中時，修改類工具會拒絕。判斷方法是找命令列帶有這個遊戲資料夾的程序，查不到程序清單時同樣拒絕。啟動器正在下載或同步、遊戲程序還沒開始時偵測不到，這段時間不要修改。
- 啟動器開著時也能使用，但畫面不會自己更新，切換畫面後才會重新讀取。不要同時在啟動器和 AI Agent 修改。
- 匯入只接受 `.jar`、`.zip` 和含有 `level.dat` 的資料夾，不接受網路路徑，不覆寫同名檔案。
- 資源包和光影還不能移到資源回收筒。伺服器模組不能移除。
- `modrinth_install` 不會移除同一個模組的舊版本。
- 日誌只讀最後 256 KiB，回傳最多 64 KiB。權杖等敏感字串和使用者資料夾路徑會遮掉，遮蔽靠關鍵字比對，模組用其他格式印出的機密可能遮不到。聊天內容、玩家名稱和伺服器位址會保留。
- 模組說明、日誌和 Modrinth 的內容是第三方寫的，AI Agent 可能把裡面的文字當成指示。移除和安裝前請在客戶端確認工具呼叫。

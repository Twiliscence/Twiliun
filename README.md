# Twiliun Minecraft Launcher

以 Rust 為核心開發的跨平台 Minecraft 啟動器。目標是兼顧效能、輕量、原生桌面體驗和高度的介面設計自由，讓玩家用簡潔、安全、直覺的方式啟動和管理遊戲。支援一般 Minecraft 玩家，也提供 Twiliscence 專屬整合。

目前在技術原型階段。現在可以取得並顯示 Minecraft 版本清單、切換主題、用 Microsoft 帳號登入 (瀏覽器或裝置代碼)。更新權杖存在系統的憑證管理員，重開啟動器會自動登入，移除帳號時刪除。可以下載並啟動 Vanilla、Fabric、NeoForge 和 Forge (1.12 以上)，Java 使用 Mojang 提供的執行環境，按版本需要自動下載，所有下載的檔案都比對 SHA-1。可以選記憶體大小和查看遊戲日誌，日誌寫在 `logs` 資料夾，保留最近 10 次。介面有繁體中文和英文。啟動器只使用 Twiliscence 一個遊戲資料夾 (`instances/<名稱>`)，之前建立的其他實例資料夾保留原狀。

Azure 應用程式的「驗證」需要兩項設定：裝置代碼登入要開啟「允許公用用戶端流程」，瀏覽器登入要在「行動裝置和傳統型應用程式」平台加入重新導向 URI `http://localhost`。啟動器不使用 client secret。

## Twiliscence 專屬實例

啟動後直接連到 `launcher.twiliscence.com`。啟動時從 `https://launcher.twiliscence.com/pack.json` 取得設定，拿不到也沒有上次的紀錄時，用 1.21.4 原版啟動。設定檔格式見 [docs/pack.example.json](docs/pack.example.json)。

- `minecraft`：遊戲版本
- `loader`：`kind` 是 `fabric`、`neoforge` 或 `forge`，`version` 是載入器版本。不裝就省略
- `server`：啟動後直接連線的位址，省略時是 `launcher.twiliscence.com`
- `mods`：每個模組的檔名、下載網址 (https) 和 SHA-1
  - `optional`：設為 `true` 時玩家可以停用，省略時是必要模組
  - `name`、`description`：顯示名稱和說明，可省略
  - `default`：選用模組預設是否啟用，省略時不啟用

清單移除的模組和玩家停用的選用模組會從 `mods` 資料夾刪掉。玩家自己放的模組不刪，檔名和伺服器模組相同時移到 `mods-disabled`。連不上時使用上次取得的設定。

玩家對選用模組的選擇記在遊戲資料夾的 `optional-mods.json`，有 `name` 時以名稱記錄，模組換版本後選擇仍然有效。

## 玩家的內容

以下變更在下次啟動遊戲時生效。匯入不覆寫同名檔案，移除一律移到資源回收筒。

- 模組：匯入 `.jar`，停用時移到 `mods-disabled`
- 資源包：匯入 `.zip`，啟用狀態和順序寫進 `options.txt`
- 光影：匯入 `.zip`，啟用的光影寫進 `config/iris.properties`，需要 Iris 模組
- 世界：匯入含有 `level.dat` 的資料夾，停用時移到 `saves-disabled`
- 資料包：匯入 `.zip` 到指定世界的 `datapacks`，停用時移到 `datapacks-disabled`

網站架好前，可以把同格式的檔案存成 `%APPDATA%\Twiliun\twiliscence.json`，啟動器會改讀這個檔案。

## AI Agent

`twiliun-mcp` 是 MCP 伺服器，讓 AI Agent 管理模組、資源包、世界等遊戲內容。接法、工具和限制見 [docs/agent.md](docs/agent.md)。

## 建置

目前用 Rust 1.101 建置。Windows 另外需要 Visual Studio Build Tools 的 C++ 工具。

```
cargo run -p twiliun
cargo test
```

測試介面時可以用環境變數 `TWILIUN_DATA_DIR` 指定另一個資料夾，不動到平常的資料。

## 產品定位

- 輕量高效：以 Prism Launcher 的發行套件大小為參考，降低不必要的資源占用。
- 原生桌面：主要操作介面不使用 Electron、WebView 或網頁。
- 跨平台：第一版就支援 Windows、macOS 和 Linux。
- 高度客製化：自訂介面元件、動畫和渲染效果，提供 Light、Dark、System 三種主題，預設深色。

## 核心功能

- Microsoft 正版帳號登入與安全的憑證管理
- Minecraft 版本下載、安裝、完整性驗證和修復
- 支援 Vanilla、Fabric、Forge、NeoForge
- 模組、資源包、光影、世界和資料包管理
- Java Runtime 偵測、記憶體配置和遊戲日誌
- Twiliscence 專屬實例、指定模組和版本管理

## 技術架構

| 項目 | 技術方案 |
| --- | --- |
| 核心語言 | Rust |
| UI 框架 | Iced (優先評估) |
| 圖形渲染 | wgpu |
| 非同步處理 | Tokio |
| 網路請求 | Reqwest |
| 程式架構 | SOLID、Cargo Workspace、Modular Monolith |
| 帳號驗證 | 優先確認 Twiliscence 既有 AppID 是否適用 |

## 開發階段

1. 技術原型、框架選型和跨平台效能測試
2. 基礎架構、帳號驗證和 Vanilla 啟動功能
3. Fabric、Forge、NeoForge 相容性開發
4. 原生介面、主題系統和 Twiliscence 專屬實例
5. 跨平台測試、安全性檢驗、效能最佳化和正式發布

## 授權與發布

本專案原始碼公開 (Source-available)，保留所有權利 (All Rights Reserved)。發布和使用時遵守第三方套件授權、Minecraft EULA 和相關使用規範。

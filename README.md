# Twiliun Minecraft Launcher

以 Rust 為核心開發的跨平台 Minecraft 啟動器。目標是兼顧效能、輕量、原生桌面體驗和高度的介面設計自由，讓玩家用簡潔、安全、直覺的方式啟動和管理遊戲。支援一般 Minecraft 玩家，也提供 Twiliscence 專屬整合。

目前在技術原型階段。現在可以取得並顯示 Minecraft 版本清單、切換主題、用 Microsoft 帳號登入 (瀏覽器或裝置代碼)。更新權杖存在系統的憑證管理員，重開啟動器會自動登入，按「登出」時刪除。可以下載並啟動 Vanilla、Fabric、NeoForge 和 Forge (1.12 以上)，Java 使用 Mojang 提供的執行環境，按版本需要自動下載，所有下載的檔案都比對 SHA-1。可以選記憶體大小和查看遊戲日誌。可以建立多個實例，每個實例有自己的版本、記憶體設定和遊戲資料夾 (`instances/<名稱>`)，刪除時移到資源回收筒。

Azure 應用程式的「驗證」需要兩項設定：裝置代碼登入要開啟「允許公用用戶端流程」，瀏覽器登入要在「行動裝置和傳統型應用程式」平台加入重新導向 URI `http://localhost`。啟動器不使用 client secret。

## Twiliscence 專屬實例

啟動後直接連到 `launcher.twiliscence.com`。啟動時從 `https://launcher.twiliscence.com/pack.json` 取得設定，拿不到也沒有上次的紀錄時，用 1.21.4 原版啟動。設定檔格式見 [docs/pack.example.json](docs/pack.example.json)。

- `minecraft`：遊戲版本
- `loader`：`kind` 是 `fabric`、`neoforge` 或 `forge`，`version` 是載入器版本。不裝就省略
- `server`：啟動後直接連線的位址，省略時是 `launcher.twiliscence.com`
- `mods`：每個模組的檔名、下載網址 (https) 和 SHA-1

清單移除的模組會從玩家的 `mods` 資料夾刪掉，玩家自己放的模組不動。連不上時使用上次取得的設定。

網站架好前，可以把同格式的檔案存成 `%APPDATA%\Twiliun\twiliscence.json`，啟動器會改讀這個檔案。

## 建置

目前用 Rust 1.101 建置。Windows 另外需要 Visual Studio Build Tools 的 C++ 工具。

```
cargo run -p twiliun
cargo test
```

## 產品定位

- 輕量高效：以 Prism Launcher 的發行套件大小為參考，降低不必要的資源占用。
- 原生桌面：主要操作介面不使用 Electron、WebView 或網頁。
- 跨平台：第一版就支援 Windows、macOS 和 Linux。
- 高度客製化：自訂介面元件、動畫和渲染效果，提供 Light、Dark、System 三種主題。

## 核心功能

- Microsoft 正版帳號登入與安全的憑證管理
- Minecraft 版本下載、安裝、完整性驗證和修復
- 支援 Vanilla、Fabric、Forge、NeoForge
- 多實例管理，每個實例有獨立的遊戲環境和啟動設定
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

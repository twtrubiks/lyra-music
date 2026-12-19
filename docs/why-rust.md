# 為什麼 Lyra Music 選擇 Rust

## 1. 零系統依賴的音訊引擎

專案使用 [rodio](https://github.com/RustAudio/rodio)（純 Rust 音訊庫）處理解碼和播放，不需要使用者安裝 GStreamer、MPV、FFmpeg 等系統音訊框架。打包出來就是一個獨立執行檔，部署極為簡單。

## 2. 效能與記憶體安全

- 音訊解碼、檔案遞迴掃描、SQLite 讀寫這些都是 CPU/IO 密集操作，Rust 的效能接近 C/C++，但有編譯期記憶體安全保證，不會出現 use-after-free、buffer overflow 等問題。
- Gapless playback（預先解碼下一首曲目）這類需要精確控制記憶體和時序的功能，Rust 的 ownership 模型非常適合。

## 3. 介面也是 Rust

0.2 起介面用 [GPUI Kit](https://github.com/longbridge/gpui-kit)，整個程式是單一 Rust 行程：

- **沒有 WebView，也沒有 JavaScript 執行環境** — 不用捆綁或依賴瀏覽器引擎
- **沒有 IPC** — 介面直接呼叫後端的函式，資料不用序列化來回傳
- 播放佇列、選取、排序這些邏輯和後端用同一套型別、同一套測試（`cargo test`）

0.1.x 是 Tauri 2 + Svelte 5（Rust 後端 + WebView 前端），留在 `tauri` 分支。

## 4. 豐富的生態系統剛好覆蓋需求

專案用到的 crate 都是成熟的純 Rust 實作：

| Crate | 用途 |
|-------|------|
| `rodio 0.23` | 音訊解碼與播放 |
| `lofty 0.25` | 讀寫 ID3/Vorbis/MP4 標籤與封面圖 |
| `rusqlite 0.39` (bundled) | SQLite，連 C library 都直接編譯進去 |
| `notify 9` | 檔案系統監視，即時偵測資料夾變化 |
| `walkdir 2.5` | 遞迴掃描目錄 |
| `trash 5` | 跨平台送進垃圾桶 |
| `serde` / `serde_json` | 序列化/反序列化（設定檔、LRCLIB 回應） |
| `thiserror 2` | 錯誤型別定義 |
| `base64 0.22` | 封面圖 Base64 編碼 |

全部都是 bundled 或純 Rust，不需要額外的系統 library。

## 5. 跨平台潛力

目前只支援 Linux：系統匣（ksni）與媒體控制（MPRIS）是 Linux 專用的。音訊、資料庫、元資料這些相依都是純 Rust 或 bundled，GPUI 本身也支援 macOS 與 Windows，但那兩個平台沒有驗證過，也還缺對應的系統匣實作。

## 總結

對 Lyra Music 來說，Rust 最核心的價值是：讓一個音樂播放器能以極低的系統依賴、極小的體積、極低的記憶體佔用運行，同時保有接近 C 的效能和編譯期安全保證。這些對一個需要長時間背景運行、處理即時音訊的桌面應用來說都很關鍵。

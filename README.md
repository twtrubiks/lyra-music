<p align="center">
  <img src="docs/images/logo.png" alt="Lyra Music" width="140" />
</p>

# Lyra Music

[English](README.en.md) | 繁體中文

[![CI](https://github.com/twtrubiks/lyra-music/actions/workflows/ci.yml/badge.svg)](https://github.com/twtrubiks/lyra-music/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/twtrubiks/lyra-music)](https://github.com/twtrubiks/lyra-music/releases)
[![AppImageHub](https://img.shields.io/badge/AppImageHub-listed-blue.svg)](https://appimage.github.io/Lyra_Music/)
[![GPUI Kit](https://img.shields.io/badge/GPUI_Kit-1-6e56cf.svg)](https://github.com/longbridge/gpui-kit)
[![Rust](https://img.shields.io/badge/Rust-dea584.svg)](https://www.rust-lang.org/)
[![rodio](https://img.shields.io/badge/rodio-0.23-e2603a.svg)](https://github.com/RustAudio/rodio)

全 Rust 的 Linux 桌面音樂播放器，介面用 [GPUI Kit](https://github.com/longbridge/gpui-kit)（GPU 繪製，沒有 WebView）。純本地播放，核心功能不依賴任何網路服務；唯一的網路功能是使用者手動觸發的線上歌詞搜尋。

## 該用哪個版本

0.2 起介面從 Tauri 2 + Svelte 5（WebView）改寫為 GPUI。

| 你的系統 | 建議版本 | 取得方式 |
| --- | --- | --- |
| Linux | 0.2 以上（這個分支） | [GitHub Releases](https://github.com/twtrubiks/lyra-music/releases/latest) |
| macOS、Windows | 0.1.10（Tauri 版） | [v0.1.10](https://github.com/twtrubiks/lyra-music/releases/tag/v0.1.10)，原始碼在 [`tauri` 分支](https://github.com/twtrubiks/lyra-music/tree/tauri) |

- **Linux 建議用 0.2**：同一台機器、同一份 5000 首的音樂庫，記憶體約為 0.1.10 的三分之一（101 MB 對 292 MB），啟動約快 2.8 倍，播放中 CPU 約少三分之一。數字與量測方式見[效能比較](docs/performance.md)。音樂庫、封面與日誌沿用同一個資料目錄，升級後不用重新匯入；語言、排序、欄寬等介面設定不會帶過來。
- **macOS 與 Windows 暫時請留在 0.1.10**：0.2 還沒有在這兩個平台驗證過，系統匣與打包也只做了 Linux。0.1.10 不再加新功能。

## 畫面截圖

![主介面 - 音樂庫與播放器](docs/images/main-player-library.png)

![Mini Player 模式](docs/images/mini-player.png)

![主介面 - 歌詞顯示](docs/images/main-player-lyrics.png)

## 為什麼是 Lyra Music？

Lyra 的設計原則：

**零依賴啟動** -- 音訊引擎使用 [rodio](https://github.com/RustAudio/rodio)（純 Rust），不需要 GStreamer、MPV、FFmpeg。下載二進位即可執行。

**輕量、不是小功能** -- 單一執行檔，不帶瀏覽器引擎，也沒有 JavaScript 執行環境。但保留了多數使用者實際需要的功能：Gapless Playback、斷點續播、播放清單管理、元資料編輯、System Tray。

**你的音樂留在你的機器** -- 無 telemetry（不會在背景收集或回傳任何使用資料）、無帳號、不會自動連網。唯一會發出的網路請求是你手動點「線上搜尋歌詞」時對 LRCLIB 的查詢，只送出演出者、標題、專輯與時長。MIT 授權，程式碼完全透明。

## 下載

前往 **[GitHub Releases](https://github.com/twtrubiks/lyra-music/releases/latest)** 下載 AppImage：

```bash
chmod +x lyra-music-*.AppImage && ./lyra-music-*.AppImage
```

AppImage 只包執行檔，系統需要 ALSA（`libasound2`）、`libxkbcommon-x11-0` 與 Vulkan 驅動（`mesa-vulkan-drivers`）。

## 技術架構

延伸閱讀：[為什麼選擇 Rust](docs/why-rust.md)

| 層級       | 技術                       | 說明                                                   |
| ---------- | -------------------------- | ------------------------------------------------------ |
| 介面       | GPUI Kit 1（GPUI 0.3）     | GPU 繪製的原生介面，狀態與畫面都是 Rust                |
| 音訊引擎   | rodio 0.23                 | 純 Rust 實作，不需要安裝 GStreamer、MPV 等系統音訊框架 |
| 元資料解析 | lofty 0.26                 | 讀寫 ID3/Vorbis/MP4 標籤與封面圖                       |
| 檔案監視   | notify 9                   | 即時偵測資料夾變化，自動更新音樂庫                     |
| 資料庫     | SQLite (rusqlite, bundled) | WAL mode，schema migration 管理                        |
| 線上歌詞   | ureq 3 (rustls)            | LRCLIB API 手動搜尋，同步歌詞快取為 `.lrc` sidecar     |
| 系統匣     | ksni 0.3                   | StatusNotifierItem（D-Bus），不需要 GTK                |
| 媒體控制   | souvlaki 0.9               | MPRIS                                                  |
| 測試       | cargo test                 | 純邏輯的單元測試、後端整合測試                         |

## 主要功能

**本地音樂播放** -- 支援 MP3、FLAC、WAV、OGG、M4A、AAC 格式。音訊引擎基於 rodio，play / pause / stop / seek 完整控制，音量使用二次曲線映射（UI 0.5 對應實際 0.25），聽感更自然。

**Gapless playback** -- 預先解碼下一首並 append 到同一 sink，實現無縫銜接。不要求前後曲目 sample rate 一致。

**播放清單與斷點續播** -- 建立、編輯、刪除播放清單，支援拖曳排序。每個播放清單記錄最後播放的曲目與秒數位置，按播放清單的「播放」鈕即從上次進度繼續；雙擊指定曲目則從該曲目從頭播放。

**Mini Player + System Tray** -- 按 `m` 切換為 420x80 精簡視窗（GPUI 沒有讓既有視窗置頂的 API，所以不會保持在最上層）。系統匣支援 Play/Pause、上一首、下一首、顯示視窗、退出。關閉視窗後程式留在系統匣繼續播放；桌面沒有系統匣時，關閉視窗就結束程式。

**全 Rust 架構** -- 介面與後端在同一個行程裡，沒有 IPC。播放狀態放在不綁視窗的 `AppModel`，視窗關掉再開只重建畫面；碰資料庫或磁碟的工作一律丟背景執行緒。

其他功能：

- 時間同步滾動歌詞與線上歌詞搜尋（LRCLIB）——取得方式見[歌詞](#歌詞)
- 演出者 / 專輯瀏覽視圖（網格封面、搜尋過濾、詳情視圖）
- 曲目元資料編輯（標題、演出者、專輯寫回檔案）
- 資料夾即時監視（新增/修改/刪除自動同步音樂庫；同檔案系統內的搬移/改名保留播放統計與清單歸屬；可新增、檢視與移除監控資料夾，移除不影響已匯入曲目，不存在的路徑會標示警示）
- 啟動時對帳音樂庫資料夾：補匯入 App 關閉期間新增的檔案、移除已不存在的曲目（資料夾不存在或外接碟沒插上時不移除）
- 欄標題排序（偏好持久化）、在欄標題按右鍵可隱藏欄位、播放計數追蹤（Most Played 排行視圖）
- 音樂庫遞迴掃描，自動讀取 metadata 與封面快取
- 播放模式（循環/單曲/隨機）、即時搜尋過濾、多選操作、右鍵選單、拖放匯入（在播放清單檢視拖入會同時加入該清單）
- MPRIS：桌面的媒體控制（KDE 媒體小工具、鍵盤媒體鍵）可顯示播放中的曲目並控制播放／暫停、上一首、下一首
- 繁體中文 / 英文介面（預設依系統語系，可在側邊欄切換）

## 歌詞

播放歌曲後按 `l`（或點播放列的 Lyrics 鈕）開啟歌詞面板。歌詞來源依優先順序：

1. **同名 `.lrc` 檔（sidecar）**——與音檔同目錄、同檔名，UTF-8 編碼：

   ```text
   ~/Music/
   ├── 周杰倫 - 晴天.mp3
   └── 周杰倫 - 晴天.lrc
   ```

2. **內嵌歌詞標籤**——音檔本身的歌詞標籤（如 MP3 的 USLT、FLAC 的 LYRICS）。
3. **線上搜尋（LRCLIB）**——前兩者都沒有時，歌詞面板會出現「線上搜尋歌詞」按鈕；純文字歌詞也可點「搜尋同步歌詞」升級為同步版。搜到的同步歌詞自動存成同名 `.lrc`（不覆蓋既有檔案），之後離線也能使用。

注意事項：

- 線上搜尋以「演出者＋標題＋時長」比對，標籤缺失或不正確都會找不到——可**右鍵曲目 →「屬性」→「編輯」**修正標題／演出者／專輯（寫回檔案）後再搜；缺演出者標籤時不會顯示搜尋按鈕。
- `.lrc` 僅支援 UTF-8，其他編碼（GBK/Big5）會被忽略並 fallback 到內嵌標籤。
- 同步歌詞隨播放進度滾動；純文字歌詞為靜態顯示。Lyrics 鈕上的指示點：灰＝純文字、紅＝同步歌詞。

## 前置需求

- [Rust toolchain](https://rustup.rs/) (rustup, Rust 1.100+)
- Vulkan 驅動（一般桌面已經有；Mesa 為 `mesa-vulkan-drivers`）

Debian/Ubuntu 建置需要：

```
sudo apt install build-essential pkg-config libssl-dev libasound2-dev libdbus-1-dev \
  libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libx11-dev libx11-xcb-dev \
  libxcb1-dev libfontconfig1-dev libfreetype-dev libzstd-dev
```

## 安裝與啟動

```bash
cargo run                     # 開發模式
cargo build --release         # 正式建置，執行檔在 target/release/lyra-music
scripts/build-appimage.sh     # 打包 AppImage（需要 appimagetool，見腳本開頭的說明）
```

音樂庫、封面、設定與日誌都在 `~/.local/share/com.lyra.music/`。開發時可以用 `LYRA_DATA_DIR=/some/dir cargo run` 指到別的目錄，不動到平常在用的音樂庫。

## 測試

```bash
cargo test                          # 單元測試＋後端整合測試（音訊測試預設跳過）
cargo test --features audio-tests   # 含音訊測試（需音訊裝置）
cargo fmt --check                   # 格式
cargo clippy -- -D warnings         # Lint（pedantic）
```

介面可以用 GPUI Kit 的 driver 以腳本操作真實視窗（點擊、打字、查元件）：

```bash
printf 'click label:Shortcuts\nfind role:button\n' | \
  LYRA_DATA_DIR=/tmp/lyra-dev GPUI_KIT_DRIVER=stdin cargo run --features driver
```

## 鍵盤快捷鍵

所有快捷鍵在輸入框聚焦時不生效。

| 按鍵                                                      | 動作                                             |
| --------------------------------------------------------- | ------------------------------------------------ |
| `Space`                                                   | 播放 / 暫停                                      |
| `ArrowLeft` / `ArrowRight`                                | 快退 / 快進 5 秒                                 |
| `ArrowUp` / `ArrowDown`                                   | 音量增加 / 降低 5%（曲目列表未聚焦時）           |
| `n` / `p`                                                 | 下一首 / 上一首                                  |
| `s`                                                       | 切換隨機播放                                     |
| `r`                                                       | 切換循環模式（off / repeat-all / repeat-one）    |
| `m`                                                       | 切換 Mini Player                                 |
| `l`                                                       | 切換歌詞面板                                     |
| `Escape`                                                  | 關閉歌詞面板 / 退出 Mini Player                  |
| `Ctrl+F`                                                  | 聚焦搜尋框                                       |
| `Ctrl+J`                                                  | 跳到播放中的曲目（也可點擊播放列左側的曲目資訊） |
| 聚焦進度列後 `←` `→` / `PageUp` `PageDown` / `Home` `End` | 倒轉／快轉 5 秒、30 秒、跳到開頭／結尾           |
| `?`                                                       | 顯示快捷鍵說明                                   |

**曲目列表聚焦時：**

| 按鍵                                          | 動作                                                                     |
| --------------------------------------------- | ------------------------------------------------------------------------ |
| `ArrowUp` / `ArrowDown`                       | 上一首 / 下一首曲目                                                      |
| `Shift+ArrowUp` / `Shift+ArrowDown`           | 向上 / 向下擴展選取                                                      |
| `Ctrl+A`                                      | 全選曲目                                                                 |
| `Enter`                                       | 播放聚焦曲目                                                             |
| `Home` / `End`                                | 跳到第一首 / 最後一首                                                    |
| `Ctrl+Shift+ArrowUp` / `Ctrl+Shift+ArrowDown` | 上移 / 下移選取曲目（播放清單內）                                        |
| `Delete`                                      | 移除選取曲目（播放清單內只從該清單移除，其他檢視從音樂庫移除，檔案保留） |
| `Shift+Delete`                                | 將選取曲目丟進垃圾桶                                                     |

**播放清單檢視中：**

| 按鍵                                          | 動作                            |
| --------------------------------------------- | ------------------------------- |
| `Ctrl+Shift+ArrowUp` / `Ctrl+Shift+ArrowDown` | 在側邊欄上移 / 下移目前播放清單 |

## 專案結構

```
src/
  main.rs                         # 進入點：日誌、後端、系統匣、開視窗
  app.rs                          # AppModel：音樂庫、播放清單、播放佇列的狀態與動作（不綁視窗）
  backend.rs                      # 介面能要求後端做的所有事
  events.rs                       # 背景執行緒送給介面的事件
  ui/                             # 畫面（側邊欄、曲目列表、播放列、歌詞、瀏覽、對話框）
  logic/                          # 純函式（播放模式、佇列、選取、排序、快捷鍵、歌詞解析、格式化）
  i18n/                           # 介面翻譯（繁體中文 + 英文）
  audio/                          # 音訊引擎 (rodio sink, gapless queue)
  scanner/                        # 資料夾掃描與檔案監視 (walkdir, notify)
  metadata/                       # 元資料讀寫與封面快取 (lofty)
  storage/                        # SQLite 資料庫 (schema migration, WAL mode)
  service/                        # 匯入、批次刪除
  models/                         # 資料結構定義 (track, playlist, player_state)
  settings.rs tray.rs media_controls.rs logging.rs paths.rs
tests/                            # 後端整合測試
packaging/ scripts/               # .desktop、圖示、AppImage 打包腳本
```

## 日誌

錯誤與警告（掃描略過的檔案、資料夾監控失敗、音訊裝置無法開啟、操作失敗、程式 panic 等）會寫入 `~/.local/share/com.lyra.music/logs/lyra.log`，回報問題時請附上。

檔案上限 1 MB，寫滿時改名為同目錄的 `lyra.old.log`（只保留這一個）。時間為 UTC。日誌內容包含檔案路徑，分享前請自行檢視。

## Donation

文章都是我自己研究內化後原創，如果有幫助到您，也想鼓勵我的話，歡迎請我喝一杯咖啡 :laughing:

綠界科技ECPAY ( 不需註冊會員 )

![alt tag](https://payment.ecpay.com.tw/Upload/QRCode/201906/QRCode_672351b8-5ab3-42dd-9c7c-c24c3e6a10a0.png)

[贊助者付款](http://bit.ly/2F7Jrha)

歐付寶 ( 需註冊會員 )

![alt tag](https://i.imgur.com/LRct9xa.png)

[贊助者付款](https://payment.opay.tw/Broadcaster/Donate/9E47FDEF85ABE383A0F5FC6A218606F8)

## 贊助名單

[贊助名單](https://github.com/twtrubiks/Thank-you-for-donate)

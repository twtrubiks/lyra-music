# GPUI 移植計畫（`gpui` 分支）

把 Lyra Music 從 Tauri 2 + Svelte 5 移到 GPUI Kit 1.0（純 Rust、無 WebView、無 npm）。
舊版留在 `tauri` 分支。做法參考 ptt-desktop：根目錄是單一 Rust 專案，UI 是薄薄一層。

標記：`[x]` 做完並驗證過、`[~]` 寫了但還沒在真實視窗驗證、`[ ]` 還沒做。

## 架構

```
src/
  main.rs            進入點：日誌、Backend、系統匣、開視窗
  backend.rs         UI 能要求非 UI 那一側做的所有事（原本的 44 個 Tauri command）
  events.rs          背景執行緒送給 UI 的事件（原本的 Tauri event）
  audio/ metadata/ scanner/ storage/ models/ service/   原後端，邏輯沒動
  logging.rs tray.rs media_controls.rs paths.rs settings.rs
  i18n/              繁中＋英文字典（由原本的 TS 字典轉出）
  logic/             純函式（原 src/lib/logic/*.ts），不依賴 GPUI，有測試
  app/               AppModel：播放佇列、音樂庫、播放清單、歌詞的狀態與動作（不綁視窗）
  ui/                視窗內的畫面（綁視窗，關掉再開會重建）
```

- 狀態在 `AppModel`（app 層的 Entity），畫面在 `ui/`。關視窗＝收進系統匣時只丟掉畫面，播放不中斷。
- 會碰資料庫或磁碟的呼叫一律丟背景執行緒；播放指令只拿很短的播放器鎖，直接呼叫（保序）。
- 資料目錄沿用 `~/.local/share/com.lyra.music/`，舊版的音樂庫、封面直接接手。
  開發與測試用 `LYRA_DATA_DIR` 指到別處，不碰真的音樂庫。

## 階段

1. [x] 專案改成純 Rust、後端脫離 Tauri（`Backend`、`BackendEvent`、日誌、系統匣、MPRIS），原後端測試全過
2. [x] 純邏輯移植＋測試：playmode、selection、reorder、sorting、format、lrc、resume、queue、columns、reveal、seek keys、i18n、settings
3. [x] AppModel：播放、佇列、自動換曲、無縫播放、斷點續播、刪除／丟垃圾桶、匯入、歌詞
4. [x] 畫面：側邊欄、曲目列表（虛擬捲動、多選、排序、欄寬、隱藏欄位、右鍵選單、拖到播放清單）、播放列、歌詞面板、
   演出者／專輯／最常播放、屬性與編輯、監控資料夾、快捷鍵說明、通知、拖放匯入、Mini Player、全域快捷鍵
5. [~] 打包（AppImage 腳本與 release workflow 已寫，還沒實際跑過）、CI、README／CLAUDE.md

## 驗證狀態

在真實視窗（X11，GPUI Kit driver 送輸入、`xwd` 擷取畫面）操作並看過結果的：

- 播放、暫停、上下首、自動換到下一首、進度列點擊 seek、隨機／循環切換、播放次數更新
- 歌詞面板（同步歌詞跟著播放置中）、Mini 模式縮放、語言切換
- 曲目列表：單選、Shift 範圍選取、鍵盤上下移動、排序、欄位選單、右鍵選單、Delete 移除、Shift+Delete 丟垃圾桶
  （含移除播放中的曲目後接著播下一首）、Ctrl+J 跳到播放中曲目
- 播放清單：新增、雙擊改名（Enter／Esc／失焦）、刪除確認、把曲目拖進側邊欄的播放清單
- 演出者、專輯牆、專輯詳情、屬性對話框與編輯存檔、監控資料夾對話框、快捷鍵說明
- 系統匣：以 D-Bus 呼叫 `Activate` 收起視窗（程式仍在、繼續播放）再叫回來

還沒有在真實視窗驗證的：

- 從檔案管理員拖放檔案匯入、掃描資料夾（系統的選資料夾對話框）——driver 送不出這兩種輸入
- 欄寬拖曳、播放清單內 Ctrl+Shift+↑↓ 重排、斷點續播（播放清單的「播放」鈕）
- 線上歌詞搜尋（會連外）、錯誤通知的樣子、資料夾監控事件（外部新增／刪除檔案）
- MPRIS（媒體鍵、桌面媒體小工具）、系統匣右鍵選單的各項目

## 與舊版不同的地方（決定與原因）

- 暫時只支援 Linux（舊版有 macOS／Windows，留在 `tauri` 分支與 v0.1.10）：系統匣（ksni）是 Linux 專用，`main.rs` 無條件呼叫它，其他平台目前編不過；打包也只有 AppImage。要補回來需要：系統匣呼叫加平台條件、CI 改三平台、補 macOS 與 Windows 的打包，並在那兩個平台實測。
- 介面設定（語言、排序、欄寬、欄位顯示）原本存在 WebView 的 localStorage，改存 `settings.json`，舊設定不會帶過來。
- Mini Player 不置頂：GPUI 沒有讓既有視窗置頂的 API，Wayland 也不允許一般視窗自行置頂。
- 進度列聚焦時的按鍵沿用舊版（方向鍵 5 秒、PageUp／PageDown 30 秒、Home／End），其餘滑桿行為是 GPUI Kit 的。
- 日誌輪替改成固定檔名 `lyra.old.log`（原本是 tauri-plugin-log 的帶時間戳檔名）。
- 文字排序用 ICU（`icu_collator`），規則同舊版的 `Intl.Collator`（忽略大小寫與重音、數字照數值比）；語言取自 `LC_ALL`／`LC_COLLATE`／`LANG`，舊版取自 WebView 的語言設定，兩者不同時順序會不同。
- 對話框開著時 Esc 與空白鍵歸對話框（Esc 關閉、空白鍵按下聚焦的按鈕），不會同時收起歌詞、離開 Mini 模式或播放／暫停（舊版兩邊都會觸發）；其餘全域快捷鍵照常。
- 收進系統匣是真的關掉視窗，叫回時重建：播放、佇列、所在頁面、Mini 模式都還在，搜尋文字、選取、捲動位置不保留。視窗大小會記住。
- 沒有系統匣可用時，關視窗就是結束程式（舊版一律隱藏）。

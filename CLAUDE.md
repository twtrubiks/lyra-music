# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## 專案概述

Lyra Music 是一個輕量級 Linux 桌面音樂播放器，全 Rust：介面用 **GPUI Kit 1**（`gpui-kit`，GPU 繪製、沒有 WebView），音訊播放使用 **rodio**（純 Rust，無需 FFmpeg/GStreamer）。資料儲存於 **SQLite**（rusqlite，WAL 模式）。音樂元資料透過 **lofty** 讀寫。

`main` 是 GPUI 版（0.2 起）；舊的 Tauri 2 + Svelte 5 版留在 `tauri` 分支（0.1.x）。移植的階段與決定記在 `Plans.md`。

## 常用指令

```bash
cargo run                           # 開發模式
cargo build --release               # 正式建置（target/release/lyra-music）
scripts/build-appimage.sh           # 打包 AppImage

cargo test                          # 單元測試＋整合測試
cargo test --test storage_test      # 單一測試檔案
cargo test --features audio-tests   # 包含音訊裝置測試
cargo fmt --check
cargo clippy -- -D warnings
```

**開發與測試一律用 `LYRA_DATA_DIR=<暫存目錄>`**，不要讓程式寫到 `~/.local/share/com.lyra.music/`（使用者真正的音樂庫）。

用腳本操作真實視窗（GPUI Kit driver，只在 debug build 生效）：

```bash
LYRA_DATA_DIR=/tmp/lyra-dev GPUI_KIT_DRIVER=stdin cargo run --features driver < script.txt
# 或 GPUI_KIT_DRIVER=socket:/tmp/lyra.sock 之後逐行送指令（click / key / type / find / windows / quit）
```

driver 的 `screenshot` 在 Linux 沒有實作（`render_to_image not implemented for this platform`）。要看畫面：用 `WAYLAND_DISPLAY=` 讓程式走 X11，再用 `xwd -id <視窗>` 擷取（`ffmpeg -i x.xwd x.png` 轉檔）。

## 架構

```text
ui/（畫面，綁視窗）  ──讀取／呼叫──  app.rs AppModel（狀態，不綁視窗）  ──  backend.rs Backend  ──  audio / storage / scanner / metadata
                                          ▲
                     背景執行緒 ── events.rs BackendEvent（經 channel）
```

- `main.rs` — 進入點：日誌、`Backend::start`、系統匣、`AppModel`、開視窗。`QuitMode::Explicit`：關視窗不結束程式（留在系統匣繼續播放）；系統匣註冊失敗時，關視窗就結束。系統匣的 Show／左鍵點擊在沒有視窗時重開一個。背景執行緒的事件經 `EventSink` → unbounded channel → 主執行緒的 task；`PlayerState` 事件帶產生當下的 `Instant`
- `app.rs` — `AppModel`（app 層 Entity）：音樂庫、播放清單、播放佇列、播放器鏡像、歌詞、Mini／歌詞面板開關、設定。播放指令直接同步呼叫 `Backend`（只拿很短的播放器鎖，天然保序）；**碰資料庫或磁碟的一律走 `AppModel::run`（背景執行緒做、結果回主執行緒）**。對外事件 `AppEvent`：`Notice`（要顯示給使用者）、`Progress`（250ms 的進度）、`TracksChanged`／`TracksRemoved`／`PlaylistTracksChanged`（各列表據此重抓或即時移除）。`Lang` 是存介面語言的 Global，`tr(cx, key)`／`trp(cx, key, params)` 翻譯
- `backend.rs` — `Backend`：介面能要求後端做的所有事（原本的 Tauri command）。碰檔案 I/O 的方法採短鎖模式：短鎖取資料 → 放鎖做檔案 I/O → 需要時再上鎖寫 DB（`get_track_lyrics`、`update_track_metadata` 為範例）。啟動播放器輪詢執行緒（250ms；**play_count 在此入帳**——完成偵測與 DB 寫入同執行緒同鎖，`AppModel` 僅透過 level-triggered 的 `completion_seq` 鏡像顯示）
- `events.rs` — `BackendEvent`：`PlayerState`、`LibraryChanged`、`TracksRemoved`、`WatcherError`、`Next`／`Previous`／`Play`（系統匣與媒體鍵；佇列在 `AppModel`，所以轉送而不是就地處理。`Play` 只在播放器沒有已載入的曲目時才送——佇列播完或載入失敗，`AudioPlayer::resume` 回傳 false——由 `AppModel` 重播目前曲目）、`ShowWindow`／`ToggleWindow`／`Quit`
- `ui/` — `mod.rs`（`MainView`：版面、全域快捷鍵、拖放匯入、通知、Mini 模式、圖示資源 `AppAssets`）、`sidebar.rs`、`track_page.rs`（音樂庫／播放清單／單一演出者／單一專輯／最常播放共用的曲目列表頁：`uniform_list` 虛擬捲動、多選、排序、欄寬與隱藏欄位、右鍵選單、拖到播放清單）、`browse.rs`（演出者、專輯牆）、`player_bar.rs`、`lyrics.rs`、`dialogs.rs`（快捷鍵、監控資料夾、屬性與編輯）、`theme.rs`（配色）
- `logic/` — 不依賴 GPUI 的純函式，各自帶單元測試：`playmode`、`queue`（播放佇列：換曲、隨機、移除、重排）、`selection`、`reorder`、`sorting`、`format`、`lrc`、`resume`（斷點續播與存檔節流）、`columns`、`keyboard`、`reveal`、`marquee`（正在播放文字的捲動）、`glide`（歌詞捲到中央的緩動）。**新邏輯優先寫在這裡**，`app.rs`／`ui/` 只做接線
- `i18n/` — `en.rs`／`zh_tw.rs` 兩份字典（key 相同）、`mod.rs`（偵測系統語言、插值、複數）。**使用者可見字串一律走 `tr`／`trp`，不可寫死**。`notify_critical` 第一個參數是 `action.*` 的 key。系統匣選單與 `AppError` 前綴不在 i18n 範圍內（維持英文）
- `settings.rs` — 介面設定（語言、排序、欄寬、欄位顯示）存資料目錄的 `settings.json`；讀不到或壞掉就用預設值
- `service/library.rs` — 匯入（鎖外解析、分塊短鎖插入）、批次移除／丟垃圾桶、`reconcile_folder`（啟動時由 `Backend::start` 在背景執行緒對每個已存的音樂庫資料夾呼叫：補匯入 App 關閉期間新增的檔案、移除檔案確定不存在的曲目；已在庫的檔案不重新解析，所以關閉期間改過標籤的檔案不會更新。**只在有把握時才移除**：資料夾不存在或裡面完全沒有音訊檔（當成磁碟沒掛載）、檔案只是無法存取，一律保留。掛載在音樂庫資料夾**裡面**的磁碟不特別處理：沒掛上時底下曲目會被當成已刪除而移除——刻意的取捨，否則刪掉演出者唯一的專輯、留下空資料夾時曲目清不掉）
- `storage/` — Repository 模式：`library_repo.rs`（Track CRUD）、`playlist_repo.rs`（Playlist CRUD）、`db.rs`（schema + migrations）
- `audio/player.rs` — rodio sink 封裝，支援無縫播放（pre-decode + 排入同一 sink）。rodio 的 `Player` 只能從佇列前端跳過、無法抽掉尾端，所以已排入的下一首以 `audio/cancellable.rs` 的 `Cancellable` 包裝：`queue_next` 再呼叫即替換、`clear_queued_next` 取消（被取消的來源輪到時立刻結束）。`AppModel` 在「下一首可能改變」時（刪除曲目、切換隨機／循環、從來源播放清單移除或重新排序、seek）必須呼叫 `requeue_next`／`queue_next` 重新同步，否則舊的下一首照播
- `scanner/` — `folder_scanner.rs`（walkdir 掃描）、`watcher.rs`（notify 即時監控；事件經 2 秒 debounce 合批（持續事件流下批次最長累積 10 秒就強制處理），notify 回報的錯誤與事件佇列溢位（inotify 以帶 rescan 旗標的一般事件回報，不是 `Err`）以 `WatcherError` 事件通知（60 秒限流）；啟動時最近一筆錯誤另存於 `PendingWatcherError`，`AppModel::new` 以 `take_watcher_error` 取一次。一批至多發一次 `LibraryChanged`，`AppModel` 全量重抓並同步播放佇列與目前曲目的 `file_path`（改名後 Next／無縫預載才不用舊路徑），各列表頁收到 `TracksChanged` 重載；刪除走 `TracksRemoved` 帶 track ids，`AppModel` 集中清理佇列與播放清單。匯入先去重同檔重複事件後重用 `import_audio_files`，不持 DB 鎖做檔案 I/O。刻意不做增量 payload）
- `metadata/` — `reader.rs`（lofty 讀取；含歌詞：sidecar `.lrc` 優先、fallback 內嵌標籤）、`writer.rs`（標籤寫入）、`lyrics_online.rs`（LRCLIB 線上歌詞查詢，僅使用者手動觸發；兩段式：`/api/get` 精確匹配優先——duration 容差僅 ±2 秒，重轉檔/尾端靜音必漏——404 後 fallback `/api/search`，title 正規化後須完全相等（排除 medley），artist 採雙向包含比對——接受「Jay Chou 周杰倫」式裝飾異寫（部分曲目在 LRCLIB 上只有這種寫法），拒絕不同歌手，兩側須非空（`contains("")` 恆真）——並在 ±15 秒內取時長最接近本地檔者（更遠視為不同版本，寧可回報找不到）；同步歌詞以 `create_new` 快取為 sidecar，不覆蓋既有檔）
- `models/` — Serde 結構體：Track、Playlist、PlayerState、ArtistSummary、AlbumSummary、WatchedFolder、TrackDetails、ImportResult、FailedFile
- `error.rs` — `AppError` 列舉（thiserror）
- `lock.rs` — `LockRecover::lock_recover()`：上鎖並在鎖中毒（持鎖的執行緒 panic）時復原、清除中毒旗標、記一筆 error。**App 內的 `Mutex` 一律用 `lock_recover()`，不要用 `lock()`**——否則一次 panic 就讓播放器或資料庫整個不能用，直到重開 App
- `logging.rs` — 診斷日誌：`log::error!`／`warn!`／`info!` 同時寫 stderr 與資料目錄的 `logs/lyra.log`（上限 1 MB，寫滿改名為 `lyra.old.log` 並只留這一個，UTC 時間戳）；相依套件的訊息只收 warn 以上。另有 panic hook 寫入日誌，日誌檔開不了時退回只寫 stderr（不擋啟動）。打包後沒有終端機，**要回報問題一律用 `log::` 巨集，不要用 `eprintln!`**
- `tray.rs` — 系統匣（ksni，StatusNotifierItem）；`media_controls.rs` — MPRIS（souvlaki）；`paths.rs` — 資料目錄（`LYRA_DATA_DIR` 優先）

### GPUI 上要注意的事

- 鍵盤事件只會送到「有焦點的元素」的祖先鏈。`MainView::render` 在沒有任何焦點時把焦點放回自己，全域快捷鍵才收得到；**不要在別處搶焦點**（曾因為切換檢視時搶焦點，讓播放清單改名的輸入框拿不到焦點）
- 輸入框把 Escape 綁成 action：要在外層攔 Escape 得用 `.on_action(|_: &Escape, …|)`，`on_key_down` 收不到
- 全域快捷鍵在輸入框聚焦時不處理（`window.has_focused_input(cx)`）；對話框開著時焦點在對話框裡，按鍵不會到 `MainView`
- 預設資源只含約一百個圖示；播放器另外用到的列在 `ui/mod.rs` 的 `icon_assets!`，**新用到的 Lucide 圖示要加進那個清單**，否則畫面上是空的
- 進度每 250ms 來一次：只發 `AppEvent::Progress`（播放列與歌詞面板訂閱），不 `cx.notify()` 整個 model，避免所有畫面跟著重繪
- 背景執行緒送來的 `PlayerState` 可能在手動換曲之前產生：`AppModel` 以事件的時間戳對 `last_manual_change` 丟掉過期快照的換曲判斷，否則佇列會被拉回上一首
- GPUI 沒有讓既有視窗置頂的 API、Wayland 也不允許：Mini Player 只縮小視窗，不置頂

## 關鍵慣例

### Rust

- **Clippy pedantic** 強制啟用（`-D warnings`），`unsafe_code` 禁用
- `unwrap_used` = warn、`clone_on_ref_ptr` = warn
- rustfmt：`max_width = 100`、`use_field_init_shorthand = true`
- MSRV：1.100（edition 2024）

### 版本

版本號只在 `Cargo.toml`。Release CI 會驗證它與 git tag 是否吻合。

## 開發原則

- 簡單方案優先，不要 over-engineer
- README 不要用過多 emoji 和行銷語調，保持開發者風格

### 可逆性與回滾優先

- 保持變更易於還原（小範圍、小型 commit、清晰的影響範圍）
- 對於有風險的變更，在合併前定義回滾路徑
- 避免阻礙安全回滾的混合巨型補丁
- 優先選擇確定性行為而非聰明的捷徑
- 如果不確定，留下帶有驗證脈絡的具體 TODO，而非隱藏的猜測

### 反模式（禁止事項）

- 不要為了小便利而新增重量級相依
- 不要靜默弱化安全策略或存取約束
- 不要「以防萬一」地新增推測性的設定/功能旗標
- 不要將大量純格式化變更與功能變更混合
- 不要「順便」修改無關模組
- 不要在沒有明確說明的情況下繞過失敗的檢查
- 不要在重構 commit 中隱藏改變行為的副作用
- 不要在測試資料、範例、文件或 commit 中包含個人身分或敏感資訊
- 除非維護者明確要求，否則不要嘗試儲存庫品牌重塑/身分替換
- 除非維護者明確要求，否則不要引入新的平台面（例如 `web` 應用、儀表板、UI 入口）

## 已知問題

- **lofty**：含非數字 ASCII 字元的 timestamp（如 `H17.10.26`）在預設的 `BestAttempt` 解析模式下會讓整個檔案讀取失敗。`metadata/reader.rs` 與 `writer.rs` 因此統一使用 `ParsingMode::Relaxed`（共用 `read_tagged_file`；壞的 timestamp frame 會被跳過，其餘標籤保留）。取捨：編輯標籤存檔時壞 frame 會被移除——比起這類檔案永遠無法編輯標籤，這是較好的行為。
- **watcher 與搬移/改名**：同檔案系統的搬移/改名要配成 `RenameMode::Both` 事件才會由 `watcher.rs` 的 `apply_rename_events` 直接 UPDATE `file_path`（保留 play_count 與播放清單歸屬）。Linux 的 inotify 後端自己以 rename cookie 配對，且所有 rename 事件都帶 tracker；無 tracker 的 `From`／`To` 相鄰事件（其他平台的後端）由 `pair_split_renames` 配成 Both——帶 tracker 的 From/To 是 inotify 真正落單的一半（移出／移入監控樹），不可配對。目錄改名以前綴 UPDATE 子曲目（inotify 不發子檔案事件），前綴用 `MAIN_SEPARATOR_STR` 而非寫死 `/`。跨檔案系統搬移（copy+delete，無 cookie）同樣是 delete + re-import，歷史不保留。資料夾整個搬進／搬出監控樹只有資料夾本身的一個事件（沒有子檔案事件）：搬進（`Create`／`Name` 且現為目錄）由 `scan_new_dirs` 掃描匯入，搬出或刪除（路徑已不存在）以前綴刪除子曲目；樹內改名沒有任何子曲目在庫時也改為掃描。`path_state` 區分「不存在」與「無法存取」（權限、I/O 錯誤），後者一律不動資料列；notify 把卸載回報成每個監控目錄的 `Remove`（info 為 `unmount`），該批次中這些路徑底下的移除全部略過。垃圾桶在監控樹內時（來源是掛載點根目錄：`.Trash-<uid>`／`.Trash`；或家目錄：`.local/share/Trash`），`folder_scanner::is_in_trash` 的路徑不掃描、不匯入，搬進垃圾桶的改名視為刪除；修正前已匯入的垃圾桶路徑曲目由啟動時的 `reconcile_folder` 移除。
- **掃描 symlink 去重的範圍**：`folder_scanner.rs` 以 canonical path 記錄已走訪目錄並 `skip_current_dir()`，但 `visited_dirs` 只活在單次 `scan_folder` 內。同一目錄在**同一次掃描**裡經實體路徑與 symlink 各被走到時只匯入一次，保留的是檔案系統先列舉到的那條路徑（不保證是實體路徑）；若使用者把實體資料夾和指向它的 symlink 分別加成兩個音樂庫來源，仍會以兩個 `file_path` 各匯入一筆（DB 以路徑字串去重，不 canonicalize）。修正前已重複匯入的曲目不會自動清理。
- **lofty 歌詞 ItemKey**：ID3 的 USLT frame 對映到 `ItemKey::UnsyncLyrics`，不是 `ItemKey::Lyrics`（後者對映 Vorbis `LYRICS`/MP4 `©lyr`）。`read_lyrics` 兩個都查才同時支援 MP3 與 FLAC。sidecar `.lrc` 僅支援 UTF-8，非 UTF-8（GBK/Big5 常見）會跳過並 fallback 內嵌標籤，不會顯示亂碼。
- **lofty 錯誤訊息**：0.25 起 `FileParseError`／`FileEncodingError` 的 `Display` 只有 `failed to parse file`／`failed to write to file`，真正原因（找不到檔案、權限不足）在 `source()` 鏈裡。會顯示給使用者或寫進日誌的 lofty 錯誤一律用 `metadata/reader.rs` 的 `error_chain` 格式化，不要直接 `{e}`／`to_string()`。
- **線上歌詞 HTTP client 選型**：用 ureq 3（rustls + webpki-roots，不需系統 openssl-dev），不用 reqwest。ureq 的 blocking API 與「`Backend` 方法全是同步、由 `AppModel::run` 丟到背景執行緒」的既有模式一致；reqwest 的 `native-tls` 還需要系統 openssl-dev。目前 `Cargo.lock` 的 rustls 會帶進 aws-lc-rs（經 aws-lc-sys 編譯 C 程式碼）。
- **音訊裝置開啟時的 ALSA 訊息**：在 PipeWire 的 ALSA 相容層上，啟動時 stderr 會出現數十行 `audio stream error: ALSA function 'snd_pcm_avail_delay' failed`（rodio 的預設錯誤回呼直接印出，不經 `log`）。只在開啟裝置時出現，播放正常。

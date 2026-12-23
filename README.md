# SourceDock

同時管理很多 git repo 的 Windows 桌面程式。

- 一次 fetch 或 pull 多個 repo，彼此同時進行；每個 repo 顯示耗時和結果，失敗時顯示 git 的錯誤訊息。
- 同一個資料夾的 repo 自動排成一組，可以摺疊、改名、整組勾選。
- 點選 repo 會顯示所有分支的線圖。
- 每個 repo 可以指定自己的 SSH 鑰匙。
- 暫存、提交、推送、clone。

## 使用條件

- Windows 10 或 11（在 Windows 11 上測試）
- git 2.27 以上（以 2.49 測試）。使用電腦上安裝的 git，可在「設定」指定位置。

## 開發

需要 Rust、Node.js、pnpm，以及 Visual Studio Build Tools 的 C++ 工具和 Windows SDK。

```sh
pnpm install
pnpm tauri dev                # 開發模式，改介面會立即更新
pnpm tauri build --no-bundle  # 產生 src-tauri/target/release/sourcedock.exe
```

測試會在暫存資料夾建立 repo，用電腦上的 git 實際執行：

```sh
cd src-tauri
cargo test -p sourcedock-core
```

| 位置 | 內容 |
|---|---|
| `src/` | 介面（React + TypeScript） |
| `src-tauri/src/main.rs` | 視窗，以及介面可以呼叫的指令 |
| `src-tauri/core/` | 執行 git、解析狀態、線圖排版、鑰匙、設定檔；不依賴 Tauri |

## 運作方式

**Fetch**：執行 `git fetch`，只下載遠端的新 commit，不改變本機的分支和檔案。

**Pull**：先執行 `git fetch`，再用 `git merge --ff-only` 把目前的分支前進到上游分支。以下情況會拒絕並保留原狀：

- 本機和遠端各有對方沒有的 commit。
- 會蓋掉本機檔案，包括未提交的修改和被 `.gitignore` 忽略的檔案。`git pull` 會直接蓋掉後者，所以這裡不用它。

兩者最多 8 個 repo 同時進行，submodule 不會一起更新。

**線圖**：顯示所有本機分支、遠端分支和標籤的 commit，先讀最新的 1000 個，可以再往前載入。遠端的部分以上次 fetch 或 pull 時為準。讀過的線圖會留在記憶體裡，再點同一個 repo 時立刻顯示，同時在背景重讀；fetch 和 pull 完成後也會先在背景讀好。關閉程式後不保留。

**推送**：只推送畫面上的分支，到畫面上那個遠端的同名分支；`push.default`、`remote.pushDefault` 等設定不影響。

**SSH 鑰匙**：只記錄鑰匙檔的位置，不讀取內容。

- 指定鑰匙會寫入該 repo 的 `core.sshCommand`，所以在終端機執行 git 時也會用同一把。例外是環境變數 `GIT_SSH_COMMAND`：設定後，終端機的 git 會優先用它。
- 寫入的指令不讀取 `~/.ssh/config`（`ssh -F none`）。設定檔如果替同一個主機指定了別把鑰匙，ssh 也會送出那一把，可能登入到錯的帳號。
- 指定鑰匙時，會把設定檔裡連線需要的設定（別名對應的主機、連接埠、代理等）一起寫入，只用在該主機。之後若修改 `~/.ssh/config`，或把 remote 改成另一個別名，請重新指定一次鑰匙。
- 手動寫的 `core.sshCommand` 會顯示為「自訂」。
- SourceDock 無法詢問是否信任新的主機，請先在終端機連線一次。
- SourceDock 也無法詢問鑰匙的密碼。有密碼的鑰匙要先載入 ssh-agent，而且 SourceDock 要能連到它：在 Git Bash 執行 `eval "$(ssh-agent)"` 和 `ssh-add 鑰匙檔`，再從同一個視窗啟動 SourceDock。

**設定檔**：`%APPDATA%\io.github.xuexiahanmei.sourcedock\config.json`。測試時可用環境變數 `SOURCEDOCK_CONFIG_DIR` 換到別的資料夾。

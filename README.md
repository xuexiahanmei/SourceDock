# SourceDock

同時管理很多 git repo 的 Windows 桌面程式。

- 一次 fetch 或 pull 多個 repo，彼此同時進行；每個 repo 顯示耗時和結果，失敗時顯示 git 的錯誤訊息。
- 同一個資料夾的 repo 自動排成一組，可以摺疊、改名、整組勾選。
- 點選 repo 會顯示所有分支的線圖。
- 切換分支、merge、rebase，以及處理衝突。
- 每個 repo 可以指定自己的 SSH 鑰匙。
- 暫存、提交、推送、clone。

## 使用條件

- Windows 10 或 11（在 Windows 11 上測試）
- git 2.38 以上（以 2.49 測試）。使用電腦上安裝的 git，可在「設定」指定位置。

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

**線圖**：顯示所有本機分支、遠端分支和標籤的 commit，先讀最新的 1000 個，可以再往前載入。遠端的部分以上次 fetch 或 pull 時為準。讀過的線圖會留在記憶體裡，再點同一個 repo 時立刻顯示，同時在背景重讀；fetch 和 pull 完成後也會先在背景讀好。關閉程式後不保留。點分支的標籤，可以切換到它、把它 merge 進來，或 rebase 到它後面。

**切換分支**：切換到本機分支，從遠端分支建立同名的本機分支，或從目前的分支開新分支。未提交的修改會一起帶過去。

**Merge 和 Rebase**：選好分支後，會先說明結果，例如合併幾個 commit、會不會產生 merge commit、有沒有已經推送過的 commit，確認後才執行。Rebase 時，未提交的修改會先收起來，結束後放回來；merge commit 不會保留。

SourceDock 不做強制推送。Rebase 已經推送過的 commit 之後，要在終端機執行 `git push --force-with-lease`。

**保護本機檔案**：切換分支、merge 和 rebase 之前，會先算出 git 將改動哪些檔案。以下情況會拒絕並保留原狀，並列出是哪些檔案：

- 會蓋掉或刪除沒有受 git 管理的檔案，包括被 `.gitignore` 忽略的檔案。git 在 merge 和 rebase 時不保護後者。
- 要改動的檔案，或會有衝突的檔案，有未提交的修改。
- 要改動的檔案正被其他程式使用。git 會跳過這種檔案，留下只更新一半的結果。
- 有已暫存的修改。只需要把分支往前移的 merge 例外；切換分支時，只看要改動的檔案。
- 要改動的檔案設定了 `assume-unchanged` 或 `skip-worktree`，git 看不出裡面有沒有修改。Rebase 和會產生 commit 的 merge 可能還原所有設定了 `assume-unchanged` 的檔案，所以只要有這種檔案就會拒絕。

git 仍然可能中途失敗，例如檔案的路徑太長。這時 SourceDock 會把未提交的修改放回來；放不回來的會留在 stash，並說明怎麼取回。只更新到一半的檔案也會列出來。Rebase 中途失敗時（不是因為衝突停下來），會自動回到開始之前的樣子；如果你已經解決過衝突，就由你按「放棄」。如果只是 commit 建立不起來，例如簽章沒有完成，排除問題後可以按「繼續」。

**衝突**：merge 或 rebase 因為衝突停下來時，可以在編輯器改好檔案再標記為已解決，或直接用其中一邊的版本，然後按「繼續」；也可以放棄，回到開始之前的樣子。Rebase 還可以跳過目前的 commit。以下檔案不能標記為已解決：

- 還有衝突標記（`<<<<<<<` 和 `>>>>>>>`）的檔案。
- git 無法合併、也還沒有人改過的檔案，例如圖片。這時檔案裡只有其中一邊的內容，而且看不出來。
- submodule。請選其中一邊的版本。

在終端機開始的 merge 和 rebase，也可以在 SourceDock 接著處理。以下的 rebase 例外，只能在這裡解決衝突或放棄，要回終端機繼續：

- 要修改提交訊息的，例如 `reword`、`squash`。
- 會重做 merge commit（`--rebase-merges`），或指定了合併方法（`-s`、`-X`）的。

**推送**：只推送畫面上的分支，到畫面上那個遠端的同名分支；`push.default`、`remote.pushDefault` 等設定不影響。

**SSH 鑰匙**：只記錄鑰匙檔的位置，不讀取內容。

- 指定鑰匙會寫入該 repo 的 `core.sshCommand`，所以在終端機執行 git 時也會用同一把。例外是環境變數 `GIT_SSH_COMMAND`：設定後，終端機的 git 會優先用它。
- 寫入的指令不讀取 `~/.ssh/config`（`ssh -F none`）。設定檔如果替同一個主機指定了別把鑰匙，ssh 也會送出那一把，可能登入到錯的帳號。
- 指定鑰匙時，會把設定檔裡連線需要的設定（別名對應的主機、連接埠、代理等）一起寫入，只用在該主機。之後若修改 `~/.ssh/config`，或把 remote 改成另一個別名，請重新指定一次鑰匙。
- 手動寫的 `core.sshCommand` 會顯示為「自訂」。
- SourceDock 無法詢問是否信任新的主機，請先在終端機連線一次。
- SourceDock 也無法詢問鑰匙的密碼。有密碼的鑰匙要先載入 ssh-agent，而且 SourceDock 要能連到它：在 Git Bash 執行 `eval "$(ssh-agent)"` 和 `ssh-add 鑰匙檔`，再從同一個視窗啟動 SourceDock。

**設定檔**：`%APPDATA%\io.github.xuexiahanmei.sourcedock\config.json`。測試時可用環境變數 `SOURCEDOCK_CONFIG_DIR` 換到別的資料夾。

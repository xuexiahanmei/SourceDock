# SourceDock 需求

建立日期：2026-12-22

## 目的

用 Rust 寫一個比 SourceTree 更快、更方便的 git 工具。

## 要解決的問題

1. **多把 SSH 鑰匙不好管理**：SourceTree 目前無法方便地同時管理多個帳號的鑰匙。
2. **更版等待太久**：更版時要拉很多 repo 的最新內容。

## 已決定

| 項目 | 決定 |
|---|---|
| 語言 | Rust |
| git 的使用方式 | 呼叫系統上的 `git` 指令，不使用 `git2`、`gix`，也不打包 `git.exe` |
| 介面 | 視窗版 |
| GUI 框架 | Tauri 2，前端用 React + TypeScript（2026-12-22 決定） |
| Fetch 和 Pull | 原本的「更新」分成兩個按鈕（2026-12-23）：Fetch 只執行 `git fetch`；Pull 是原本的「更新」，做法不變 |
| 群組 | 同一個上層資料夾的 repo 為一組，可摺疊、改名、整組勾選（2026-12-23） |
| 線圖 | 點選 repo 時顯示所有分支的線圖；暫存和提交移到旁邊的「變更」分頁（2026-12-23） |
| 分支操作 | 切換分支、merge、rebase、處理衝突（2026-12-24 依需求加入）；做法見「分支、merge、rebase」 |
| Pull 的方式 | 等同 `git pull --ff-only`，不自動合併（2026-12-22 決定）；實際執行 `git fetch` 和 `git merge --ff-only`，原因見「實作注意事項」 |
| 發布 | 先自用，名稱維持 SourceDock（2026-12-22 決定） |

## 功能需求

### 多 repo 同時更新
- 多個 repo 平行更新。
- 每個 repo 顯示耗時與成功或失敗，失敗時顯示 git 的錯誤訊息。
- 一個 repo 失敗不影響其他 repo。

### 鑰匙管理
- 每個 repo 可指定使用哪一把 SSH 鑰匙。
- 做法：寫入該 repo 的 `core.sshCommand`，並加上 `-o IdentitiesOnly=yes`，避免用到別把鑰匙。
- 用 `-o IdentityFile=` 指定鑰匙，不用 `-i`：鑰匙檔不存在時，`-i` 只給警告並改用預設鑰匙，可能登入到錯的帳號。
- 一律用 `ssh -F none` 略過 SSH 設定檔。實測只加 `IdentitiesOnly=yes` 時，ssh 仍會送出設定檔替該主機指定的鑰匙（例如 `github-xue` 這種別名）；ssh-agent 裡有那把鑰匙時還會先送它。
- 連線需要的設定（連接埠、代理、演算法等）從 `ssh -G` 讀出，和預設值不同的才寫入。Git for Windows 內建的設定檔也有 Azure DevOps 需要的演算法，不能漏掉。
- 這些設定只套用在各自的主機。如果對所有主機生效，之後改了 remote，git 會顯示推送到新主機，實際卻可能連到舊主機。
- 網址裡有連接埠時，以網址為準。git 用 `-p` 傳入它，但 ssh 只認最先出現的值，寫在前面的 `-o Port=` 會蓋過它，所以這時不能加。
- 不是由 SourceDock 寫入的 `core.sshCommand` 顯示為「自訂」，因為不保證只用一把鑰匙。
- 工具只記錄鑰匙的路徑，不讀取、不複製鑰匙內容。

### 第一版範圍
- repo 清單
- clone
- status
- stage
- commit
- pull
- push

第一版原本不做 commit 線圖和衝突處理；依需求在 2026-12-23 和 2026-12-24 加入。

### 分支、merge、rebase（2026-12-24）
- 切換分支：本機分支、遠端分支（建立同名的本機分支並設定上游）、從目前的分支開新分支。
- Merge 和 Rebase 先顯示結果再執行：各有幾個 commit、會不會產生 merge commit、幾個已經推送過、幾個的修改對方已經有了。
- 停在衝突時，表格和面板都顯示「還沒完成」，可以繼續、放棄、跳過（只有 rebase 停在還沒套用的 commit 時）。每個檔案可以標記為已解決，或用其中一邊的版本；使用者改過的檔案會先問。
- Rebase 中途失敗時（不是因為衝突停下來），自動回到原本的樣子。回不去時，或使用者已經解決過衝突時，只能放棄，不能繼續，否則 git 會漏掉那個 commit。
- 只是沒辦法建立 commit（例如簽章沒有完成、hook 失敗），或最後移動分支時失敗，則停在那裡，排除問題後可以繼續。
- 在終端機開始的 rebase，如果要修改提交訊息、重做 merge commit（`-r`）或指定了合併方法（`-s`、`-X`），在這裡只能解決衝突或放棄，要回終端機繼續。前者需要編輯器；後兩者沒辦法事先算出會寫入哪些檔案，失敗時 git 也可能漏掉 commit 卻不說。
- Rebase 不保留 merge commit，即使使用者設定了 `rebase.rebaseMerges`。確認視窗會說明。
- 原則和 Pull 一樣：寧可拒絕，也不丟掉未提交或被忽略的檔案。git 自己的保護不夠（見「實作注意事項」），所以分兩層：
  1. 執行前算出 git 會寫入的所有檔案，逐一檢查，有問題就不執行。
  2. git 還是失敗時，把未提交的修改放回來；放不回來的留在 stash，並告訴使用者。
- 分支一律用全名（`refs/heads/x`）傳給 git，因為標籤可能同名。
- 繼續、放棄、跳過之前，確認 repo 的狀態還是畫面上的那一步，因為使用者可能剛在終端機做了下一步。
- 已知限制：
  - 切換、merge、rebase 都不更新 submodule 的資料夾，和 Pull 一樣。
  - 遠端名稱有斜線時（例如 `team/server`），從 `team/server/feature` 建立的本機分支會叫 `server/feature`。畫面會先顯示這個名稱。
  - 任何一邊改過資料夾名稱時，rebase 的檢查會把新舊兩個位置都算進去，所以可能擋下其實沒問題的 rebase（少見）。
  - 用 junction 取代受 git 管理的連結時，會改到它的操作一律拒絕。連結指向絕對路徑時也一樣，因為分辨不出兩者。
  - 設定了 `merge.directoryRenames=true`（不是預設值），而且自己的 commit 連續三次以上改同一個資料夾的名稱時，rebase 的檢查會漏掉中間的位置。
  - 其他程式用「可以同時讀取和刪除，但不能寫入」的方式開啟檔案時，git 其實換得掉它，但檢查會拒絕。沒有發現常見的編輯器這樣做。
  - 有檔案擋住時，git 會把那一步放回清單。如果使用者這時在終端機用 `git rebase --edit-todo` 刪掉那一步，看起來就和中途失敗一樣，所以在這裡只能放棄；在終端機可以繼續。
  - 沒有提交訊息的 commit 有衝突時，在這裡只能跳過或放棄，因為 git 要求輸入訊息。
  - Pull 沒有檢查檔案是否正被其他程式使用。這時 git 會失敗，分支不變，但檔案可能只更新了一半。
- 還不能做，依優先順序：
  1. Stash。
  2. 強制推送 `git push --force-with-lease`。風險高，要先決定怎麼確認。
  3. 點 commit 或檔案看修改內容。
  4. 刪除分支、cherry-pick、一次切換多個 repo 的分支。

### 線圖
- 用 `git log --date-order` 讀取所有本機分支、遠端分支、標籤和 HEAD。
- 排版在 Rust（`core/src/graph.rs`），有單元測試；介面只負責畫。每條線在兩端之間固定待在同一欄，所以不會穿過別的 commit。
- 先讀 1000 個 commit，可以再往前載入；畫面只畫看得到的部分。
- 讀過的線圖留在記憶體，再點同一個 repo 時立刻顯示，同時在背景重讀。Fetch 或 Pull 完成後，也會先在背景讀好每個 repo 的線圖（2026-12-23）。不存到硬碟，關閉程式後不保留。
- 點分支的標籤可以切換、merge、rebase（2026-12-24）。
- 還不能做：點 commit 看修改內容。

## 實作注意事項

- 解析機器格式的輸出，例如 `git status --porcelain=v2 -z`。
- 設定 `GIT_TERMINAL_PROMPT=0`，避免卡在等待輸入。
- Windows 啟動子程序時加上 `CREATE_NO_WINDOW`，避免閃黑窗。
- git 指令在背景執行緒執行，畫面不可卡住。
- git 執行檔路徑做成可設定。
- Pull 分成 `git fetch` 和 `git merge` 兩步，不用 `git pull`：
  - `git pull` 會直接蓋掉被 `.gitignore` 忽略的本機檔案（例如本機設定檔），而且不接受 `--no-overwrite-ignore`。
  - 要加 `--no-autostash`。使用者開啟 autostash 時，更新會把衝突標記寫進未提交的檔案，卻回報成功。
  - 要合併的 commit 從 `FETCH_HEAD` 讀取，而且名稱要和分支設定的上游（`branch.<名稱>.merge`）完全相同，因為其他程式同時抓取時也會寫入這個檔案。
  - 不用 `@{upstream}`：上游分支被刪除時會說「已是最新」；只抓單一分支的 clone 可能沒有它；遠端有只差大小寫的分支（例如 `dev` 和 `Dev`）時，在 Windows 上可能指到另一個。
  - 還沒有任何 commit 時改用 `git checkout -b`，因為這時 `git merge` 仍會蓋掉被忽略的檔案。不能用 `-B`：使用者如果在抓取期間提交了第一個 commit，`-B` 會把它丟掉。
  - 沒有新內容時不必執行 merge，比 `git pull` 快。
- 分支操作，git 會丟掉東西的情況（以 git 2.49 實測）：
  - 真正的 merge 和 rebase 不理會 `--no-overwrite-ignore`，會直接蓋掉被忽略的檔案。Rebase 還會重寫並刪除「自己的 commit 加入過、後來不再追蹤」的檔案。
  - 會產生 commit 的 merge 如果失敗或被 git 拒絕，git 會先還原所有未提交的修改，再放回來。放不回來時什麼都不說，stash 清單裡也沒有。原因可能是檔案正被使用，或有檔案永遠被當成已修改（換行格式和 `.gitattributes` 不一致）。
  - 上面的還原，以及 `git rebase --autostash`、`--skip`、`--abort`，會刪除「取代了原本檔案的新資料夾」和裡面的檔案，也會跟著 junction 動到 repo 外面的檔案。
  - `git rebase --autostash` 開始時就失敗的話，修改可能只留在 `.git/rebase-merge/autostash`，而且會擋住之後的 rebase。`git rebase --quit` 會把它移到 stash 清單。
  - `git rebase --autostash` 遇到兩邊都改過的檔案時，會留下衝突標記，卻回報成功，所以這種情況事先拒絕。
  - 檔案有衝突、但 git 留著目前分支的版本時，不管它有沒有未提交的修改，merge 都會開始；之後 `git merge --abort` 會把修改還原掉。這包括一邊改一邊刪除、改名後對方刪除、兩邊改成不同名稱、二進位檔，以及設定了 `-merge` 屬性的檔案。
  - 兩邊把同一個檔案改成不同名稱時，舊名稱也算有衝突。如果那個位置有使用者自己的檔案，放棄、跳過和 `git rm` 會刪除它，`git add` 會提交它。
  - git 把 junction 當成一般資料夾。使用者用 junction 取代受管理的連結時，rebase 和 `git reset` 會刪除 junction 指向的檔案。
  - Rebase 還沒套用第一個 commit 就失敗時（例如 Git LFS 的伺服器連不上、檔案路徑太長），會停在原本的分支並留下 `.git/rebase-merge`。這時 `git rebase --continue` 會回報「Successfully rebased」，但分支完全沒有動。使用者在終端機編輯步驟清單時，也是同樣的狀態。用「有 `rebase-merge`，但沒有 `msgnum`」判斷。
  - Rebase 在後面的步驟失敗時（例如 Git LFS 的伺服器連不上，或 git 被強制結束），git 已經把那個 commit 從清單上劃掉，所以 `git rebase --continue` 會不聲不響地漏掉它，還回報成功。判斷方式：`done` 的最後一行不是 `exec` 或 `break`、沒有 `message` 檔，而且沒有以下兩種情況：
    - 那一步還在 `git-rebase-todo` 裡。有些錯誤（例如有檔案擋住）會讓 git 把它放回清單，這時可以繼續。
    - 那個 commit 是 `rewritten-list` 的最後一個。這表示 commit 都做好了，只是最後移動分支時失敗，也可以繼續。
  - Rebase 已經改好檔案，卻沒辦法建立 commit 時（簽章失敗、`prepare-commit-msg` 失敗），git 會把那一步放回清單，但留著已暫存的修改。之後 `git rebase --continue` 一定失敗（`you have staged changes`）。這時有 `CHERRY_PICK_HEAD` 而沒有 `message`，所以先用 `git commit --no-edit --no-verify` 補上那個 commit（作者和訊息都不變），再繼續；git 做到那一步時會發現沒有東西要改，自動略過。
  - Rebase 的步驟如果由另一個 git 程式執行（`-s resolve`，或用 `-X` 重做 merge commit），那個程式中途失敗時，git 仍然寫下 `message`，看起來和衝突一樣，繼續就會漏掉那個 commit。所以這種 rebase 不能在這裡繼續。
  - Rebase 停下來時，使用者可以用 `git checkout` 換到別的分支。這時 `git rebase --continue` 會把 commit 接到那個分支上，所以 HEAD 在分支上時拒絕繼續和跳過。
  - 檔案正被其他程式使用時，git 會跳過它、繼續更新其他檔案；`git switch` 還會回報成功（結束代碼 0，只印出 `error: unable to unlink`）。
  - `git merge --abort` 會丟掉所有已暫存的修改，包括和 merge 無關的，所以先取消暫存無關的檔案。
  - `git rebase --skip` 和 `--abort` 會丟掉停下來之後對檔案做的所有修改，包括和衝突無關的，所以確認視窗要說清楚。
  - `submodule.recurse=true` 時，切換和放棄 merge 會還原 submodule 裡未提交的修改，所以固定關掉。
  - 設定了 `assume-unchanged` 的檔案，git 以為沒有修改；失敗的 merge 和 `git rebase --skip`、`--abort` 會還原它。
- 分支操作，算出 git 會寫入哪些檔案：
  - 切換：`git diff HEAD <分支>`。
  - Merge：`git merge-tree --write-tree` 的結果和 HEAD 比較，這樣也包括改過名稱的資料夾；需要 git 2.38。有衝突的檔案也要算進去，因為結果裡可能就是 HEAD 的版本，比較不出來。
  - Rebase：到對方分支的差異、自己每個 commit 改過的檔案、最後的結果，三者合起來。`git log` 要加 `--root`，否則 `log.showRoot=false` 時不會列出第一個 commit 的檔案。任何一邊改過資料夾名稱時，git 會把另一邊在舊資料夾做的修改移到新資料夾，所以兩個位置都算。
  - 繼續和跳過 rebase：從 `git-rebase-todo` 讀取還沒做的步驟，因為在終端機開始的 rebase 可以加入任何 commit。`pick`、`edit`、`fixup` 看那個 commit 改過的檔案。清單裡有 `reset` 或 `merge` 時（重做 merge commit）拒絕，因為 git 會回到舊的 commit，那時受管理的檔案，現在可能是被忽略的本機檔案；試過算出這些步驟會寫入什麼，但漏掉了好幾種情況。沒有清單時（`rebase.backend=apply`），看開始前的分支有而 HEAD 沒有的 commit。
  - 開始時收起來的修改（autostash），結束時會放回來，所以那些檔案也要檢查。
  - 會還原所有未提交修改的指令，也要檢查那些檔案。
  - 比對檔名不分大小寫，因為在 Windows 上是同一個檔案。
  - 檔案是否正被使用：用刪除和寫入的權限開啟看看。只用刪除的權限時，看不出正在執行的程式。
- 分支操作，失敗後放回修改：會產生 commit 的 merge 執行前，先用 `git stash create` 留一份。放回時用 `git restore --source=<stash>` 逐一處理，不用 `git stash apply`，因為有檔案永遠被當成已修改時，後者會整個拒絕。之後又改過的檔案不蓋掉，整份留在 stash。
- 分支操作，其他（以 git 2.49 實測）：
  - `branch.<名稱>.mergeOptions` 設成 `--squash` 時，`git merge` 會回報成功卻沒有合併；設成 `-s ours` 時，會丟掉對方的所有修改。所以固定用 `--config-env` 把它設成空的；不用 `-c`，因為分支名稱裡有 `=` 時，git 會切在錯的地方。`pull.twohead` 也能換掉合併的方式，連 rebase 都會用到：設成 `ours` 時，rebase 會丟掉自己的所有 commit，還回報成功。所以兩者都固定加上 `--strategy=ort`。
  - `rebase.updateRefs=true` 會一起移動其他分支，`rebase.rebaseMerges=true` 會回到舊的 commit 重做 merge，所以都固定關掉。
  - `git rebase` 要指定分支名稱，這樣就算使用者剛好在終端機切換分支，也不會動到別的分支。`git merge` 不能指定，所以合併後再用 `git merge-base --is-ancestor` 確認真的進了畫面上的分支。
  - 切換後執行的 hook（`post-checkout`）失敗時，git 回報失敗，但分支已經換了，所以要再看一次目前的分支。
  - 二進位檔衝突時，git 留下「目前分支」的版本而且沒有標記，這時 `git add` 會不聲不響地丟掉另一邊。用 `git diff AUTO_MERGE` 判斷檔案有沒有人改過。一次合併多個分支，或用 `-s resolve`、`-s ours` 合併時，git 不寫 `AUTO_MERGE`，但先前的 rebase 或 `git stash pop` 可能留下一份舊的。所以 `MERGE_HEAD` 有兩行以上，或它的檔案沒有一個在暫存區時，不用它，改看對方的分支改過哪些檔案。
  - 使用者取消暫存一部分檔案再繼續，那些修改會不聲不響地從 commit 消失；放棄 merge 時，它們會留下來。所以兩種都拒絕，請使用者先暫存。放棄時要說明：暫存之後會一起消失，需要的話先複製到別的地方。
  - submodule 衝突不能用 `git checkout --theirs` 加 `git add`，那樣記錄的是目前簽出的 commit。要用 `git update-index --cacheinfo`，刪除則用 `--force-remove`。
  - Rebase 時「ours」是要接上的分支，「theirs」是自己的 commit，和 merge 相反，所以介面不用這兩個字。
  - 設定 `GIT_EDITOR=:`，否則繼續 merge 或 rebase 時，git 會打開編輯器並一直等待。副作用是 `reword`、`squash`、`fixup -c` 和 `merge -c` 會不聲不響地沿用舊訊息，所以在終端機開始的 rebase 有這些步驟時，拒絕繼續和跳過。
  - 繼續時，git 會把訊息裡以 `#` 開頭的行當成註解刪掉。用 `commit.cleanup=verbatim` 保留整份訊息，並先移除 git 自己加在最後的衝突清單。這個設定也影響之後的每個 commit，所以不能用會整理訊息的值。訊息最後沒有換行時（例如在 GitHub 網站上寫的），清單會緊接在最後一段後面，不能整段移除。
  - `fixup` 有衝突時，訊息裡有 git 自己加的說明（`# This is a combination of 2 commits.`）。git 把沒有說明的版本存在 `rebase-merge/message-fixup`，所以先換成它。沒有這個檔案時，表示那一串裡有 `squash` 或 `fixup -c`，git 會要求編輯訊息，所以拒絕繼續。
- 在這台電腦上量到的時間：啟動一次 git 約 0.15 秒；要改動 10,000 個檔案時，git 寫入約 70 到 86 秒，事先檢查約 10 秒。
- 暫存時，已追蹤的檔案用 `git add --update`，新檔案才用 `git add`。不用 `git update-index`：它不處理 Windows 的大小寫，會讓同一個資料夾出現兩種寫法。
- 提交前要確認目前的分支就是畫面上的分支，因為使用者可能剛在終端機切換過。更新時，抓取後到合併前也要確認分支沒有換過，合併後再確認新內容真的進了原本的分支。
- 推送要明確指定遠端和兩邊的分支名稱，否則 `push.default`、`remote.pushDefault` 等設定可能多推其他分支，或推到別的遠端。
- 設定 `GIT_CEILING_DIRECTORIES`，避免清單中的資料夾已經不是 repo 時，git 改去操作外層的 repo。資料夾是連結時，要包含連結指向的位置。
- 同一個 repo 的多個 worktree 同時更新時，git 可能回報 `cannot lock ref`，這時重試一次。

## 參考量測（2026-12-22）

7 個 repo 執行 `git ls-remote`：依序 18.0 秒，同時 2.7 秒。這只包含連線與查詢，不含下載與更新檔案，不代表實際 pull 的加速幅度。

## 待決定

- 日後若要公開發布，需先重新考慮名稱（`SourceDock` 已有同名專案，且與 Atlassian Sourcetree 相近），並一起改掉程式識別碼 `io.github.xuexiahanmei.sourcedock`；它決定設定檔的位置。

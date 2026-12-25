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
| Stash | 收起來、放回來、刪除（2026-12-25 依需求加入）；做法見「Stash」 |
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
- Rebase 中途失敗時（不是因為衝突停下來），自動放棄，回到原本的 commit；還是和那個 commit 不同的檔案會列出來。回不去時，或使用者已經解決過衝突時，只能放棄，不能繼續，否則 git 會漏掉那個 commit。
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
  - Pull 也沒有檢查 `.git/HEAD.lock`（之前的 git 沒有正常結束時會留下）。這時 git 會失敗，新的內容全部變成已暫存的修改。照訊息刪除那個檔案，再 Pull 一次就好。
- 還不能做，依優先順序：
  1. 強制推送 `git push --force-with-lease`。風險高，要先決定怎麼確認。
  2. 點 commit 或檔案看修改內容。
  3. 刪除分支、cherry-pick、一次切換多個 repo 的分支。

### Stash（2026-12-25）
- 收起所有還沒提交的修改，可以加說明。新檔案和 git 一樣預設不收，可以勾選；只有新檔案時就直接收。
- 「Stash」分頁列出每一份的說明、分支、時間和檔案，在終端機收起來的也一樣。檔案本身沒變、只有暫存的版本不同時，會註明「只在暫存區」，否則清單會像是空的。表格會顯示每個 repo 有幾份，避免忘記。
- 每一份可以放回來（並從清單刪除）、放回來並保留，或刪除。刪除前會先問，刪除後會顯示放回清單的指令。
- 原本已暫存的部分，放回來時恢復成已暫存。
- 放回來會有衝突時，先列出檔案，使用者確認後才執行。這時 stash 一律留著，因為 git 沒有辦法放棄。
- 原則和分支操作一樣，也分兩層：
  1. 執行前檢查會改動的檔案，有問題就不執行。收起來時，先完整存好再檢查一次，確定這段時間沒有別的程式改過檔案，才開始還原。
  2. git 還是失敗時，收起來的部分自動放回檔案；放回來則要全部放好才刪除 stash，否則可以再放一次。
- 只刪除確定已經存進 stash 的新檔案。之後才出現的、存好後又改過的，都留在原來的位置。
- 用 commit 的編號指定是哪一份，不用 `stash@{0}`，因為使用者可能剛在終端機又收起一份。
- 已知限制：
  - 空的資料夾、submodule 的資料夾和 repo 裡的另一個 repo 不會收起來，留在原來的位置。和其他修改一起收起來時，submodule 已暫存的部分也會收，放回來時恢復暫存。
  - 名稱是 git 不允許的新檔案（例如 Windows 保留的 `nul`、`con`）存不了，會留在原來的位置，並告訴使用者。Git 讀不到的資料夾（例如路徑太長）也一樣。
  - Git 裡有兩個只差大小寫的名稱、其中一個看起來有修改時，會拒絕收起來，因為在 Windows 上它們是同一個檔案。
  - Windows 上，4 GB 以上的檔案不能收起來。這種檔案有還沒提交的修改時，也不能 rebase 或做會產生 commit 的 merge，因為 git 中途失敗時會需要放回修改。一般的提交沒有檢查這一點。
  - git 只保存轉換過的內容。設定了 `core.autocrlf=true` 時，用 LF 換行的檔案放回來後會變成 CRLF；用 filter 濾掉的內容（例如 `nbstripout` 濾掉的執行結果）放回來後也不會有。
  - 設定了自訂的 merge driver 時，如果放回來的檔案還是和最新的 commit 一樣，會列出來並留著 stash。可能是 driver 只保留 commit 的版本（例如 `merge=ours`），也可能是 commit 裡已經有同樣的修改，這裡分不出來。
  - 只改了資料夾名稱的大小寫時，放回來後，磁碟上的資料夾是舊的寫法。收起來中途失敗、自動放回檔案時，只改了大小寫的檔名也一樣。
  - 已暫存的新檔案如果後來又刪除，放回來時會再出現，因為 git 沒有記下它已經刪除。
  - 只有已暫存的版本會有衝突時，檔案會放回來，但不會恢復成已暫存；stash 會留著。
  - 在終端機連同新檔案一起收起來，而且有新的檔案或資料夾取代了原本的東西時，要先把原本的移走，才能放回來。在這裡則沒辦法把這種修改收起來。
  - 放回來有衝突，stash 裡又有 `.gitattributes` 時，git 可能照舊的規則寫檔案，內容不對。這時 stash 還留著。
  - 最後一次檢查之後，到 git 寫完檔案為止，其他程式如果剛好寫入同一個檔案，那個內容會被蓋掉。檔案越多，這段時間越長：在這台電腦上，100 個檔案約 0.5 秒，2,000 個約 7 秒。
- 還不能做：只收起一部分檔案、看 stash 裡的修改內容。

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
- 分支操作，失敗後放回修改：rebase 和會產生 commit 的 merge 執行前，先用 `git stash create` 留一份。放回時和 Stash 的「放回來」用同一套做法（見下面），已暫存的部分也會恢復。不用 `git stash apply`，因為有檔案永遠被當成已修改時，它會整個拒絕。之後又改過的檔案不蓋掉，整份留在 stash。
- 分支操作，其他（以 git 2.49 實測）：
  - `branch.<名稱>.mergeOptions` 設成 `--squash` 時，`git merge` 會回報成功卻沒有合併；設成 `-s ours` 時，會丟掉對方的所有修改。所以固定用 `--config-env` 把它設成空的；不用 `-c`，因為分支名稱裡有 `=` 時，git 會切在錯的地方。`pull.twohead` 也能換掉合併的方式，連 rebase 都會用到：設成 `ours` 時，rebase 會丟掉自己的所有 commit，還回報成功。所以兩者都固定加上 `--strategy=ort`。
  - `rebase.updateRefs=true` 會一起移動其他分支，`rebase.rebaseMerges=true` 會回到舊的 commit 重做 merge，所以都固定關掉。
  - `git rebase` 要指定分支名稱，這樣就算使用者剛好在終端機切換分支，也不會動到別的分支。`git merge` 不能指定，所以合併後再用 `git merge-base --is-ancestor` 確認真的進了畫面上的分支。
  - 切換後執行的 hook（`post-checkout`）失敗時，git 回報失敗，但分支已經換了，所以要再看一次目前的分支。
  - 切換分支、rebase，以及只把分支往前移的 merge，都是先換好檔案和暫存區，最後才移動分支。最後一步失敗時，換掉的檔案全部變成已暫存的修改，git 卻沒有說。例如之前的 git 沒有正常結束時，會留下 `.git/HEAD.lock`；這個檔案事先就看得到，所以有的話先拒絕。因為其他原因失敗時，列出換掉的檔案，並說明用 `git restore --staged --worktree` 還原。停下來等使用者解決衝突時不能這樣還原，因為已暫存的是合併的結果。
  - Rebase 離不開目前的分支時，git 還是會把一開始收起來的修改放回來，但放進了對方分支的檔案，檔名也可能是對方分支的。這些檔案裡混著使用者的修改和對方的內容，所以也要列出來，請使用者還原，再從 stash 放回完整的一份。使用者改過的檔案，如果現在的內容正好是 git 要寫的，也一起列出；內容是別的，就是其他程式剛寫的，不能叫使用者還原。
  - 二進位檔衝突時，git 留下「目前分支」的版本而且沒有標記，這時 `git add` 會不聲不響地丟掉另一邊。用 `git diff AUTO_MERGE` 判斷檔案有沒有人改過。一次合併多個分支，或用 `-s resolve`、`-s ours` 合併時，git 不寫 `AUTO_MERGE`，但先前的 rebase 或 `git stash pop` 可能留下一份舊的。所以 `MERGE_HEAD` 有兩行以上，或它的檔案沒有一個在暫存區時，不用它，改看對方的分支改過哪些檔案。
  - 使用者取消暫存一部分檔案再繼續，那些修改會不聲不響地從 commit 消失；放棄 merge 時，它們會留下來。所以兩種都拒絕，請使用者先暫存。放棄時要說明：暫存之後會一起消失，需要的話先複製到別的地方。
  - submodule 衝突不能用 `git checkout --theirs` 加 `git add`，那樣記錄的是目前簽出的 commit。要用 `git update-index --cacheinfo`，刪除則用 `--force-remove`。
  - Rebase 時「ours」是要接上的分支，「theirs」是自己的 commit，和 merge 相反，所以介面不用這兩個字。
  - 設定 `GIT_EDITOR=:`，否則繼續 merge 或 rebase 時，git 會打開編輯器並一直等待。副作用是 `reword`、`squash`、`fixup -c` 和 `merge -c` 會不聲不響地沿用舊訊息，所以在終端機開始的 rebase 有這些步驟時，拒絕繼續和跳過。
  - 繼續時，git 會把訊息裡以 `#` 開頭的行當成註解刪掉。用 `commit.cleanup=verbatim` 保留整份訊息，並先移除 git 自己加在最後的衝突清單。這個設定也影響之後的每個 commit，所以不能用會整理訊息的值。訊息最後沒有換行時（例如在 GitHub 網站上寫的），清單會緊接在最後一段後面，不能整段移除。
  - `fixup` 有衝突時，訊息裡有 git 自己加的說明（`# This is a combination of 2 commits.`）。git 把沒有說明的版本存在 `rebase-merge/message-fixup`，所以先換成它。沒有這個檔案時，表示那一串裡有 `squash` 或 `fixup -c`，git 會要求編輯訊息，所以拒絕繼續。
- Stash，git 會丟掉東西或說得不對的情況（以 git 2.49 實測）：
  - `git stash push` 先保存，再還原檔案。還原到一半失敗時（例如檔案正被使用），清單裡已經有這一份，檔案卻只還原了一部分。
  - `git stash push -u` 保存新檔案後，用 `git clean` 刪除當時找到的所有新檔案。保存之後才出現的檔案、空的資料夾，以及損壞的 repo 的 `.git` 也會一起刪除。
  - 還原時，取代了原本檔案的新資料夾會整個刪除，但裡面被忽略的檔案沒有保存。設定了 `assume-unchanged` 的檔案會被還原，修改也沒有保存。
  - 衝突都解決、還沒提交的 merge 或 cherry-pick，會不聲不響地被放棄。
  - 沒有東西可以收時，也回報成功（`No local changes to save`）。加上 `-u`，而且只有另一個 repo 時，會存下一份空的。
  - `git stash apply` 會直接蓋掉被忽略的檔案。它和暫存區合併，不是和最新的 commit，所以會出現事先算不到的衝突。它也比較晚才寫 `.gitattributes`，依照它轉換的檔案（例如 LFS）內容就不對。
  - `git stash apply --index` 就算拒絕執行，也已經先取消了目前的暫存，只存在暫存區的版本會消失。所以不加 `--index`，之後再用 `git update-index --index-info` 恢復暫存。不用 `git restore --staged`，因為檔案和資料夾互換位置時它會失敗。
  - Stash 裡有永遠被當成已修改的檔案時，`git stash apply` 就整個拒絕。新檔案已經存在時，即使內容相同也算失敗。
  - `git update-index` 遇到不允許的名稱（例如 `con`、`aux.c`）時，只印出 `Ignoring path`，仍然回報成功。所以存好之後要列出實際存了哪些，只刪除那些。使用者設定了 `core.protectNTFS=false` 時，`a.` 這種名稱也存得進去，但對 Windows 來說它就是 `a`，刪除時會刪到另一個檔案，所以存的時候要改回 `true`。
  - 檔案刪不掉時，git 只印出警告（`warning: unable to unlink`），仍然回報成功。所以放回來時，要刪除的檔案由 SourceDock 自己刪；收起來時，`git reset` 之後還要看它印出的內容。
  - 有資料夾讀不到時（例如路徑太長），`git ls-files --others` 也只印出警告（`could not open directory`），所以要告訴使用者裡面的新檔案沒有收。
  - 只有 submodule 有修改時，就算已經暫存，`git stash create` 也不存任何東西。
  - `git reset --hard` 可能先還原所有檔案，到最後才失敗，例如之前的 git 沒有正常結束，留下了 `.git/HEAD.lock`。所以失敗時一律把修改放回檔案，不能假設還沒開始。
  - `git reset --hard` 寫檔案時，也會照磁碟上還沒暫存的 `.gitattributes` 轉換。如果它是要一起收起來的新檔案，其他檔案就會照它寫錯，看起來像有修改。所以存好之後，先刪除這種檔案再還原；還原失敗時，再把它寫回去。
  - 不在 sparse-checkout 範圍內的檔案不見時，git 不會當成刪除。所以放回這種刪除時，要先執行 `git update-index --no-skip-worktree`。
  - 設定了 `index.sparse=true` 時，`git update-index --index-info` 會把範圍外的檔案排在錯的位置，之後 git 就找不到它們（`is not in the cache`）。所以執行時固定關掉這個設定。
  - 新加入的 submodule 沒有資料夾時，git 會當成已經刪除（`AD`）。所以放回來時也要建立它的資料夾。
  - Windows 上，4 GB 以上的檔案存得進去，也回報成功，但之後讀不出來（`bad object header`）。所以先檢查大小。
  - 有自訂的 merge driver 時（例如 `merge.ours.driver=true`），合併沒有衝突，但 stash 的修改會不聲不響地不見。所以放回來之後還是和 HEAD 一樣的檔案，要告訴使用者。
  - 刪除只能用清單上的位置（`stash@{n}`）指定。所以刪除前先找出位置，刪除後再核對 git 印出的編號；如果刪到別的，就放回去。
- Stash，收起來的做法：不用 `git stash push`。先用 `git stash create` 存受 git 管理的檔案（不會動到檔案），新檔案用自己的 index 存成另一個 commit，再用 `git commit-tree` 組成和 git 一樣的 stash。受 git 管理的檔案裡，只有 submodule 有已暫存的修改時，那個 commit 也要自己做。接著再執行一次 `git status`，並比對檔案的大小和時間；沒有變化才用 `git stash store` 放進清單。然後刪除新的 `.gitattributes`，執行 `git reset --hard`，最後刪除其他已經存好的新檔案。
- Stash，放回來的做法：沒有衝突時，直接寫出算好的結果。有衝突時才用 `git stash apply`，因為衝突標記要由 git 寫。順序如下：
  1. 自己刪除 stash 裡已經刪除的檔案，刪除前再比對一次大小和時間。檔案和資料夾互換位置時，要先刪才能寫。
  2. 先寫 `.gitattributes`，再寫其他檔案，因為內容要依照它轉換。
  3. 用 `git checkout-index` 寫出檔案。改過的檔案加上 `--force`；原本沒有的不加，那個位置如果剛好出現別的檔案，git 會跳過它並回報失敗。不用 `git restore`，因為它會直接蓋掉。
  4. 用 `git update-index --index-info` 恢復暫存。
- Stash，放回來時用一份自己的 index：複製目前的，再改成放回來之後的樣子。`git checkout-index` 只能寫出 index 裡的檔案；磁碟上沒有 `.gitattributes` 時，git 也從 index 讀取規則。直接用原本的 index 的話，stash 刪除了 `.gitattributes`，git 還是會照舊的規則寫檔案。
- Stash，放到一半失敗時：下一次放回來會先看每個檔案是不是已經放好，只做剩下的部分。收起來時 `git reset` 失敗，也用同一套做法放回去。
- Stash，判斷檔案裡有沒有使用者的修改：`git status` 說有修改的檔案不一定真的有，例如換行格式和 `.gitattributes` 的設定不一致時。所以要和 git 會寫出的內容比對，一樣的才能改寫。
  - 用 `git cat-file --batch --filters` 一次取出所有檔案的內容，否則有幾千個這種檔案時，每個都要啟動一次 git。它印出的大小是轉換之前的，不能用來切開內容，所以要在每個檔案前面加上隨機的記號。
  - 檔案在不在 commit 裡，要看 `git ls-tree -r HEAD`。`git diff HEAD` 不會列出沒有受 git 管理的檔案，用它的話，那些檔案會被當成沒有修改。
  - Stash 改變了 `.gitattributes`，而且放到一半失敗時，磁碟上的檔案可能是照舊的規則寫的，也可能是照新的。所以兩種都比對，用 `GIT_ATTR_SOURCE` 指定（git 2.41 以後才有；更舊的版本只看磁碟上的規則，可能會把放好的檔案當成有修改而拒絕）。
- `git status --porcelain=v2` 裡，HEAD、暫存區和磁碟三者只要有一個是 submodule，就會標示成 submodule。原本是檔案、現在是 submodule 的時候，還原會刪除整個 submodule，所以三個都要看。
- Stash，算出放回來的結果：用 `git merge-tree` 合併 HEAD 和 stash。HEAD 在別的分支時，共同的起點不是 stash 的起點，會把其他 commit 的修改也帶進來。所以先用 `git commit-tree` 建立一個暫時的 commit：內容和 HEAD 一樣，上一個 commit 是 stash 的起點。
- Stash，只改了檔名的大小寫時（Windows）：stash 裡新舊兩個名稱都有，但在磁碟上是同一個檔案。所以先寫舊的名稱，再寫新的名稱，這時也要加上 `--force`。
- Windows 上，檔名裡 A 到 Z 以外的字母（例如 `É`、`Я`）只差大小寫時，git 認不出是同一個檔案：
  - `git status` 會把已經追蹤的檔案列成新檔案。當成新檔案收起來的話，會連原本的檔案一起刪除，所以要自己比對名稱。
  - `core.fscache` 開啟時（預設），`git restore` 找不到已經在那裡的檔案，寫入失敗（`File exists`）。`git checkout-index` 沒有這個問題。
- `git status` 說有修改的檔案，`git stash create` 可能認為沒有，例如檔名只差大小寫時。這時沒有印出編號，但也不是失敗。
- Repo 用 reftable 格式時（`git init --ref-format=reftable`），`CHERRY_PICK_HEAD` 和 `REVERT_HEAD` 不是檔案，要用 `git rev-parse --verify` 查；`MERGE_HEAD` 仍然是檔案。
- 在這台電腦上量到的時間：啟動一次 git 約 0.15 秒；要改動 10,000 個檔案時，git 寫入約 70 到 86 秒，事先檢查約 10 秒。Stash 1,000 個修改過的檔案和 100 個新檔案時，收起來 18 秒，放回來 9 秒；直接用 `git stash push -u` 和 `git stash pop` 是 17 秒和 8 秒。
- 暫存時，已追蹤的檔案用 `git add --update`，新檔案才用 `git add`。不用 `git update-index`：它不處理 Windows 的大小寫，會讓同一個資料夾出現兩種寫法。
- 提交前要確認目前的分支就是畫面上的分支，因為使用者可能剛在終端機切換過。更新時，抓取後到合併前也要確認分支沒有換過，合併後再確認新內容真的進了原本的分支。
- 推送要明確指定遠端和兩邊的分支名稱，否則 `push.default`、`remote.pushDefault` 等設定可能多推其他分支，或推到別的遠端。
- 設定 `GIT_CEILING_DIRECTORIES`，避免清單中的資料夾已經不是 repo 時，git 改去操作外層的 repo。資料夾是連結時，要包含連結指向的位置。
- 同一個 repo 的多個 worktree 同時更新時，git 可能回報 `cannot lock ref`，這時重試一次。

## 參考量測（2026-12-22）

7 個 repo 執行 `git ls-remote`：依序 18.0 秒，同時 2.7 秒。這只包含連線與查詢，不含下載與更新檔案，不代表實際 pull 的加速幅度。

## 待決定

- 日後若要公開發布，需先重新考慮名稱（`SourceDock` 已有同名專案，且與 Atlassian Sourcetree 相近），並一起改掉程式識別碼 `io.github.xuexiahanmei.sourcedock`；它決定設定檔的位置。

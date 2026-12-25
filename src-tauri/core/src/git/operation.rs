//! Runs merges and rebases, and gets on with those that have stopped before their end.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};

use super::branches::LOCAL;
use super::work_tree::{WorkTree, Write, refuse};
use super::{Failure, Git, OpResult, advice, explain, noted, with_advice};

/// A merge or rebase that has stopped before its end, usually because of conflicts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Operation {
    pub kind: OperationKind,
    /// The branch that is being rebased. None is checked out until that has ended.
    pub branch: Option<String>,
    /// The first line of the merge message, or of the commit that the rebase has reached.
    pub subject: Option<String>,
    /// The number of that commit, and how many the rebase has to apply.
    pub progress: Option<(u32, u32)>,
    /// Whether uncommitted changes have been put aside. They come back at the end.
    pub stashed: bool,
    /// Whether it waits for the user. Otherwise git has failed on the way or is still at work in a
    /// terminal, where the user can also be editing the steps of a rebase. All that can be done here
    /// is to give up.
    pub can_continue: bool,
    /// Whether the rebase waits at a commit that it could leave out.
    pub can_skip: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OperationKind {
    Merge,
    Rebase,
}

/// What to do with a merge or rebase that has stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Resume {
    Continue,
    /// Leaves out the commit that the rebase has stopped at.
    Skip,
    /// Goes back to how it was before.
    Abort,
}

/// One of the two versions of a file with a conflict. In a rebase, `Ours` is the branch that the
/// commits are moved to, and `Theirs` is the commit that is being moved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Side {
    Ours,
    Theirs,
}

/// The mode and id of each side's version of a file with a conflict, unless that side has none.
#[derive(Default)]
pub(super) struct Versions {
    ours: Option<String>,
    theirs: Option<String>,
}

impl Versions {
    fn has_submodule(&self) -> bool {
        let mut versions = [&self.ours, &self.theirs].into_iter().flatten();
        versions.any(|version| submodule_commit(version).is_some())
    }
}

/// The commit, if this version is that of a submodule.
fn submodule_commit(version: &str) -> Option<&str> {
    version.strip_prefix("160000 ")
}

impl Git {
    /// A command that changes the history and can stop because of conflicts.
    pub(super) fn history_command(&self, repo: &Path, settings: &[&str], name: &str) -> Command {
        let mut cmd = self.network_command(repo);
        // Otherwise git explains which commands to type now.
        cmd.args(["-c", "advice.mergeConflict=false"]);
        // Could reset uncommitted changes in submodules.
        cmd.args(["-c", "submodule.recurse=false"]);
        // Could move other branches as well.
        cmd.args(["-c", "rebase.updateRefs=false"]);
        // Could keep merges, although the user has seen that a rebase leaves them out. To make them
        // again, git goes back to old commits.
        cmd.args(["-c", "rebase.rebaseMerges=false"]);
        cmd.args(settings).arg(name);
        cmd
    }

    /// Runs a [`Self::history_command`]. `tree` is how the files were before, `writes` are those
    /// that it can write, and `backup` is a stash with uncommitted changes that it can reset.
    ///
    /// Brings back uncommitted changes that git has not. Every error says how to go on.
    pub(super) fn change_history(
        &self,
        name: &str,
        cmd: Command,
        tree: &WorkTree,
        writes: &[Write],
        backup: &str,
    ) -> Result<String, Failure> {
        let repo = tree.repo;
        let before = operation(repo);
        let mut result = self.run(cmd, None);
        let is_done = result.is_ok();
        let (Ok(message) | Err(message)) = &mut result;
        if before.is_none()
            && let Some(printed) = self.undo_failed_rebase(repo)
        {
            message.push_str(&format!("\n{printed}"));
        }

        let mut notes = Vec::new();
        let stopped = operation(repo);
        let is_stopped = stopped.is_some();
        // When git has refused to go on, it is where it was before. A step that it has tried again
        // counts as another one for it, so look at how many are left.
        let left = |(step, all): (u32, u32)| (0, all.saturating_sub(step));
        let place = |operation: &Operation| Operation {
            progress: operation.progress.map(left),
            ..operation.clone()
        };
        let mut waits = is_stopped && stopped.as_ref().map(place) != before.as_ref().map(place);
        // What to say about uncommitted changes that are only in the stash now.
        let mut saved = None;
        if message.contains("Your changes are safe in the stash") {
            // What git says about that is either no longer true, or in the note.
            let is_about_it = |line: &&str| {
                let words = ["autostash", "Autostash", "in the stash", "git stash"];
                words.iter().any(|words| line.contains(words))
            };
            let rest: Vec<_> = message.lines().filter(|line| !is_about_it(line)).collect();
            *message = rest.join("\n");
            saved = self.empty_stash(repo, is_done);
            // Then only these changes are left to deal with.
            waits |= is_done && saved.is_some();
        } else if !is_done && !is_stopped && !backup.is_empty() {
            saved = self.restore_backup(name, tree, backup);
        }
        let has_advice = is_done || advice(message).is_some();
        if stopped.is_some_and(|operation| !operation.can_continue) {
            let advice = "Rebase 中途失敗了，沒辦法接著做。\
                          請先排除下面的問題，再按「放棄」，回到開始之前的樣子。";
            notes.extend(saved);
            notes.push(advice.to_owned());
            return Ok(noted(result, notes)?);
        }
        // These files stand in the way of the changes in the stash.
        notes.extend(self.half_written(tree, writes, &result, saved.is_some()));
        notes.extend(saved);
        if is_stopped && !has_advice {
            let advice = "如果有衝突，請在「變更」分頁解決；如果是別的問題，請先排除。\
                          然後按「繼續」，也可以按「放棄」，回到開始之前的樣子。";
            notes.push(advice.to_owned());
        }
        noted(result, notes).map_err(|message| Failure {
            message,
            stopped: waits,
        })
    }

    /// Goes back when a rebase has failed, rather than stopped for the user, and returns what git
    /// has printed. Otherwise it would wait there, and git would call it a success to go on without
    /// some or all of the commits.
    fn undo_failed_rebase(&self, repo: &Path) -> Option<String> {
        let folder = git_dir(repo).join("rebase-merge");
        if !folder.exists() || operation(repo).is_some_and(|operation| operation.can_continue) {
            return None;
        }
        let option = match folder.join("head-name").exists() {
            true => "--abort",
            // Git has not even noted where to go back to. Only a file leads to the changes that it
            // has put aside, and because of that, it refuses the next rebase. This moves them to
            // the stash.
            false => "--quit",
        };
        let mut cmd = self.history_command(repo, &[], "rebase");
        cmd.arg(option);
        Some(self.run(cmd, None).unwrap_or_else(|error| error))
    }

    /// Brings back the changes that git has left in the newest stash, and deletes that. If it is
    /// still there afterwards, returns a note for the user.
    fn empty_stash(&self, repo: &Path, is_done: bool) -> Option<String> {
        let stash = self.read(Some(repo), &["rev-parse", "stash@{0}"]);
        // When git has failed, the changes do not fit the files of the other branch, but these have
        // to go again anyway.
        let has_conflicts = is_done && self.conflicts(repo).is_ok_and(|files| !files.is_empty());
        let start = if is_done {
            "git 已經做完，但"
        } else {
            ""
        };
        if !has_conflicts
            && let Ok(stash) = &stash
            && self.bring_back(repo, stash).is_ok()
        {
            let is_left = self.delete_stash(repo, stash).is_err();
            return is_left.then(|| {
                format!(
                    "{start}原本還沒提交的修改放回檔案裡之後，stash 裡的那一份沒辦法刪除。\
                     確認沒問題後，請到「Stash」分頁刪除「autostash」。"
                )
            });
        }
        Some(match has_conflicts {
            true => format!(
                "{start}原本還沒提交的修改和新的內容有衝突。它們完整保存在 stash 裡。\
                 請解決衝突，確認沒問題後，再到「Stash」分頁刪除那一份。"
            ),
            false => format!(
                "{start}原本還沒提交的修改沒有放回檔案裡。它們完整保存在 stash 裡，\
                 請先排除問題，再到「Stash」分頁放回來。"
            ),
        })
    }

    /// Saves a copy of the uncommitted changes, because git may reset them. Returns the commit, or
    /// an empty text when there are none.
    pub(super) fn backup(&self, repo: &Path) -> Result<String, String> {
        let copy = self.read(Some(repo), &["stash", "create"]);
        copy.map_err(explain)
    }

    /// Brings back changes that git has reset. If that is not possible, puts them in the stash and
    /// returns a note for the user.
    fn restore_backup(&self, name: &str, tree: &WorkTree, backup: &str) -> Option<String> {
        let repo = tree.repo;
        if self.bring_back(repo, backup).is_ok() {
            return None;
        }
        // As git writes it, so that the list shows the branch.
        let branch = tree.status.branch.as_deref().unwrap_or("(no branch)");
        let message = format!("On {branch}: {name} 失敗前還沒提交的修改");
        let store = ["stash", "store", "--message", &message, backup];
        let place = match self.read(Some(repo), &store) {
            Ok(_) => "「Stash」分頁".to_owned(),
            Err(_) => format!("終端機用 git stash apply {backup} "),
        };
        Some(format!(
            "原本還沒提交的修改沒有全部留在檔案裡，但 git 還存著完整的一份。\
             請先排除問題，再到{place}放回來。"
        ))
    }

    /// Goes on with a merge or rebase that has stopped, or ends it. `shown` is what the user has
    /// seen of it.
    pub fn resume(&self, repo: &Path, shown: &Operation, how: Resume) -> OpResult {
        OpResult::of(|| {
            // It may have gone on in a terminal. The user would then skip another commit.
            if operation(repo).as_ref() != Some(shown) {
                return Err(
                    "這個 repo 的狀態剛剛改變了，和畫面上的不同，所以沒有執行。請確認後再試一次。"
                        .to_owned()
                        .into(),
                );
            }
            if how == Resume::Skip && !shown.can_skip {
                return Err("現在沒有可以跳過的 commit，所以沒有執行。"
                    .to_owned()
                    .into());
            }
            let (name, option) = match how {
                Resume::Continue => ("繼續", "--continue"),
                Resume::Skip => ("跳過", "--skip"),
                Resume::Abort => ("放棄", "--abort"),
            };
            let tree = self.work_tree(repo)?;
            let dir = git_dir(repo);
            let is_rebase = shown.kind == OperationKind::Rebase;
            if is_rebase && how != Resume::Abort {
                refuse_elsewhere(name, shown, tree.status.branch.as_deref())?;
            }
            // In the end, git brings back the changes that it has put aside.
            let folder = rebase_folder(repo);
            let aside = match &folder {
                Some(folder) => first_line(&folder.join("autostash")),
                None => first_line(&dir.join("MERGE_AUTOSTASH")),
            };
            let mut writes = match aside {
                Some(stash) => self.writes(repo, &["diff", &format!("{stash}^1"), &stash])?,
                None => Vec::new(),
            };
            let mut unrelated = Vec::new();
            if let Some(folder) = folder {
                let start = first_line(&folder.join("orig-head")).unwrap_or_default();
                if how == Resume::Abort {
                    writes.extend(self.writes(repo, &["diff", "--cached", &start])?);
                } else {
                    refuse_unsupported(&folder)?;
                    writes.extend(self.coming_writes(repo, &folder, &start)?);
                }
                if how != Resume::Continue {
                    // Git resets all files at first.
                    tree.refuse_assumed(name)?;
                    writes.extend(tree.uncommitted());
                }
            }
            if how == Resume::Continue || !is_rebase {
                let merged = self.merged_files(repo)?;
                if how == Resume::Abort {
                    unrelated = self.unrelated_files(repo, &merged)?;
                    let staged = self.writes(repo, &["diff", "--cached", "HEAD"])?;
                    let related = |write: &Write| !unrelated.contains(&write.path);
                    writes.extend(staged.into_iter().filter(related));
                }
                tree.refuse_unstaged(name, merged, how == Resume::Abort)?;
            }
            tree.refuse_to_overwrite(name, &writes)?;
            tree.refuse_locked(name, &writes)?;
            tree.refuse_other_git(name)?;

            let mut settings = Vec::new();
            if how == Resume::Continue {
                remove_remarks(&dir)?;
                // By default, git takes lines that start with `#` for comments, even if the user has
                // written them. This counts for all commits that are yet to come.
                settings = vec!["-c", "commit.cleanup=verbatim"];
                // Then it must not add others.
                settings.extend(["-c", "commit.status=false"]);
                self.make_missing_commit(&tree, &settings)?;
            }
            // Giving up a merge throws away everything that is staged. Without this, that would
            // include changes that have nothing to do with it, for example when the user has
            // staged all files.
            self.unstage(repo, &unrelated)?;
            let command = if is_rebase { "rebase" } else { "merge" };
            let mut cmd = self.history_command(repo, &settings, command);
            cmd.arg(option);
            let result = self.change_history(name, cmd, &tree, &writes, "");
            result.map_err(|Failure { message, stopped }| {
                let is_changed = message.contains("not uptodate. Cannot merge");
                let advice = "下列檔案在 merge 之後又改過，而且還沒暫存，所以沒有放棄 merge。\
                              如果不需要這些修改，請先暫存再放棄，它們會一起消失；\
                              如果需要，請先複製到別的地方。";
                let message = with_advice(message, is_changed.then_some(advice));
                Failure { message, stopped }
            })
        })
    }

    /// Makes the commit for which a rebase has already changed the files. Git has failed to do so,
    /// for example because nobody has confirmed the signature, and refuses to go on beside them.
    fn make_missing_commit(&self, tree: &WorkTree, settings: &[&str]) -> Result<(), String> {
        let folder = git_dir(tree.repo).join("rebase-merge");
        let is_staged = tree.status.files.iter().any(|file| file.staged.is_some());
        // Git notes which commit it is about. When it has stopped for the user, it makes the commit
        // itself, and there is a message for that.
        let is_missing = self.has_noted(tree.repo, "CHERRY_PICK_HEAD")
            && !folder.join("message").exists()
            && is_staged;
        if !is_missing {
            return Ok(());
        }
        let mut cmd = self.history_command(tree.repo, settings, "commit");
        // As in the rebase, without the hooks that check a commit.
        cmd.args(["--no-edit", "--no-verify"]);
        // The user can have told the rebase to sign all commits.
        cmd.args(first_line(&folder.join("gpg_sign_opt")));
        let advice = "Git 還是沒辦法建立這個 commit。請先排除問題，再按「繼續」；\
                      也可以按「放棄」，回到開始之前的樣子。";
        let result = self.run(cmd, None);
        result.map_err(|error| with_advice(error, Some(advice)))?;
        Ok(())
    }

    /// Whether git has noted a commit that it is at work on, such as `CHERRY_PICK_HEAD`.
    pub(super) fn has_noted(&self, repo: &Path, name: &str) -> bool {
        let dir = git_dir(repo);
        let read = ["rev-parse", "--verify", "--quiet", name];
        // In a repository with the newer format, this is not a file of its own.
        dir.join(name).exists()
            || dir.join("reftable").exists() && self.read(Some(repo), &read).is_ok()
    }

    /// What a rebase can write in the steps that it has yet to do. `start` is where its branch was
    /// at the beginning.
    fn coming_writes(&self, repo: &Path, folder: &Path, start: &str) -> Result<Vec<Write>, String> {
        let other = format!("{start}...HEAD");
        let list = folder.join("git-rebase-todo");
        if !list.exists() {
            // There is another way to rebase, without a list.
            return self.step_writes(repo, &[&format!("HEAD..{start}")], &other);
        }
        let steps = lines(&list);
        let commits = steps.iter().filter_map(|step| commit_of_step(step));
        let commits: Vec<_> = commits.map(|(id, _)| id).collect();
        let mut writes = Vec::new();
        // Windows limits the length of a command.
        for commits in commits.chunks(500) {
            let commits = [&["--no-walk"], commits].concat();
            writes.extend(self.step_writes(repo, &commits, &other)?);
        }
        Ok(writes)
    }

    /// Marks conflicts as resolved: with the files as they are now or, if `side` is given, with
    /// that version of them.
    pub fn resolve(&self, repo: &Path, paths: &[String], side: Option<Side>) -> Result<(), String> {
        let conflicts = self.conflicts(repo)?;
        // For git, a file without conflicts would look like one that the chosen side has deleted.
        if let Some(path) = paths.iter().find(|path| !conflicts.contains_key(*path)) {
            return Err(format!("「{path}」已經沒有衝突，所以沒有變更。"));
        }
        let is_gone = |path: &&String| {
            let versions = &conflicts[*path];
            versions.ours.is_none() && versions.theirs.is_none()
        };
        let is_there = |path: &&String| repo.join(path).symlink_metadata().is_ok();
        refuse(
            paths.iter().filter(is_gone).filter(is_there).cloned(),
            "兩邊都已經刪除或移走這些檔案，但同一個位置有你自己的檔案。\
             git 會提交或刪除它們，所以沒有執行",
            "請先把它們移到別的地方，再試一次。",
        )?;
        // The user may have chosen to see only some of the folders (`sparse-checkout`). Without
        // this option, git refuses files from the others.
        let add = ["add", "--sparse", "--update"];
        let Some(side) = side else {
            self.refuse_unresolved(repo, paths, &conflicts)?;
            return self.change_index(repo, &add, paths);
        };

        let (mut files, mut deleted, mut submodules) = (Vec::new(), Vec::new(), Vec::new());
        for path in paths {
            let version = match side {
                Side::Ours => &conflicts[path].ours,
                Side::Theirs => &conflicts[path].theirs,
            };
            match version.as_deref().map(submodule_commit) {
                Some(None) => files.push(path.clone()),
                // Other commands would take the commit that is checked out there, or would delete
                // the files of the submodule.
                Some(Some(commit)) => {
                    submodules.push(vec!["--cacheinfo", "160000", commit, path]);
                }
                None if conflicts[path].has_submodule() => {
                    submodules.push(vec!["--force-remove", "--", path]);
                }
                None => deleted.push(path.clone()),
            }
        }
        // The user may have put a folder in the place of the file.
        let is_file = |path: &&String| !conflicts[*path].has_submodule();
        let writes: Vec<_> = paths
            .iter()
            .filter(is_file)
            .map(|path| Write::file(path))
            .collect();
        self.work_tree(repo)?
            .refuse_to_overwrite("用其中一邊的版本", &writes)?;
        let checkout = match side {
            Side::Ours => ["checkout", "--ours"],
            Side::Theirs => ["checkout", "--theirs"],
        };
        self.change_index(repo, &checkout, &files)?;
        self.change_index(repo, &add, &files)?;
        self.change_index(repo, &["rm", "--quiet", "--sparse"], &deleted)?;
        for submodule in submodules {
            self.read(Some(repo), &[&["update-index"], &submodule[..]].concat())?;
        }
        Ok(())
    }

    /// Those of the files that the user has changed since git has left the conflicts in them.
    pub fn edited(&self, repo: &Path, paths: &[String]) -> Vec<String> {
        let mut paths = paths.to_vec();
        paths.retain(|path| repo.join(path).exists());
        // Not every merge leaves a note of that. Then it could be any of them.
        if let Ok(edited) = self.changed_files(repo, &["AUTO_MERGE"]) {
            paths.retain(|path| edited.contains(path));
        }
        paths
    }

    /// Fails when a conflict still has to be resolved, as far as that can be seen.
    fn refuse_unresolved(
        &self,
        repo: &Path,
        paths: &[String],
        conflicts: &HashMap<String, Versions>,
    ) -> Result<(), String> {
        let marked = paths.iter().filter(|path| has_markers(&repo.join(path)));
        refuse(
            marked.cloned(),
            "這些檔案裡還有衝突標記（<<<<<<< 和 >>>>>>>），所以沒有標記為已解決",
            "請先在編輯器改好並存檔。",
        )?;
        let submodules = paths.iter().filter(|path| conflicts[*path].has_submodule());
        refuse(
            submodules.cloned(),
            "這些是 submodule，git 沒辦法合併它們的兩個版本，所以沒有標記為已解決",
            "請選其中一邊的版本。要用其他 commit 的話，請在 submodule 裡切換過去，\
             再到終端機用 git add 標記。",
        )?;
        // Git cannot combine two versions of a binary file. It leaves one of them there, without
        // a mark.
        let Ok(edited) = self.changed_files(repo, &["AUTO_MERGE"]) else {
            return Ok(());
        };
        let edited: HashSet<_> = edited.iter().collect();
        let has_both =
            |path: &String| conflicts[path].ours.is_some() && conflicts[path].theirs.is_some();
        let untouched = paths
            .iter()
            .filter(|path| has_both(path) && !edited.contains(path));
        refuse(
            untouched.cloned(),
            "git 沒辦法合併這些檔案的兩個版本（例如圖片），所以沒有標記為已解決",
            "請選其中一邊的版本，或先把檔案改好。",
        )
    }

    /// The files with conflicts.
    pub(super) fn conflicts(&self, repo: &Path) -> Result<HashMap<String, Versions>, String> {
        let mut conflicts: HashMap<_, Versions> = HashMap::new();
        // Each has the mode, the id, the stage, a tab and the path. There is one for each version.
        for entry in self.list(repo, &["ls-files", "--unmerged", "-z"])? {
            let Some((version, path)) = entry.split_once('\t') else {
                continue;
            };
            let versions = conflicts.entry(path.to_owned()).or_default();
            if let Some(version) = version.strip_suffix(" 2") {
                versions.ours = Some(version.to_owned());
            } else if let Some(version) = version.strip_suffix(" 3") {
                versions.theirs = Some(version.to_owned());
            }
        }
        Ok(conflicts)
    }

    /// The files that a merge, or the commit that a rebase has reached, has changed so far.
    pub(super) fn merged_files(&self, repo: &Path) -> Result<Vec<String>, String> {
        let others = fs::read_to_string(git_dir(repo).join("MERGE_HEAD")).unwrap_or_default();
        let others: Vec<_> = others.lines().collect();
        // What git has written when it stopped. When it merges several branches at once, or in
        // another way than usual, it leaves no note of that, but one from before can still be
        // there. That has nothing to do with what is staged.
        if others.len() < 2
            && let Ok(files) = self.changed_files(repo, &["HEAD", "AUTO_MERGE"])
        {
            let staged = self.changed_files(repo, &["--cached", "HEAD"])?;
            if others.is_empty() || files.is_empty() || files.iter().any(|f| staged.contains(f)) {
                return Ok(files);
            }
        }
        let mut files = Vec::new();
        for other in others {
            files.extend(self.changed_files(repo, &[&format!("HEAD...{other}")])?);
        }
        Ok(files)
    }

    /// Staged changes that do not come from the merge that is going on. `merged` are its files.
    fn unrelated_files(&self, repo: &Path, merged: &[String]) -> Result<Vec<String>, String> {
        let mut staged = self.changed_files(repo, &["--cached", "--diff-filter=u", "HEAD"])?;
        // For some conflicts, such as in binary files, git leaves the file as it was.
        let resolved = self.list(repo, &["ls-files", "--resolve-undo", "-z"])?;
        let resolved = resolved.iter().filter_map(|entry| entry.split_once('\t'));
        let mut related: HashSet<_> = resolved.map(|(_, path)| path).collect();
        related.extend(merged.iter().map(String::as_str));
        staged.retain(|path| !related.contains(path.as_str()));
        Ok(staged)
    }
}

/// The merge or rebase that git is in the middle of, according to the files it keeps.
pub(super) fn operation(repo: &Path) -> Option<Operation> {
    let Some(folder) = rebase_folder(repo) else {
        let dir = git_dir(repo);
        return dir.join("MERGE_HEAD").exists().then(|| Operation {
            kind: OperationKind::Merge,
            branch: None,
            subject: first_line(&dir.join("MERGE_MSG")),
            progress: None,
            stashed: dir.join("MERGE_AUTOSTASH").exists(),
            can_continue: true,
            can_skip: false,
        });
    };
    // The names are different in the two folders.
    let read = |names: [&str; 2]| {
        let mut files = names.iter().map(|name| folder.join(name));
        files.find_map(|file| first_line(&file))
    };
    let number = |names| read(names)?.parse().ok();
    let is_there = |name| folder.join(name).exists();
    let branch = first_line(&folder.join("head-name")).unwrap_or_default();
    let progress = number(["msgnum", "next"]).zip(number(["end", "last"]));
    let reached = lines(&folder.join("done")).pop();
    let commit = reached.as_deref().and_then(commit_of_step);
    // Git crosses a step off its list before it does it. When it has failed on the way, for example
    // because a filter has, it would go on without that commit.
    let is_lost = reached.as_ref().is_some_and(|step| {
        let (command, about) = step.split_once(' ').unwrap_or((step, ""));
        let is_stop = ["exec", "x", "break", "b"].contains(&command);
        // When something was in the way, git has put the step back. The user's settings can have
        // made the command shorter since then.
        let mut to_come = lines(&folder.join("git-rebase-todo")).into_iter();
        let is_back = to_come.any(|next| next.ends_with(about));
        // When only the end has failed, there is a new commit for the last one.
        let made = lines(&folder.join("rewritten-list")).pop();
        let is_made = |(id, _): (&str, _)| made.is_some_and(|made| made.starts_with(id));
        // When it stops for the user, it leaves a message.
        !is_stop && !is_back && !commit.is_some_and(is_made) && !is_there("message")
    });
    let can_continue = progress.is_some() && !is_lost;
    let is_fixup = is_at_fixup(&folder);
    let line = read(["message", "final-commit"]).filter(|line| !line.is_empty());
    // The message can also be missing or empty, or that of the commit that this one becomes a part
    // of.
    let subject = match is_lost || is_fixup || (is_there("message") && line.is_none()) {
        true => commit.map(|(_, line)| line.to_owned()),
        false => line,
    };
    Some(Operation {
        kind: OperationKind::Rebase,
        branch: branch.strip_prefix(LOCAL).map(str::to_owned),
        can_continue,
        // The user can also have told the rebase to stop between two commits, or after one that
        // is already there, to change it. Git notes the latter in the same way as a conflict in a
        // commit that is to become a part of the one before.
        can_skip: can_continue && subject.is_some() && (!is_there("amend") || is_fixup),
        subject,
        progress,
        stashed: is_there("autostash"),
    })
}

/// Where git keeps the state of a rebase. There are two ways to rebase, each with its own folder.
fn rebase_folder(repo: &Path) -> Option<PathBuf> {
    let folders = ["rebase-merge", "rebase-apply"].map(|name| git_dir(repo).join(name));
    // `git am` uses the second folder as well, but does not note a branch there.
    let mut folders = folders.into_iter();
    folders.find(|folder| folder.join("head-name").exists())
}

/// Where git keeps the state of this work tree.
pub(super) fn git_dir(repo: &Path) -> PathBuf {
    let path = repo.join(".git");
    // In a linked worktree or a submodule, `.git` is a file that tells where the folder is.
    match fs::read_to_string(&path) {
        Ok(link) => repo.join(link.trim().trim_start_matches("gitdir: ")),
        Err(_) => path,
    }
}

fn first_line(file: &Path) -> Option<String> {
    let content = fs::read(file).ok()?;
    let content = String::from_utf8_lossy(&content);
    Some(content.lines().next()?.trim().to_owned())
}

fn lines(file: &Path) -> Vec<String> {
    let content = fs::read(file).unwrap_or_default();
    let content = String::from_utf8_lossy(&content);
    content.lines().map(|line| line.trim().to_owned()).collect()
}

/// Whether a rebase has stopped at a commit that is to become a part of the one before.
fn is_at_fixup(folder: &Path) -> bool {
    // When the user has skipped one, git leaves the file there, but empty.
    first_line(&folder.join("current-fixups")).is_some()
}

/// The commit that a step such as `fixup -C <id> # <line>` is about, and the first line of its
/// message. Older versions of git leave out the `#`, and the user can have written only the id.
fn commit_of_step(step: &str) -> Option<(&str, &str)> {
    const COMMANDS: [&str; 10] = [
        "pick", "p", "reword", "r", "edit", "e", "squash", "s", "fixup", "f",
    ];
    let (command, step) = step.split_once(' ')?;
    if !COMMANDS.contains(&command) {
        return None;
    }
    let step = step.trim_start_matches("-C ").trim_start_matches("-c ");
    let (id, line) = step.split_once(' ').unwrap_or((step, step));
    Some((id, line.strip_prefix("# ").unwrap_or(line)))
}

/// Fails when a rebase is not where it has stopped. Git would go on nevertheless, and would call it
/// a success, although the branch stays where it was, or another one gets its commits.
fn refuse_elsewhere(name: &str, shown: &Operation, branch: Option<&str>) -> Result<(), String> {
    let (reason, condition) = match branch {
        _ if !shown.can_continue => (
            "Git 可能還在終端機裡執行這個 rebase，也可能已經中途失敗".to_owned(),
            "如果已經失敗，",
        ),
        Some(branch) => (
            format!("目前在「{branch}」分支上，不在 rebase 停下來的地方"),
            "",
        ),
        None => return Ok(()),
    };
    Err(format!(
        "{reason}，所以不能{name}。{condition}請按「放棄」，回到開始之前的樣子。"
    ))
}

/// Fails when a rebase that the user has started in a terminal can only go on there.
fn refuse_unsupported(folder: &Path) -> Result<(), String> {
    // There is no editor here. Git would keep the messages as they are, without a word. When several
    // commits become one, it keeps the message for it, unless the user has to edit it.
    let mut has_messages = is_at_fixup(folder) && !folder.join("message-fixup").exists();
    // To make merges again, git goes to other commits, and other strategies combine changes in
    // other ways. Then nobody knows beforehand which files it writes. It does not notice either when
    // some of these ways fail, and would go on without the commit.
    let strategy = first_line(&folder.join("strategy"));
    let mut is_unknown = strategy.is_some_and(|name| name != "ort");
    is_unknown |= folder.join("strategy_opts").exists();
    // The step it has reached, and those to come.
    let reached = lines(&folder.join("done")).pop();
    let to_come = lines(&folder.join("git-rebase-todo"));
    for step in reached.iter().chain(&to_come) {
        let mut words = step.split(' ');
        // Depending on the user's settings, git writes only the first letter.
        match words.next() {
            Some("reword" | "r" | "squash" | "s") => has_messages = true,
            Some("fixup" | "f") => has_messages |= words.next() == Some("-c"),
            Some("merge" | "m" | "reset" | "t") => is_unknown = true,
            _ => {}
        }
    }
    let reason = if has_messages {
        "這個 rebase 有 commit 要修改提交訊息（reword 或 squash），SourceDock 沒有編輯器可以做"
    } else if is_unknown {
        "這個 rebase 會重做 merge commit，或指定了合併的方法（-s 或 -X），\
         SourceDock 沒辦法事先確認它會不會蓋掉你的檔案"
    } else {
        return Ok(());
    };
    Err(format!(
        "{reason}，所以沒有執行。\
         請在終端機用 git rebase --continue 或 git rebase --skip 接著做。"
    ))
}

/// Removes what git has added to the message of the next commit. It is written as comments, but those
/// of the user have to stay.
fn remove_remarks(git_dir: &Path) -> Result<(), String> {
    let write = |file: &Path, message: &[u8]| {
        fs::write(file, message).map_err(|e| format!("無法寫入 {}：{e}", file.display()))
    };
    let folder = git_dir.join("rebase-merge");
    for file in [git_dir.join("MERGE_MSG"), folder.join("message")] {
        let message = fs::read(&file).unwrap_or_default();
        if let Some(message) = without_conflict_list(&message) {
            write(&file, message)?;
        }
    }
    // When several commits become one, there are also remarks between the parts. Git keeps the
    // message that it would take without a conflict.
    if is_at_fixup(&folder)
        && let Ok(message) = fs::read(folder.join("message-fixup"))
    {
        write(&folder.join("message"), &message)?;
    }
    Ok(())
}

/// What comes before the list, if there is one. It is at the end of the message, often after an
/// empty line, which belongs to it. The sign at the start of its lines depends on the settings.
fn without_conflict_list(message: &[u8]) -> Option<&[u8]> {
    let text = message.trim_ascii_end();
    let lines: Vec<_> = text.split_inclusive(|byte| *byte == b'\n').collect();
    let title = |line: &&[u8]| line.ends_with(b" Conflicts:\n");
    let title = lines.iter().rposition(title)?;
    let sign = lines[title].strip_suffix(b" Conflicts:\n")?;
    let is_file = |line: &&[u8]| {
        let line = line.strip_prefix(sign);
        line.is_some_and(|line| line.starts_with(b"\t"))
    };
    if sign.is_empty() || !lines[title + 1..].iter().all(is_file) {
        return None;
    }
    // With some settings, four more lines of git come before it. The first is `# --- >8 ---`.
    let mut end = match title.checked_sub(4) {
        Some(start) if lines[start].windows(4).any(|part| part == b" >8 ") => start,
        _ => title,
    };
    while end > 0 && lines[end - 1].trim_ascii().is_empty() {
        end -= 1;
    }
    let length = lines[..end].iter().map(|line| line.len()).sum();
    Some(&message[..length])
}

/// Whether the file still has the lines that git puts around the two versions of a conflict.
fn has_markers(file: &Path) -> bool {
    let content = fs::read(file).unwrap_or_default();
    let mut lines = content.split(|byte| *byte == b'\n');
    // The user's settings can make them longer.
    let is_marker = |line: &[u8], sign: u8| {
        let length = line.iter().take_while(|byte| **byte == sign).count();
        length >= 7 && line.get(length) == Some(&b' ')
    };
    lines.any(|line| is_marker(line, b'<')) && lines.any(|line| is_marker(line, b'>'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_names_its_commit() {
        let commands = "pick p reword r edit e squash s fixup f";
        for command in commands.split(' ') {
            let step = format!("{command} 1a2b3c4 fix");
            assert_eq!(commit_of_step(&step), Some(("1a2b3c4", "fix")), "{step}");
        }
        for (step, expected) in [
            ("pick 1a2b3c4 #5 a # b", Some("#5 a # b")),
            ("pick 1a2b3c4 # #5 a # b", Some("#5 a # b")),
            ("fixup -C 1a2b3c4 # fix -c this", Some("fix -c this")),
            ("fixup -c 1a2b3c4 fix -C this", Some("fix -C this")),
            ("pick 1a2b3c4", Some("1a2b3c4")),
            ("break", None),
            ("exec make all", None),
        ] {
            let expected = expected.map(|line| ("1a2b3c4", line));
            assert_eq!(commit_of_step(step), expected, "{step}");
        }
    }

    #[test]
    fn only_the_list_of_conflicts_is_removed_from_a_message() {
        let cut = "# ------------------------ >8 ------------------------\n\
                   # Do not modify or remove the line above.\n\
                   # Everything below it will be ignored.\n#\n";
        for (message, expected) in [
            ("fix\n\n# Conflicts:\n#\ta.txt\n#\tb c.txt\n", Some("fix\n")),
            // With other settings.
            ("fix\n\n; Conflicts:\n;\ta.txt\n", Some("fix\n")),
            (
                &format!("fix\n\n#1 too\n\n{cut}# Conflicts:\n#\ta.txt\n"),
                Some("fix\n\n#1 too\n"),
            ),
            ("\n# Conflicts:\n#\ta.txt\n", Some("")),
            // Not every program ends the last line of a message.
            (
                "fix\n\nThis\nand that\n# Conflicts:\n#\ta.txt\n",
                Some("fix\n\nThis\nand that\n"),
            ),
            (
                &format!("fix\n{cut}# Conflicts:\n#\ta.txt\n"),
                Some("fix\n"),
            ),
            // What the user has written.
            ("#1 fix\n\n#2 is fixed as well\n", None),
            ("fix\n\n# Conflicts:\n#\ta.txt\n\nResolved by hand.\n", None),
            ("fix\n\n# Conflicts:\n#\ta.txt\nResolved by hand.\n", None),
            ("fix\n\nResolved Conflicts:\n", None),
            ("fix\n\nConflicts:\n\ta.txt\n", None),
            ("fix\n\n Conflicts:\n\ta.txt\n", None),
            ("", None),
        ] {
            let kept = without_conflict_list(message.as_bytes());
            assert_eq!(kept, expected.map(str::as_bytes), "{message:?}");
        }
    }
}

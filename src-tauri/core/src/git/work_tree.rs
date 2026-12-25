//! Looks after the files of a repository while git switches, merges or rebases branches.
//!
//! Git protects them less than one would think:
//! - A merge and a rebase overwrite ignored files without a word.
//! - When a merge fails, git resets all files with uncommitted changes. It then tries to bring the
//!   changes back, but does not say so when that fails. A rebase puts them aside the same way.
//! - Such a reset deletes a new folder that has taken the place of a file, with everything in it.
//!   It even follows a junction to a folder somewhere else.
//! - A merge can start although a file that turns out to have a conflict has uncommitted changes.
//!   When the user gives it up, they are gone.
//! - When another program has a file open, git goes on with the other files. After a switch, it
//!   even calls that a success.
//!
//! So SourceDock finds out which files git is going to write, and checks them before git starts.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::{self, Metadata};
use std::path::Path;
use std::thread;
use std::time::SystemTime;

use super::operation::{git_dir, operation};
use super::{Git, UNFINISHED, text};
use crate::status::{self, FileChange, Status};

/// A file that git writes or deletes, or a submodule for which it notes another commit.
#[derive(Clone, PartialEq)]
pub(super) struct Write {
    pub(super) path: String,
    /// Git leaves the folder of a submodule as it is.
    pub(super) submodule: bool,
    /// Whether nothing has been there before.
    pub(super) is_added: bool,
    /// The mode and the id of the content, with a space between them. All of them are zeros when
    /// git deletes the file. Empty when that is not known.
    pub(super) entry: String,
}

impl Write {
    pub(super) fn file(path: &str) -> Self {
        Write {
            path: path.to_owned(),
            submodule: false,
            is_added: false,
            entry: String::new(),
        }
    }

    pub(super) fn is_deleted(&self) -> bool {
        self.entry.starts_with("000000 ")
    }

    /// The id of the content.
    pub(super) fn id(&self) -> &str {
        self.entry.split_once(' ').unwrap_or_default().1
    }

    /// Whether it is known to be a file or a link afterwards. Of a submodule, git has only the id.
    pub(super) fn has_content(&self) -> bool {
        let mode = self.entry.split_once(' ').unwrap_or(("000000", "")).0;
        matches!(Kind::of(mode), Some(Kind::File | Kind::Link))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    File,
    Link,
    Submodule,
}

impl Kind {
    /// `None` when the mode is that of something that does not exist.
    fn of(mode: &str) -> Option<Kind> {
        match mode {
            "000000" => None,
            "120000" => Some(Kind::Link),
            "160000" => Some(Kind::Submodule),
            _ => Some(Kind::File),
        }
    }
}

/// A file with its size and the time of its last change, if it is there.
pub(super) type Stamped = (String, Option<(u64, SystemTime)>);

/// The files of a repository, as far as something in them could be lost.
pub(super) struct WorkTree<'a> {
    pub(super) repo: &'a Path,
    /// Its files are only those that git tracks.
    pub(super) status: Status,
    /// The same as git has printed it.
    changes: Vec<u8>,
    /// The files with uncommitted changes. From then on, other programs can change them again.
    stamped: Vec<Stamped>,
    /// Whether git is in the middle of a cherry-pick, a revert or `git am`.
    is_picking: bool,
    /// What git tracks, by [`comparable`] path: the name, and what it is.
    tracked: HashMap<String, (String, Kind)>,
    /// Names that git tracks more than once, because they differ only in case. All but one of them
    /// always look changed, and nobody can tell which one the file on the disk belongs to.
    twins: HashSet<String>,
    /// Files that git has been told to take for unchanged (`assume-unchanged`). It cannot say
    /// whether they are, and some commands reset them.
    assumed: Vec<String>,
    /// Files that git has been told to leave alone (`skip-worktree`).
    skipped: Vec<String>,
    /// Ordinary folders that have been looked at. Each look takes time, and thousands of files can
    /// be in the same few folders.
    folders: RefCell<HashSet<String>>,
}

impl Git {
    pub(super) fn work_tree<'a>(&self, repo: &'a Path) -> Result<WorkTree<'a>, String> {
        let (tracked, changes) = thread::scope(|scope| {
            let tracked = scope.spawn(|| self.list(repo, &["ls-files", "-v", "--stage", "-z"]));
            let changes = self.tracked_changes(repo);
            (tracked.join().expect("listing the files panicked"), changes)
        });
        let changes = changes?;
        let status = status::parse(&changes);
        // Other things can happen in a submodule.
        let files = status.files.iter().filter(|file| !file.submodule);
        let notes = ["CHERRY_PICK_HEAD", "REVERT_HEAD", "rebase-apply/applying"];
        let mut tree = WorkTree {
            repo,
            stamped: files.map(|file| stamped(repo, &file.path)).collect(),
            is_picking: notes.iter().any(|name| self.has_noted(repo, name)),
            status,
            changes,
            tracked: HashMap::new(),
            twins: HashSet::new(),
            assumed: Vec::new(),
            skipped: Vec::new(),
            folders: RefCell::default(),
        };
        for entry in tracked? {
            // A letter, the mode, the id and the stage, then a tab and the path.
            let Some((info, path)) = entry.split_once('\t') else {
                continue;
            };
            let info: Vec<_> = info.split(' ').collect();
            let [letter, mode, _, stage] = info[..] else {
                continue;
            };
            // In a conflict, stage 1 is the version that both sides started from. When there is no
            // other, git has deleted the file, and one that is there belongs to the user.
            if stage != "1"
                && let Some(kind) = Kind::of(mode)
                && tree.track(path, kind).is_some()
                && stage == "0"
            {
                tree.twins.insert(comparable(path));
            }
            if letter.starts_with(char::is_lowercase) {
                tree.assumed.push(path.to_owned());
            } else if letter == "S" {
                tree.skipped.push(path.to_owned());
            }
        }
        Ok(tree)
    }

    /// The uncommitted changes of the files that git tracks, for [`status::parse`].
    fn tracked_changes(&self, repo: &Path) -> Result<Vec<u8>, String> {
        let mut cmd = self.command(Some(repo));
        cmd.args(["status", "--porcelain=v2", "--branch", "--no-ahead-behind"]);
        cmd.args(["--untracked-files=no", "--no-renames"]);
        cmd.args(["--ignore-submodules=dirty", "-z"]);
        Ok(self.checked_output(cmd)?.stdout)
    }

    /// Fails when the files that git tracks have changed since `before`, or one of the `others` has.
    /// Whatever has been worked out from that would no longer be right.
    pub(super) fn refuse_meanwhile(
        &self,
        name: &str,
        before: &WorkTree,
        others: &[Stamped],
    ) -> Result<(), String> {
        let now = self.tracked_changes(before.repo)?;
        if status::parse(&now).head != before.status.head {
            return Err(format!(
                "這個 repo 的狀態剛剛改變了，所以沒有執行「{name}」。請確認後再試一次。"
            ));
        }
        let [old, now] = [&before.changes, &now].map(|list| String::from_utf8_lossy(list));
        // What git says about the branch names no files. It can change when something is fetched.
        let [old, now] = [&old, &now].map(|list| list.split('\0').collect::<HashSet<_>>());
        let changed = old.symmetric_difference(&now);
        let changed = changed.flat_map(|entry| status::parse(entry.as_bytes()).files);
        let edited = before.stamped.iter().chain(others);
        let edited = edited.filter(|file| !is_unchanged(before.repo, file));
        refuse(
            changed
                .map(|file| file.path)
                .chain(edited.map(|(path, _)| path.clone())),
            &format!("這些檔案剛剛又改變了，可能有其他程式正在寫入它們，所以沒有執行「{name}」"),
            "請再試一次。",
        )
    }

    /// What a `diff` or `log` between commits lists as changed. A renamed file counts as two.
    pub(super) fn writes(&self, repo: &Path, args: &[&str]) -> Result<Vec<Write>, String> {
        let (command, args) = args.split_at(1);
        let format = ["-z", "--raw", "--no-abbrev", "--no-renames"];
        let all = ["--ignore-submodules=none"];
        let list = self.list(repo, &[command, &format, &all, args, &["--"]].concat())?;
        let mut fields = list.into_iter();
        let mut writes = Vec::new();
        // For each change a colon, the old and the new mode, two ids and a letter, then the path.
        while let (Some(info), Some(path)) = (fields.next(), fields.next()) {
            let info: Vec<_> = info.trim_start_matches(':').split(' ').collect();
            let [old, new, _, id, ..] = info[..] else {
                continue;
            };
            let kinds = [old, new].map(Kind::of);
            writes.push(Write {
                path,
                // A file that becomes a submodule is deleted, and the other way round.
                submodule: kinds.iter().flatten().all(|kind| *kind == Kind::Submodule),
                is_added: kinds[0].is_none(),
                entry: format!("{new} {id}"),
            });
        }
        Ok(writes)
    }

    /// What merging `theirs` into `ours` writes, and what giving up that merge resets when there
    /// are conflicts.
    pub(super) fn merge_writes(
        &self,
        repo: &Path,
        ours: &str,
        theirs: &str,
    ) -> Result<Vec<Write>, String> {
        let (tree, conflicts) = self.merge_tree(repo, ours, theirs)?;
        let mut writes = self.writes(repo, &["diff", ours, &tree])?;
        // Git can leave a file with a conflict as it was, for example when only the other side has
        // deleted it.
        writes.extend(conflicts);
        Ok(writes)
    }

    /// The tree that merging `theirs` into `ours` makes, and the files with conflicts.
    pub(super) fn merge_tree(
        &self,
        repo: &Path,
        ours: &str,
        theirs: &str,
    ) -> Result<(String, Vec<Write>), String> {
        // In a partial clone, this can fetch files.
        let mut cmd = self.network_command(repo);
        cmd.args(["merge-tree", "--write-tree", "--no-messages", "-z"]);
        // A rebase needs no common history. A merge does, but that is for git to say.
        cmd.args(["--allow-unrelated-histories", ours, theirs]);
        let out = self.output(cmd, None)?;
        // With conflicts, the exit code is 1, as for some errors. Those print no tree.
        let printed = String::from_utf8_lossy(&out.stdout);
        let mut printed = printed.split_terminator('\0');
        let tree = printed.next().unwrap_or_default();
        if tree.is_empty() || !matches!(out.status.code(), Some(0 | 1)) {
            let error = text(&out);
            return Err(match error.contains("usage: git merge-tree") {
                true => "Merge 和 rebase 需要 git 2.38 以上的版本。".to_owned(),
                false => error,
            });
        }
        // For each version of a file with a conflict: the mode, the id, the stage, a tab and the
        // path.
        let conflicts = printed.filter_map(|entry| {
            let (version, path) = entry.split_once('\t')?;
            Some(Write {
                submodule: version.starts_with("160000 "),
                ..Write::file(path)
            })
        });
        Ok((tree.to_owned(), conflicts.collect()))
    }

    /// What a rebase writes when it makes the changes of `commits` again, one after the other. A
    /// file can come and go on the way. `commits` are arguments for `git log`, and `other` is the
    /// range of commits with the changes that they meet.
    pub(super) fn step_writes(
        &self,
        repo: &Path,
        commits: &[&str],
        other: &str,
    ) -> Result<Vec<Write>, String> {
        let changes = |args: &[&str]| {
            thread::scope(|scope| {
                let folders = scope.spawn(|| self.renamed_folders(repo, args));
                let writes = self.writes(repo, args);
                (writes, folders.join().expect("comparing panicked"))
            })
        };
        let (own, other) = thread::scope(|scope| {
            let other = scope.spawn(|| changes(&["diff", other]));
            // With some settings, git would not list the files of a first commit.
            let log = ["log", "--root", "--format=", "--no-show-signature"];
            let own = changes(&[&log, commits].concat());
            (own, other.join().expect("comparing panicked"))
        });
        let (mut writes, mut folders) = (own.0?, own.1?);
        // There is no such range without a common commit. Then nothing can have been renamed.
        let other = (other.0.unwrap_or_default(), other.1.unwrap_or_default());
        folders.extend(other.1);
        // When one side has renamed a folder, git also moves what the other side does in it.
        let mut moved = Vec::new();
        for write in writes.iter().chain(&other.0) {
            for (old, new) in &folders {
                if let Some(rest) = write.path.strip_prefix(old) {
                    moved.push(Write {
                        submodule: write.submodule,
                        ..Write::file(&format!("{new}{rest}"))
                    });
                }
            }
        }
        writes.extend(moved);
        Ok(writes)
    }

    /// The old and new names of folders that a `diff` or `log` shows as renamed, as far as that
    /// can be told from their files. All end with a slash, but for the top folder, which is empty.
    fn renamed_folders(
        &self,
        repo: &Path,
        args: &[&str],
    ) -> Result<BTreeSet<(String, String)>, String> {
        let (command, args) = args.split_at(1);
        // In a partial clone, this can fetch files.
        let mut cmd = self.network_command(repo);
        cmd.args(command).args(["-z", "--name-status"]);
        cmd.args(["--find-renames", "--diff-filter=R"]);
        cmd.args(args).arg("--");
        let list = self.checked_output(cmd)?;
        let list = String::from_utf8_lossy(&list.stdout);
        let list: Vec<_> = list.split_terminator('\0').collect();
        let mut folders = BTreeSet::new();
        // For each file the letter R with a number, and both names.
        for [_, old, new] in list.as_chunks().0 {
            let (mut old, mut new) = (parent(old), parent(new));
            while old != new && !old.is_empty() {
                folders.insert((old.to_owned(), new.to_owned()));
                let (old_parent, new_parent) = (parent(old), parent(new));
                // The folder around it has been renamed only if this one has kept its own name.
                if old[old_parent.len()..] != new[new_parent.len()..] {
                    break;
                }
                (old, new) = (old_parent, new_parent);
            }
        }
        Ok(folders)
    }

    /// The files that differ. A renamed one counts as two. Submodules are left out, because git
    /// does not touch their files.
    pub(super) fn changed_files(&self, repo: &Path, args: &[&str]) -> Result<Vec<String>, String> {
        // With another setting, git also lists files of which only the date has changed.
        let diff = ["-c", "diff.autoRefreshIndex=true", "diff"];
        let format = ["-z", "--name-only", "--no-renames", "--ignore-submodules"];
        self.list(repo, &[&diff[..], &format, args, &["--"]].concat())
    }

    /// Names the files that git was going to write and has left neither as they were nor as they
    /// should be, because it could not write one of them. `is_saved` tells whether the stash has
    /// the uncommitted changes that the user had before.
    pub(super) fn half_written(
        &self,
        before: &WorkTree,
        writes: &[Write],
        result: &Result<String, String>,
        is_saved: bool,
    ) -> Option<String> {
        let (Ok(message) | Err(message)) = result;
        let failed = result.is_err() && operation(before.repo).is_none();
        if !failed && !has_write_errors(message) {
            return None;
        }
        let now = self.work_tree(before.repo).ok()?;
        let own: HashSet<_> = before.status.files.iter().map(|file| &file.path).collect();
        // When git could only not move the branch, the changes are staged as well. Those of a merge
        // or rebase that has stopped are as they should be.
        let is_staged = |file: &&FileChange| failed && file.staged.is_some();
        let written = match is_saved {
            true => self.written(
                &now,
                writes.iter().filter(|write| own.contains(&write.path)),
            ),
            false => HashSet::new(),
        };
        let is_changed = |file: &&FileChange| match own.contains(&file.path) {
            // A rebase then puts the changes of the user in the files of the other branch. But what
            // another program has written since then is not in the stash.
            true => is_saved && is_staged(file) || written.contains(&file.path),
            false => is_staged(file) || file.unstaged.is_some() && !file.conflicted,
        };
        let changed = now.status.files.iter().filter(is_changed);
        let changed: HashSet<_> = changed.map(|file| &file.path).collect();
        let files = writes.iter().filter(|write| !write.submodule);
        let files = files.filter_map(|write| match changed.contains(&write.path) {
            true => Some(write.path.clone()),
            false if own.contains(&write.path) => None,
            false => now.in_the_way(write),
        });
        let reason = match result {
            Ok(_) => {
                "git 已經做完，但沒辦法寫入或刪除這些檔案，\
                 所以它們的內容和目前的分支不一致（不是你改的）"
            }
            Err(_) if is_saved => {
                "git 中途失敗，這些檔案只做到一半，內容和目前的分支不一致，\
                 裡面也可能有你還沒提交的修改"
            }
            Err(_) => "git 中途失敗，這些檔案只做到一半，內容和目前的分支不一致（不是你改的）",
        };
        let restore = match failed {
            true => "git restore --staged --worktree",
            false => "git restore",
        };
        let remedy =
            format!("請先排除下面的問題，再到終端機用 {restore} 還原它們；多出來的檔案請刪除。");
        refuse(files, reason, &remedy).err()
    }

    /// The files that are there as git was going to write them.
    fn written<'a>(
        &self,
        tree: &WorkTree,
        writes: impl Iterator<Item = &'a Write>,
    ) -> HashSet<String> {
        let files = writes.filter(|write| tree.has_file(&write.path));
        let files: Vec<_> = files.cloned().collect();
        let others = self.differing(tree.repo, files.clone(), &[], None);
        let others = others.unwrap_or_else(|_| files.clone());
        let written = files.into_iter().filter(|file| !others.contains(file));
        written.map(|file| file.path).collect()
    }
}

/// The checks before git starts. `name` is what the user has chosen to do.
impl WorkTree<'_> {
    /// Fails in the middle of a merge, rebase or cherry-pick, and when there are conflicts.
    pub(super) fn refuse_unfinished(&self) -> Result<(), String> {
        let has_conflicts = self.status.files.iter().any(|file| file.conflicted);
        match has_conflicts || self.is_picking || operation(self.repo).is_some() {
            true => Err(UNFINISHED.to_owned()),
            false => Ok(()),
        }
    }

    pub(super) fn refuse_staged(&self, name: &str) -> Result<(), String> {
        // `git add --intent-to-add` stages a new file without its content.
        let is_staged = |file: &&FileChange| file.staged.is_some() || file.unstaged == Some('A');
        let staged = self.status.files.iter().filter(is_staged);
        refuse(
            staged.map(|file| file.path.clone()),
            &format!("這些檔案有已暫存但還沒提交的修改，所以沒有執行「{name}」"),
            "請先提交、取消暫存，或用「Stash」收起來，再試一次。",
        )
    }

    /// Fails when new files are staged without their content. Git cannot put them aside.
    pub(super) fn refuse_without_content(&self, name: &str) -> Result<(), String> {
        let files = self.status.files.iter();
        refuse(
            files
                .filter(|file| file.unstaged == Some('A'))
                .map(|file| file.path.clone()),
            &format!(
                "這些新檔案只加入了名稱（git add --intent-to-add），還沒暫存內容，\
                 git 沒辦法收起來，所以沒有執行「{name}」"
            ),
            "請先暫存或取消暫存它們，再試一次。",
        )
    }

    /// Fails before the first commit of a branch, because git compares changes with a commit.
    pub(super) fn refuse_without_commit(&self, name: &str) -> Result<(), String> {
        match &self.status.head {
            Some(_) => Ok(()),
            None => Err(format!(
                "目前的分支還沒有任何 commit，所以沒有執行「{name}」。請先提交一次，再試一次。"
            )),
        }
    }

    /// Fails when one of two files whose names differ only in case looks changed. Git would put a
    /// change aside that is none, and never bring it back.
    pub(super) fn refuse_twins(&self, name: &str) -> Result<(), String> {
        let files = self.status.files.iter().map(|file| file.path.clone());
        refuse(
            files.filter(|path| self.twins.contains(&comparable(path))),
            &format!(
                "這些檔案在 git 裡各有兩個只差大小寫的名稱，在這台電腦上卻是同一個檔案，\
                 git 分不清楚改的是哪一個，所以沒有執行「{name}」"
            ),
            "請先在終端機用 git 改掉或刪除其中一個名稱並提交，再試一次。",
        )
    }

    /// Fails when git has been told to take files for unchanged. It could reset them.
    pub(super) fn refuse_assumed(&self, name: &str) -> Result<(), String> {
        let assumed = self.assumed.iter().filter(|path| self.exists(path));
        refuse(
            assumed.cloned(),
            &format!(
                "這些檔案設定了 assume-unchanged，git 看不出裡面有沒有你的修改，\
                 「{name}」可能會還原它們，所以沒有執行"
            ),
            "請先用 git update-index --no-assume-unchanged 取消設定，再試一次。",
        )
    }

    /// Fails when git could not bring back files with uncommitted changes, or some of the `others`,
    /// once it has reset them. On Windows, it saves a file of 4 GB without a word, but it cannot read
    /// that again.
    pub(super) fn refuse_too_large(&self, name: &str, others: &[Stamped]) -> Result<(), String> {
        let is_too_large = |(_, found): &&Stamped| {
            cfg!(windows) && found.is_some_and(|(size, _)| size > u32::MAX.into())
        };
        let large = self.stamped.iter().chain(others).filter(is_too_large);
        refuse(
            large.map(|(path, _)| path.clone()),
            &format!(
                "這些檔案有 4 GB 以上，git 在 Windows 上存得進去卻讀不回來，所以沒有執行「{name}」"
            ),
            "請先把它們移到別的地方，再試一次。",
        )
    }

    /// Fails when writing the files would replace something that git does not know about.
    pub(super) fn refuse_to_overwrite(&self, name: &str, writes: &[Write]) -> Result<(), String> {
        // A rebase can write the same file several times.
        let places = writes
            .iter()
            .map(|write| ((&write.path, write.submodule), write));
        let places: BTreeMap<_, _> = places.collect();
        let others = places.values().filter_map(|write| self.in_the_way(write));
        refuse_to_lose(name, others)?;
        self.refuse_hidden(name, writes)
    }

    /// Fails when git has been told not to look at some of the files.
    pub(super) fn refuse_hidden(&self, name: &str, writes: &[Write]) -> Result<(), String> {
        let written = files_of(writes);
        let hidden = self.assumed.iter().chain(&self.skipped);
        let hidden = hidden.filter(|path| written.contains(path.as_str()) && self.exists(path));
        refuse(
            hidden.cloned(),
            &format!(
                "這些檔案設定了 assume-unchanged 或 skip-worktree，git 看不出裡面有沒有你的修改，\
                 而「{name}」會改到它們，所以沒有執行"
            ),
            "請先用 git update-index --no-assume-unchanged 或 --no-skip-worktree 取消設定，再試一次。",
        )
    }

    /// Fails when resetting the files would delete more than their own content, which has been saved
    /// before: git makes room for a file by deleting the folder that has taken its place, and it
    /// follows a link to another folder. It also deletes a file that has taken the place of a
    /// submodule, and does not save that.
    pub(super) fn refuse_to_delete(&self, name: &str, files: &[Write]) -> Result<(), String> {
        let is_saved = |file: &&Write| {
            self.kind(&file.path) != Some(Kind::Submodule) && self.has_file(&file.path)
        };
        let others = files.iter().filter(|file| !is_saved(file));
        refuse_to_lose(name, others.filter_map(|file| self.in_the_way(file)))
    }

    /// Fails when files with uncommitted changes are among those that will be different.
    pub(super) fn refuse_to_change(&self, name: &str, writes: &[Write]) -> Result<(), String> {
        let written = files_of(writes);
        let uncommitted = self.status.files.iter().map(|file| &file.path);
        let both = uncommitted.filter(|path| written.contains(path.as_str()));
        refuse_changed(name, both.cloned())
    }

    /// Fails when another git is at work, or was killed and has left its lock behind. Git itself
    /// notices that only when it wants to move the branch, after it has changed all files.
    pub(super) fn refuse_other_git(&self, name: &str) -> Result<(), String> {
        let lock = git_dir(self.repo).join("HEAD.lock");
        match lock.exists() {
            true => Err(format!(
                "可能有其他 git 程式正在使用這個 repo，所以沒有執行「{name}」。\
                 請等它結束，再試一次。如果沒有，就是之前的 git 沒有正常結束：\
                 請刪除它留下的 {}，再試一次。",
                lock.display()
            )),
            false => Ok(()),
        }
    }

    /// Fails when git could not write the files, because another program has them open.
    pub(super) fn refuse_locked(&self, name: &str, writes: &[Write]) -> Result<(), String> {
        let files = files_of(writes).into_iter();
        let locked = files.filter(|path| is_locked(&self.repo.join(path)));
        refuse(
            locked.map(str::to_owned),
            &format!("這些檔案正被其他程式使用，「{name}」沒辦法更新它們，所以沒有執行"),
            "請先關閉使用它們的程式，再試一次。",
        )
    }

    /// Fails when the user has unstaged some of the files that git has staged for a merge or for
    /// the commit that a rebase has reached. Their changes would be missing from it or, if it
    /// `is_given_up`, would stay.
    pub(super) fn refuse_unstaged(
        &self,
        name: &str,
        merged: Vec<String>,
        is_given_up: bool,
    ) -> Result<(), String> {
        let is_unstaged = |path: &String| {
            let mut changed = self.status.files.iter();
            match changed.find(|file| file.path == *path) {
                Some(file) => file.staged.is_none(),
                // A new file is not tracked then.
                None => !self.tracks(path) && self.exists(path),
            }
        };
        refuse(
            merged.into_iter().filter(is_unstaged),
            &format!(
                "這些檔案的修改也屬於進行中的 merge 或 rebase，但沒有暫存，所以沒有執行「{name}」"
            ),
            match is_given_up {
                // Whatever is staged goes away.
                true => {
                    "如果不需要這些修改，請先在「變更」分頁暫存它們，再試一次，它們會一起消失；\
                     如果需要，請先複製到別的地方。"
                }
                false => {
                    "請先在「變更」分頁暫存它們，再試一次。\
                     如果是故意不要這些修改，請先還原或移走這些檔案。"
                }
            },
        )
    }

    /// The files with uncommitted changes, for a command that resets them.
    pub(super) fn uncommitted(&self) -> impl Iterator<Item = Write> {
        self.status.files.iter().map(|file| Write {
            submodule: file.submodule,
            ..Write::file(&file.path)
        })
    }

    /// The file or folder that git does not track and that stands where it is going to write.
    ///
    /// `git ls-files --others` would not do: it does not look into other repositories inside of
    /// this one.
    pub(super) fn in_the_way(&self, write: &Write) -> Option<String> {
        let (place, found) = self.obstacle(&write.path)?;
        if found.is_dir() {
            return (!write.submodule && self.has_untracked(&place)).then_some(place);
        }
        let is_tracked = match self.kind(&place) {
            Some(Kind::File) => !found.is_symlink(),
            // Where links are not possible, git writes a file instead.
            Some(Kind::Link) => !is_junction(&self.repo.join(&place)),
            Some(Kind::Submodule) | None => false,
        };
        (!is_tracked).then_some(place)
    }

    /// Whether git has been told to leave this file alone, as in a sparse checkout.
    pub(super) fn is_skipped(&self, path: &str) -> bool {
        self.skipped.iter().any(|skipped| skipped == path)
    }

    /// Whether there is an ordinary file at this path.
    pub(super) fn has_file(&self, path: &str) -> bool {
        let found = self.obstacle(path);
        found.is_some_and(|(place, found)| place == path && found.is_file())
    }

    /// What is already there: all of the path, or a file or link where one of its folders should be.
    pub(super) fn obstacle(&self, path: &str) -> Option<(String, Metadata)> {
        let mut place = String::new();
        let mut names = path.split('/').peekable();
        while let Some(name) = names.next() {
            if !place.is_empty() {
                place.push('/');
            }
            place.push_str(name);
            let is_last = names.peek().is_none();
            if !is_last && self.folders.borrow().contains(&place) {
                continue;
            }
            let found = self.repo.join(&place).symlink_metadata().ok()?;
            // A link to a folder, such as a junction, is none.
            if is_last || !found.is_dir() {
                return Some((place, found));
            }
            self.folders.borrow_mut().insert(place.clone());
        }
        None
    }

    /// Whether there are files in the folder that git does not track.
    fn has_untracked(&self, folder: &str) -> bool {
        let Ok(entries) = fs::read_dir(self.repo.join(folder)) else {
            return true;
        };
        entries.flatten().any(|entry| {
            let path = format!("{folder}/{}", entry.file_name().to_string_lossy());
            match entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                true => self.has_untracked(&path),
                false => !self.tracks(&path),
            }
        })
    }

    fn track(&mut self, path: &str, kind: Kind) -> Option<(String, Kind)> {
        self.tracked
            .insert(comparable(path), (path.to_owned(), kind))
    }

    /// From now on, treats a file that git has written like those that it tracks.
    pub(super) fn track_file(&mut self, path: &str) {
        self.track(path, Kind::File);
    }

    /// What git tracks under this name, whatever its case is.
    fn kind(&self, path: &str) -> Option<Kind> {
        self.tracked.get(&comparable(path)).map(|(_, kind)| *kind)
    }

    fn tracks(&self, path: &str) -> bool {
        self.kind(path).is_some()
    }

    /// The name under which git tracks a file. On the disk, it can have another case.
    pub(super) fn tracked_name(&self, path: &str) -> Option<&str> {
        let tracked = self.tracked.get(&comparable(path));
        tracked.map(|(name, _)| name.as_str())
    }

    fn exists(&self, path: &str) -> bool {
        self.repo.join(path).symlink_metadata().is_ok()
    }
}

/// The folder that a file or folder is in, with a slash at its end. Empty for the top one.
fn parent(path: &str) -> &str {
    let name = path.trim_end_matches('/').rfind('/');
    name.map_or("", |slash| &path[..=slash])
}

/// Whether this is a junction. For git, that is an ordinary folder, and to get rid of it, git
/// deletes the files in the folder that it leads to.
fn is_junction(place: &Path) -> bool {
    // Unlike the links that people commit, it always has a full path.
    cfg!(windows) && fs::read_link(place).is_ok_and(|target| target.is_absolute())
}

/// The paths without those of submodules.
fn files_of(writes: &[Write]) -> HashSet<&str> {
    let files = writes.iter().filter(|write| !write.submodule);
    files.map(|write| write.path.as_str()).collect()
}

/// On Windows, names that differ only in case are the same file.
pub(super) fn comparable(path: &str) -> String {
    match cfg!(windows) {
        true => path.to_lowercase(),
        false => path.to_owned(),
    }
}

/// Whether git has printed that it could not write or delete a file. It may still have called that
/// a success.
pub(super) fn has_write_errors(message: &str) -> bool {
    let errors = ["error: unable to ", "warning: unable to unlink "];
    let mut lines = message.lines();
    lines.any(|line| errors.iter().any(|error| line.starts_with(error)))
}

/// Whether another program has the file open in a way that keeps git from replacing it, or is that
/// file itself.
#[cfg(windows)]
fn is_locked(file: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    // When a program is running, Windows refuses to delete its file, but not to open it for that.
    const DELETE_OR_WRITE: u32 = 0x0001_0000 | 0x0002;
    const ERROR_SHARING_VIOLATION: i32 = 32;
    let mut options = fs::OpenOptions::new();
    let opened = options.access_mode(DELETE_OR_WRITE).open(file);
    opened.is_err_and(|error| error.raw_os_error() == Some(ERROR_SHARING_VIOLATION))
}

/// Elsewhere, an open file can be replaced.
#[cfg(not(windows))]
fn is_locked(_: &Path) -> bool {
    false
}

pub(super) fn stamped(repo: &Path, path: &str) -> Stamped {
    let found = repo.join(path).symlink_metadata();
    let time = |found: Metadata| Some((found.len(), found.modified().ok()?));
    (path.to_owned(), found.ok().and_then(time))
}

/// Whether nobody has changed a file since then.
pub(super) fn is_unchanged(repo: &Path, file: &Stamped) -> bool {
    stamped(repo, &file.0) == *file
}

/// Fails if there are any files. They have uncommitted changes and would be written.
pub(super) fn refuse_changed(
    name: &str,
    files: impl Iterator<Item = String>,
) -> Result<(), String> {
    refuse(
        files,
        &format!("這些檔案有還沒提交的修改，而「{name}」也會改到它們，所以沒有執行"),
        "請先提交這些修改，或用「Stash」收起來，再試一次。",
    )
}

/// Fails if there is anything that git does not know about and would overwrite or delete.
fn refuse_to_lose(name: &str, places: impl Iterator<Item = String>) -> Result<(), String> {
    refuse(
        places,
        &format!(
            "這些檔案或資料夾沒有受 git 管理（可能列在 .gitignore），\
             「{name}」可能會蓋掉或刪除它們，所以沒有執行"
        ),
        "請先把它們移到別的地方，再試一次。",
    )
}

/// Fails if there are any files, and lists the first few between the reason and the remedy.
pub(super) fn refuse(
    files: impl Iterator<Item = String>,
    reason: &str,
    remedy: &str,
) -> Result<(), String> {
    const MAX: usize = 10;
    let files: BTreeSet<_> = files.collect();
    if files.is_empty() {
        return Ok(());
    }
    let mut lines: Vec<_> = files.iter().take(MAX).map(|f| format!("- {f}")).collect();
    if files.len() > MAX {
        lines.push(format!("- 還有 {} 個", files.len() - MAX));
    }
    Err(format!("{reason}：\n{}\n{remedy}", lines.join("\n")))
}

#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn a_running_program_is_in_use() {
        assert!(super::is_locked(&std::env::current_exe().unwrap()));
    }
}

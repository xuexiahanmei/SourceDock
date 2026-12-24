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
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::thread;

use super::operation::operation;
use super::{Git, UNFINISHED, text};
use crate::status::{self, FileChange, Status};

/// A file that git writes or deletes, or a submodule for which it notes another commit.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Write {
    pub(super) path: String,
    /// Git leaves the folder of a submodule as it is.
    submodule: bool,
}

impl Write {
    pub(super) fn file(path: &str) -> Self {
        Write {
            path: path.to_owned(),
            submodule: false,
        }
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

/// The files of a repository, as far as something in them could be lost.
pub(super) struct WorkTree<'a> {
    pub(super) repo: &'a Path,
    /// Its files are only those that git tracks.
    pub(super) status: Status,
    /// What git tracks, by [`comparable`] path.
    tracked: HashMap<String, Kind>,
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
        let mut status = self.command(Some(repo));
        status.args(["status", "--porcelain=v2", "--branch", "--no-ahead-behind"]);
        status.args(["--untracked-files=no", "--no-renames"]);
        status.args(["--ignore-submodules=dirty", "-z"]);
        let (tracked, status) = thread::scope(|scope| {
            let tracked = scope.spawn(|| self.list(repo, &["ls-files", "-v", "--stage", "-z"]));
            let status = self.checked_output(status);
            (tracked.join().expect("listing the files panicked"), status)
        });
        let mut tree = WorkTree {
            repo,
            status: status::parse(&status?.stdout),
            tracked: HashMap::new(),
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
            {
                tree.tracked.insert(comparable(path), kind);
            }
            if letter.starts_with(char::is_lowercase) {
                tree.assumed.push(path.to_owned());
            } else if letter == "S" {
                tree.skipped.push(path.to_owned());
            }
        }
        Ok(tree)
    }

    /// What a `diff` or `log` between commits lists as changed. A renamed file counts as two.
    pub(super) fn writes(&self, repo: &Path, args: &[&str]) -> Result<Vec<Write>, String> {
        let (command, args) = args.split_at(1);
        let format = ["-z", "--raw", "--no-renames", "--ignore-submodules=none"];
        let list = self.list(repo, &[command, &format, args, &["--"]].concat())?;
        let mut fields = list.into_iter();
        let mut writes = Vec::new();
        // For each change a colon, the old and the new mode, two ids and a letter, then the path.
        while let (Some(info), Some(path)) = (fields.next(), fields.next()) {
            let mut kinds = info.trim_start_matches(':').split(' ').map(Kind::of);
            let (old, new) = (kinds.next().flatten(), kinds.next().flatten());
            let submodule = new.or(old) == Some(Kind::Submodule);
            writes.push(Write { path, submodule });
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
        let mut writes = self.writes(repo, &["diff", ours, tree])?;
        // Git can leave a file with a conflict as it was, for example when only the other side has
        // deleted it. For each version of such a file: the mode, the id, the stage, a tab and the
        // path.
        writes.extend(printed.filter_map(|entry| {
            let (version, path) = entry.split_once('\t')?;
            Some(Write {
                path: path.to_owned(),
                submodule: version.starts_with("160000 "),
            })
        }));
        Ok(writes)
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
                    let path = format!("{new}{rest}");
                    let submodule = write.submodule;
                    moved.push(Write { path, submodule });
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

    /// Puts the uncommitted changes that `stash` holds back into the files that no longer have
    /// them. Returns `false` when they cannot come back without replacing something else.
    ///
    /// `git stash apply` would not do: it refuses when a file always looks changed to git, for
    /// example because of its line endings.
    pub(super) fn bring_back(&self, repo: &Path, stash: &str) -> Result<bool, String> {
        let [before, index] = ["^1", "^2"].map(|parent| format!("{stash}{parent}"));
        if !self.changed_files(repo, &[&before, &index])?.is_empty() {
            // What was staged would no longer be.
            return Ok(false);
        }
        let changed = self.changed_files(repo, &[&before, stash])?;
        let missing = || -> Result<Vec<String>, String> {
            let mut files = self.changed_files(repo, &[stash])?;
            files.retain(|path| changed.contains(path));
            Ok(files)
        };
        let files = missing()?;
        if files.is_empty() {
            return Ok(true);
        }
        let tree = self.work_tree(repo)?;
        let moved = self.changed_files(repo, &[&before, "HEAD"])?;
        let is_newer = |path: &String| {
            let looks_changed = tree.status.files.iter().any(|file| file.path == *path);
            moved.contains(path)
                || tree.in_the_way(&Write::file(path)).is_some()
                || (looks_changed && !self.is_as_committed(repo, path))
        };
        if files.iter().any(is_newer) {
            return Ok(false);
        }
        let restore = ["restore", "--worktree", "--source", stash];
        self.change_index(repo, &restore, &files)?;
        Ok(missing()?.is_empty())
    }

    /// Whether a file is missing or exactly as git writes it, even if it looks changed to git.
    fn is_as_committed(&self, repo: &Path, path: &str) -> bool {
        let Ok(content) = fs::read(repo.join(path)) else {
            return repo.join(path).symlink_metadata().is_err();
        };
        let mut cmd = self.command(Some(repo));
        cmd.args(["cat-file", "--filters", &format!("HEAD:{path}")]);
        self.checked_output(cmd)
            .is_ok_and(|committed| committed.stdout == content)
    }

    /// Names the files that git was going to write and has left neither as they were nor as they
    /// should be, because it could not write one of them.
    pub(super) fn half_written(
        &self,
        before: &WorkTree,
        writes: &[Write],
        result: &Result<String, String>,
    ) -> Option<String> {
        let (Ok(message) | Err(message)) = result;
        let failed = result.is_err() && operation(before.repo).is_none();
        if !failed && !has_write_errors(message) {
            return None;
        }
        let now = self.work_tree(before.repo).ok()?;
        let before: HashSet<_> = before.status.files.iter().map(|file| &file.path).collect();
        let changed = now.status.files.iter();
        let changed = changed.filter(|file| file.unstaged.is_some() && !file.conflicted);
        let changed: HashSet<_> = changed.map(|file| &file.path).collect();
        let files = writes
            .iter()
            .filter(|write| !write.submodule && !before.contains(&write.path))
            .filter_map(|write| match changed.contains(&write.path) {
                true => Some(write.path.clone()),
                false => now.in_the_way(write),
            });
        refuse(
            files,
            "git 中途失敗，這些檔案只做到一半，內容和目前的分支不一致（不是你改的）",
            "請先排除下面的問題，再到終端機用 git restore 還原它們；多出來的檔案請刪除。",
        )
        .err()
    }
}

/// The checks before git starts. `name` is what the user has chosen to do.
impl WorkTree<'_> {
    /// Fails in the middle of a merge or rebase, and when there are conflicts.
    pub(super) fn refuse_unfinished(&self) -> Result<(), String> {
        let has_conflicts = self.status.files.iter().any(|file| file.conflicted);
        match has_conflicts || operation(self.repo).is_some() {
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
            "請先提交或取消暫存，再試一次。",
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

    /// Fails when writing the files would replace something that git does not know about.
    pub(super) fn refuse_to_overwrite(&self, name: &str, writes: &[Write]) -> Result<(), String> {
        // A rebase can write the same file several times.
        let places: BTreeSet<_> = writes.iter().collect();
        refuse(
            places.iter().filter_map(|write| self.in_the_way(write)),
            &format!(
                "這些檔案或資料夾沒有受 git 管理（可能列在 .gitignore），\
                 「{name}」可能會蓋掉或刪除它們，所以沒有執行"
            ),
            "請先把它們移到別的地方，再試一次。",
        )?;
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

    /// Fails when files with uncommitted changes are among those that will be different.
    pub(super) fn refuse_to_change(&self, name: &str, writes: &[Write]) -> Result<(), String> {
        let written = files_of(writes);
        let uncommitted = self.status.files.iter().map(|file| &file.path);
        let both = uncommitted.filter(|path| written.contains(path.as_str()));
        refuse(
            both.cloned(),
            &format!("這些檔案有還沒提交的修改，而「{name}」也會改到它們，所以沒有執行"),
            "請先提交這些修改，再試一次。",
        )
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
                None => !self.tracked.contains_key(&comparable(path)) && self.exists(path),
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
            path: file.path.clone(),
            submodule: self.tracked.get(&comparable(&file.path)) == Some(&Kind::Submodule),
        })
    }

    /// The file or folder that git does not track and that stands where it is going to write.
    ///
    /// `git ls-files --others` would not do: it does not look into other repositories inside of
    /// this one.
    fn in_the_way(&self, write: &Write) -> Option<String> {
        let mut place = String::new();
        for name in write.path.split('/') {
            if !place.is_empty() {
                place.push('/');
            }
            place.push_str(name);
            if self.folders.borrow().contains(&place) {
                continue;
            }
            let found = self.repo.join(&place).symlink_metadata().ok()?;
            // A link to a folder, such as a junction, is none.
            if found.is_dir() {
                self.folders.borrow_mut().insert(place.clone());
                continue;
            }
            let is_tracked = match self.tracked.get(&comparable(&place)) {
                Some(Kind::File) => !found.is_symlink(),
                // Where links are not possible, git writes a file instead.
                Some(Kind::Link) => !is_junction(&self.repo.join(&place)),
                Some(Kind::Submodule) | None => false,
            };
            return (!is_tracked).then_some(place);
        }
        (!write.submodule && self.has_untracked(&place)).then_some(place)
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
                false => !self.tracked.contains_key(&comparable(&path)),
            }
        })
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
fn comparable(path: &str) -> String {
    match cfg!(windows) {
        true => path.to_lowercase(),
        false => path.to_owned(),
    }
}

/// Whether git has printed that it could not write or delete a file.
fn has_write_errors(message: &str) -> bool {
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

//! Puts uncommitted changes aside and brings them back.
//!
//! Git can lose something on the way:
//! - `git stash push` saves new files, and then deletes whatever it finds that it does not track.
//!   That includes files that have come since, and the `.git` folder of a damaged repository.
//! - It resets the other files. That deletes a new folder that has taken the place of a file, with
//!   the ignored files in it. It also resets files that it has been told to take for unchanged,
//!   although it has not saved their changes.
//! - When a file is in use, it stops halfway.
//! - `git stash apply` overwrites ignored files. It merges with what is staged now, so there can be
//!   conflicts that nobody expects. It writes `.gitattributes` after files that depend on it. When
//!   a file always looks changed, it brings back only the new files.
//! - With `--index`, it first unstages whatever is staged now, even if it then refuses to go on.
//!
//! So SourceDock lets git save the changes without touching the files. It checks them before git
//! resets or writes any, as it does for branches, and deletes only what has been saved. It works
//! out itself what a stash becomes on the newest commit, and leaves only conflicts to
//! `git stash apply`. A stash is deleted only when everything in it is back.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs::{self, File};
use std::hash::{BuildHasher, Hasher, RandomState};
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use std::process::{self, Command};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::{iter, mem, thread};

use serde::Serialize;

use super::operation::git_dir;
use super::work_tree::{
    Stamped, WorkTree, Write, comparable, has_write_errors, is_unchanged, refuse, refuse_changed,
    stamped,
};
use super::{Failure, Git, OpResult, explain, noted, on_screen, text};
use crate::status::FileChange;

/// Uncommitted changes that have been put aside.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Stash {
    /// The commit that git keeps them in. Its place in the list can change at any time.
    pub id: String,
    /// What the user has written about them. Empty when there is nothing.
    pub message: String,
    /// The branch that they were made on, if git has noted one.
    pub branch: Option<String>,
    /// In seconds since 1970.
    pub time: i64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UnstashResult {
    #[serde(flatten)]
    pub result: OpResult,
    /// The files that would have conflicts. Nothing has been done then, because the user has to be
    /// asked first.
    pub conflicts: Vec<String>,
}

/// The commits that belong to a stash. Its own has the files as they were.
struct Parts {
    /// The commit that the changes were made on.
    before: String,
    /// Has the files as they were staged.
    index: String,
    /// Has the new files, if they were put aside as well.
    new: Option<String>,
}

/// What has to be done to bring a stash back.
struct Plan {
    /// The tree with the attributes that count afterwards, if the stash changes them.
    attributes: Option<String>,
    /// The files that differ from the newest commit afterwards, and those with conflicts.
    changes: Vec<Write>,
    /// Those of them that do not have the changes yet.
    writes: Vec<Write>,
    /// Those of them that are deleted.
    deleted: Vec<Stamped>,
    /// Those that have the changes already, because git has failed halfway the last time.
    done: HashSet<String>,
    conflicts: Vec<String>,
    /// The new files that were put aside as well.
    new: Vec<Write>,
    /// What has to be staged.
    staged: Vec<Write>,
    /// Those that cannot be staged, because that would need a decision.
    unclear: Vec<String>,
    /// Those that are staged now, but neither as they are in the files afterwards nor as they were
    /// staged.
    foreign: HashSet<String>,
    /// Those that have been changed in the stash, but are as in the newest commit afterwards.
    left_out: Vec<String>,
}

/// What git has saved before it resets the files.
struct Saved {
    /// The commit that has only the changes of the files that git tracks, if there are any.
    changes: Option<String>,
    /// The commit that has everything.
    stash: String,
    /// The new files in it.
    new: Vec<Stamped>,
    /// The new files that git has left out, because it does not allow their names.
    left_out: Vec<String>,
}

/// An index of its own for git. The file is deleted afterwards.
struct OwnIndex<'a> {
    repo: &'a Path,
    file: PathBuf,
}

impl<'a> OwnIndex<'a> {
    fn new(repo: &'a Path) -> Self {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let name = format!("sourcedock-{}-{count}.index", process::id());
        let file = git_dir(repo).join(name);
        // Another process can have ended before it has deleted its own.
        let _ = fs::remove_file(&file);
        OwnIndex { repo, file }
    }

    /// A command that uses this one instead of the index of the repository.
    fn command(&self, git: &Git, args: &[&str]) -> Command {
        let mut cmd = git.command(Some(self.repo));
        cmd.env("GIT_INDEX_FILE", &self.file).args(args);
        cmd
    }
}

impl Drop for OwnIndex<'_> {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.file);
    }
}

/// What the user chooses to bring a stash back.
const NAME: &str = "放回來";
const NOTHING: &str = "沒有可以收起來的修改，所以沒有執行。";

impl Git {
    /// The newest one comes first.
    pub fn stashes(&self, repo: &Path) -> Result<Vec<Stash>, String> {
        let format = ["--encoding=UTF-8", "--format=%H%x00%ct%x00%gs%x00%s"];
        let list = self.list(repo, &[&["stash", "list", "-z"], &format[..]].concat())?;
        let stash = |[id, time, note, subject]: &[String; 4]| {
            // Git notes this when a deleted one is put back with the command that `drop_stash`
            // names. The commit still has the text from before.
            let (branch, message) = parse_note(match note.as_str() {
                "Created via \"git stash store\"." => subject,
                note => note,
            });
            Stash {
                id: id.clone(),
                message: message.to_owned(),
                branch: branch.map(str::to_owned),
                time: time.parse().unwrap_or_default(),
            }
        };
        Ok(list.as_chunks().0.iter().map(stash).collect())
    }

    /// The files that a stash changes, as changes that are not staged. Only those of which nothing
    /// but the staged version is different are staged.
    pub fn stash_files(&self, repo: &Path, stash: &str) -> Result<Vec<FileChange>, String> {
        let parts = self.parts(repo, stash)?;
        let (changed, staged, new) = thread::scope(|scope| {
            let new = scope.spawn(|| self.new_files(repo, stash, &parts));
            let staged = scope.spawn(|| self.changes_since(repo, &parts.before, &parts.index));
            let changed = self.changes_since(repo, &parts.before, stash);
            let staged = staged.join().expect("comparing panicked");
            let new = new.join().expect("listing the files panicked");
            (changed, staged, new)
        });
        let (mut files, mut staged) = (changed?, staged?);
        let names = files
            .iter()
            .flat_map(|file| [Some(&file.path), file.orig_path.as_ref()]);
        let names: HashSet<_> = names.flatten().cloned().collect();
        staged.retain(|file| !names.contains(&file.path));
        files.extend(staged.into_iter().map(|file| FileChange {
            staged: file.unstaged,
            unstaged: None,
            ..file
        }));
        files.extend(new?.into_iter().map(|file| FileChange {
            path: file.path,
            unstaged: Some('?'),
            ..Default::default()
        }));
        Ok(files)
    }

    /// The files that differ between two commits, as changes that are not staged.
    fn changes_since(&self, repo: &Path, old: &str, new: &str) -> Result<Vec<FileChange>, String> {
        let format = ["-z", "--name-status", "--find-renames"];
        let both = ["--ignore-submodules=none", old, new, "--"];
        let list = self.list(repo, &[&["diff"], &format[..], &both].concat())?;
        let mut fields = list.into_iter();
        let mut files = Vec::new();
        while let (Some(kind), Some(path)) = (fields.next(), fields.next()) {
            let letter = kind.chars().next();
            // A renamed file has two names, the old one first.
            let (path, orig_path) = match letter {
                Some('R') => (fields.next().unwrap_or_default(), Some(path)),
                _ => (path, None),
            };
            files.push(FileChange {
                path,
                orig_path,
                unstaged: letter,
                ..Default::default()
            });
        }
        Ok(files)
    }

    /// Puts all uncommitted changes aside, so that the files are as in the newest commit. New files
    /// stay, unless they are to be put aside as well.
    pub fn stash(&self, repo: &Path, message: &str, with_new: bool) -> OpResult {
        OpResult::of(|| -> Result<String, Failure> {
            let (tree, new, commit) = thread::scope(|scope| {
                let new = scope.spawn(|| match with_new {
                    true => self.untracked(repo),
                    false => Ok((Vec::new(), String::new())),
                });
                let commit = scope.spawn(|| {
                    let format = ["--no-show-signature", "--encoding=UTF-8", "--format=%h %s"];
                    self.read(Some(repo), &[&["log", "-1"], &format[..]].concat())
                });
                let tree = self.work_tree(repo);
                let new = new.join().expect("listing the files panicked");
                (
                    tree,
                    new,
                    commit.join().expect("reading the commit panicked"),
                )
            });
            let tree = tree?;
            tree.refuse_unfinished()?;
            let name = "Stash";
            tree.refuse_without_commit(name)?;
            tree.refuse_without_content(name)?;
            tree.refuse_assumed(name)?;
            tree.refuse_twins(name)?;
            let (mut new, warnings) = new?;
            let mut files: Vec<_> = tree.uncommitted().collect();
            // Other repositories inside of this one are left alone. When the user has told git to
            // forget a file, but has kept it, it belongs to the changes of the others. And only for
            // git, a file is new as soon as the case of some letters in its name has changed.
            let names = files
                .iter()
                .map(|file| (comparable(&file.path), &*file.path));
            let changed: HashMap<_, _> = names.collect();
            let is_known = |path: &str| {
                let name = changed.get(&comparable(path)).copied();
                let name = name.or_else(|| tree.tracked_name(path));
                name.is_some_and(|name| is_same_file(repo, name, path))
            };
            new.retain(|path| !path.ends_with('/') && !is_known(path));
            files.extend(new.iter().map(|path| Write::file(path)));
            if files.iter().all(|file| file.submodule) {
                return Err(NOTHING.to_owned().into());
            }
            tree.refuse_to_delete(name, &files)?;
            tree.refuse_hidden(name, &files)?;
            tree.refuse_locked(name, &files)?;
            tree.refuse_other_git(name)?;

            // From here on, other programs can change them again.
            let new: Vec<_> = new.iter().map(|path| stamped(repo, path)).collect();
            tree.refuse_too_large(name, &new)?;
            // As git writes it, so that the list shows the branch and the message.
            let branch = tree.status.branch.as_deref().unwrap_or("(no branch)");
            let note = match message {
                "" => format!("WIP on {branch}: {}", commit?),
                _ => format!("On {branch}: {message}"),
            };
            let mut saved = self.save(&tree, message, &note, new).map_err(explain)?;
            let mut unsaved = mem::take(&mut saved.left_out);
            if !unsaved.is_empty() {
                // Another program can have deleted some of them.
                let there: HashSet<_> = self.untracked(repo)?.0.into_iter().collect();
                unsaved.retain(|path| there.contains(path));
            }
            let reason =
                "git 存不了這些新檔案，通常是因為名稱（例如 nul 和 con 是 Windows 保留的）";
            if saved.changes.is_none() && saved.new.is_empty() {
                let reason = format!("{reason}，所以沒有執行「{name}」");
                refuse(unsaved.into_iter(), &reason, "請先改名或刪除，再試一次。")?;
                return Err(NOTHING.to_owned().into());
            }
            self.refuse_meanwhile(name, &tree, &saved.new)?;
            let store = ["stash", "store", "--message", &note, &saved.stash];
            self.read(Some(repo), &store).map_err(explain)?;
            if let Some(changes) = &saved.changes {
                self.reset(&tree, changes, &saved)?;
            }
            let unread = "git 讀不到有些資料夾，裡面的新檔案（如果有）還留在原來的位置。\
                          其他修改都已經收起來了。";
            let notes = [
                refuse(
                    delete_unchanged(&tree, &saved.new).into_iter(),
                    "這些新檔案已經存進 stash，但剛剛又改變了或正被其他程式使用，所以還留在原來的位置",
                    "其他修改都已經收起來了。如果不需要這些檔案，請自己刪除。",
                ),
                refuse(
                    unsaved.into_iter(),
                    &format!("{reason}，所以還留在原來的位置"),
                    "其他修改都已經收起來了。",
                ),
                match warnings.is_empty() {
                    true => Ok(()),
                    false => Err(format!("{unread}\n\n{}", explain(warnings))),
                },
            ];
            let notes: Vec<_> = notes.into_iter().filter_map(Result::err).collect();
            match notes.is_empty() {
                true => Ok(String::new()),
                false => Err(Failure::stopped(notes.join("\n\n"))),
            }
        })
    }

    /// Saves changes without touching the files.
    fn save(
        &self,
        tree: &WorkTree,
        message: &str,
        note: &str,
        new: Vec<Stamped>,
    ) -> Result<Saved, String> {
        let repo = tree.repo;
        let (changes, added) = thread::scope(|scope| {
            let commit = || self.commit_new(repo, &new, note);
            let added = (!new.is_empty()).then(|| scope.spawn(commit));
            let changes = self.commit_changes(tree, message, note);
            let added = added.map(|added| added.join().expect("saving the new files panicked"));
            (changes, added.transpose())
        });
        let changes = changes?;
        let (added, names) = added?.unzip();
        let head = tree.status.head.as_deref().unwrap_or_default();
        let stash = match (&changes, &added) {
            (Some(changes), None) => changes.clone(),
            (Some(changes), Some(added)) => {
                let index = format!("{changes}^2");
                self.commit_tree(repo, changes, &[head, &index, added], note)?
            }
            (None, Some(added)) => {
                let index = self.commit_tree(repo, head, &[head], note)?;
                self.commit_tree(repo, head, &[head, &index, added], note)?
            }
            (None, None) => return Err(NOTHING.to_owned()),
        };
        let names: HashSet<_> = names.unwrap_or_default();
        let (new, left_out): (Vec<_>, Vec<_>) =
            new.into_iter().partition(|(path, _)| names.contains(path));
        Ok(Saved {
            changes,
            stash,
            new,
            left_out: left_out.into_iter().map(|(path, _)| path).collect(),
        })
    }

    /// The files that git does not track, and what it says about folders that it cannot read. The
    /// name of another repository ends with a slash.
    fn untracked(&self, repo: &Path) -> Result<(Vec<String>, String), String> {
        let mut cmd = self.command(Some(repo));
        cmd.args(["ls-files", "--others", "--exclude-standard", "-z"]);
        let out = self.checked_output(cmd)?;
        let files = String::from_utf8_lossy(&out.stdout);
        let files = files.split_terminator('\0').map(str::to_owned);
        let printed = on_screen(&out.stderr);
        let is_unread = |line: &&str| line.contains("could not open directory");
        let unread: Vec<_> = printed.lines().filter(is_unread).collect();
        Ok((files.collect(), unread.join("\n")))
    }

    /// Makes a commit with the changes of the files that git tracks, unless there are none. Git can
    /// list a file as changed because the case of its name is another one, or another program has
    /// undone the changes just now.
    fn commit_changes(
        &self,
        tree: &WorkTree,
        message: &str,
        note: &str,
    ) -> Result<Option<String>, String> {
        let repo = tree.repo;
        let files = &tree.status.files;
        if files.iter().any(|file| !file.submodule) {
            let mut cmd = self.history_command(repo, &[], "stash");
            cmd.arg("create");
            if !message.is_empty() {
                cmd.arg(message);
            }
            let out = self.checked_output(cmd)?;
            let id = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            if !id.is_empty() {
                return Ok(Some(id));
            }
        }
        let is_staged = |file: &FileChange| file.submodule && file.staged.is_some();
        if !files.iter().any(is_staged) {
            return Ok(None);
        }
        // Of submodules alone, git does not save anything. What is staged would stay so.
        let head = tree.status.head.as_deref().unwrap_or_default();
        let staged = self.read(Some(repo), &["write-tree"])?;
        let index = self.commit_tree(repo, &staged, &[head], note)?;
        let commit = self.commit_tree(repo, &staged, &[head, &index], note)?;
        Ok(Some(commit))
    }

    /// Makes a commit with new files, and tells which ones are in it. Git leaves out those with a
    /// name that it does not allow, and does not call that an error.
    fn commit_new(
        &self,
        repo: &Path,
        files: &[Stamped],
        note: &str,
    ) -> Result<(String, HashSet<String>), String> {
        let index = OwnIndex::new(repo);
        // Otherwise, git could save a file such as `a.`, although that also is a name of `a` for
        // Windows. Then the other one would be deleted.
        let protect = ["-c", "core.protectNTFS=true"];
        let add = ["update-index", "-z", "--add", "--remove", "--stdin"];
        let add = index.command(self, &[&protect[..], &add].concat());
        let paths: Vec<_> = files.iter().map(|(path, _)| path.as_str()).collect();
        self.run(add, Some(&paths.join("\0")))?;
        let saved = self.checked_output(index.command(self, &["ls-files", "-z"]))?;
        let saved = String::from_utf8_lossy(&saved.stdout);
        let tree = self.checked_output(index.command(self, &["write-tree"]))?;
        let tree = String::from_utf8_lossy(&tree.stdout);
        let commit = self.commit_tree(repo, tree.trim(), &[], note)?;
        let saved = saved.split_terminator('\0').map(str::to_owned);
        Ok((commit, saved.collect()))
    }

    /// Makes a commit with the files of another one, or of a tree, that is on no branch.
    fn commit_tree(
        &self,
        repo: &Path,
        files: &str,
        parents: &[&str],
        note: &str,
    ) -> Result<String, String> {
        let commit = |names: &[(&str, &str)]| {
            let mut cmd = self.command(Some(repo));
            cmd.envs(names.iter().copied());
            cmd.args(["commit-tree", "-m", note]);
            cmd.args(parents.iter().flat_map(|parent| ["-p", parent]));
            cmd.arg(format!("{files}^{{tree}}"));
            let out = self.checked_output(cmd)?;
            Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
        };
        // Like `git stash`, do without the name of the user if git does not know it.
        commit(&[]).or_else(|_: String| {
            commit(&[
                ("GIT_AUTHOR_NAME", "git"),
                ("GIT_AUTHOR_EMAIL", "git@stash"),
                ("GIT_COMMITTER_NAME", "git"),
                ("GIT_COMMITTER_EMAIL", "git@stash"),
            ])
        })
    }

    /// Resets the files that git tracks. When that fails halfway, puts their `changes` back and
    /// deletes the stash again.
    fn reset(&self, tree: &WorkTree, changes: &str, saved: &Saved) -> Result<(), String> {
        let repo = tree.repo;
        // Git would also follow new attributes when it writes the files, although these are put
        // aside as well.
        let new = saved.new.iter().filter(|(path, _)| has_attributes(path));
        let new = new.filter(|(path, _)| tree.has_file(path));
        let content = |path| fs::read(repo.join(path)).ok();
        let new = new.filter_map(|file| Some((file.clone(), content(&file.0)?)));
        let (attributes, contents): (Vec<_>, Vec<_>) = new.unzip();
        let left = delete_unchanged(tree, &attributes);

        let mut cmd = self.history_command(repo, &[], "reset");
        cmd.args(["--hard", "--quiet"]);
        let result = self.run(cmd, None);
        let (Ok(printed) | Err(printed)) = &result;
        if result.is_ok() && !has_write_errors(printed) {
            return Ok(());
        }
        let mut deleted = attributes.iter().zip(&contents);
        let is_undone = deleted.try_for_each(|((path, _), content)| match left.contains(path) {
            true => Ok(()),
            false => put_back(repo, path, content),
        });
        let is_undone = is_undone.and_then(|()| self.bring_back(repo, changes));
        let is_undone = is_undone.and_then(|()| self.delete_stash(repo, &saved.stash));
        let (note, error) = match is_undone {
            Ok(_) => (
                "Git 中途失敗，所以修改沒有收起來，已經放回檔案裡。",
                String::new(),
            ),
            Err(error) => (
                "Git 中途失敗：修改已經完整存進 stash，但檔案可能只還原了一部分。\
                 請先排除下面的問題，再到「Stash」分頁放回來。",
                error,
            ),
        };
        let errors = format!("{printed}\n{error}").trim_end().to_owned();
        noted(Err(errors), vec![note.to_owned()]).map(|_| ())
    }

    /// Brings back changes that git has put into a stash and then not back into the files, because
    /// it has failed. Does nothing when the user has to decide something.
    pub(super) fn bring_back(&self, repo: &Path, stash: &str) -> Result<(), String> {
        let (tree, plan) = self.plan(repo, stash)?;
        let open = [&plan.conflicts, &plan.unclear, &plan.left_out];
        if open.iter().any(|files| !files.is_empty()) {
            return Err(String::new());
        }
        self.write_back(&tree, &plan)?;
        self.stage_entries(self.command(Some(repo)), &plan.staged)
    }

    /// Brings a stash back and, unless it is to be kept, deletes it. When there would be conflicts,
    /// does so only `with_conflicts`, and always keeps it.
    pub fn unstash(
        &self,
        repo: &Path,
        stash: &str,
        keep: bool,
        with_conflicts: bool,
    ) -> UnstashResult {
        let mut conflicts = Vec::new();
        let result = OpResult::of(|| -> Result<String, Failure> {
            let (tree, plan) = self.plan(repo, stash)?;
            let has_conflicts = !plan.conflicts.is_empty();
            if has_conflicts {
                // Then git stages the files without conflicts, and nobody could tell them apart.
                tree.refuse_staged(NAME)?;
                self.refuse_looking_changed(&tree, &plan)?;
                if !with_conflicts {
                    conflicts = plan.conflicts;
                    let asked = refuse(
                        conflicts.iter().cloned(),
                        &format!("「{NAME}」會讓這些檔案有衝突，所以還沒有執行"),
                        &format!("要執行的話，請再按一次「{NAME}」，確認後才會開始。"),
                    );
                    return asked.map(|()| String::new()).map_err(Failure::stopped);
                }
            }
            self.apply_stash(&tree, stash, &plan)?;
            if !keep && !has_conflicts {
                // It does not matter when the user has already deleted it in a terminal.
                self.delete_stash(repo, stash).map_err(|error| {
                    Failure::stopped(format!("修改已經放回來，但 stash 沒有刪除。\n\n{error}"))
                })?;
            }
            Ok(String::new())
        });
        UnstashResult { result, conflicts }
    }

    /// Writes the changes of a stash into the files, and stages what was staged.
    fn apply_stash(&self, tree: &WorkTree, stash: &str, plan: &Plan) -> Result<(), Failure> {
        let repo = tree.repo;
        let incomplete = |error, remedy| {
            let note = "修改沒有全部放回來，stash 裡還有完整的一份。請先排除下面的問題";
            noted(Err(error), vec![format!("{note}{remedy}")]).map(|_| ())
        };
        if plan.conflicts.is_empty() {
            let result = self.write_back(tree, plan);
            result.or_else(|error| incomplete(error, "，再放回來一次。"))?;
        } else {
            let result = self.merge_back(repo, stash);
            if !self.conflicts(repo)?.is_empty() {
                let note = "有些檔案有衝突，請在「變更」分頁解決。";
                return self.finish(repo, stash, plan, note, result);
            }
            let remedy = "。如果有些檔案已經改變了，請用「Stash」把它們收起來（新檔案也要勾選），\
                          再把這一份放回來。剛收起來的那一份只有一部分，之後可以刪除。";
            result.or_else(|error| incomplete(error, remedy))?;
        }
        let result = self.stage_entries(self.command(Some(repo)), &plan.staged);
        result.or_else(|error| {
            // The versions that were staged are only in the stash.
            let note = "修改都放回檔案裡了，但沒辦法像原來那樣暫存。\
                        請先排除下面的問題，再放回來一次。";
            let result = noted(Err(error), vec![note.to_owned()]);
            result.map(|_| ()).map_err(Failure::stopped)
        })?;
        let reason = "修改都放回檔案裡了，但這些檔案沒辦法像原來那樣暫存";
        let note = match refuse(plan.unclear.iter().cloned(), reason, "") {
            Err(note) => note,
            Ok(()) if plan.left_out.is_empty() => return Ok(()),
            Ok(()) => "修改放回來了，但請看看下面的檔案。".to_owned(),
        };
        self.finish(repo, stash, plan, &note, Ok(()))
    }

    /// Tells the user what to look at before they delete the stash themselves.
    fn finish(
        &self,
        repo: &Path,
        stash: &str,
        plan: &Plan,
        note: &str,
        result: Result<(), String>,
    ) -> Result<(), Failure> {
        // The user can have deleted it in a terminal.
        let stays = match self.place_of(repo, stash) {
            Ok(Some(_)) => "這一份 stash 還留著，確認沒問題後，再到「Stash」分頁刪除。",
            _ => "",
        };
        let left_out = refuse(
            plan.left_out.iter().cloned(),
            "這些檔案放回來之後還是和最新的 commit 一樣，可能是 commit 裡已經有同樣的修改，\
             也可能是 merge 設定（例如 .gitattributes 的 merge=ours）只保留 commit 的版本",
            "",
        );
        let notes = [Some(format!("{note}{stays}")), left_out.err()];
        let notes = notes.into_iter().flatten().collect();
        let result = noted(result.map(|()| String::new()), notes);
        result.map(|_| ()).map_err(Failure::stopped)
    }

    /// Lets git bring back a stash with conflicts, because it has to mark them in the files.
    fn merge_back(&self, repo: &Path, stash: &str) -> Result<(), String> {
        // By a setting, git could resolve conflicts as the user has done before, and stage that.
        // Then nobody would hear about them.
        let settings = ["-c", "rerere.autoUpdate=false"];
        let mut cmd = self.history_command(repo, &settings, "stash");
        // By another one, it could stage what was staged, and give up when that has conflicts.
        cmd.args(["apply", "--quiet", "--no-index", stash]);
        self.run(cmd, None).map(|_| ())
    }

    /// Writes the files as they are in a stash without conflicts.
    fn write_back(&self, tree: &WorkTree, plan: &Plan) -> Result<(), String> {
        let repo = tree.repo;
        // This comes first. A folder can take the place of a file, and on Windows, the old and the
        // new name can be the same file.
        refuse(
            delete_unchanged(tree, &plan.deleted).into_iter(),
            "這些檔案沒有刪除，因為剛剛又改變了，或正被其他程式使用",
            "",
        )?;
        let (deleted, writes): (Vec<_>, Vec<_>) =
            plan.writes.iter().partition(|write| write.is_deleted());
        for submodule in deleted.iter().filter(|write| write.submodule) {
            // Fails when there is something in it.
            let _ = fs::remove_dir(repo.join(&submodule.path));
        }
        // Git takes it for normal that a file outside of a sparse checkout is not there. So tell it
        // that these are really deleted.
        let skipped = deleted.iter().map(|write| write.path.as_str());
        let skipped: Vec<_> = skipped.filter(|path| tree.is_skipped(path)).collect();
        if !skipped.is_empty() {
            let mut cmd = self.command(Some(repo));
            cmd.args(["update-index", "--no-skip-worktree", "-z", "--stdin"]);
            self.run(cmd, Some(&skipped.join("\0")))?;
        }
        // Git writes files from an index. It also looks for attributes in there, so this one has all
        // files as they are afterwards, also those that are back already.
        let index = OwnIndex::new(repo);
        let _ = fs::copy(git_dir(repo).join("index"), &index.file);
        let changes = plan.changes.iter().chain(&plan.new);
        self.stage_entries(index.command(self, &[]), changes)?;

        // What git writes into the others depends on the attributes. Of a new submodule, git writes
        // the folder. Another commit of one is only something to stage.
        let files = writes.into_iter();
        let files = files.filter(|write| !write.submodule || write.is_added);
        let (attributes, others): (Vec<_>, Vec<_>) = files
            .chain(&plan.new)
            .partition(|write| has_attributes(&write.path));
        for files in [attributes, others] {
            let (added, changed): (Vec<_>, Vec<_>) =
                files.into_iter().partition(|write| write.is_added);
            self.write_files(&index, &changed, "--force")?;
            // Other programs can have put something there in the meantime. But there can also be
            // folders without files and, on Windows, a file that git has just written under a name
            // in another case.
            let is_there = |file: &&Write| tree.obstacle(&file.path).is_some();
            let (there, missing): (Vec<_>, Vec<_>) = added.into_iter().partition(is_there);
            refuse(
                there.iter().filter_map(|file| tree.in_the_way(file)),
                "這些位置剛剛出現了別的檔案或資料夾",
                "請先把它們移到別的地方。",
            )?;
            self.write_files(&index, &missing, "--no-force")?;
            self.write_files(&index, &there, "--force")?;
        }
        Ok(())
    }

    /// Writes files as they are in an index. Without `--force`, git leaves alone what is there, and
    /// fails.
    fn write_files(&self, index: &OwnIndex, files: &[&Write], force: &str) -> Result<(), String> {
        if files.is_empty() {
            return Ok(());
        }
        let write = ["checkout-index", force, "-z", "--stdin"];
        let paths: Vec<_> = files.iter().map(|file| file.path.as_str()).collect();
        let write = index.command(self, &write);
        self.run(write, Some(&paths.join("\0"))).map(|_| ())
    }

    /// Stages files as they are after `writes`, in the index that `cmd` uses. Those on the disk do
    /// not matter.
    ///
    /// `git restore --staged` would not do when a file and a folder have changed places.
    fn stage_entries<'a>(
        &self,
        mut cmd: Command,
        writes: impl IntoIterator<Item = &'a Write>,
    ) -> Result<(), String> {
        let writes = writes.into_iter();
        let entries = writes.map(|write| format!("{}\t{}\0", write.entry, write.path));
        let entries: String = entries.collect();
        if entries.is_empty() {
            return Ok(());
        }
        // In a sparse checkout, the index can have only the names of whole folders. When this command
        // adds files to such a folder, git 2.49 does not find some of them afterwards.
        cmd.args(["-c", "index.sparse=false"]);
        cmd.args(["update-index", "-z", "--index-info"]);
        self.run(cmd, Some(&entries)).map(|_| ())
    }

    /// Works out how to bring a stash back. Fails when that would replace something else, or could
    /// not work.
    fn plan<'a>(&self, repo: &'a Path, stash: &str) -> Result<(WorkTree<'a>, Plan), String> {
        let (tree, plan) = thread::scope(|scope| {
            let plan = scope.spawn(|| self.compare_stash(repo, stash));
            let tree = self.work_tree(repo);
            (tree, plan.join().expect("comparing panicked"))
        });
        let mut tree = tree?;
        tree.refuse_unfinished()?;
        tree.refuse_without_commit(NAME)?;
        let mut plan = plan?;

        // When git has failed halfway the last time, it may not track files that it has written. And
        // when the stash changes the attributes, they can look changed. They are as in the stash or
        // as in the newest commit.
        let listed = tree.status.files.iter().map(|file| &file.path);
        let listed = listed.filter(|path| plan.attributes.is_some() && !plan.done.contains(*path));
        let listed: HashSet<_> = listed.collect();
        let is_unclear = |write: &&Write| {
            let is_untracked = || tree.in_the_way(write).is_some();
            tree.has_file(&write.path) && (listed.contains(&write.path) || is_untracked())
        };
        let unclear: Vec<_> = plan.writes.iter().filter(is_unclear).cloned().collect();
        let attributes = plan.attributes.as_deref();
        let (_, others) = self.missing_files(&tree, unclear.clone(), attributes)?;
        let changed = self.changed_by_user(&tree, &plan, others.iter().map(String::as_str))?;
        for write in unclear {
            if !others.contains(&write.path) {
                plan.done.insert(write.path);
            } else if !changed.contains(&write.path) {
                // Git does not say that one is there again that has been deleted.
                plan.done.remove(&write.path);
                tree.track_file(&write.path);
            }
        }
        let new = mem::take(&mut plan.new);
        let (new, blocked) = self.missing_files(&tree, new, plan.attributes.as_deref())?;
        refuse(
            blocked.into_iter(),
            &format!(
                "stash 裡的新檔案要放在這些位置，但那裡已經有別的檔案或資料夾，所以沒有執行「{NAME}」"
            ),
            "請先把它們移到別的地方，再試一次。",
        )?;
        plan.new = new;
        // Whether the folder of a submodule is there is nothing that git talks about.
        plan.writes
            .retain(|write| write.submodule || !plan.done.contains(&write.path));
        tree.refuse_to_overwrite(NAME, &plan.writes)?;
        self.refuse_uncommitted(&tree, &plan)?;
        tree.refuse_locked(NAME, &plan.writes)?;

        // From here on, other programs can change them again.
        let deleted = plan.writes.iter();
        let deleted = deleted.filter(|write| write.is_deleted() && !write.submodule);
        plan.deleted = deleted.map(|write| stamped(repo, &write.path)).collect();
        self.refuse_meanwhile(NAME, &tree, &[])?;
        Ok((tree, plan))
    }

    /// Fails when files with uncommitted changes are among those that will be different, or when a
    /// file and a folder want the same place.
    fn refuse_uncommitted(&self, tree: &WorkTree, plan: &Plan) -> Result<(), String> {
        let writes = plan.writes.iter().chain(&plan.staged);
        let written: HashSet<_> = writes.clone().map(|write| write.path.as_str()).collect();
        let added = writes.filter(|write| write.is_added);
        let added: HashSet<_> = added.map(|write| comparable(&write.path)).collect();
        let folders: HashSet<_> = added.iter().flat_map(|path| folders_of(path)).collect();
        let is_concerned = |path: &str| {
            let place = comparable(path);
            written.contains(path)
                || added.contains(&place)
                || folders.contains(place.as_str())
                || folders_of(&place).any(|folder| added.contains(folder))
        };
        // After a failure halfway, what is staged can be from the stash.
        let is_foreign =
            |file: &&FileChange| file.staged.is_some() && plan.foreign.contains(&file.path);
        let files = tree.status.files.iter();
        let concerned = files.filter(|file| is_concerned(&file.path));
        let (foreign, others): (Vec<_>, Vec<_>) = concerned.partition(is_foreign);
        let others = others.into_iter().map(|file| file.path.as_str());
        let others = others.filter(|path| !plan.done.contains(*path));
        let changed = self.changed_by_user(tree, plan, others)?;
        let foreign = foreign.into_iter().map(|file| file.path.clone());
        refuse_changed(NAME, foreign.chain(changed))
    }

    /// Fails when git would refuse to bring back a stash with conflicts, because files that it has
    /// to write look changed.
    fn refuse_looking_changed(&self, tree: &WorkTree, plan: &Plan) -> Result<(), String> {
        let written = plan.writes.iter().map(|write| write.path.as_str());
        let written: HashSet<_> = written.collect();
        let files = tree.status.files.iter().map(|file| file.path.as_str());
        let files = files.filter(|path| written.contains(path) || plan.done.contains(*path));
        // Git writes one that is missing.
        let files = files.filter(|path| tree.has_file(path));
        let changed = self.changed_by_user(tree, plan, files.clone())?;
        refuse_changed(NAME, changed.into_iter())?;
        refuse(
            files.map(str::to_owned),
            "stash 和之後的 commit 有衝突，而 git 一直把這些檔案當成已修改，所以沒辦法放回來。\
             通常是檔案的換行格式和 .gitattributes 的設定不一致",
            "請先提交這些檔案，再試一次。",
        )
    }

    /// Compares a stash with the files and with the newest commit.
    fn compare_stash(&self, repo: &Path, stash: &str) -> Result<Plan, String> {
        let parts = self.parts(repo, stash)?;
        let old = format!("{}^{{tree}}", parts.before);
        let trees = self.read(Some(repo), &["rev-parse", "HEAD^{tree}", &old])?;
        let (head, old) = trees.split_once('\n').unwrap_or_default();
        let both = [stash, &parts.index];
        let [(tree, conflicts), (index, unclear)] = match head == old {
            true => both.map(|commit| (commit.to_owned(), Vec::new())),
            false => self.on_head(repo, head, &parts.before, both)?,
        };
        let (writes, staged, new, missing, foreign) = thread::scope(|scope| {
            let diff = |args: [&str; 2]| {
                let args = args.map(str::to_owned);
                scope.spawn(move || self.writes(repo, &["diff", &args[0], &args[1]]))
            };
            let lists = [
                diff([head, &tree]),
                diff([head, &index]),
                diff(["--cached", &tree]),
                diff(["--cached", &index]),
            ];
            let new = scope.spawn(|| self.new_files(repo, stash, &parts));
            let missing = self.changed_files(repo, &[&tree]);
            let [writes, staged, not_tree, not_index] =
                lists.map(|list| list.join().expect("comparing panicked"));
            let foreign = not_tree.and_then(|files| Ok((files, not_index?)));
            let new = new.join().expect("comparing panicked");
            (writes, staged, new, missing, foreign)
        });
        let mut writes = writes?;
        let left_out = match head == old {
            true => Vec::new(),
            false => {
                let written: Vec<_> = writes.iter().chain(&conflicts).collect();
                self.left_out(repo, [&parts.before, stash, head], &written)?
            }
        };
        let missing: HashSet<_> = missing?.into_iter().collect();
        let done = writes.iter().map(|write| write.path.clone());
        let done = done.filter(|path| !missing.contains(path)).collect();
        writes.extend(conflicts.iter().cloned());
        let (not_tree, not_index) = foreign?;
        let not_index: HashSet<_> = not_index.into_iter().map(|write| write.path).collect();
        let foreign = not_tree.into_iter().map(|write| write.path);
        let unclear = names_of(&unclear);
        let mut staged = staged?;
        staged.retain(|write| not_index.contains(&write.path) && !unclear.contains(&write.path));
        let changes_them = writes.iter().any(|write| has_attributes(&write.path));
        Ok(Plan {
            attributes: changes_them.then_some(tree),
            changes: writes.clone(),
            writes,
            deleted: Vec::new(),
            done,
            conflicts: names_of(&conflicts),
            new: new?,
            staged,
            unclear,
            foreign: foreign.filter(|path| not_index.contains(path)).collect(),
            left_out,
        })
    }

    /// The files that have been changed between the first two commits, but would be as in `head`
    /// afterwards, because they are not among the `written` ones. The user can have told git to keep
    /// one side, or to leave the decision to another program.
    fn left_out(
        &self,
        repo: &Path,
        [before, stash, head]: [&str; 3],
        written: &[&Write],
    ) -> Result<Vec<String>, String> {
        // Without such a setting, `head` has the same changes. This fails when there is none.
        let settings = ["config", "--get-regexp", r"^merge\..*\.driver$"];
        if self.read(Some(repo), &settings).is_err() {
            return Ok(Vec::new());
        }
        let changed = self.changed_files(repo, &[before, stash])?;
        let changed: HashSet<_> = changed.iter().collect();
        let written: HashSet<_> = written.iter().map(|write| &write.path).collect();
        let mut files = self.writes(repo, &["diff", head, stash])?;
        // One that is not in `head` can have another name there.
        files.retain(|file| {
            !file.is_added && changed.contains(&file.path) && !written.contains(&file.path)
        });
        Ok(files.into_iter().map(|file| file.path).collect())
    }

    /// What two commits that were made on `before` would be on HEAD, whose files are `head`: the
    /// trees, and the files with conflicts.
    fn on_head(
        &self,
        repo: &Path,
        head: &str,
        before: &str,
        commits: [&str; 2],
    ) -> Result<[(String, Vec<Write>); 2], String> {
        // A merge starts from the newest commit that both sides have in common. When HEAD is on
        // another branch, that is not `before`, and the changes of other commits would come along.
        // So make a commit with the files of HEAD that follows `before`.
        let ours = self.commit_tree(repo, head, &[before], "HEAD")?;
        let [first, second] = thread::scope(|scope| {
            let merges = commits.map(|commit| {
                let ours = &ours;
                scope.spawn(move || self.merge_tree(repo, ours, commit))
            });
            merges.map(|merge| merge.join().expect("comparing panicked"))
        });
        Ok([first?, second?])
    }

    /// Those of the files that are not as git has written them for the newest commit, or are not in
    /// there. Git can list others as changed as well, for example because of their line endings.
    fn changed_by_user<'a>(
        &self,
        tree: &WorkTree,
        plan: &Plan,
        paths: impl Iterator<Item = &'a str>,
    ) -> Result<Vec<String>, String> {
        let repo = tree.repo;
        // Of a file that is missing, nothing can be lost. And what is in a folder that has taken its
        // place is not about this file.
        let is_there = |path: &&str| {
            let found = tree.obstacle(path);
            found.is_some_and(|(place, found)| place == *path && !found.is_dir())
        };
        let paths: HashSet<_> = paths.filter(is_there).collect();
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        let committed = self.list(repo, &["ls-tree", "-r", "-z", "HEAD"])?;
        // For each file the mode, the kind and the id, then a tab and the path.
        let entries = committed.iter().filter_map(|entry| {
            let (info, path) = entry.split_once('\t')?;
            let mut info = info.split(' ');
            Some((path, format!("{} {}", info.next()?, info.nth(1)?)))
        });
        let mut entries: HashMap<_, _> = entries.collect();
        let files = paths.into_iter().map(|path| Write {
            entry: entries.remove(path).unwrap_or_default(),
            ..Write::file(path)
        });
        let mut files = self.differing(repo, files.collect(), &["--no-filters"], None)?;
        // The attributes can have changed since git has written them.
        let committed = plan.attributes.as_ref().map(|_| "HEAD");
        for attributes in iter::once(None).chain(committed.map(Some)) {
            let contents = self.contents(repo, &files, attributes)?;
            files.retain(|file| {
                let content = contents.get(&file.path);
                content.is_none() || content != fs::read(repo.join(&file.path)).ok().as_ref()
            });
        }
        Ok(files.into_iter().map(|file| file.path).collect())
    }

    /// Those of the files that are not there, and what else is in the place of others. `attributes`
    /// can name a tree with other attributes than there are now.
    fn missing_files(
        &self,
        tree: &WorkTree,
        files: Vec<Write>,
        attributes: Option<&str>,
    ) -> Result<(Vec<Write>, Vec<String>), String> {
        let (mut missing, mut others, mut existing) = (Vec::new(), Vec::new(), Vec::new());
        for file in files {
            match tree.obstacle(&file.path) {
                None => missing.push(file),
                Some(_) if tree.has_file(&file.path) => existing.push(file),
                Some((place, _)) => others.push(place),
            }
        }
        // What git has written can be something else than what it would commit, for example because
        // of the line endings.
        let ways = [(&[][..], None), (&["--no-filters"], None)];
        let ways = ways
            .into_iter()
            .chain(attributes.map(|tree| (&[][..], Some(tree))));
        for (options, attributes) in ways {
            existing = self.differing(tree.repo, existing, options, attributes)?;
        }
        others.extend(existing.into_iter().map(|file| file.path));
        Ok((missing, others))
    }

    /// Those of the files that would be in a commit with another content than in their entries.
    pub(super) fn differing(
        &self,
        repo: &Path,
        mut files: Vec<Write>,
        options: &[&str],
        attributes: Option<&str>,
    ) -> Result<Vec<Write>, String> {
        if files.is_empty() {
            return Ok(files);
        }
        let mut cmd = self.command_with_attributes(repo, attributes);
        cmd.args(["hash-object", "--stdin-paths"]).args(options);
        let paths: Vec<_> = files.iter().map(|file| file.path.as_str()).collect();
        let out = self.output(cmd, Some(&paths.join("\n")))?;
        if !out.status.success() {
            return Err(explain(text(&out)));
        }
        let ids = String::from_utf8_lossy(&out.stdout);
        let mut ids = ids.lines();
        files.retain(|file| Some(file.id()) != ids.next());
        Ok(files)
    }

    /// What git would write into the files for their entries, by path. When a filter fails, some
    /// of them are missing.
    fn contents(
        &self,
        repo: &Path,
        files: &[Write],
        attributes: Option<&str>,
    ) -> Result<HashMap<String, Vec<u8>>, String> {
        let files = files.iter().filter(|file| file.has_content());
        let files = files.map(|file| format!("{} {}\n", file.id(), file.path));
        let files: String = files.collect();
        if files.is_empty() {
            return Ok(HashMap::new());
        }
        // Git tells the size of a file only as it is before it replaces line endings and the like.
        // So each one starts with a mark that nobody can have written into it.
        let mark = format!("{:016x} ", RandomState::new().build_hasher().finish());
        let mut cmd = self.command_with_attributes(repo, attributes);
        cmd.args(["cat-file", "--filters", &format!("--batch={mark}%(rest)")]);
        let printed = self.output(cmd, Some(&files))?.stdout;
        let places = printed.windows(mark.len()).enumerate();
        let marks = places.filter(|(_, part)| *part == mark.as_bytes());
        let starts: Vec<_> = marks.map(|(place, _)| place + mark.len()).collect();
        let next = starts.iter().skip(1).map(|start| start - mark.len());
        let ends = next.chain([printed.len()]);
        // The path and the content, with a line break after each of them.
        let contents = starts.iter().zip(ends).filter_map(|(start, end)| {
            let file = &printed[*start..end];
            let path_end = file.iter().position(|byte| *byte == b'\n')?;
            let content = file[path_end + 1..].strip_suffix(b"\n")?;
            let path = String::from_utf8_lossy(&file[..path_end]);
            Some((path.into_owned(), content.to_vec()))
        });
        Ok(contents.collect())
    }

    /// A command that takes attributes from a tree instead of the files on the disk.
    fn command_with_attributes(&self, repo: &Path, tree: Option<&str>) -> Command {
        let mut cmd = self.command(Some(repo));
        // Before 2.41, git does not know this and still looks at the disk.
        cmd.envs(tree.map(|tree| ("GIT_ATTR_SOURCE", tree)));
        cmd
    }

    /// Deletes a stash. Its changes are gone then.
    pub fn drop_stash(&self, repo: &Path, stash: &str) -> OpResult {
        OpResult::of(|| match self.delete_stash(repo, stash)? {
            true => Ok(format!(
                "刪錯的話，短期內還可以在終端機用這個指令放回清單：\ngit stash store {stash}"
            )),
            false => Err("這一份 stash 已經不在清單上，可能已經在別的地方刪除了。".to_owned()),
        })
    }

    /// Returns `false` when it is not on the list.
    pub(super) fn delete_stash(&self, repo: &Path, stash: &str) -> Result<bool, String> {
        let Some(place) = self.place_of(repo, stash)? else {
            return Ok(false);
        };
        let drop = ["stash", "drop", &format!("stash@{{{place}}}")];
        let dropped = self.read(Some(repo), &drop)?;
        // It ends with the id in brackets.
        let dropped = dropped.rsplit_once('(').unwrap_or_default().1;
        let dropped = dropped.trim_end_matches(')');
        if dropped == stash {
            return Ok(true);
        }
        // The list has changed in the meantime.
        let note = self.read(Some(repo), &["log", "-1", "--format=%s", dropped])?;
        self.read(Some(repo), &["stash", "store", "--message", &note, dropped])?;
        Err("Stash 清單剛剛改變了，所以沒有刪除。請再試一次。".to_owned())
    }

    /// Its place in the list. Git deletes only by that, and it changes with every new stash.
    fn place_of(&self, repo: &Path, stash: &str) -> Result<Option<usize>, String> {
        let list = self.list(repo, &["stash", "list", "-z", "--format=%H"])?;
        Ok(list.iter().position(|id| id == stash))
    }

    fn parts(&self, repo: &Path, stash: &str) -> Result<Parts, String> {
        let parents = self.read(Some(repo), &["rev-parse", &format!("{stash}^@")])?;
        let mut parents = parents.lines().map(str::to_owned);
        match (parents.next(), parents.next(), parents.next()) {
            (Some(before), Some(index), new) => Ok(Parts { before, index, new }),
            _ => Err(format!("{stash} 不是 stash。")),
        }
    }

    /// The new files that were put aside as well.
    fn new_files(&self, repo: &Path, stash: &str, parts: &Parts) -> Result<Vec<Write>, String> {
        match &parts.new {
            // When the user has told git to forget a file, but has kept it, both commits have it.
            Some(new) => self.writes(repo, &["diff", "--diff-filter=A", stash, new]),
            None => Ok(Vec::new()),
        }
    }
}

/// Deletes files, and the folders that are empty then, unless another program has changed them in the
/// meantime. Returns those that are still there.
fn delete_unchanged(tree: &WorkTree, files: &[Stamped]) -> Vec<String> {
    let (mut left, mut folders) = (Vec::new(), BTreeSet::new());
    for file in files {
        let (path, _) = file;
        let place = tree.repo.join(path);
        // Windows deletes a link to a folder only like a folder.
        let delete = || fs::remove_file(&place).or_else(|_| fs::remove_dir(&place));
        if is_unchanged(tree.repo, file) && delete().is_ok() {
            folders.extend(folders_of(path));
        } else if place.symlink_metadata().is_ok() {
            left.push(path.clone());
        }
    }
    // Git expects that the folder of a submodule is there, even if it is empty.
    for submodule in tree.uncommitted().filter(|file| file.submodule) {
        folders.remove(&*submodule.path);
    }
    // In this order, the inner ones come after the others.
    for folder in folders.into_iter().rev() {
        // Fails when there is still something in it.
        let _ = fs::remove_dir(tree.repo.join(folder));
    }
    left
}

/// Writes a file again that has been deleted. Fails when there is something else in its place by now.
fn put_back(repo: &Path, path: &str, content: &[u8]) -> Result<(), String> {
    let place = repo.join(path);
    let write = || {
        fs::create_dir_all(place.parent().unwrap_or(repo))?;
        File::create_new(&place)?.write_all(content)
    };
    write().map_err(|error| format!("{path}: {error}"))
}

/// Whether two names that differ at most in case lead to the same file. On Windows, they do, unless
/// they are in a folder in which case matters, as Linux programs make them.
fn is_same_file(repo: &Path, a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let place = |path| repo.join(path).canonicalize();
    match (place(a), place(b)) {
        (Ok(a), Ok(b)) => a == b,
        (Err(error), _) | (_, Err(error)) => error.kind() != ErrorKind::NotFound,
    }
}

/// All folders that a file is in, without a slash at their end.
fn folders_of(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('/').map(|(end, _)| &path[..end])
}

/// Whether the file tells git how to write others.
fn has_attributes(path: &str) -> bool {
    comparable(path).ends_with(".gitattributes")
}

/// The names of files with conflicts. `merge-tree` lists each version of them.
fn names_of(conflicts: &[Write]) -> Vec<String> {
    let names = conflicts.iter().map(|write| {
        let is_id = |id: &str| id.len() >= 40 && id.bytes().all(|byte| byte.is_ascii_hexdigit());
        match write.path.rsplit_once('~') {
            // When a file and a folder want the same place, git gives the file another name that
            // ends with the commit it is from.
            Some((name, id)) if is_id(id) => name,
            _ => &write.path,
        }
    });
    let names: BTreeSet<_> = names.collect();
    names.into_iter().map(str::to_owned).collect()
}

/// Splits what git has noted about a stash into the branch and the message of the user:
/// `On main: message`, or `WIP on main: 1234567 subject of the commit` without one.
fn parse_note(note: &str) -> (Option<&str>, &str) {
    let split = |start| note.strip_prefix(start)?.split_once(": ");
    let (branch, message) = match (split("On "), split("WIP on ")) {
        (Some(parts), _) => parts,
        (_, Some((branch, _))) => (branch, ""),
        // Such as `autostash`. Any program can choose its own text.
        _ => return (None, note),
    };
    // No branch was checked out.
    let branch = Some(branch).filter(|branch| *branch != "(no branch)");
    (branch, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_names_the_branch_and_the_message() {
        for (note, expected) in [
            ("On main: fix: login", (Some("main"), "fix: login")),
            ("WIP on fix/a: 1234567 first: x", (Some("fix/a"), "")),
            ("On (no branch): x", (None, "x")),
            ("WIP on (no branch): 1234567 first", (None, "")),
            ("autostash", (None, "autostash")),
            ("On hold", (None, "On hold")),
        ] {
            assert_eq!(parse_note(note), expected, "{note}");
        }
    }
}

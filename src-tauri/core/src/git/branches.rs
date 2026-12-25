//! Lists and compares branches, switches between them, and starts merges and rebases.
//!
//! Branches are given by their full names, because a tag can have the same short name.

use std::path::Path;
use std::thread;

use serde::Serialize;

use super::{Failure, Git, OpResult, noted};

pub(super) const LOCAL: &str = "refs/heads/";
const REMOTE: &str = "refs/remotes/";
/// The name of an environment variable without a value.
const EMPTY: &str = "SOURCEDOCK_EMPTY";

/// A local branch, or a branch of a remote as it was when last fetched.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Branch {
    /// Such as `refs/heads/main` or `refs/remotes/origin/main`.
    pub full_name: String,
    /// Such as `main` or `origin/main`.
    pub name: String,
    pub remote: bool,
    /// When its newest commit was made, in seconds since 1970.
    pub time: i64,
    /// The first line of that commit's message.
    pub subject: String,
}

/// The commits that the current branch and another one do not have in common.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Comparison {
    /// How many only the other branch has.
    pub theirs: u32,
    /// How many only the current branch has.
    pub ours: u32,
    /// How many of `ours` are on a server already.
    pub pushed: u32,
    /// How many of `ours` are merges, which a rebase leaves out.
    pub merges: u32,
    /// How many of `ours` make a change that the other branch has as well, in another commit. A
    /// rebase leaves them out.
    pub applied: u32,
}

impl Git {
    /// All branches, those with the newest commits first.
    pub fn branches(&self, repo: &Path) -> Result<Vec<Branch>, String> {
        let mut cmd = self.command(Some(repo));
        cmd.args(["for-each-ref", "--sort=-committerdate"]);
        cmd.arg("--format=%(refname)%00%(committerdate:unix)%00%(contents:subject)");
        cmd.args([LOCAL, REMOTE]);
        let out = self.checked_output(cmd)?;
        let list = String::from_utf8_lossy(&out.stdout);
        Ok(list.lines().filter_map(parse_branch).collect())
    }

    /// Compares the current branch with another one.
    pub fn compare(&self, repo: &Path, other: &str) -> Result<Comparison, String> {
        let both = format!("{other}...HEAD");
        let not_other = format!("^{other}");
        // Starting programs is slow on Windows, so do not wait for one before starting the next.
        let (sides, own, unpushed) = thread::scope(|scope| {
            let sides = scope.spawn(|| self.count(repo, &["--left-right", &both]));
            let own = scope.spawn(|| {
                let own = ["--right-only", "--no-merges", "--cherry-mark", &both];
                self.count(repo, &own)
            });
            let unpushed = self.count(repo, &["HEAD", &not_other, "--not", "--remotes"]);
            let [sides, own] = [sides, own].map(|count| count.join().expect("counting panicked"));
            (sides, own, unpushed)
        });
        let ([theirs, ours], [new, applied], [unpushed]) = (sides?, own?, unpushed?);
        Ok(Comparison {
            theirs,
            ours,
            pushed: ours.saturating_sub(unpushed),
            merges: ours.saturating_sub(new + applied),
            applied,
        })
    }

    /// Counts commits. With some options, git prints several numbers.
    fn count<const N: usize>(&self, repo: &Path, args: &[&str]) -> Result<[u32; N], String> {
        let printed = self.read(Some(repo), &[&["rev-list", "--count"], args].concat())?;
        let numbers = printed.split('\t').filter_map(|number| number.parse().ok());
        let numbers: Vec<_> = numbers.collect();
        numbers
            .try_into()
            .map_err(|_| format!("無法比較分支：{printed}"))
    }

    /// Switches to a branch. For a branch of a remote, creates the local branch that follows it.
    pub fn switch_branch(&self, repo: &Path, branch: &str) -> OpResult {
        OpResult::of(|| {
            let (tree, writes) = thread::scope(|scope| {
                let writes = scope.spawn(|| self.writes(repo, &["diff", "HEAD", branch]));
                let tree = self.work_tree(repo);
                (tree, writes.join().expect("comparing panicked"))
            });
            let tree = tree?;
            tree.refuse_unfinished()?;
            // Before the first commit, there is nothing to compare with. Git then protects all
            // files itself.
            let writes = match tree.status.head {
                Some(_) => writes?,
                None => Vec::new(),
            };
            let name = "切換分支";
            tree.refuse_to_overwrite(name, &writes)?;
            tree.refuse_to_change(name, &writes)?;
            tree.refuse_locked(name, &writes)?;
            tree.refuse_other_git(name)?;

            // In a partial clone, this can fetch files.
            let mut cmd = self.network_command(repo);
            // By default, git overwrites ignored files. With another setting, it would also reset
            // uncommitted changes in submodules.
            cmd.args(["switch", "--no-overwrite-ignore", "--no-recurse-submodules"]);
            let name = match branch.strip_prefix(REMOTE) {
                Some(name) => {
                    let (_, name) = name.split_once('/').unwrap_or_default();
                    cmd.args(["--create", name, "--track", branch]);
                    name
                }
                None => {
                    let name = short_name(branch);
                    // When the branch has just been deleted, git would create it again from a
                    // remote.
                    cmd.args(["--no-guess", name]);
                    name
                }
            };
            let result = self.run(cmd, None);
            let mut notes: Vec<_> = self.note_switch(repo, name, &result).into_iter().collect();
            notes.extend(self.half_written(&tree, &writes, &result, false));
            noted(result, notes)
        })
    }

    /// Creates a branch where the current one is, and switches to it. `current` is the branch that
    /// the user expects to start from.
    pub fn create_branch(&self, repo: &Path, current: Option<&str>, name: &str) -> OpResult {
        OpResult::of(|| {
            self.expect_branch(repo, current.unwrap_or_default())?;
            let mut cmd = self.command(Some(repo));
            // With some settings, the new branch would follow the current one.
            cmd.args(["switch", "--no-track", "--create", name]);
            let result = self.run(cmd, None);
            let note = self.note_switch(repo, name, &result);
            noted(result, note.into_iter().collect())
        })
    }

    /// Notes that git has switched to the branch, although it has reported a failure. That is how
    /// a failing hook looks, which runs afterwards.
    fn note_switch(
        &self,
        repo: &Path,
        branch: &str,
        result: &Result<String, String>,
    ) -> Option<String> {
        let is_there = |current| current == branch;
        let has_switched = result.is_err() && self.current_branch(repo).is_ok_and(is_there);
        has_switched.then(|| {
            format!(
                "已經切換到「{branch}」，但之後的步驟失敗了。\
                 通常是這個 repo 的 hook（post-checkout）有問題。"
            )
        })
    }

    /// Merges `other` into `branch`, which has to be the current one. With `always_commit`, this
    /// creates a merge commit even when the branch could simply move forward.
    pub fn merge(&self, repo: &Path, branch: &str, other: &str, always_commit: bool) -> OpResult {
        OpResult::of(|| -> Result<String, Failure> {
            let (tree, writes, is_behind) = thread::scope(|scope| {
                let writes = scope.spawn(|| self.merge_writes(repo, "HEAD", other));
                let is_behind = scope.spawn(|| {
                    let is_ancestor = ["merge-base", "--is-ancestor", "HEAD", other];
                    self.read(Some(repo), &is_ancestor).is_ok()
                });
                let tree = self.work_tree(repo);
                let writes = writes.join().expect("comparing panicked");
                (tree, writes, is_behind.join().expect("comparing panicked"))
            });
            let tree = tree?;
            tree.refuse_unfinished()?;
            let writes = writes?;
            let name = "Merge";
            let creates_commit = always_commit || !is_behind;
            if creates_commit {
                // When such a merge fails, git resets all uncommitted changes, not only those in
                // the files that it has to write.
                tree.refuse_staged(name)?;
                tree.refuse_assumed(name)?;
                tree.refuse_too_large(name, &[])?;
                let uncommitted: Vec<_> = tree.uncommitted().collect();
                tree.refuse_to_overwrite(name, &uncommitted)?;
            }
            tree.refuse_to_overwrite(name, &writes)?;
            tree.refuse_to_change(name, &writes)?;
            tree.refuse_locked(name, &writes)?;
            tree.refuse_other_git(name)?;

            self.expect_branch(repo, branch)?;
            let backup = match creates_commit {
                true => self.backup(repo)?,
                false => String::new(),
            };
            let kind = match other.starts_with(REMOTE) {
                true => "remote-tracking branch",
                false => "branch",
            };
            let message = format!("Merge {kind} '{}' into {branch}", short_name(other));
            // The user's settings could turn the merge into something else than what the user has
            // seen and what has been checked. With `-c`, a `=` in the name would end the setting.
            let no_options = format!("--config-env=branch.{branch}.mergeOptions={EMPTY}");
            let mut cmd = self.history_command(repo, &[&no_options], "merge");
            cmd.env(EMPTY, "");
            cmd.arg("--strategy=ort");
            cmd.arg(if always_commit { "--no-ff" } else { "--ff" });
            // With autostash, git could leave conflict markers in uncommitted work.
            cmd.arg("--no-autostash");
            cmd.args(["-m", &message, other]);
            let output = self.change_history(name, cmd, &tree, &writes, &backup)?;

            // If the user has switched to another branch at the last moment, git has changed that
            // one. The commit can also be missing because a fetch has moved `other` since then.
            let merged = format!("{LOCAL}{branch}");
            let merged = ["merge-base", "--is-ancestor", other, &merged];
            if self.read(Some(repo), &merged).is_err() && self.expect_branch(repo, branch).is_err()
            {
                return Err(format!(
                    "Merge 時剛好切換了分支，所以「{branch}」沒有變更，「{}」可能合併進了切換後的分支。\
                     請檢查這兩個分支。",
                    short_name(other)
                )
                .into());
            }
            Ok(output)
        })
    }

    /// Moves the commits that only `branch` has to the end of `onto`. `branch` has to be the
    /// current one.
    ///
    /// Uncommitted changes stay, as in a merge. Git refuses to rebase beside them, so they are put
    /// aside for that time. Because that ends in conflict markers when `onto` has changed the same
    /// files, that is not even tried.
    pub fn rebase(&self, repo: &Path, branch: &str, onto: &str) -> OpResult {
        OpResult::of(|| {
            // Git first goes to `onto`, and then makes the changes of each commit again.
            let (tree, start, steps, end) = thread::scope(|scope| {
                let start = scope.spawn(|| self.writes(repo, &["diff", "HEAD", onto]));
                let steps = scope.spawn(|| {
                    let (own, other) = (format!("{onto}..HEAD"), format!("HEAD...{onto}"));
                    self.step_writes(repo, &[&own], &other)
                });
                let end = scope.spawn(|| self.merge_writes(repo, "HEAD", onto));
                let tree = self.work_tree(repo);
                let [start, steps, end] =
                    [start, steps, end].map(|list| list.join().expect("comparing panicked"));
                (tree, start, steps, end)
            });
            let tree = tree?;
            tree.refuse_unfinished()?;
            let name = "Rebase";
            tree.refuse_staged(name)?;
            tree.refuse_assumed(name)?;
            tree.refuse_too_large(name, &[])?;
            let end = end?;
            // Git resets the files with uncommitted changes when it puts these aside.
            let mut writes = [start?, steps?, end.clone()].concat();
            writes.extend(tree.uncommitted());
            tree.refuse_to_overwrite(name, &writes)?;
            tree.refuse_to_change(name, &end)?;
            tree.refuse_locked(name, &writes)?;
            tree.refuse_other_git(name)?;

            self.expect_branch(repo, branch)?;
            // Git also puts them aside itself, but not always back where they were.
            let backup = self.backup(repo)?;
            let mut cmd = self.history_command(repo, &[], "rebase");
            cmd.arg(match tree.status.files.is_empty() {
                true => "--no-autostash",
                false => "--autostash",
            });
            // The user's settings could choose another way to rebase, or a strategy that drops the
            // own changes.
            cmd.arg("--strategy=ort");
            // With its name, git can only move this branch, whatever is checked out by then.
            cmd.args([onto, branch]);
            self.change_history(name, cmd, &tree, &writes, &backup)
        })
    }
}

fn parse_branch(line: &str) -> Option<Branch> {
    let mut fields = line.splitn(3, '\0');
    let (full_name, time, subject) = (fields.next()?, fields.next()?, fields.next()?);
    let remote = full_name.starts_with(REMOTE);
    // Only says which branch a clone starts with.
    if remote && full_name.ends_with("/HEAD") {
        return None;
    }
    Some(Branch {
        full_name: full_name.to_owned(),
        name: short_name(full_name).to_owned(),
        remote,
        time: time.parse().unwrap_or_default(),
        subject: subject.to_owned(),
    })
}

fn short_name(branch: &str) -> &str {
    let mut kinds = [LOCAL, REMOTE].into_iter();
    let name = kinds.find_map(|kind| branch.strip_prefix(kind));
    name.unwrap_or(branch)
}

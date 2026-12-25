//! Runs the system `git` and offers the operations the app needs.

use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::io::{self, ErrorKind, Read, Write};
use std::iter;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::graph::{self, Graph};
use crate::ssh::{self, Settings};
use crate::status::{self, FileChange};

mod branches;
mod operation;
mod stash;
mod work_tree;

pub use branches::{Branch, Comparison};
use operation::operation;
pub use operation::{Operation, OperationKind, Resume, Side};
pub use stash::{Stash, UnstashResult};

pub struct Git {
    exe: PathBuf,
}

/// The outcome of an operation whose result is shown to the user.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpResult {
    pub ok: bool,
    /// Whether it now waits for the user, for example to resolve conflicts. Otherwise, one that is
    /// not `ok` has failed or was not carried out.
    pub stopped: bool,
    pub duration_ms: u64,
    /// What git printed, or why the operation was not carried out.
    pub output: String,
}

impl OpResult {
    fn of<E: Into<Failure>>(operation: impl FnOnce() -> Result<String, E>) -> Self {
        let started = Instant::now();
        let result = operation();
        let (ok, stopped, output) = match result.map_err(E::into) {
            Ok(output) => (true, false, output),
            Err(Failure { stopped, message }) => (false, stopped, message),
        };
        OpResult {
            ok,
            stopped,
            duration_ms: started.elapsed().as_millis() as u64,
            output,
        }
    }
}

/// Why an operation has not come to its end.
struct Failure {
    message: String,
    /// See [`OpResult`].
    stopped: bool,
}

impl Failure {
    fn stopped(message: String) -> Self {
        Failure {
            message,
            stopped: true,
        }
    }
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Failure {
            message,
            stopped: false,
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PullResult {
    #[serde(flatten)]
    pub result: OpResult,
    /// Whether the current branch has moved.
    pub updated: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoStatus {
    pub head: Option<String>,
    pub branch: Option<String>,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub changed: usize,
    pub conflicted: usize,
    /// Only filled in on request, because the list can be long.
    pub files: Option<Vec<FileChange>>,
    /// The remote that the current branch uses.
    pub remote: Option<String>,
    pub remote_url: Option<String>,
    /// The repository's own `core.sshCommand`, and the key if it is tied to one.
    pub ssh_command: Option<String>,
    pub key_path: Option<String>,
    /// A merge or rebase that waits for the user.
    pub operation: Option<Operation>,
    /// How many times uncommitted changes have been put aside. All worktrees of a repository have
    /// the same list.
    pub stashes: usize,
}

impl Git {
    /// An empty path means `git` from PATH.
    pub fn new(exe: &str) -> Self {
        let exe = if exe.is_empty() { "git" } else { exe };
        Git { exe: exe.into() }
    }

    pub fn version(&self) -> Result<String, String> {
        self.read(None, &["--version"])
    }

    /// Finds the repositories that a chosen folder stands for: the folder itself, else its
    /// direct subfolders, else the repository around it.
    pub fn find_repos(&self, dir: &Path) -> Result<Vec<String>, String> {
        let is_repo = |path: &Path| path.join(".git").exists();
        if !is_repo(dir) {
            let entries =
                fs::read_dir(dir).map_err(|e| format!("無法讀取資料夾 {}：{e}", dir.display()))?;
            let mut repos: Vec<String> = entries
                .filter_map(|entry| Some(entry.ok()?.path()))
                .filter(|path| is_repo(path))
                .map(|path| ssh::native_path(&path.to_string_lossy()))
                .collect();
            if !repos.is_empty() {
                repos.sort();
                return Ok(repos);
            }
        }
        let mut cmd = self.command(None);
        cmd.arg("-C").arg(dir);
        cmd.args(["rev-parse", "--show-toplevel"]);
        let out = self
            .checked_output(cmd)
            .map_err(|e| format!("這個資料夾和它的下一層都找不到可用的 repo。\n{e}"))?;
        let root = String::from_utf8_lossy(&out.stdout);
        Ok(vec![ssh::native_path(root.trim())])
    }

    pub fn status(&self, repo: &Path, with_files: bool) -> Result<RepoStatus, String> {
        let mut cmd = self.command(Some(repo));
        // Without this, reading the status could block a git command the user is running.
        cmd.arg("--no-optional-locks");
        cmd.args(["status", "--porcelain=v2", "--branch", "--ahead-behind"]);
        cmd.args(["--show-stash", "--untracked-files=all", "-z"]);
        // Starting programs is slow on Windows, so do not wait for one before starting the other.
        let (status, config) = thread::scope(|scope| {
            let config = scope.spawn(|| self.local_config(repo));
            (self.checked_output(cmd), config.join())
        });
        let status = status::parse(&status?.stdout);
        let config = config.expect("reading the settings panicked")?;
        let setting = |name: &str| {
            let last = config.iter().rfind(|(key, _)| key == name);
            last.map(|(_, value)| value.clone())
        };
        let url_of = |remote: &str| {
            let name = format!("remote.{remote}.url");
            // A remote can have several URLs. Git fetches from the first.
            let first = config.iter().find(|(key, _)| *key == name);
            first.map(|(_, value)| value.clone())
        };
        let remote = status
            .branch
            .as_ref()
            .and_then(|branch| setting(&format!("branch.{branch}.remote")))
            // The upstream is a local branch.
            .filter(|remote| remote != ".")
            .or_else(|| url_of("origin").map(|_| "origin".to_owned()))
            .or_else(|| {
                let (key, _) = config.iter().find(|(key, _)| key.starts_with("remote."))?;
                Some(key["remote.".len()..key.len() - ".url".len()].to_owned())
            });
        let ssh_command = setting("core.sshcommand");

        Ok(RepoStatus {
            changed: status.files.len(),
            conflicted: status.files.iter().filter(|f| f.conflicted).count(),
            files: with_files.then_some(status.files),
            head: status.head,
            branch: status.branch,
            upstream: status.upstream,
            ahead: status.ahead,
            behind: status.behind,
            remote_url: remote.as_deref().and_then(url_of),
            remote,
            key_path: ssh_command.as_deref().and_then(ssh::key_in_command),
            ssh_command,
            operation: operation(repo),
            stashes: status.stashes,
        })
    }

    /// The newest commits of all branches and tags, at most `limit`.
    pub fn graph(&self, repo: &Path, limit: usize) -> Result<Graph, String> {
        let mut cmd = self.command(Some(repo));
        cmd.args(["log", "-z", "--date-order", "--decorate=full"]);
        // The user's settings could add text or choose another encoding.
        cmd.args(["--no-show-signature", "--encoding=UTF-8"]);
        cmd.arg(format!("--format={}", graph::FORMAT));
        // One more, to know whether there are more.
        cmd.arg(format!("--max-count={}", limit.saturating_add(1)));
        // Before the first commit, there is no HEAD.
        cmd.args(["--ignore-missing", "HEAD"]);
        cmd.args(["--branches", "--remotes", "--tags", "--"]);
        Ok(graph::parse(&self.checked_output(cmd)?.stdout, limit))
    }

    /// Stages changed or deleted files that git already tracks, and new files.
    ///
    /// Git has to be told which are which. For a tracked file, a plain `git add` complains when
    /// its folder is ignored, and when a folder has taken its place it stages that folder too.
    pub fn stage(
        &self,
        repo: &Path,
        tracked: &[String],
        untracked: &[String],
    ) -> Result<(), String> {
        self.change_index(repo, &["add", "--update"], tracked)?;
        self.change_index(repo, &["add"], untracked)
    }

    pub fn unstage(&self, repo: &Path, paths: &[String]) -> Result<(), String> {
        // Unlike `git restore --staged`, this also works before the first commit.
        self.change_index(repo, &["reset", "--quiet"], paths)
    }

    /// Commits what is staged. `branch` is the branch that the user expects to commit on.
    pub fn commit(&self, repo: &Path, branch: Option<&str>, message: &str) -> OpResult {
        OpResult::of(|| {
            self.expect_branch(repo, branch.unwrap_or_default())?;
            // Then this is the commit that ends a merge.
            if operation(repo).is_some() {
                let merged = self.merged_files(repo)?;
                self.work_tree(repo)?
                    .refuse_unstaged("提交", merged, false)?;
            }
            let mut cmd = self.command(Some(repo));
            cmd.args(["commit", "--file=-"]);
            self.run(cmd, Some(message))
        })
    }

    /// Gets the news from the server. Changes neither the local branches nor the files.
    pub fn fetch(&self, repo: &Path) -> OpResult {
        OpResult::of(|| self.fetch_remote(repo).map_err(explain))
    }

    /// Fetches, then moves the current branch forward to its upstream. Never merges.
    ///
    /// These are the steps of `git pull --ff-only`, which does not let us protect ignored files.
    pub fn pull(&self, repo: &Path) -> PullResult {
        let mut updated = false;
        let result = OpResult::of(|| {
            let mut refs = self.command(Some(repo));
            refs.args(["rev-parse", "--git-path", "FETCH_HEAD", "HEAD"]);
            let (fetched, refs, branch) = thread::scope(|scope| {
                let refs = scope.spawn(move || self.output(refs, None));
                let branch = scope.spawn(|| self.branch_and_upstream(repo));
                let fetched = self.fetch_remote(repo);
                let refs = refs.join().expect("reading HEAD panicked");
                (fetched, refs, branch.join().expect("reading HEAD panicked"))
            });
            fetched.map_err(explain)?;
            let (refs, (branch, upstream)) = (refs?, branch?);
            let lines = String::from_utf8_lossy(&refs.stdout);
            let mut lines = lines.lines();
            let fetch_head = repo.join(lines.next().unwrap_or_default());
            // Before the first commit, `rev-parse` fails and there is no HEAD.
            let old_head = lines.next().filter(|_| refs.status.success());
            let fetched = fs::read(&fetch_head)
                .map_err(|e| format!("無法讀取 {}：{e}", fetch_head.display()))?;
            let fetched = String::from_utf8_lossy(&fetched);
            let news = fetched_commit(&fetched, &upstream)?;
            let has_news = |commit: &str| {
                let args = ["merge-base", "--is-ancestor", news, commit];
                commit == news || self.read(Some(repo), &args).is_ok()
            };
            // Commits that are not on the server yet may already follow the news.
            if old_head.is_some_and(&has_news) {
                return Ok(String::new());
            }

            // The user may have switched to another branch in the meantime.
            self.expect_branch(repo, &branch)?;
            // In a partial clone, this can fetch files.
            let mut forward = self.network_command(repo);
            if old_head.is_some() {
                // By default git overwrites ignored files. And with autostash, it would leave
                // conflict markers in uncommitted work and still report success.
                forward.args(["merge", "--ff-only", "--no-autostash"]);
            } else {
                // Before the first commit, `git merge` overwrites ignored files in any case.
                // Not `-B`: it would throw away a commit that the user has made in the meantime.
                forward.args(["checkout", "-b", &branch]);
            }
            forward.args(["--no-overwrite-ignore", news]);
            let output = self.run(forward, None).map_err(explain)?;

            // If the user has switched to another branch at the last moment, git has moved that one.
            let new_head =
                self.read(Some(repo), &["rev-parse", &format!("refs/heads/{branch}")])?;
            if !has_news(&new_head) {
                return Err(format!(
                    "Pull 時剛好切換了分支，所以「{branch}」沒有更新，新的內容可能進了切換後的分支。\
                     請檢查這兩個分支。"
                ));
            }
            updated = true;
            Ok(output)
        });
        PullResult { result, updated }
    }

    /// Pushes `branch` to the branch of that name on `remote`, which is created if necessary.
    pub fn push(&self, repo: &Path, remote: &str, branch: &str, set_upstream: bool) -> OpResult {
        OpResult::of(|| {
            let mut cmd = self.network_command(repo);
            cmd.arg("push");
            if set_upstream {
                cmd.arg("--set-upstream");
            }
            // With less than this, git's settings can add other branches or choose another remote.
            let refs = format!("refs/heads/{branch}:refs/heads/{branch}");
            cmd.args([remote, &refs]);
            self.run(cmd, None).map_err(explain)
        })
    }

    /// Clones and, when a key is given, ties the new repository to it. When that worked, the
    /// output is empty or a warning.
    pub fn clone_repo(
        &self,
        url: &str,
        dest: &Path,
        key: Option<&str>,
        on_progress: impl FnMut(&str),
    ) -> OpResult {
        OpResult::of(|| {
            let mut cmd = self.command(None);
            cmd.args(["clone", "--progress"]);
            let mut warning = None;
            if let Some(key) = key {
                // The URL git really uses, after its `url.*.insteadOf` settings.
                let real_url = self.read(None, &["ls-remote", "--get-url", "--", url])?;
                let ssh_command;
                (ssh_command, warning) = self.ssh_command(key, &[real_url])?;
                // `clone -c` uses the setting for the transfer and also stores it in the clone.
                cmd.arg("-c").arg(format!("core.sshCommand={ssh_command}"));
                cmd.env_remove(SSH_VARIABLE);
            }
            cmd.arg("--").arg(url).arg(dest);
            cmd.stdout(Stdio::null()).stderr(Stdio::piped());
            let result = start(|| cmd.spawn()).and_then(|mut child| {
                let stderr = read_in_background(child.stderr.take().expect("stderr is piped"));
                let output = read_progress(read_while_running(stderr, &mut child), on_progress);
                Ok((child.wait()?.success(), output))
            });
            match result.map_err(|e| self.start_error(e))? {
                (true, _) => Ok(warning.unwrap_or_default()),
                (false, output) => Err(explain(output)),
            }
        })
    }

    /// Ties the repository to a key, or with `None` back to the user's SSH defaults.
    /// Returns a warning when the key will not be used as expected.
    pub fn set_key(&self, repo: &Path, key: Option<&str>) -> Result<Option<String>, String> {
        let mut cmd = self.command(Some(repo));
        cmd.args(["config", "--local"]);
        let Some(key) = key else {
            cmd.args(["--unset-all", "core.sshCommand"]);
            let out = self.output(cmd, None)?;
            // Exit code 5: it was not set.
            return match out.status.code() {
                Some(0 | 5) => Ok(None),
                _ => Err(text(&out)),
            };
        };
        let (ssh_command, warning) = self.ssh_command(key, &self.remote_urls(repo)?)?;
        cmd.args(["--replace-all", "core.sshCommand", &ssh_command]);
        self.run(cmd, None)?;
        Ok(warning)
    }

    /// Builds the `core.sshCommand` that makes git use only `key` for these remotes, and a
    /// warning if it will not be used.
    fn ssh_command(&self, key: &str, urls: &[String]) -> Result<(String, Option<String>), String> {
        let destinations: BTreeSet<_> = urls.iter().filter_map(|u| ssh::destination(u)).collect();
        let mut hosts = Vec::new();
        for destination in destinations {
            let settings = self
                .ssh_settings(destination)
                .map_err(|e| format!("無法讀取 SSH 設定：{e}"))?;
            hosts.push((destination, settings));
        }
        let warning = "這個 repo 的 remote 不是 SSH 網址，目前不會用到這把鑰匙。";
        let warning = hosts.is_empty().then(|| warning.to_owned());
        Ok((ssh::command(key, &hosts), warning))
    }

    /// Asks the ssh that git uses how it would connect (`ssh -G`; it does not connect).
    fn ssh_settings(&self, destination: &str) -> Result<Settings, String> {
        let mut cmd = self.command(None);
        // Git finds its own ssh even when that is not on PATH, so run it through an alias.
        let print = r#"!f() { ssh -G "$@" && echo && ssh -F none -G "$@"; }; f"#;
        cmd.arg("-c").arg(format!("alias.sourcedock-ssh={print}"));
        cmd.args(["sourcedock-ssh", "--", destination]);
        let out = self.checked_output(cmd)?;
        let printed = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n");
        let (configured, default) = printed.split_once("\n\n").unwrap_or((&printed, ""));
        Ok(Settings {
            configured: configured.to_owned(),
            default: default.to_owned(),
        })
    }

    /// The URLs git really uses, after its `url.*.insteadOf` settings.
    fn remote_urls(&self, repo: &Path) -> Result<Vec<String>, String> {
        let list = self.read(Some(repo), &["remote", "--verbose"])?;
        // name <tab> url (fetch)
        let url = |line: &str| Some(line.split_once('\t')?.1.rsplit_once(" (")?.0.to_owned());
        Ok(list.lines().filter_map(url).collect())
    }

    fn local_config(&self, repo: &Path) -> Result<Vec<(String, String)>, String> {
        let mut cmd = self.command(Some(repo));
        cmd.args(["config", "--local", "--includes", "-z", "--get-regexp"]);
        cmd.arg(r"^(core\.sshcommand|remote\..*\.url|branch\..*\.remote)$");
        let out = self.output(cmd, None)?;
        // Exit code 1: nothing matched.
        if !matches!(out.status.code(), Some(0 | 1)) {
            return Err(text(&out));
        }
        let entry = |record: &str| {
            let (key, value) = record.split_once('\n')?;
            Some((key.to_owned(), value.to_owned()))
        };
        let entries = String::from_utf8_lossy(&out.stdout);
        Ok(entries.split('\0').filter_map(entry).collect())
    }

    fn change_index(&self, repo: &Path, args: &[&str], paths: &[String]) -> Result<(), String> {
        // Without paths, git would change the whole index.
        if paths.is_empty() {
            return Ok(());
        }
        let mut cmd = self.command(Some(repo));
        // A name like `[id].tsx` is a file here, not a pattern.
        cmd.arg("--literal-pathspecs").args(args);
        cmd.args(["--pathspec-from-file=-", "--pathspec-file-nul"]);
        self.run(cmd, Some(&paths.join("\0"))).map(|_| ())
    }

    /// Empty when no branch is checked out.
    fn current_branch(&self, repo: &Path) -> Result<String, String> {
        self.read(Some(repo), &["branch", "--show-current"])
    }

    /// The current branch and its upstream as the server calls it, such as `refs/heads/main`.
    /// Empty when there is none.
    fn branch_and_upstream(&self, repo: &Path) -> Result<(String, String), String> {
        let branch = self.current_branch(repo)?;
        let setting = format!("branch.{branch}.merge");
        let upstream = self.read(Some(repo), &["config", "--get-all", &setting]);
        Ok((branch, upstream.unwrap_or_default()))
    }

    /// Fails when another branch is checked out than expected, for example because the user has
    /// switched in a terminal.
    fn expect_branch(&self, repo: &Path, expected: &str) -> Result<(), String> {
        let current = self.current_branch(repo)?;
        if current == expected {
            return Ok(());
        }
        let name = |branch: &str| match branch {
            "" => "（不在分支上）".to_owned(),
            _ => format!("「{branch}」"),
        };
        Err(format!(
            "目前的分支已經從{}變成{}，所以沒有執行。請確認後再試一次。",
            name(expected),
            name(&current)
        ))
    }

    /// Fetches from the remote of the current branch.
    fn fetch_remote(&self, repo: &Path) -> Result<String, String> {
        let fetch = || {
            let mut cmd = self.network_command(repo);
            // Git's automatic maintenance can wait for the next merge or commit.
            cmd.args(["fetch", "--no-recurse-submodules", "--no-auto-gc"]);
            self.run(cmd, None)
        };
        match fetch() {
            // Another worktree of the repository has fetched the same branch at the same time.
            Err(error) if error.contains("cannot lock ref") => fetch(),
            result => result,
        }
    }

    /// A command that may connect to the server.
    fn network_command(&self, repo: &Path) -> Command {
        let mut cmd = self.command(Some(repo));
        let own_command = ["config", "--local", "--includes", "core.sshCommand"];
        // Otherwise the variable would win over the repository's own key.
        if env::var_os(SSH_VARIABLE).is_some() && self.read(Some(repo), &own_command).is_ok() {
            cmd.env_remove(SSH_VARIABLE);
        }
        cmd
    }

    fn command(&self, repo: Option<&Path>) -> Command {
        let mut cmd = Command::new(&self.exe);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        cmd.stdin(Stdio::null()).env("GIT_TERMINAL_PROMPT", "0");
        // To git, this means that messages stay as they are. An editor would wait for the user,
        // who may not even see it.
        cmd.env("GIT_EDITOR", ":");
        // Some builds of git speak other languages, but here, its messages are only known in
        // English.
        cmd.env("LANGUAGE", "en");
        // Inherited from a git hook, these would point every command at another repository.
        for name in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"] {
            cmd.env_remove(name);
        }
        if let Some(repo) = repo {
            cmd.arg("-C").arg(repo);
            // When the folder is no longer a repository, git must not work on one around it. If
            // the folder is a link, that includes the surroundings of the place it leads to.
            let real = fs::canonicalize(repo).unwrap_or_default();
            let parents = [repo, &real].into_iter().filter_map(Path::parent);
            if let Ok(parents) = env::join_paths(parents) {
                cmd.env("GIT_CEILING_DIRECTORIES", parents);
            }
        }
        cmd
    }

    /// Runs a command that prints a list with `-z`.
    fn list(&self, repo: &Path, args: &[&str]) -> Result<Vec<String>, String> {
        let mut cmd = self.command(Some(repo));
        cmd.args(args);
        let out = self.checked_output(cmd)?;
        let list = String::from_utf8_lossy(&out.stdout);
        Ok(list.split_terminator('\0').map(str::to_owned).collect())
    }

    /// Runs a command and returns its trimmed output, or git's error message.
    fn read(&self, repo: Option<&Path>, args: &[&str]) -> Result<String, String> {
        let mut cmd = self.command(repo);
        cmd.args(args);
        let out = self.checked_output(cmd)?;
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    }

    /// Runs a command and returns everything it printed, as an error if it failed.
    fn run(&self, cmd: Command, input: Option<&str>) -> Result<String, String> {
        let out = self.output(cmd, input)?;
        if out.status.success() {
            Ok(text(&out))
        } else {
            Err(text(&out))
        }
    }

    fn checked_output(&self, cmd: Command) -> Result<Output, String> {
        let out = self.output(cmd, None)?;
        if out.status.success() {
            Ok(out)
        } else {
            Err(text(&out))
        }
    }

    fn output(&self, mut cmd: Command, input: Option<&str>) -> Result<Output, String> {
        if input.is_some() {
            cmd.stdin(Stdio::piped());
        }
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        let result = start(|| cmd.spawn()).and_then(|mut child| {
            let stdout = read_in_background(child.stdout.take().expect("stdout is piped"));
            let stderr = read_in_background(child.stderr.take().expect("stderr is piped"));
            if let (Some(mut stdin), Some(input)) = (child.stdin.take(), input) {
                // If this fails, git's own message says why.
                let _ = stdin.write_all(input.as_bytes());
            }
            let status = child.wait()?;
            let deadline = Instant::now() + LEFTOVER_LIMIT;
            Ok(Output {
                status,
                stdout: read_until(stdout, deadline),
                stderr: read_until(stderr, deadline),
            })
        });
        result.map_err(|e| self.start_error(e))
    }

    fn start_error(&self, error: io::Error) -> String {
        format!("無法執行 git（{}）：{error}", self.exe.display())
    }
}

/// Wins over `core.sshCommand` when it is set.
const SSH_VARIABLE: &str = "GIT_SSH_COMMAND";

/// Starts a program. On some computers, Windows refuses that now and then ("access denied") and
/// allows it again a moment later.
fn start(mut spawn: impl FnMut() -> io::Result<Child>) -> io::Result<Child> {
    for _ in 0..3 {
        match spawn() {
            Err(e) if e.kind() == ErrorKind::PermissionDenied => {
                thread::sleep(Duration::from_millis(100));
            }
            result => return result,
        }
    }
    spawn()
}

/// How long to wait for more output after git has ended. Normally the output ends with git,
/// but a program that a hook has left running can keep it open.
const LEFTOVER_LIMIT: Duration = Duration::from_secs(3);

fn read_in_background(mut stream: impl Read + Send + 'static) -> Receiver<Vec<u8>> {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut buffer = [0; 8192];
        while let Ok(length @ 1..) = stream.read(&mut buffer) {
            if sender.send(buffer[..length].to_vec()).is_err() {
                break;
            }
        }
    });
    receiver
}

/// Everything that arrives before the stream ends or the deadline has passed.
fn read_until(stream: Receiver<Vec<u8>>, deadline: Instant) -> Vec<u8> {
    let mut all = Vec::new();
    while let Ok(part) = stream.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        all.extend(part);
    }
    all
}

/// Everything that arrives before the stream ends or, if something keeps it open, git has ended.
fn read_while_running(stream: Receiver<Vec<u8>>, git: &mut Child) -> impl Iterator<Item = Vec<u8>> {
    iter::from_fn(move || {
        loop {
            match stream.recv_timeout(LEFTOVER_LIMIT) {
                Ok(part) => return Some(part),
                Err(RecvTimeoutError::Timeout) if matches!(git.try_wait(), Ok(None)) => {}
                Err(_) => return None,
            }
        }
    })
}

/// Finds the commit of `upstream` in the text of FETCH_HEAD, where git notes what it has fetched.
///
/// Each line has a commit, a tab, "not-for-merge" unless `git pull` would merge it, another tab and
/// a description such as `branch 'main' of github.com:org/repo`. The name has to be checked:
/// another program that fetches at the same time writes to the same file, and in a clone of a
/// single branch, git offers that one to all branches without an upstream.
///
/// `@{upstream}` would not do. It still exists when the branch is gone from the server, does not
/// exist for the other branches in a clone of a single branch, and on Windows it can lead to a
/// branch whose name differs only in case.
fn fetched_commit<'a>(fetch_head: &'a str, upstream: &str) -> Result<&'a str, String> {
    if upstream.is_empty() || upstream.contains('\n') {
        return Err(
            "沒有可以 pull 的來源：目前不在分支上、分支沒有設定上游，或設定了多個上游。".to_owned(),
        );
    }
    let mut kinds = ["refs/heads/", "refs/tags/"].into_iter();
    let name = kinds.find_map(|kind| upstream.strip_prefix(kind));
    let name = name.unwrap_or(upstream);
    let wanted = format!("'{name}' of ");
    let mut commits: Vec<&str> = fetch_head
        .lines()
        .filter_map(|line| line.split_once("\t\t"))
        .filter(|(_, description)| description.contains(&wanted))
        .map(|(commit, _)| commit)
        .collect();
    commits.dedup();
    match commits[..] {
        [commit] => Ok(commit),
        _ => Err(format!(
            "遠端沒有上游分支「{name}」，可能已經刪除。\
             如果剛好有其他程式也在抓取這個 repo，請再試一次。"
        )),
    }
}

/// Adds advice to messages that do not say what to do.
fn explain(message: String) -> String {
    let advice = advice(&message);
    with_advice(message, advice)
}

/// The advice comes first, because the end of a long message is out of sight.
fn with_advice(message: String, advice: Option<&str>) -> String {
    match advice {
        Some(advice) => format!("{advice}\n\n{message}"),
        None => message,
    }
}

/// Adds notes and advice to a failure. With a note, even what git calls a success is a failure.
fn noted(result: Result<String, String>, mut notes: Vec<String>) -> Result<String, String> {
    let message = match result {
        Ok(message) if notes.is_empty() => return Ok(message),
        // Trying again would do nothing.
        Ok(message) => explain(message).replace("，再試一次。", "。"),
        Err(message) => explain(message),
    };
    if !message.is_empty() {
        notes.push(message);
    }
    Err(notes.join("\n\n"))
}

const UNFINISHED: &str = "這個 repo 有還沒解決的衝突，或還沒完成的操作（例如 merge 或 cherry-pick），\
                          所以沒有執行。請先處理完，再試一次。";

fn advice(message: &str) -> Option<&'static str> {
    let advice = if message.contains("Host key verification failed") {
        "SourceDock 無法詢問是否信任這個主機。請先在終端機連線一次（例如在這個 repo 執行 git fetch），\
         確認主機指紋後再回來重試。"
    } else if message.contains("Permission denied (") {
        "伺服器不接受這次使用的鑰匙：可能選錯鑰匙、鑰匙還沒加到有權限的帳號，或鑰匙有密碼。\
         SourceDock 無法詢問鑰匙的密碼。請先用 ssh-agent 載入，再從同一個終端機啟動 SourceDock。"
    } else if message.contains("Could not resolve hostname") {
        "找不到這個主機，可能是網路不通。\
         如果它是 SSH 設定檔裡的別名，請重新指定一次這個 repo 的鑰匙。"
    } else if message.contains("Not possible to fast-forward") {
        "本機和遠端各有對方沒有的 commit，所以沒有更新。請用「Merge」或「Rebase」接上遠端的分支。\
         如果是因為剛 rebase 過已經推送的 commit，請改用 git push --force-with-lease 推送。"
    } else if message.contains("[rejected]") && message.contains("failed to push") {
        "遠端有本機沒有的 commit，所以沒有推送。請先 Pull；如果兩邊都有新的 commit，\
         請用「Merge」或「Rebase」接上遠端的分支。\
         如果是因為剛 rebase 過已經推送的 commit，請改用 git push --force-with-lease 推送。"
    } else if message.contains("Exiting because of")
        || message.contains("cannot switch branch while")
    {
        UNFINISHED
    } else if message.contains("You must edit all merge conflicts") {
        "還有修改沒有暫存，所以沒有繼續。如果它們屬於這個 commit，\
         請在「變更」分頁暫存它們，再按「繼續」；如果不是，請先還原它們。"
    } else if message.contains("cannot rebase: You have unstaged changes") {
        "git 一直把某些檔案當成已修改，所以沒辦法 rebase。\
         通常是檔案的換行格式和 .gitattributes 的設定不一致。\
         請先提交「變更」分頁裡你沒有改過、卻列出來的檔案，再試一次。"
    } else if message.contains("untracked working tree files would be")
        || message.contains("already exists, no checkout")
        || message.contains("cannot create directory at") && message.contains("File exists")
    {
        "下列檔案沒有受 git 管理，而 git 要在同一個位置寫入檔案，所以停了下來。\
         請先把它們移到別的地方，再試一次。"
    } else if message.contains("Your local changes to the following files would be overwritten") {
        "下列檔案有還沒提交的修改，而 git 要改寫它們，所以停了下來。\
         請先提交這些修改，或用「Stash」收起來，再試一次。"
    } else if message.contains("could not write index") {
        "可能有其他 git 程式正在使用這個 repo。請等它結束，再試一次。\
         如果沒有，就是之前的 git 沒有正常結束：請刪除它留在 .git 資料夾裡的 index.lock，再試一次。"
    } else if message.contains("Filename too long") {
        "檔案的路徑太長，Windows 沒辦法建立。\
         請先在終端機執行 git config --global core.longpaths true，再試一次。"
    } else if message.contains("unable to unlink")
        || message.contains("unable to create file")
        || message.contains("for reading: Permission denied")
    {
        "git 沒辦法讀取、寫入或刪除檔案，可能是其他程式正在使用它。請關閉那個程式，再試一次。"
    } else {
        return None;
    };
    Some(advice)
}

/// Everything a command printed, for showing to the user.
fn text(out: &Output) -> String {
    format!("{}\n{}", on_screen(&out.stdout), on_screen(&out.stderr))
        .trim()
        .to_owned()
}

/// The text a terminal would end up showing, where a line ending in `\r` is overwritten by the
/// next one.
fn on_screen(printed: &[u8]) -> String {
    let printed = String::from_utf8_lossy(printed);
    let visible = |line: &str| line.trim_end().rsplit('\r').next().unwrap_or("").to_owned();
    let lines: Vec<String> = printed.lines().map(visible).collect();
    lines.join("\n").trim().to_owned()
}

/// Reports each progress line as it arrives and returns the text that stays on the screen.
fn read_progress(
    parts: impl Iterator<Item = Vec<u8>>,
    mut on_progress: impl FnMut(&str),
) -> String {
    let mut all = Vec::new();
    let mut line_start = 0;
    for byte in parts.flatten() {
        if byte == b'\r' || byte == b'\n' {
            let line = String::from_utf8_lossy(&all[line_start..]);
            if !line.trim().is_empty() {
                on_progress(line.trim());
            }
            line_start = all.len() + 1;
        }
        all.push(byte);
    }
    on_screen(&all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reading_ends_with_git_when_something_else_keeps_the_stream_open() {
        let mut cmd = Git::new("").command(None);
        cmd.args(["-c", "alias.leave=!sleep 20 & echo done >&2 #", "leave"]);
        let mut git = cmd.stderr(Stdio::piped()).spawn().unwrap();
        let stderr = read_in_background(git.stderr.take().unwrap());
        let started = Instant::now();
        let parts: Vec<_> = read_while_running(stderr, &mut git).collect();
        assert_eq!(parts.concat(), b"done\n");
        assert!(started.elapsed() < Duration::from_secs(15));
    }

    #[test]
    fn finds_the_commit_of_the_upstream() {
        let fetch_head = "a1\t\tbranch 'main' of github.com:org/repo\n\
                          b2\tnot-for-merge\tbranch 'old' of github.com:org/repo\n\
                          c3\t\ttag 'v1' of github.com:org/repo\n\
                          d4\t\tbranch 'Main' of github.com:org/repo\n\
                          a1\t\tbranch 'main' of github.com:org/repo\n";
        for (upstream, commit) in [
            ("refs/heads/main", Some("a1")),
            ("refs/heads/Main", Some("d4")),
            ("refs/tags/v1", Some("c3")),
            ("main", Some("a1")),
            ("refs/heads/old", None),
            ("refs/heads/gone", None),
            ("refs/heads/main\nrefs/heads/old", None),
            ("", None),
        ] {
            assert_eq!(
                fetched_commit(fetch_head, upstream).ok(),
                commit,
                "{upstream}"
            );
        }
        // The same branch of two servers.
        let fetch_head = format!("{fetch_head}e5\t\tbranch 'main' of example.com:repo\n");
        assert!(fetched_commit(&fetch_head, "refs/heads/main").is_err());
    }

    #[test]
    fn a_program_that_windows_refuses_to_start_is_tried_again() {
        let mut version = Git::new("").command(None);
        version.arg("--version").stdout(Stdio::null());
        let mut refusals = 3;
        let mut git = start(|| match refusals {
            0 => version.spawn(),
            _ => {
                refusals -= 1;
                Err(ErrorKind::PermissionDenied.into())
            }
        });
        assert!(git.as_mut().unwrap().wait().unwrap().success());

        for (error, expected_tries) in [(ErrorKind::PermissionDenied, 4), (ErrorKind::NotFound, 1)]
        {
            let mut tries = 0;
            let result = start(|| {
                tries += 1;
                Err(error.into())
            });
            assert_eq!(result.unwrap_err().kind(), error);
            assert_eq!(tries, expected_tries);
        }
    }

    #[test]
    fn progress_lines_are_reported_but_not_kept() {
        let printed = b"Cloning into 'x'...\nReceiving:  50%\rReceiving: 100%, done.\n\
                        Host key verification failed.\r\nfatal: no access\n";
        // The parts can end anywhere in a line.
        let parts = printed.chunks(7).map(<[u8]>::to_vec);
        let mut seen = Vec::new();
        let kept = read_progress(parts, |line| seen.push(line.to_owned()));
        assert_eq!(
            seen,
            [
                "Cloning into 'x'...",
                "Receiving:  50%",
                "Receiving: 100%, done.",
                "Host key verification failed.",
                "fatal: no access"
            ]
        );
        assert_eq!(
            kept,
            "Cloning into 'x'...\nReceiving: 100%, done.\n\
             Host key verification failed.\nfatal: no access"
        );
    }
}

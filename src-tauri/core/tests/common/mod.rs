//! What the tests with throwaway repositories have in common.

// Each file with tests uses other parts of this.
#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;

use sourcedock_core::git::{Git, OpResult, Operation, OperationKind, Resume};
use tempfile::TempDir;

/// Runs git directly, to prepare a repository or to check the outcome.
pub fn git(dir: &Path, args: &[&str]) -> String {
    let mut cmd = Command::new("git");
    // Set when the tests run inside a git hook.
    for name in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"] {
        cmd.env_remove(name);
    }
    let out = cmd.arg("-C").arg(dir).args(args).output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "git {args:?}: {stderr}");
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

/// Runs git as a user in a terminal, where a merge or rebase can stop.
#[track_caller]
pub fn stops(repo: &Path, args: &[&str]) {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(repo).args(args);
    let out = cmd.output().unwrap();
    assert!(!out.status.success(), "git {args:?} did not stop");
}

/// Checks all cases at the same time, because each of them starts git many times.
pub fn for_all<T: Send>(cases: impl IntoIterator<Item = T>, check: impl Fn(T) + Sync) {
    let check = &check;
    thread::scope(|scope| {
        for case in cases {
            scope.spawn(move || check(case));
        }
    });
}

pub fn write(repo: &Path, name: &str, content: &str) {
    let file = repo.join(name);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, content).unwrap();
}

pub fn commit_file(repo: &Path, name: &str, content: &str) {
    write(repo, name, content);
    git(repo, &["add", "--all"]);
    git(repo, &["commit", "--quiet", "-m", name]);
}

pub fn head(repo: &Path) -> String {
    git(repo, &["rev-parse", "HEAD"])
}

/// Settings that make a repository independent of whoever runs the tests.
pub const SETTINGS: [&str; 10] = [
    "-c",
    "user.name=Test",
    "-c",
    "user.email=test@example.com",
    "-c",
    "commit.gpgsign=false",
    "-c",
    "core.autocrlf=false",
    "-c",
    "maintenance.auto=false",
];

pub fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|v| v.to_string()).collect()
}

/// A bare "server" repository with one commit on `main`, and clones of it.
pub struct Server {
    pub dir: TempDir,
}

impl Server {
    pub fn new() -> Self {
        let server = Server {
            dir: tempfile::tempdir().unwrap(),
        };
        git(
            server.dir.path(),
            &["init", "--quiet", "--bare", "-b", "main", "server.git"],
        );
        let first = server.clone("first");
        commit_file(&first, "readme.txt", "one\n");
        git(&first, &["push", "--quiet", "origin", "HEAD:main"]);
        server
    }

    pub fn path(&self) -> PathBuf {
        self.dir.path().join("server.git")
    }

    pub fn clone(&self, name: &str) -> PathBuf {
        // `clone -c` stores the settings in the new repository.
        let args = [&["clone", "--quiet"], &SETTINGS[..], &["server.git", name]].concat();
        git(self.dir.path(), &args);
        self.dir.path().join(name)
    }

    /// Adds a commit to `main` on the server. Only for tests in which nobody else pushes.
    pub fn publish(&self, file: &str, content: &str) {
        let first = self.dir.path().join("first");
        commit_file(&first, file, content);
        git(&first, &["push", "--quiet", "origin", "HEAD:main"]);
    }
}

pub const MAIN: &str = "refs/heads/main";
pub const FEATURE: &str = "refs/heads/feature";

/// A repository with `base.txt` and `other.txt` on `main`.
pub fn repository() -> (TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "--quiet", "-b", "main", "工作 區"]);
    let repo = dir.path().join("工作 區");
    let config = fs::read_to_string(repo.join(".git/config")).unwrap();
    // This editor fails as soon as git starts it. A real one would wait for the user.
    let settings = "[user]\nname = Test\nemail = test@example.com\n[commit]\ngpgsign = false\n\
                    [core]\nautocrlf = false\neditor = false\n[maintenance]\nauto = false\n";
    write(&repo, ".git/config", &(config + settings));
    write(&repo, "other.txt", "one\n");
    commit_file(&repo, "base.txt", "one\n");
    (dir, repo)
}

/// Lets git keep the names of the branches, and most of its other notes, in tables. Versions that do
/// not know them leave the repository as it is.
pub fn use_newer_format(repo: &Path) {
    let mut migrate = Command::new("git");
    migrate.arg("-C").arg(repo);
    let migrate = migrate.args(["refs", "migrate", "--ref-format=reftable"]);
    let is_known = migrate.output().unwrap().status.success();
    assert_eq!(repo.join(".git/reftable").exists(), is_known);
}

/// Commits a link as it is where the system has none: as a file that contains where it leads to.
pub fn commit_link(repo: &Path, name: &str, target: &str) {
    git(repo, &["config", "core.symlinks", "false"]);
    write(repo, name, target);
    let blob = git(repo, &["hash-object", "-w", name]);
    let entry = format!("120000,{blob},{name}");
    git(repo, &["update-index", "--add", "--cacheinfo", &entry]);
    git(repo, &["commit", "--quiet", "-m", name]);
}

/// Creates a branch with a commit for each file, and comes back.
pub fn branch_with(repo: &Path, branch: &str, files: &[(&str, &str)]) {
    git(repo, &["switch", "--quiet", "--create", branch]);
    for (name, content) in files {
        commit_file(repo, name, content);
    }
    git(repo, &["switch", "--quiet", "-"]);
}

/// `feature` has merged a branch from the time when git still tracked `local.cfg`, which is now a
/// private file. It has also changed `file`, and `main` has changed `base.txt`.
pub fn with_old_branch(file: &str) -> (TempDir, PathBuf) {
    let (dir, repo) = repository();
    commit_file(&repo, "local.cfg", "old\n");
    branch_with(&repo, "side", &[("side.txt", "x")]);
    git(&repo, &["rm", "--quiet", "local.cfg"]);
    commit_file(&repo, ".gitignore", "local.cfg\n");
    branch_with(&repo, "feature", &[(file, "feature\n")]);
    commit_file(&repo, "base.txt", "main\n");
    git(&repo, &["switch", "--quiet", "feature"]);
    git(&repo, &["merge", "--quiet", "--no-edit", "side"]);
    write(&repo, "local.cfg", "mine\n");
    (dir, repo)
}

/// `main` and `feature` have changed `base.txt` in different ways.
pub fn conflicting() -> (TempDir, PathBuf) {
    let (dir, repo) = repository();
    let files = [("base.txt", "feature\n"), ("second.txt", "x")];
    branch_with(&repo, "feature", &files);
    commit_file(&repo, "base.txt", "main\n");
    (dir, repo)
}

/// Merges `feature` into `main` with every kind of conflict. Returns the names of the files.
pub fn with_all_conflicts(repo: &Path) -> Vec<String> {
    let files = [
        "both [1] 中文.txt",
        "binary",
        "new",
        "gone here",
        "gone there",
    ];
    let [both, binary, new, gone_here, gone_there] = files;
    for file in [both, gone_here, gone_there] {
        write(repo, file, "one\n");
    }
    commit_file(repo, binary, "\0one");
    git(repo, &["switch", "--quiet", "--create", "feature"]);
    for file in [both, new, gone_here] {
        write(repo, file, "feature\n");
    }
    fs::remove_file(repo.join(gone_there)).unwrap();
    commit_file(repo, binary, "\0feature");
    git(repo, &["switch", "--quiet", "main"]);
    for file in [both, new, gone_there] {
        write(repo, file, "main\n");
    }
    fs::remove_file(repo.join(gone_here)).unwrap();
    commit_file(repo, binary, "\0main");

    assert!(!Git::new("").merge(repo, "main", FEATURE, false).ok);
    let conflicts = git(repo, &["diff", "--name-only", "--diff-filter=U", "-z"]);
    assert_eq!(conflicts.split_terminator('\0').count(), files.len());
    strings(&files)
}

/// Adds a commit to the repository in a folder of another one, which it creates if necessary.
pub fn commit_inside(repo: &Path, name: &str) {
    git(repo, &["init", "--quiet", name]);
    let commit = ["commit", "--quiet", "--allow-empty", "-m", name];
    git(&repo.join(name), &[&SETTINGS[..], &commit].concat());
}

/// Makes git ignore a file or folder without a file in the repository.
pub fn ignore(repo: &Path, name: &str) {
    write(repo, ".git/info/exclude", &format!("/{name}\n"));
}

pub fn content(repo: &Path, name: &str) -> String {
    let file = repo.join(name);
    fs::read_to_string(&file).unwrap_or_else(|e| panic!("{}: {e}", file.display()))
}

pub fn current(repo: &Path) -> String {
    git(repo, &["branch", "--show-current"])
}

pub fn operation(repo: &Path) -> Option<Operation> {
    Git::new("").status(repo, false).unwrap().operation
}

/// Goes on with what `repo` is in the middle of, as the window does.
pub fn resume(repo: &Path, how: Resume) -> OpResult {
    Git::new("").resume(repo, &operation(repo).unwrap(), how)
}

/// Fails unless the operation was refused or has failed, with all of these words in its output.
#[track_caller]
pub fn assert_fails(result: &OpResult, words: &[&str]) {
    assert!(!result.stopped, "waits for the user: {}", result.output);
    assert_ends_early(result, words);
}

/// Fails unless the operation now waits for the user, with all of these words in its output.
#[track_caller]
pub fn assert_stops(result: &OpResult, words: &[&str]) {
    assert!(result.ok || result.stopped, "failed: {}", result.output);
    assert_ends_early(result, words);
}

#[track_caller]
fn assert_ends_early(result: &OpResult, words: &[&str]) {
    let output = &result.output;
    assert!(!result.ok, "{output}");
    for word in words {
        assert!(output.contains(word), "{word} is missing in: {output}");
    }
}

#[track_caller]
pub fn assert_works(result: &OpResult) {
    assert!(result.ok, "{}", result.output);
}

/// A `git` that is a script. When the command contains `words`, it runs `lines` before the real git.
/// In them, `%~2` is the folder of the repository.
#[cfg(windows)]
pub fn scripted_git(dir: &Path, words: &str, lines: &str) -> Git {
    // Now and then, Windows refuses to start a program, which gives the code 5. The next try works.
    // Without the last line, the script would always return 0.
    let script = format!(
        "@echo off\r\n\
         set \"command=%*\"\r\n\
         set \"command=%command:\"=%\"\r\n\
         if \"%command:{words}=%\"==\"%command%\" goto run\r\n\
         {lines}\r\n\
         :run\r\n\
         git %*\r\n\
         if %errorlevel%==5 git %*\r\n\
         exit /b %errorlevel%\r\n"
    );
    write(dir, "git and more.cmd", &script);
    Git::new(dir.join("git and more.cmd").to_str().unwrap())
}

/// A `git` that first runs `other` when the command contains `words`, as the user can do in a
/// terminal at that moment. Creates the file `done`.
#[cfg(windows)]
pub fn git_that_first_runs(other: &str, words: &str, dir: &Path) -> Git {
    let line = format!("git -C \"%~2\" {other} > \"%~dp0done\"");
    scripted_git(dir, words, &line)
}

/// Sets an attribute with which a file whose lines were committed with CRLF always looks changed
/// to git, as soon as anything has written it.
pub fn expect_lf(repo: &Path) {
    let old = fs::read_to_string(repo.join(".git/info/attributes")).unwrap_or_default();
    write(repo, ".git/info/attributes", &(old + "*.txt text eol=lf\n"));
}

/// Merges `feature` into `main`, or rebases `main` onto it.
pub fn merge_or_rebase(repo: &Path, name: &str) -> OpResult {
    match name {
        "merge" => Git::new("").merge(repo, "main", FEATURE, false),
        _ => Git::new("").rebase(repo, "main", FEATURE),
    }
}

/// Makes a file as large as git for Windows cannot read it again. It takes up that much space, but
/// nothing is written.
#[cfg(windows)]
pub fn make_too_large(repo: &Path, name: &str) {
    let file = fs::File::create(repo.join(name)).unwrap();
    file.set_len(1 << 32).unwrap();
}

/// Creates a junction. To git, it looks like a folder of the repository, but its files are somewhere
/// else.
#[cfg(windows)]
pub fn link_folder(place: &Path, target: &Path) {
    let mut mklink = Command::new("cmd");
    mklink.args(["/c", "mklink", "/J"]).arg(place).arg(target);
    assert!(mklink.output().unwrap().status.success());
}

/// Starts to rebase the current branch onto `main` as a user in a terminal, who changes the list
/// of steps with a `sed` command. Fails unless the rebase stops.
pub fn rebase_interactively(repo: &Path, edit: &str) {
    let mut rebase = Command::new("git");
    rebase.env("GIT_EDITOR", "true").arg("-C").arg(repo);
    rebase.args(["-c", &format!("sequence.editor=sed -i '{edit}'")]);
    rebase.args(["rebase", "--interactive", "main"]);
    rebase.output().unwrap();
    assert_eq!(operation(repo).unwrap().kind, OperationKind::Rebase);
}

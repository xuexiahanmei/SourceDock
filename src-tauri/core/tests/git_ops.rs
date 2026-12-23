//! Runs the operations with the real `git` on throwaway repositories.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use sourcedock_core::git::Git;
use tempfile::TempDir;

/// Runs git directly, to prepare a repository or to check the outcome.
fn git(dir: &Path, args: &[&str]) -> String {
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

fn write(repo: &Path, name: &str, content: &str) {
    let file = repo.join(name);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, content).unwrap();
}

fn commit_file(repo: &Path, name: &str, content: &str) {
    write(repo, name, content);
    git(repo, &["add", "--all"]);
    git(repo, &["commit", "--quiet", "-m", name]);
}

fn head(repo: &Path) -> String {
    git(repo, &["rev-parse", "HEAD"])
}

/// Settings that make a repository independent of whoever runs the tests.
const SETTINGS: [&str; 10] = [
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

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|v| v.to_string()).collect()
}

/// A bare "server" repository with one commit on `main`, and clones of it.
struct Server {
    dir: TempDir,
}

impl Server {
    fn new() -> Self {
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

    fn path(&self) -> PathBuf {
        self.dir.path().join("server.git")
    }

    fn clone(&self, name: &str) -> PathBuf {
        // `clone -c` stores the settings in the new repository.
        let args = [&["clone", "--quiet"], &SETTINGS[..], &["server.git", name]].concat();
        git(self.dir.path(), &args);
        self.dir.path().join(name)
    }

    /// Adds a commit to `main` on the server. Only for tests in which nobody else pushes.
    fn publish(&self, file: &str, content: &str) {
        let first = self.dir.path().join("first");
        commit_file(&first, file, content);
        git(&first, &["push", "--quiet", "origin", "HEAD:main"]);
    }
}

#[test]
fn status_shows_branch_remote_and_files() {
    let server = Server::new();
    let repo = server.clone("工作 區");
    server.publish("other.txt", "x");
    git(&repo, &["fetch", "--quiet"]);
    commit_file(&repo, "local.txt", "x");
    write(&repo, "readme.txt", "changed\n");
    write(&repo, "新 資料夾/[id].tsx", "x");

    let status = Git::new("").status(&repo, true).unwrap();
    assert_eq!(status.head, Some(head(&repo)));
    assert_eq!(status.branch.as_deref(), Some("main"));
    assert_eq!(status.upstream.as_deref(), Some("origin/main"));
    assert_eq!((status.ahead, status.behind), (1, 1));
    assert_eq!(status.remote.as_deref(), Some("origin"));
    assert!(status.remote_url.unwrap().ends_with("server.git"));
    assert_eq!((status.changed, status.conflicted), (2, 0));
    let files: Vec<_> = status
        .files
        .unwrap()
        .into_iter()
        .map(|f| (f.path, f.staged, f.unstaged))
        .collect();
    assert_eq!(
        files,
        [
            ("readme.txt".to_owned(), None, Some('M')),
            ("新 資料夾/[id].tsx".to_owned(), None, Some('?')),
        ]
    );

    let summary = Git::new("").status(&repo, false).unwrap();
    assert_eq!(summary.changed, 2);
    assert!(summary.files.is_none());
}

#[test]
fn staging_works_before_the_first_commit() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    git(repo, &["init", "--quiet", "-b", "main"]);
    write(repo, "a.txt", "a");
    let app = Git::new("");

    app.stage(repo, &[], &strings(&["a.txt"])).unwrap();
    let status = app.status(repo, true).unwrap();
    assert_eq!((status.head, status.remote), (None, None));
    assert_eq!(status.files.unwrap()[0].staged, Some('A'));

    app.unstage(repo, &strings(&["a.txt"])).unwrap();
    let files = app.status(repo, true).unwrap().files.unwrap();
    assert_eq!((files[0].staged, files[0].unstaged), (None, Some('?')));
}

#[test]
fn staging_takes_names_literally() {
    let server = Server::new();
    let repo = server.clone("work");
    let app = Git::new("");
    // As a pattern, `[id].txt` would match `d.txt`.
    for name in ["[id].txt", "d.txt", "中文 檔名.txt", "readme.txt"] {
        write(&repo, name, "new");
    }
    let staged = || {
        git(
            &repo,
            &[
                "-c",
                "core.quotePath=false",
                "diff",
                "--cached",
                "--name-only",
            ],
        )
    };

    app.stage(&repo, &[], &strings(&["[id].txt", "中文 檔名.txt"]))
        .unwrap();
    assert_eq!(staged(), "[id].txt\n中文 檔名.txt");

    app.unstage(&repo, &strings(&["[id].txt"])).unwrap();
    assert_eq!(staged(), "中文 檔名.txt");

    // An empty list must not mean "everything".
    app.stage(&repo, &[], &[]).unwrap();
    app.unstage(&repo, &[]).unwrap();
    assert_eq!(staged(), "中文 檔名.txt");

    let missing = strings(&["missing.txt"]);
    let error = app.stage(&repo, &[], &missing).unwrap_err();
    assert!(error.contains("missing.txt"), "{error}");
}

#[test]
fn staging_a_tracked_file_ignores_everything_else() {
    let server = Server::new();
    let repo = server.clone("work");
    commit_file(&repo, "build/out.txt", "1");
    commit_file(&repo, "thing", "1");
    commit_file(&repo, ".gitignore", "build/\n");
    let app = Git::new("");

    // `git add` reports an error for a tracked file in an ignored folder.
    write(&repo, "build/out.txt", "2");
    app.stage(&repo, &strings(&["build/out.txt"]), &[]).unwrap();

    // The files in a folder that has replaced a file are changes of their own.
    fs::remove_file(repo.join("thing")).unwrap();
    write(&repo, "thing/new.txt", "x");
    app.stage(&repo, &strings(&["thing"]), &[]).unwrap();
    assert_eq!(
        git(&repo, &["diff", "--cached", "--name-status"]),
        "M\tbuild/out.txt\nD\tthing"
    );
}

#[test]
fn stages_and_unstages_deletions_and_renames() {
    let server = Server::new();
    let repo = server.clone("work");
    commit_file(&repo, "delete me.txt", "to be deleted");
    fs::remove_file(repo.join("delete me.txt")).unwrap();
    fs::rename(repo.join("readme.txt"), repo.join("renamed.txt")).unwrap();
    let app = Git::new("");

    let deleted = strings(&["delete me.txt", "readme.txt"]);
    app.stage(&repo, &deleted, &strings(&["renamed.txt"]))
        .unwrap();
    let files = app.status(&repo, true).unwrap().files.unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!(files[0].staged, Some('D'));
    assert_eq!(files[1].staged, Some('R'));
    assert_eq!(files[1].orig_path.as_deref(), Some("readme.txt"));

    let all = strings(&["delete me.txt", "readme.txt", "renamed.txt"]);
    app.unstage(&repo, &all).unwrap();
    assert_eq!(git(&repo, &["diff", "--cached", "--name-only"]), "");
}

#[test]
fn commit_keeps_the_message_as_written() {
    let server = Server::new();
    let repo = server.clone("work");
    let app = Git::new("");

    let nothing_staged = app.commit(&repo, Some("main"), "empty");
    assert!(!nothing_staged.ok);
    assert!(!nothing_staged.output.is_empty());

    write(&repo, "a.txt", "a");
    app.stage(&repo, &[], &strings(&["a.txt"])).unwrap();
    let message = "修正「登入」畫面\n\n#123 這一行不是註解\n- \"引號\" 與 $HOME";
    let result = app.commit(&repo, Some("main"), message);
    assert!(result.ok, "{}", result.output);
    assert_eq!(git(&repo, &["log", "-1", "--format=%B"]), message);
}

#[test]
fn commit_refuses_another_branch_than_the_user_sees() {
    let server = Server::new();
    let repo = server.clone("work");
    git(&repo, &["switch", "--quiet", "--create", "other"]);
    write(&repo, "a.txt", "a");
    git(&repo, &["add", "a.txt"]);
    let before = head(&repo);
    let app = Git::new("");

    let result = app.commit(&repo, Some("main"), "for main");
    assert!(!result.ok && result.output.contains("other"));
    assert_eq!(head(&repo), before);

    // Without a branch there is no name to compare.
    git(&repo, &["switch", "--quiet", "--detach"]);
    assert!(!app.commit(&repo, Some("other"), "for other").ok);
    assert!(app.commit(&repo, None, "for no branch").ok);
}

#[test]
fn a_program_that_a_hook_leaves_running_does_not_block() {
    let server = Server::new();
    let repo = server.clone("work");
    write(
        &repo,
        ".git/hooks/post-commit",
        "#!/bin/sh\ncd / && sleep 20 &\n",
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let hook = repo.join(".git/hooks/post-commit");
        fs::set_permissions(hook, fs::Permissions::from_mode(0o755)).unwrap();
    }
    write(&repo, "a.txt", "a");
    git(&repo, &["add", "a.txt"]);
    let started = Instant::now();
    let result = Git::new("").commit(&repo, Some("main"), "with a hook");
    assert!(result.ok && result.output.contains("with a hook"));
    assert!(started.elapsed() < Duration::from_secs(15));
}

#[test]
fn nothing_happens_to_a_repository_around_the_folder() {
    let server = Server::new();
    let outer = server.clone("outer");
    let inner = outer.join("was a submodule");
    fs::create_dir(&inner).unwrap();
    let link = server.dir.path().join("link to it");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&inner, &link).unwrap();
    #[cfg(windows)]
    {
        let mut mklink = Command::new("cmd");
        mklink.args(["/c", "mklink", "/J"]).arg(&link).arg(&inner);
        assert!(mklink.output().unwrap().status.success());
    }
    write(&outer, "a.txt", "a");
    git(&outer, &["add", "a.txt"]);
    let before = head(&outer);
    let app = Git::new("");

    for folder in [&inner, &link] {
        assert!(app.status(folder, false).is_err());
        assert!(!app.commit(folder, Some("main"), "wrong place").ok);
        assert!(!app.push(folder, "origin", "main", false).ok);
        assert!(!app.pull(folder).result.ok);
    }
    assert_eq!(head(&outer), before);
}

#[test]
fn fetch_changes_neither_the_branch_nor_the_files() {
    let server = Server::new();
    let repo = server.clone("work");
    let old_head = head(&repo);
    write(&repo, "readme.txt", "changed, not committed\n");
    server.publish("new.txt", "x");

    let app = Git::new("");
    let fetch = app.fetch(&repo);
    assert!(fetch.ok, "{}", fetch.output);
    assert_eq!(head(&repo), old_head);
    assert!(!repo.join("new.txt").exists());
    let content = fs::read_to_string(repo.join("readme.txt")).unwrap();
    assert_eq!(content, "changed, not committed\n");
    // But the news is there, and a pull can use it.
    assert_eq!(app.status(&repo, false).unwrap().behind, 1);
    assert!(app.pull(&repo).updated);
    assert!(repo.join("new.txt").exists());

    fs::rename(server.path(), server.dir.path().join("gone.git")).unwrap();
    let fetch = app.fetch(&repo);
    assert!(
        !fetch.ok && fetch.output.contains("server.git"),
        "{}",
        fetch.output
    );
}

#[test]
fn graph_shows_all_branches_and_what_was_fetched() {
    let server = Server::new();
    let repo = server.clone("work");
    // Names that git could take for something else, and settings that change what it prints.
    write(&repo, "HEAD", "x");
    git(&repo, &["config", "log.showSignature", "true"]);
    git(&repo, &["config", "log.decorate", "false"]);
    git(&repo, &["config", "i18n.logOutputEncoding", "big5"]);
    git(&repo, &["switch", "--quiet", "-c", "功能/一"]);
    commit_file(&repo, "side.txt", "x");
    git(
        &repo,
        &["commit", "--quiet", "--allow-empty", "-m", "新增 說明"],
    );
    git(&repo, &["tag", "v1"]);
    git(&repo, &["switch", "--quiet", "main"]);
    git(&repo, &["merge", "--quiet", "--no-ff", "-m", "merge", "v1"]);
    server.publish("new.txt", "x");

    let app = Git::new("");
    assert!(app.fetch(&repo).ok);
    let graph = app.graph(&repo, 100).unwrap();
    let names = |row: usize| -> Vec<_> {
        let refs = graph.commits[row].refs.iter();
        refs.map(|r| (r.name.as_str(), r.current)).collect()
    };
    let row = |subject: &str| {
        let mut commits = graph.commits.iter();
        commits.position(|c| c.subject == subject).unwrap()
    };
    assert_eq!(graph.commits.len(), 5);
    assert_eq!(graph.commits[row("merge")].id, head(&repo));
    assert_eq!(names(row("merge")), [("main", true)]);
    assert_eq!(names(row("new.txt")), [("origin/main", false)]);
    let mut side = names(row("新增 說明"));
    side.sort();
    assert_eq!(side, [("v1", false), ("功能/一", false)]);

    // Every line leads to the parent that git names.
    for commit in &graph.commits {
        let parents = git(&repo, &["log", "-1", "--format=%P", &commit.id]);
        let from = graph
            .commits
            .iter()
            .position(|c| c.id == commit.id)
            .unwrap();
        let edges = graph.edges.iter().filter(|edge| edge.from == from);
        let ends: Vec<_> = edges
            .map(|e| graph.commits[e.to.unwrap()].id.as_str())
            .collect();
        assert_eq!(ends.join(" "), parents);
    }

    let first = app.graph(&repo, 2).unwrap();
    assert!(first.more && first.commits.len() == 2);
}

#[test]
fn graph_works_without_commits_or_a_branch() {
    let dir = tempfile::tempdir().unwrap();
    let app = Git::new("");
    git(dir.path(), &["init", "--quiet"]);
    let graph = app.graph(dir.path(), 100).unwrap();
    assert!(graph.commits.is_empty() && !graph.more);

    let server = Server::new();
    let repo = server.clone("work");
    git(&repo, &["switch", "--quiet", "--detach"]);
    commit_file(&repo, "detached.txt", "x");
    let graph = app.graph(&repo, 100).unwrap();
    assert_eq!(graph.commits[0].subject, "detached.txt");
    assert_eq!(graph.commits[0].refs[0].name, "HEAD");
}

#[test]
fn pull_works_beside_unrelated_uncommitted_work() {
    let server = Server::new();
    let repo = server.clone("work");
    // With this setting, git would refuse as soon as anything is not committed.
    git(&repo, &["config", "pull.rebase", "true"]);
    write(&repo, "readme.txt", "changed, not committed\n");
    server.publish("new.txt", "x");
    let pull = Git::new("").pull(&repo);
    assert!(pull.result.ok, "{}", pull.result.output);
    assert!(pull.updated);
    assert!(repo.join("new.txt").exists());
    let content = fs::read_to_string(repo.join("readme.txt")).unwrap();
    assert_eq!(content, "changed, not committed\n");
}

#[test]
fn pull_tells_whether_there_was_anything_new() {
    let server = Server::new();
    let repo = server.clone("work");
    let app = Git::new("");
    let pull = app.pull(&repo);
    assert!(pull.result.ok && !pull.updated, "{}", pull.result.output);

    // Commits of one's own are nothing new either.
    commit_file(&repo, "ours.txt", "x");
    let pull = app.pull(&repo);
    assert!(pull.result.ok && !pull.updated, "{}", pull.result.output);
}

#[test]
fn pull_works_before_the_first_commit() {
    let dir = tempfile::tempdir().unwrap();
    git(
        dir.path(),
        &["init", "--quiet", "--bare", "-b", "main", "server.git"],
    );
    let server = Server { dir };
    let repo = server.clone("work");
    let app = Git::new("");
    assert!(!app.pull(&repo).result.ok);

    server.clone("first");
    server.publish("new.txt", "x");
    write(&repo, ".git/info/exclude", "new.txt");
    write(&repo, "new.txt", "mine");
    let result = app.pull(&repo).result;
    assert!(!result.ok && result.output.contains("new.txt"));
    assert_eq!(fs::read_to_string(repo.join("new.txt")).unwrap(), "mine");

    fs::remove_file(repo.join("new.txt")).unwrap();
    let pull = app.pull(&repo);
    assert!(pull.result.ok && pull.updated, "{}", pull.result.output);
    assert!(repo.join("new.txt").exists());
    let status = app.status(&repo, false).unwrap();
    assert_eq!(status.upstream.as_deref(), Some("origin/main"));
}

#[test]
fn pull_keeps_a_first_commit_that_was_made_in_the_meantime() {
    let dir = tempfile::tempdir().unwrap();
    git(
        dir.path(),
        &["init", "--quiet", "--bare", "-b", "main", "server.git"],
    );
    let server = Server { dir };
    let repo = server.clone("work");
    server.clone("first");
    server.publish("new.txt", "x");
    write(&repo, "mine.txt", "x");
    git(&repo, &["add", "mine.txt"]);
    // Runs when the server is asked for news.
    let commit = "sleep 1; git commit --quiet -m mine; git-upload-pack";
    git(&repo, &["config", "remote.origin.uploadpack", commit]);
    let pull = Git::new("").pull(&repo);
    assert_eq!(git(&repo, &["log", "--format=%s"]), "mine");
    assert!(repo.join("mine.txt").exists());
    assert!(!pull.result.ok && !pull.updated, "{}", pull.result.output);
}

#[test]
fn pull_works_in_a_clone_of_a_single_branch() {
    let server = Server::new();
    let args = [
        &["clone", "--quiet", "--single-branch"],
        &SETTINGS[..],
        &["server.git", "work"],
    ];
    git(server.dir.path(), &args.concat());
    let repo = server.dir.path().join("work");
    git(&repo, &["switch", "--quiet", "--create", "dev"]);
    git(&repo, &["push", "--quiet", "-u", "origin", "dev"]);
    let other = server.clone("other");
    git(&other, &["switch", "--quiet", "dev"]);
    commit_file(&other, "dev.txt", "x");
    git(&other, &["push", "--quiet"]);
    let app = Git::new("");

    // There is no `origin/dev` here.
    let pull = app.pull(&repo);
    assert!(pull.result.ok && pull.updated, "{}", pull.result.output);
    assert_eq!(head(&repo), head(&other));

    // Git would move to `main` here.
    server.publish("new.txt", "x");
    for switch in [["--detach", "main"], ["--create", "local"]] {
        git(&repo, &[&["switch", "--quiet"], &switch[..]].concat());
        let before = head(&repo);
        assert!(!app.pull(&repo).result.ok);
        assert_eq!(head(&repo), before);
    }
}

#[test]
fn pull_leaves_a_branch_alone_that_was_switched_to_in_the_meantime() {
    let server = Server::new();
    let repo = server.clone("work");
    git(&repo, &["branch", "other"]);
    server.publish("new.txt", "x");
    // Runs when the server is asked for news.
    let switch = "sleep 1; git symbolic-ref HEAD refs/heads/other; git-upload-pack";
    git(&repo, &["config", "remote.origin.uploadpack", switch]);
    let before = head(&repo);
    let result = Git::new("").pull(&repo).result;
    assert!(!result.ok);
    assert!(result.output.contains("「other」"), "{}", result.output);
    assert_eq!(
        git(&repo, &["rev-parse", "main", "other"]),
        [&*before; 2].join("\n")
    );
}

#[test]
fn pull_reports_a_branch_that_was_switched_during_the_merge() {
    let server = Server::new();
    let repo = server.clone("work");
    git(&repo, &["branch", "other"]);
    server.publish("new.txt", "x");
    // Runs when git writes the new file, just before it moves the branch.
    write(&repo, ".git/info/attributes", "new.txt filter=switch");
    let switch = "git symbolic-ref HEAD refs/heads/other; cat";
    git(&repo, &["config", "filter.switch.smudge", switch]);
    let result = Git::new("").pull(&repo).result;
    let news = git(&server.path(), &["rev-parse", "main"]);
    assert_eq!(git(&repo, &["rev-parse", "other"]), news);
    assert!(!result.ok && result.output.contains("「main」"));
}

/// Otherwise a switch to another branch at that moment would move the other one.
#[cfg(windows)]
#[test]
fn pull_does_not_merge_when_the_branch_is_already_ahead() {
    let server = Server::new();
    let repo = server.clone("work");
    git(&repo, &["branch", "other"]);
    server.publish("new.txt", "x");
    git(&repo, &["pull", "--quiet", "--ff-only"]);
    commit_file(&repo, "local.txt", "x");
    let before = git(&repo, &["rev-parse", "main", "other"]);
    // Switches the branch right before every merge.
    let script = "@if \"%~3\"==\"merge\" git -C \"%~2\" switch --quiet other\r\n@git %*\r\n";
    write(server.dir.path(), "git and more.cmd", script);
    let exe = server.dir.path().join("git and more.cmd");
    let pull = Git::new(exe.to_str().unwrap()).pull(&repo);
    assert_eq!(git(&repo, &["rev-parse", "main", "other"]), before);
    assert!(pull.result.ok && !pull.updated, "{}", pull.result.output);
}

/// Another program can fetch at the same time, and git notes everything in the same file.
#[cfg(windows)]
#[test]
fn pull_is_not_led_astray_by_what_another_program_fetches() {
    for (other_fetch, expected_ok) in [("--append", true), ("--no-append", false)] {
        let server = Server::new();
        let repo = server.clone("work");
        let other = server.clone("other");
        commit_file(&other, "feature.txt", "x");
        git(&other, &["push", "--quiet", "origin", "HEAD:feature"]);
        server.publish("new.txt", "x");
        let before = head(&repo);
        // Right after every fetch of ours, there is one for another branch.
        let script = format!(
            "@if \"%~3\"==\"fetch\" git %* && git -C \"%~2\" fetch --quiet {other_fetch} \
             origin feature && exit /b 0\r\n@git %*\r\n"
        );
        write(server.dir.path(), "git and more.cmd", &script);
        let exe = server.dir.path().join("git and more.cmd");
        let result = Git::new(exe.to_str().unwrap()).pull(&repo).result;
        assert_eq!(result.ok, expected_ok, "{other_fetch}: {}", result.output);
        let news = git(&server.path(), &["rev-parse", "main"]);
        assert_eq!(head(&repo), if expected_ok { news } else { before });
    }
}

/// Windows keeps the remote-tracking branches `origin/main` and `origin/Main` in one file.
#[test]
fn pull_tells_branches_apart_that_differ_only_in_case() {
    let server = Server::new();
    let repo = server.clone("work");
    let other = server.clone("other");
    server.publish("new.txt", "x");
    git(&repo, &["fetch", "--quiet"]);
    git(&repo, &["pack-refs", "--all"]);
    commit_file(&other, "other.txt", "x");
    git(&other, &["push", "--quiet", "origin", "HEAD:temporary"]);
    let twin = ["update-ref", "refs/heads/Main", &head(&other)];
    for args in [&["pack-refs", "--all"][..], &twin, &["pack-refs", "--all"]] {
        git(&server.path(), args);
    }
    let news = git(&server.path(), &["rev-parse", "main"]);
    assert_ne!(news, head(&other));
    let pull = Git::new("").pull(&repo);
    assert!(pull.result.ok && pull.updated, "{}", pull.result.output);
    assert_eq!(head(&repo), news);
}

#[test]
fn worktrees_of_a_repository_can_be_updated_at_the_same_time() {
    let server = Server::new();
    let main = server.clone("work");
    let mut trees = vec![main.clone()];
    for name in ["w1", "w2", "w3", "w4"] {
        let path = server.dir.path().join(name);
        let folder = path.to_str().unwrap();
        git(
            &main,
            &[
                "worktree",
                "add",
                "--quiet",
                "-b",
                name,
                folder,
                "origin/main",
            ],
        );
        trees.push(path);
    }
    server.publish("new.txt", "x");
    let pull = |tree: &PathBuf| Git::new("").pull(tree);
    let pulls = thread::scope(|scope| {
        let pulls: Vec<_> = trees.iter().map(|t| scope.spawn(|| pull(t))).collect();
        pulls
            .into_iter()
            .map(|p| p.join().unwrap())
            .collect::<Vec<_>>()
    });
    for (tree, pull) in trees.iter().zip(pulls) {
        assert!(pull.result.ok && pull.updated, "{}", pull.result.output);
        assert!(tree.join("new.txt").exists());
    }
}

#[test]
fn pull_reports_a_missing_or_unclear_upstream() {
    let server = Server::new();
    let repo = server.clone("work");
    let app = Git::new("");
    git(&repo, &["push", "--quiet", "-u", "origin", "HEAD:old"]);
    git(&server.path(), &["branch", "--quiet", "-D", "old"]);
    // `origin/old` is still there, so for `git merge` everything is up to date.
    let gone = app.pull(&repo).result;
    git(&repo, &["switch", "--quiet", "--create", "local"]);
    let never_set = app.pull(&repo).result;
    git(&repo, &["switch", "--quiet", "--detach"]);
    let detached = app.pull(&repo).result;

    let repo = server.clone("two");
    git(&repo, &["push", "--quiet", "origin", "HEAD:second"]);
    let second = ["config", "--add", "branch.main.merge", "refs/heads/second"];
    git(&repo, &second);
    let two = app.pull(&repo).result;
    for result in [gone, never_set, detached, two] {
        assert!(!result.ok);
        assert!(result.output.contains("上游"), "{}", result.output);
    }
}

#[test]
fn pull_refuses_when_both_sides_have_commits() {
    let server = Server::new();
    let repo = server.clone("work");
    git(&repo, &["config", "pull.rebase", "true"]);
    server.publish("theirs.txt", "x");
    commit_file(&repo, "ours.txt", "x");
    let before = head(&repo);
    let result = Git::new("").pull(&repo).result;
    assert!(!result.ok);
    assert!(!result.output.is_empty());
    assert_eq!(head(&repo), before);
    assert!(!repo.join("theirs.txt").exists());
}

/// Pulls a change to a file that also has local, uncommitted content.
fn assert_pull_keeps(repo: &Path, file: &str) {
    write(repo, file, "mine, not committed\n");
    let before = head(repo);
    let result = Git::new("").pull(repo).result;
    assert!(!result.ok);
    assert!(result.output.contains(file), "{}", result.output);
    assert_eq!(head(repo), before);
    let content = fs::read_to_string(repo.join(file)).unwrap();
    assert_eq!(content, "mine, not committed\n");
}

#[test]
fn pull_never_overwrites_uncommitted_work() {
    let server = Server::new();
    let repo = server.clone("work");
    // With these settings, git would put conflict markers into the file and report success.
    git(&repo, &["config", "merge.autoStash", "true"]);
    git(
        &repo,
        &["config", "branch.main.mergeOptions", "--autostash"],
    );
    server.publish("readme.txt", "theirs\n");
    assert_pull_keeps(&repo, "readme.txt");
}

#[test]
fn pull_never_overwrites_ignored_files() {
    let server = Server::new();
    server.publish(".gitignore", "local.properties\n");
    let repo = server.clone("work");
    let first = server.dir.path().join("first");
    write(&first, "local.properties", "theirs\n");
    git(&first, &["add", "--force", "local.properties"]);
    server.publish("other.txt", "x");
    assert_pull_keeps(&repo, "local.properties");
}

#[test]
fn one_failing_pull_does_not_affect_the_others() {
    let server = Server::new();
    let repos = ["a", "broken", "c"].map(|name| server.clone(name));
    git(
        &repos[1],
        &["remote", "set-url", "origin", "no-such-server.git"],
    );
    server.publish("new.txt", "x");

    let results = thread::scope(|scope| {
        repos
            .each_ref()
            .map(|repo| scope.spawn(move || Git::new("").pull(repo)))
            .map(|pull| pull.join().unwrap())
    });
    let ok = results.each_ref().map(|pull| pull.result.ok);
    assert_eq!(ok, [true, false, true]);
    assert!(results[1].result.output.contains("no-such-server.git"));
    assert!(repos[0].join("new.txt").exists());
    assert!(repos[2].join("new.txt").exists());
}

#[test]
fn push_updates_the_server_and_can_create_the_branch() {
    let server = Server::new();
    let repo = server.clone("work");
    let app = Git::new("");
    commit_file(&repo, "a.txt", "a");
    let result = app.push(&repo, "origin", "main", false);
    assert!(result.ok, "{}", result.output);
    assert_eq!(git(&server.path(), &["rev-parse", "main"]), head(&repo));

    let branch = "功能/新增";
    git(&repo, &["switch", "--quiet", "--create", branch]);
    let result = app.push(&repo, "origin", branch, true);
    assert!(result.ok, "{}", result.output);
    let status = app.status(&repo, false).unwrap();
    assert_eq!(status.upstream.as_deref(), Some("origin/功能/新增"));
}

#[test]
fn push_publishes_the_named_branch_only() {
    let server = Server::new();
    let repo = server.clone("work");
    git(&repo, &["remote", "add", "fork", "fork.git"]);
    git(&repo, &["push", "--quiet", "origin", "HEAD:theirs"]);
    commit_file(&repo, "a.txt", "a");
    git(&repo, &["switch", "--quiet", "--create", "unfinished"]);
    commit_file(&repo, "unfinished.txt", "x");
    let app = Git::new("");
    let branches = || git(&server.path(), &["branch", "--format=%(refname:short)"]);

    // These settings are for a plain `git push`.
    git(
        &repo,
        &["config", "remote.origin.push", "refs/heads/*:refs/heads/*"],
    );
    git(&repo, &["config", "remote.pushDefault", "fork"]);
    git(&repo, &["config", "push.default", "matching"]);
    let result = app.push(&repo, "origin", "main", false);
    assert!(result.ok, "{}", result.output);
    let main = git(&repo, &["rev-parse", "main"]);
    assert_eq!(git(&server.path(), &["rev-parse", "main"]), main);
    assert_eq!(branches(), "main\ntheirs");

    // Would delete the branches that are not here.
    git(&repo, &["config", "remote.origin.mirror", "true"]);
    assert!(!app.push(&repo, "origin", "main", false).ok);
    assert_eq!(branches(), "main\ntheirs");
}

#[test]
fn clone_reports_progress_and_remembers_the_key() {
    let server = Server::new();
    let url = format!(
        "file:///{}",
        server.path().to_str().unwrap().replace('\\', "/")
    );
    let dest = server.dir.path().join("新 的");
    let key = if cfg!(windows) {
        r"C:\keys\my key"
    } else {
        "/keys/my key"
    };
    let app = Git::new("");

    let mut progress = Vec::new();
    let result = app.clone_repo(&url, &dest, Some(key), |line| {
        progress.push(line.to_owned())
    });
    assert!(result.ok, "{}", result.output);
    assert!(!progress.is_empty());
    assert!(dest.join("readme.txt").exists());
    assert_eq!(
        app.status(&dest, false).unwrap().key_path.as_deref(),
        Some(key)
    );

    let dest = server.dir.path().join("failed");
    let result = app.clone_repo(&format!("{url}-missing"), &dest, None, |_| {});
    assert!(!result.ok);
    assert!(result.output.contains("fatal"), "{}", result.output);
    assert!(!dest.exists());
}

#[test]
fn key_is_stored_in_the_repository_and_can_be_removed() {
    let server = Server::new();
    let repo = server.clone("work");
    let app = Git::new("");
    let key = if cfg!(windows) {
        r"C:\my keys\it's 100% 鑰匙"
    } else {
        "/my keys/it's 100% 鑰匙"
    };

    // The server is a local folder, so SSH and the key are not used.
    assert!(app.set_key(&repo, Some(key)).unwrap().is_some());
    let status = app.status(&repo, false).unwrap();
    assert_eq!(status.key_path.as_deref(), Some(key));

    app.set_key(&repo, None).unwrap();
    app.set_key(&repo, None).unwrap();
    assert_eq!(app.status(&repo, false).unwrap().ssh_command, None);

    // Written by hand, this does not exclude other keys.
    let by_hand = format!("ssh -i '{}'", key.replace('\'', r"'\''"));
    git(&repo, &["config", "core.sshCommand", &by_hand]);
    let status = app.status(&repo, false).unwrap();
    assert_eq!((status.ssh_command, status.key_path), (Some(by_hand), None));
}

#[test]
fn finds_repositories_from_a_folder() {
    let server = Server::new();
    let app = Git::new("");
    let root = server.dir.path();
    let second = server.clone("second");
    fs::create_dir_all(second.join("sub/folder")).unwrap();
    // Makes git print a warning, which must not end up in the path.
    git(&second, &["config", "core.fsync", "no-such-value"]);
    let names = |dir: &Path| -> Vec<String> {
        let repos = app.find_repos(dir).unwrap();
        let name = |repo: &String| {
            Path::new(repo)
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .to_owned()
        };
        repos.iter().map(name).collect()
    };

    assert_eq!(names(&second), ["second"]);
    assert_eq!(names(&second.join("sub/folder")), ["second"]);
    // `server.git` is bare: there is nothing to show or update in it.
    assert_eq!(names(root), ["first", "second"]);
    assert!(app.find_repos(&root.join("missing")).is_err());
}

#[test]
fn explains_when_git_cannot_be_started() {
    let app = Git::new("no-such-git-program");
    assert!(app.version().unwrap_err().contains("no-such-git-program"));
    let result = app.pull(Path::new(".")).result;
    assert!(!result.ok);
    assert!(result.output.contains("no-such-git-program"));
}

//! Switches, merges and rebases branches with the real `git` on throwaway repositories.

mod common;

use std::fs;
use std::path::Path;
use std::process::Command;

use common::*;
use sourcedock_core::git::{Comparison, Git, Operation, OperationKind, Resume, Side};

/// The first lines of the commit messages, newest first.
fn subjects(repo: &Path) -> Vec<String> {
    let log = git(repo, &["log", "--topo-order", "--format=%s"]);
    log.lines().map(str::to_owned).collect()
}

#[test]
fn lists_local_and_remote_branches_with_the_newest_first() {
    let server = Server::new();
    let repo = server.clone("work");
    git(&repo, &["switch", "--quiet", "--create", "功能/一"]);
    let mut commit = Command::new("git");
    commit.env("GIT_COMMITTER_DATE", "2030-01-01T00:00:00Z");
    commit.arg("-C").arg(&repo);
    commit.args([
        "commit",
        "--quiet",
        "--allow-empty",
        "-m",
        "新增 登入\n\n說明",
    ]);
    assert!(commit.status().unwrap().success());

    let branches = Git::new("").branches(&repo).unwrap();
    let names = branches
        .iter()
        .map(|b| (b.full_name.as_str(), b.name.as_str(), b.remote));
    // Not `origin/HEAD`, which the clone has as well.
    let expected = [
        ("refs/heads/功能/一", "功能/一", false),
        ("refs/heads/main", "main", false),
        ("refs/remotes/origin/main", "origin/main", true),
    ];
    assert_eq!(names.collect::<Vec<_>>(), expected);
    assert_eq!(branches[0].time, 1893456000);
    assert_eq!(branches[0].subject, "新增 登入");
}

#[test]
fn switches_beside_uncommitted_work() {
    let (_dir, repo) = repository();
    branch_with(&repo, "feature", &[("feature.txt", "x")]);
    git(&repo, &["tag", "feature", "main"]);
    write(&repo, "other.txt", "not committed\n");
    let result = Git::new("").switch_branch(&repo, FEATURE);
    assert!(result.ok, "{}", result.output);
    // The branch, not the tag.
    assert_eq!(current(&repo), "feature");
    assert!(repo.join("feature.txt").exists());
    assert_eq!(content(&repo, "other.txt"), "not committed\n");
}

#[test]
fn switching_to_a_remote_branch_creates_one_that_follows_it() {
    let server = Server::new();
    let repo = server.clone("work");
    git(&repo, &["push", "--quiet", "origin", "HEAD:功能/新"]);
    git(&repo, &["fetch", "--quiet"]);
    let app = Git::new("");
    let result = app.switch_branch(&repo, "refs/remotes/origin/功能/新");
    assert!(result.ok, "{}", result.output);
    let status = app.status(&repo, false).unwrap();
    assert_eq!(status.branch.as_deref(), Some("功能/新"));
    assert_eq!(status.upstream.as_deref(), Some("origin/功能/新"));

    // A local branch that has been deleted in the meantime does not come back.
    git(&repo, &["switch", "--quiet", "main"]);
    git(&repo, &["branch", "--quiet", "-D", "功能/新"]);
    assert!(!app.switch_branch(&repo, "refs/heads/功能/新").ok);
    assert_eq!(current(&repo), "main");
}

#[test]
fn a_new_branch_starts_at_the_current_one() {
    let (_dir, repo) = repository();
    branch_with(&repo, "feature", &[("feature.txt", "x")]);
    // Otherwise `main` would become the upstream.
    git(&repo, &["config", "branch.autoSetupMerge", "always"]);
    write(&repo, "base.txt", "not committed\n");
    let app = Git::new("");

    // The user has switched in a terminal.
    let result = app.create_branch(&repo, Some("feature"), "new");
    assert!(!result.ok && result.output.contains("「main」"));
    let result = app.create_branch(&repo, Some("main"), "bad name");
    assert!(!result.ok && result.output.contains("bad name"));
    assert_eq!(current(&repo), "main");

    let result = app.create_branch(&repo, Some("main"), "功能/新");
    assert!(result.ok, "{}", result.output);
    assert_eq!(current(&repo), "功能/新");
    assert_eq!(head(&repo), git(&repo, &["rev-parse", MAIN]));
    assert_eq!(content(&repo, "base.txt"), "not committed\n");
    assert_eq!(app.status(&repo, false).unwrap().upstream, None);
}

/// Git runs this hook when it has already switched, but ends with its exit code.
#[cfg(windows)]
#[test]
fn a_failing_hook_does_not_hide_that_the_branch_has_changed() {
    let (_dir, repo) = repository();
    branch_with(&repo, "feature", &[("feature.txt", "x")]);
    let hook = "#!/bin/sh\necho no luck >&2\nexit 1\n";
    write(&repo, ".git/hooks/post-checkout", hook);
    let app = Git::new("");
    let result = app.switch_branch(&repo, FEATURE);
    assert_fails(&result, &["已經切換到「feature」", "hook", "no luck"]);
    let result = app.create_branch(&repo, Some("feature"), "new");
    assert_fails(&result, &["已經切換到「new」", "hook", "no luck"]);
    assert_eq!(current(&repo), "new");
    // This time, nothing happens.
    let result = app.create_branch(&repo, Some("new"), "feature");
    assert!(!result.ok && !result.output.contains("已經切換"));
}

#[test]
fn switching_has_to_wait_until_conflicts_are_resolved() {
    let (_dir, repo) = conflicting();
    let app = Git::new("");
    assert!(!app.merge(&repo, "main", FEATURE, false).ok);
    let switched = app.switch_branch(&repo, FEATURE);
    let created = app.create_branch(&repo, Some("main"), "new");
    // Leaves only the conflicts, as `git stash pop` does.
    git(&repo, &["merge", "--quit"]);
    for result in [switched, created, app.switch_branch(&repo, FEATURE)] {
        assert_fails(&result, &["還沒解決的衝突"]);
    }
    assert_eq!(current(&repo), "main");
}

#[test]
fn compares_the_current_branch_with_another() {
    let server = Server::new();
    let repo = server.clone("work");
    branch_with(&repo, "side", &[("side.txt", "x")]);
    git(&repo, &["switch", "--quiet", "--create", "feature"]);
    commit_file(&repo, "pushed.txt", "x");
    git(&repo, &["push", "--quiet", "origin", "feature"]);
    git(
        &repo,
        &["merge", "--quiet", "--no-ff", "-m", "merge", "side"],
    );
    // Both sides make this change, each in a commit of its own.
    commit_file(&repo, "one.txt", "x");
    server.publish("one.txt", "x");
    server.publish("two.txt", "x");
    git(&repo, &["fetch", "--quiet"]);

    let comparison = Git::new("").compare(&repo, "refs/remotes/origin/main");
    // Of its own, the branch has one pushed commit, that of `side`, the merge and `one.txt`.
    let expected = Comparison {
        theirs: 2,
        ours: 4,
        pushed: 1,
        merges: 1,
        applied: 1,
    };
    assert_eq!(comparison, Ok(expected));
}

#[test]
fn merges_with_a_commit_only_if_necessary_or_wanted() {
    let app = Git::new("");
    for always_commit in [false, true] {
        let (_dir, repo) = repository();
        branch_with(&repo, "feature", &[("feature.txt", "x")]);
        git(&repo, &["branch", "--move", "v=1"]);
        git(&repo, &["tag", "feature", "v=1"]);
        // These settings would leave the branch where it is, or would leave out all changes.
        let options = "--squash --no-commit";
        git(&repo, &["config", "branch.v=1.mergeOptions", options]);
        git(&repo, &["config", "pull.twohead", "ours"]);
        git(
            &repo,
            &[
                "config",
                "merge.ff",
                if always_commit { "only" } else { "false" },
            ],
        );
        let result = app.merge(&repo, "v=1", FEATURE, always_commit);
        assert!(result.ok, "{}", result.output);
        assert!(repo.join("feature.txt").exists());
        let feature = git(&repo, &["rev-parse", FEATURE]);
        if always_commit {
            assert_eq!(subjects(&repo)[0], "Merge branch 'feature' into v=1");
            assert_eq!(git(&repo, &["rev-parse", "HEAD^2"]), feature);
        } else {
            assert_eq!(head(&repo), feature);
        }
    }
}

#[test]
fn merges_a_remote_branch_beside_uncommitted_work() {
    let server = Server::new();
    let repo = server.clone("work");
    commit_file(&repo, "ours.txt", "x");
    server.publish("theirs.txt", "x");
    git(&repo, &["fetch", "--quiet"]);
    // Git would put the changes aside, although nothing is in the way.
    git(&repo, &["config", "merge.autoStash", "true"]);
    write(&repo, "readme.txt", "not committed\n");
    let app = Git::new("");

    // The user has switched in a terminal.
    let before = head(&repo);
    let result = app.merge(&repo, "other", "refs/remotes/origin/main", false);
    assert!(!result.ok && result.output.contains("「main」"));
    assert_eq!(head(&repo), before);

    let result = app.merge(&repo, "main", "refs/remotes/origin/main", false);
    assert!(result.ok, "{}", result.output);
    assert!(!result.output.contains("autostash"), "{}", result.output);
    let message = "Merge remote-tracking branch 'origin/main' into main";
    assert_eq!(subjects(&repo)[0], message);
    assert!(repo.join("ours.txt").exists() && repo.join("theirs.txt").exists());
    assert_eq!(content(&repo, "readme.txt"), "not committed\n");
}

#[test]
fn a_merge_goes_on_after_its_conflicts_are_resolved() {
    let (_dir, repo) = conflicting();
    let app = Git::new("");
    assert_eq!(operation(&repo), None);
    let result = app.merge(&repo, "main", FEATURE, false);
    assert!(!result.ok && result.output.contains("「繼續」"));
    let status = app.status(&repo, false).unwrap();
    assert_eq!(status.conflicted, 1);
    let expected = Operation {
        kind: OperationKind::Merge,
        branch: None,
        subject: Some("Merge branch 'feature' into main".to_owned()),
        progress: None,
        stashed: false,
        can_continue: true,
        can_skip: false,
    };
    assert_eq!(status.operation, Some(expected));

    let file = strings(&["base.txt"]);
    let error = app.resolve(&repo, &file, None).unwrap_err();
    assert!(error.contains("base.txt") && error.contains("<<<<<<<"));
    assert!(!resume(&repo, Resume::Continue).ok);
    for result in [
        app.merge(&repo, "main", FEATURE, false),
        app.rebase(&repo, "main", FEATURE),
    ] {
        assert_fails(&result, &["還沒解決的衝突"]);
    }
    assert_eq!(app.status(&repo, false).unwrap().conflicted, 1);

    write(&repo, "base.txt", "both\n");
    app.resolve(&repo, &file, None).unwrap();
    let result = resume(&repo, Resume::Continue);
    assert!(result.ok, "{}", result.output);
    // Without the list of conflicts that git notes for the editor.
    let message = git(&repo, &["log", "-1", "--format=%B"]);
    assert_eq!(message, "Merge branch 'feature' into main");
    let feature = git(&repo, &["rev-parse", FEATURE]);
    assert_eq!(git(&repo, &["rev-parse", "HEAD^2"]), feature);
    assert_eq!(content(&repo, "base.txt"), "both\n");
    assert_eq!(operation(&repo), None);
}

/// By default, git takes lines that start with `#` for comments and removes them.
#[test]
fn messages_stay_as_the_user_has_written_them() {
    let app = Git::new("");
    // Not every program ends the last line of a message.
    let message = "#12 fix\n\n# Why\nBecause.";
    let settings = [
        "commit.cleanup default",
        "commit.cleanup scissors",
        "commit.verbose true",
        "core.commentChar auto",
        "core.commentChar ;",
    ];
    for_all(settings, |setting| {
        let (_dir, repo) = repository();
        git(&repo, &["switch", "--quiet", "--create", "feature"]);
        write(&repo, "base.txt", "feature\n");
        write(&repo, ".git/message", message);
        let commit = ["commit", "--quiet", "--all", "--cleanup=verbatim"];
        git(&repo, &[&commit[..], &["-F", ".git/message"]].concat());
        git(&repo, &["switch", "--quiet", "main"]);
        commit_file(&repo, "base.txt", "main\n");
        let (name, value) = setting.split_once(' ').unwrap();
        git(&repo, &["config", name, value]);

        let file = strings(&["base.txt"]);
        let resolve_and_go_on = || {
            app.resolve(&repo, &file, Some(Side::Theirs)).unwrap();
            assert_works(&resume(&repo, Resume::Continue));
            git(&repo, &["log", "-1", "--format=%B"])
        };
        stops(&repo, &["merge", "-m", message, "feature"]);
        assert_eq!(resolve_and_go_on(), message, "merge with {setting}");
        git(&repo, &["reset", "--quiet", "--hard", "HEAD~1"]);
        git(&repo, &["switch", "--quiet", "feature"]);
        assert!(!app.rebase(&repo, "feature", MAIN).ok);
        assert_eq!(resolve_and_go_on(), message, "rebase with {setting}");
    });
}

/// When the user has unstaged a part of a merge, it would silently be missing from the commit.
#[test]
fn a_commit_contains_everything_that_has_been_merged() {
    let app = Git::new("");
    for name in ["merge", "rebase"] {
        let (_dir, repo) = repository();
        commit_file(&repo, "gone.txt", "one\n");
        git(&repo, &["switch", "--quiet", "--create", "feature"]);
        write(&repo, "new.txt", "feature\n");
        write(&repo, "other.txt", "feature\n");
        fs::remove_file(repo.join("gone.txt")).unwrap();
        commit_file(&repo, "base.txt", "feature\n");
        let theirs = head(&repo);
        git(&repo, &["switch", "--quiet", "main"]);
        commit_file(&repo, "base.txt", "main\n");
        let result = match name {
            "merge" => app.merge(&repo, "main", FEATURE, false),
            _ => {
                git(&repo, &["switch", "--quiet", "feature"]);
                app.rebase(&repo, "feature", MAIN)
            }
        };
        assert_fails(&result, &["「繼續」"]);
        let file = strings(&["base.txt"]);
        app.resolve(&repo, &file, Some(Side::Theirs)).unwrap();
        for file in ["gone.txt", "new.txt", "other.txt"] {
            git(&repo, &["restore", "--staged", file]);
            let listed = format!("- {file}\n請先在「變更」分頁暫存");
            assert_fails(&resume(&repo, Resume::Continue), &[&listed]);
            if name == "merge" {
                let result = app.commit(&repo, Some("main"), "merge");
                assert_fails(&result, &[&listed]);
            }
            git(&repo, &["add", file]);
        }
        git(&repo, &["restore", "--staged", "."]);
        let listed = "- base.txt\n- gone.txt\n- new.txt\n- other.txt\n請先";
        assert_fails(&resume(&repo, Resume::Continue), &[listed]);
        git(&repo, &["add", "--all"]);
        assert_works(&resume(&repo, Resume::Continue));
        assert_eq!(git(&repo, &["diff", "--name-only", &theirs, "HEAD"]), "");
    }
}

#[test]
fn conflicts_can_be_resolved_with_the_version_of_one_side() {
    for (side, name) in [(Side::Ours, "main"), (Side::Theirs, "feature")] {
        let (_dir, repo) = repository();
        let files = with_all_conflicts(&repo);
        let app = Git::new("");
        app.resolve(&repo, &files, Some(side)).unwrap();
        let status = app.status(&repo, true).unwrap();
        assert_eq!(status.conflicted, 0);
        // All files are as on that branch, also those that it has deleted.
        assert_eq!(git(&repo, &["diff", "--name-only", name]), "");
        assert_eq!(git(&repo, &["diff", "--name-only", "--cached", name]), "");
        assert!(resume(&repo, Resume::Continue).ok);
    }
}

#[test]
fn resolving_leaves_files_without_conflicts_alone() {
    let (_dir, repo) = conflicting();
    let app = Git::new("");
    assert!(!app.merge(&repo, "main", FEATURE, false).ok);
    // Neither version of this file is listed, just as if both sides had deleted it.
    for side in [Side::Ours, Side::Theirs] {
        let error = app.resolve(&repo, &strings(&["other.txt"]), Some(side));
        assert!(error.unwrap_err().contains("other.txt"));
        assert_eq!(content(&repo, "other.txt"), "one\n");
    }
}

#[test]
fn a_conflict_without_markers_needs_a_decision() {
    let (_dir, repo) = repository();
    with_all_conflicts(&repo);
    // Then git lists files as changed that are not.
    git(&repo, &["config", "diff.autoRefreshIndex", "false"]);
    let app = Git::new("");
    // Nothing in this file shows that it only has the version of `main`.
    let binary = strings(&["binary"]);
    let error = app.resolve(&repo, &binary, None).unwrap_err();
    assert!(error.contains("binary"), "{error}");
    write(&repo, "binary", "\0both");
    app.resolve(&repo, &binary, None).unwrap();
    // These have one version only, which can stay.
    let single = strings(&["gone here", "gone there"]);
    app.resolve(&repo, &single, None).unwrap();
    assert_eq!(app.status(&repo, false).unwrap().conflicted, 2);
}

#[test]
fn conflict_markers_are_found_whatever_their_length() {
    let (_dir, repo) = conflicting();
    let attributes = "base.txt conflict-marker-size=10\n";
    write(&repo, ".git/info/attributes", attributes);
    let app = Git::new("");
    assert!(!app.merge(&repo, "main", FEATURE, false).ok);
    assert!(content(&repo, "base.txt").starts_with("<<<<<<<<<< "));
    let error = app.resolve(&repo, &strings(&["base.txt"]), None);
    assert!(error.unwrap_err().contains("衝突標記"));
}

#[test]
fn tells_which_conflicts_the_user_has_worked_on() {
    let (_dir, repo) = repository();
    let files = with_all_conflicts(&repo);
    let app = Git::new("");
    assert_eq!(app.edited(&repo, &files), strings(&[]));
    write(&repo, "new", "both\n");
    write(&repo, "binary", "\0both");
    fs::remove_file(repo.join("gone here")).unwrap();
    assert_eq!(app.edited(&repo, &files), ["binary", "new"]);
    assert_eq!(app.edited(&repo, &files[..1]), strings(&[]));
    // Without this note of git, it could be any of them.
    fs::remove_file(repo.join(".git/AUTO_MERGE")).unwrap();
    assert_eq!(app.edited(&repo, &files[..1]), files[..1]);
}

/// The user has chosen to see only some of the folders. For a conflict in another one, git shows
/// the file nevertheless.
#[test]
fn conflicts_in_hidden_folders_can_be_resolved() {
    let app = Git::new("");
    let files = strings(&["hidden/both.txt", "hidden/gone.txt"]);
    for side in [Some(Side::Ours), Some(Side::Theirs), None] {
        let (_dir, repo) = repository();
        write(&repo, "hidden/both.txt", "one\n");
        write(&repo, "hidden/gone.txt", "one\n");
        commit_file(&repo, "shown/a.txt", "x");
        git(&repo, &["switch", "--quiet", "--create", "feature"]);
        fs::remove_file(repo.join("hidden/gone.txt")).unwrap();
        commit_file(&repo, "hidden/both.txt", "feature\n");
        git(&repo, &["switch", "--quiet", "main"]);
        write(&repo, "hidden/gone.txt", "main\n");
        commit_file(&repo, "hidden/both.txt", "main\n");
        git(&repo, &["sparse-checkout", "set", "shown"]);
        assert!(!repo.join("hidden").exists());

        let result = app.merge(&repo, "main", FEATURE, false);
        assert_fails(&result, &["「繼續」"]);
        write(&repo, "hidden/both.txt", "both\n");
        app.resolve(&repo, &files, side).unwrap();
        assert_works(&resume(&repo, Resume::Continue));
        let both = git(&repo, &["show", "HEAD:hidden/both.txt"]);
        let hidden = git(&repo, &["ls-tree", "--name-only", "HEAD", "hidden/"]);
        let (expected, is_there) = match side {
            Some(Side::Ours) => ("main", true),
            Some(Side::Theirs) => ("feature", false),
            None => ("both", true),
        };
        assert_eq!(both, expected);
        assert_eq!(hidden.contains("gone.txt"), is_there);
    }
}

#[test]
fn a_submodule_gets_the_commit_of_the_chosen_side() {
    let (_dir, repo) = repository();
    git(&repo, &["init", "--quiet", "lib"]);
    let lib = repo.join("lib");
    let commit = |name: &str| {
        let args = ["commit", "--quiet", "--allow-empty", "-m", name];
        git(&lib, &[&SETTINGS[..], &args].concat());
        git(&repo, &["add", "lib"]);
        git(&repo, &["commit", "--quiet", "-m", name]);
        head(&lib)
    };
    commit("base");
    git(&repo, &["switch", "--quiet", "--create", "feature"]);
    let theirs = commit("feature");
    git(&repo, &["switch", "--quiet", "main"]);
    git(&lib, &["checkout", "--quiet", "HEAD~1"]);
    let ours = commit("main");
    let app = Git::new("");
    // Whatever is checked out in the folder.
    for (side, expected, other) in [(Side::Ours, &ours, &theirs), (Side::Theirs, &theirs, &ours)] {
        assert!(!app.merge(&repo, "main", FEATURE, false).ok);
        git(&lib, &["checkout", "--quiet", other]);
        let path = strings(&["lib"]);
        let error = app.resolve(&repo, &path, None).unwrap_err();
        assert!(error.contains("是 submodule"), "{error}");
        assert!(error.contains("- lib\n請選其中一邊"), "{error}");
        // The choice changes nothing in the folder.
        assert_eq!(app.edited(&repo, &path), strings(&[]));
        app.resolve(&repo, &path, Some(side)).unwrap();
        assert_works(&resume(&repo, Resume::Continue));
        assert_eq!(git(&repo, &["rev-parse", "HEAD:lib"]), *expected);
        assert_eq!(head(&lib), *other);
        git(&repo, &["reset", "--quiet", "--hard", "HEAD~1"]);
    }

    // The other branch no longer has the submodule.
    git(&repo, &["switch", "--quiet", "feature"]);
    git(&repo, &["rm", "--quiet", "--cached", "lib"]);
    git(&repo, &["commit", "--quiet", "-m", "gone"]);
    git(&repo, &["switch", "--quiet", "main"]);
    assert!(!app.merge(&repo, "main", FEATURE, false).ok);
    let path = strings(&["lib"]);
    app.resolve(&repo, &path, Some(Side::Theirs)).unwrap();
    assert_works(&resume(&repo, Resume::Continue));
    assert_eq!(git(&repo, &["ls-tree", "--name-only", "HEAD", "lib"]), "");
    // What to do with its files is for the user to say.
    assert_eq!(head(&lib), ours);
}

#[test]
fn rebase_moves_the_own_commits_beside_uncommitted_work() {
    let (_dir, repo) = repository();
    let files = [("feature.txt", "x"), ("second.txt", "x")];
    branch_with(&repo, "feature", &files);
    commit_file(&repo, "main.txt", "x");
    git(&repo, &["switch", "--quiet", "feature"]);
    // With this setting, git would also move the branches that it finds on the way.
    git(&repo, &["branch", "first", "feature~1"]);
    git(&repo, &["config", "rebase.updateRefs", "true"]);
    // And with this one, it would drop all own changes.
    git(&repo, &["config", "pull.twohead", "ours"]);
    let first = git(&repo, &["rev-parse", "first"]);
    git(&repo, &["tag", "feature"]);
    git(&repo, &["tag", "main"]);
    write(&repo, "other.txt", "not committed\n");
    write(&repo, "new.txt", "not tracked\n");
    let app = Git::new("");

    // The user has switched in a terminal.
    let before = head(&repo);
    let result = app.rebase(&repo, "other", MAIN);
    assert!(!result.ok && result.output.contains("「feature」"));
    assert_eq!(head(&repo), before);

    let result = app.rebase(&repo, "feature", MAIN);
    assert!(result.ok, "{}", result.output);
    // Of the progress, only the last state is shown.
    assert!(!result.output.contains(['\r', '(']), "{}", result.output);
    assert_eq!(current(&repo), "feature");
    let expected = ["second.txt", "feature.txt", "main.txt", "base.txt"];
    assert_eq!(subjects(&repo), expected);
    assert_eq!(content(&repo, "other.txt"), "not committed\n");
    assert_eq!(content(&repo, "new.txt"), "not tracked\n");
    assert_eq!(git(&repo, &["stash", "list"]), "");
    assert_eq!(git(&repo, &["rev-parse", "first"]), first);
}

#[test]
fn a_rebase_that_stops_can_go_on_skip_or_be_given_up() {
    let app = Git::new("");
    // Git has two ways to rebase, with different files for the state in between. The user can have
    // chosen the other one, but the app always takes the same.
    for_all([false, true], |in_terminal| {
        let (_dir, repo) = conflicting();
        git(&repo, &["config", "rebase.backend", "apply"]);
        git(&repo, &["switch", "--quiet", "feature"]);
        let before = head(&repo);
        for how in [Resume::Abort, Resume::Continue, Resume::Skip] {
            write(&repo, "other.txt", "not committed\n");
            if in_terminal {
                stops(&repo, &["rebase", "--autostash", "main"]);
                assert!(repo.join(".git/rebase-apply").exists());
            } else {
                let result = app.rebase(&repo, "feature", MAIN);
                assert_fails(&result, &["「繼續」"]);
                // Git's hints about commands to type would only confuse.
                assert!(!result.output.contains("git rebase --continue"));
                assert!(repo.join(".git/rebase-merge").exists());
            }
            let status = app.status(&repo, false).unwrap();
            assert_eq!((status.branch, status.conflicted), (None, 1));
            let expected = Operation {
                kind: OperationKind::Rebase,
                branch: Some("feature".to_owned()),
                subject: Some("base.txt".to_owned()),
                progress: Some((1, 2)),
                stashed: true,
                can_continue: true,
                can_skip: true,
            };
            assert_eq!(status.operation, Some(expected));

            if how == Resume::Continue {
                assert!(!resume(&repo, how).ok);
                // Here, "theirs" is the commit of `feature`.
                let file = strings(&["base.txt"]);
                app.resolve(&repo, &file, Some(Side::Theirs)).unwrap();
            }
            let result = resume(&repo, how);
            assert!(result.ok, "{in_terminal} {how:?}: {}", result.output);
            assert_eq!(
                (current(&repo).as_str(), operation(&repo)),
                ("feature", None)
            );
            assert_eq!(content(&repo, "other.txt"), "not committed\n");
            let expected = match how {
                Resume::Abort => ["feature\n", "second.txt base.txt base.txt"],
                Resume::Continue => ["feature\n", "second.txt base.txt base.txt base.txt"],
                Resume::Skip => ["main\n", "second.txt base.txt base.txt"],
            };
            assert_eq!(
                [content(&repo, "base.txt"), subjects(&repo).join(" ")],
                expected
            );
            git(&repo, &["reset", "--quiet", "--hard", &before]);
        }
    });
}

#[test]
fn a_rebase_does_not_go_on_with_unstaged_changes() {
    let (_dir, repo) = conflicting();
    git(&repo, &["switch", "--quiet", "feature"]);
    let app = Git::new("");
    assert!(!app.rebase(&repo, "feature", MAIN).ok);
    let file = strings(&["base.txt"]);
    app.resolve(&repo, &file, Some(Side::Theirs)).unwrap();
    write(&repo, "other.txt", "forgotten\n");
    let result = resume(&repo, Resume::Continue);
    assert!(
        !result.ok && result.output.contains("暫存"),
        "{}",
        result.output
    );
    assert_eq!(content(&repo, "other.txt"), "forgotten\n");
}

/// The user can go on in a terminal while the window still shows the step before.
#[test]
fn only_the_step_that_the_user_sees_is_taken() {
    let (_dir, repo) = repository();
    let files = [("base.txt", "feature\n"), ("base.txt", "second\n")];
    branch_with(&repo, "feature", &files);
    commit_file(&repo, "base.txt", "main\n");
    git(&repo, &["switch", "--quiet", "feature"]);
    let app = Git::new("");
    assert!(!app.rebase(&repo, "feature", MAIN).ok);
    let shown = operation(&repo).unwrap();
    let mut skip = Command::new("git");
    skip.arg("-C").arg(&repo).args(["rebase", "--skip"]);
    assert!(!skip.output().unwrap().status.success());
    let now = operation(&repo);
    assert_eq!(now.as_ref().unwrap().progress, Some((2, 2)));
    for how in [Resume::Continue, Resume::Skip, Resume::Abort] {
        let result = app.resume(&repo, &shown, how);
        assert_fails(&result, &["剛剛改變", "沒有執行"]);
        assert_eq!(operation(&repo), now);
    }
    assert_works(&resume(&repo, Resume::Abort));
    assert_fails(&app.resume(&repo, &shown, Resume::Abort), &["剛剛改變"]);
}

#[test]
fn only_a_commit_that_is_not_there_yet_can_be_skipped() {
    let (_dir, repo) = repository();
    let files = [("feature.txt", "x"), ("second.txt", "x")];
    branch_with(&repo, "feature", &files);
    commit_file(&repo, "main.txt", "x");
    git(&repo, &["switch", "--quiet", "feature"]);
    let before = head(&repo);
    // The user wants to change the first commit, or to do something before or after it.
    for edit in ["1s/pick/edit/", "1ibreak", "1abreak"] {
        rebase_interactively(&repo, edit);
        let stopped = operation(&repo).unwrap();
        assert!(!stopped.can_skip, "{edit}");
        let result = resume(&repo, Resume::Skip);
        assert_fails(&result, &["沒有可以跳過", "沒有執行"]);
        assert_eq!(operation(&repo), Some(stopped));
        assert_works(&resume(&repo, Resume::Continue));
        let expected = ["second.txt", "feature.txt", "main.txt", "base.txt"];
        assert_eq!(subjects(&repo), expected);
        git(&repo, &["reset", "--quiet", "--hard", &before]);
    }
}

#[test]
fn a_rebase_that_has_edited_a_message_goes_on() {
    let (_dir, repo) = repository();
    let files = [("feature.txt", "x"), ("base.txt", "feature\n")];
    branch_with(&repo, "feature", &files);
    commit_file(&repo, "base.txt", "main\n");
    git(&repo, &["switch", "--quiet", "feature"]);
    rebase_interactively(&repo, "1s/pick/reword/");
    assert!(content(&repo, ".git/rebase-merge/done").contains("reword "));
    assert_eq!(operation(&repo).unwrap().progress.unwrap(), (2, 2));
    assert_works(&resume(&repo, Resume::Skip));
    assert_eq!(subjects(&repo), ["feature.txt", "base.txt", "base.txt"]);
}

#[test]
fn a_rebase_that_edits_messages_goes_on_in_the_terminal() {
    let (_dir, repo) = conflicting();
    git(&repo, &["switch", "--quiet", "feature"]);
    branch_with(&repo, "side", &[("side.txt", "x")]);
    let merge = ["merge", "--quiet", "--no-ff", "-m", "merge", "side"];
    git(&repo, &merge);
    let before = head(&repo);
    let abbreviate = "rebase.abbreviateCommands=true";
    // The first commit is the one with the conflict.
    for (edit, short_names, with_merges) in [
        ("1s/pick/reword/", false, "false"),
        ("2s/pick/squash/", true, "false"),
        ("2s/pick/fixup -c/", false, "false"),
        ("s/^merge -C/merge -c/", false, "true"),
    ] {
        git(&repo, &["config", "rebase.rebaseMerges", with_merges]);
        rebase_interactively(&repo, edit);
        if short_names {
            let list = ["-c", "sequence.editor=true", "rebase", "--edit-todo"];
            git(&repo, &[&["-c", abbreviate], &list[..]].concat());
            assert!(content(&repo, ".git/rebase-merge/git-rebase-todo").starts_with("s "));
        }
        for how in [Resume::Continue, Resume::Skip] {
            let result = resume(&repo, how);
            assert!(
                !result.ok && result.output.contains("終端機"),
                "{edit} {how:?}: {}",
                result.output
            );
        }
        // Nothing has happened.
        assert_eq!(git(&repo, &["rev-parse", "main"]), head(&repo));
        assert_works(&resume(&repo, Resume::Abort));
        assert_eq!(
            (current(&repo), head(&repo)),
            ("feature".into(), before.clone())
        );
    }
}

/// When a rebase combines several commits, git asks for the message at the end.
#[test]
fn a_message_that_has_yet_to_be_edited_is_not_forgotten() {
    let (_dir, repo) = repository();
    let files = [("a.txt", "x"), ("b.txt", "x"), ("base.txt", "feature\n")];
    branch_with(&repo, "feature", &files);
    commit_file(&repo, "base.txt", "main\n");
    git(&repo, &["switch", "--quiet", "feature"]);
    rebase_interactively(&repo, "2s/pick/squash/;3s/pick/fixup/");
    let stopped = operation(&repo);
    // The step with the conflict itself needs no editor.
    let done = content(&repo, ".git/rebase-merge/done");
    assert!(done.lines().last().unwrap().starts_with("fixup "));
    for how in [Resume::Continue, Resume::Skip] {
        assert_fails(&resume(&repo, how), &["終端機", "沒有執行"]);
        assert_eq!(operation(&repo), stopped);
    }
    assert_works(&resume(&repo, Resume::Abort));

    // Without the message, nothing needs an editor.
    rebase_interactively(&repo, "3s/pick/fixup/");
    assert!(operation(&repo).unwrap().can_skip);
    assert_works(&resume(&repo, Resume::Skip));
    let expected = ["b.txt", "a.txt", "base.txt", "base.txt"];
    assert_eq!(subjects(&repo), expected);
    assert_eq!(content(&repo, "base.txt"), "main\n");
}

/// When a commit takes in others, git adds remarks to its message.
#[test]
fn remarks_of_git_stay_out_of_a_message() {
    let app = Git::new("");
    for sign in ["#", ";"] {
        let (_dir, repo) = repository();
        // To git, these lines look like its own.
        let old_list = format!("{sign} Conflicts:\n{sign}\told.txt");
        let message = format!("{sign}1 both\n\n{sign}2 as well\n{old_list}");
        let later = format!("{sign}3 later\n\n\n\nTwo blanks  \nend this line.");
        git(&repo, &["switch", "--quiet", "--create", "feature"]);
        for (name, message) in [
            ("a.txt", message.as_str()),
            ("b.txt", "second"),
            ("base.txt", "third"),
            ("c.txt", &later),
        ] {
            write(&repo, name, "feature\n");
            git(&repo, &["add", name]);
            let commit = ["commit", "--quiet", "--cleanup=verbatim", "-m", message];
            git(&repo, &commit);
        }
        git(&repo, &["switch", "--quiet", "main"]);
        commit_file(&repo, "base.txt", "main\n");
        git(&repo, &["switch", "--quiet", "feature"]);
        git(&repo, &["config", "core.commentChar", sign]);
        rebase_interactively(&repo, "2,3s/pick/fixup/");
        let remarks = content(&repo, ".git/rebase-merge/message");
        assert!(remarks.starts_with(&format!("{sign} ")), "{remarks}");
        let subject = operation(&repo).unwrap().subject;
        assert_eq!(subject.as_deref(), Some("third"));

        let file = strings(&["base.txt"]);
        app.resolve(&repo, &file, Some(Side::Theirs)).unwrap();
        assert_works(&resume(&repo, Resume::Continue));
        assert_eq!(git(&repo, &["log", "-1", "--format=%B"]), later);
        assert_eq!(git(&repo, &["log", "-1", "--format=%B", "HEAD~"]), message);
        assert_eq!(git(&repo, &["rev-list", "--count", "main.."]), "2");
        assert!(repo.join("b.txt").exists());
    }
}

/// When the user skips a commit that was to become a part of the one before, git does not clean up.
#[test]
fn a_skipped_commit_leaves_no_traces() {
    let (_dir, repo) = repository();
    let files = [
        ("a.txt", "x"),
        ("base.txt", "feature\n"),
        ("other.txt", "feature\n"),
        ("c.txt", "x"),
    ];
    branch_with(&repo, "feature", &files);
    commit_file(&repo, "base.txt", "main\n");
    commit_file(&repo, "other.txt", "main\n");
    git(&repo, &["switch", "--quiet", "feature"]);
    rebase_interactively(&repo, "2s/pick/fixup/;4s/pick/edit/");
    let stop = || {
        let stopped = operation(&repo).unwrap();
        (stopped.subject.unwrap(), stopped.can_skip)
    };
    assert_eq!(stop(), ("base.txt".to_owned(), true));
    assert!(!resume(&repo, Resume::Skip).ok);
    assert_eq!(stop(), ("other.txt".to_owned(), true));
    let file = strings(&["other.txt"]);
    let app = Git::new("");
    app.resolve(&repo, &file, Some(Side::Theirs)).unwrap();
    // Now it stops after a commit, which can no longer be skipped.
    assert_works(&resume(&repo, Resume::Continue));
    assert_eq!(stop(), ("c.txt".to_owned(), false));
    assert_works(&resume(&repo, Resume::Continue));
    let expected = ["c.txt", "other.txt", "a.txt"];
    assert_eq!(subjects(&repo)[..3], expected);
    assert_eq!(content(&repo, "base.txt"), "main\n");
}

#[test]
fn unrelated_branches_can_be_joined_by_a_rebase_only() {
    let (_dir, repo) = repository();
    git(&repo, &["switch", "--quiet", "--orphan", "feature"]);
    commit_file(&repo, "feature.txt", "x");
    git(&repo, &["switch", "--quiet", "main"]);
    let before = head(&repo);
    let app = Git::new("");
    let result = app.merge(&repo, "main", FEATURE, false);
    assert_fails(&result, &["refusing to merge unrelated histories"]);
    assert_eq!((head(&repo), operation(&repo)), (before, None));
    assert_works(&app.rebase(&repo, "main", FEATURE));
    assert_eq!(subjects(&repo), ["base.txt", "feature.txt"]);
}

#[cfg(windows)]
#[test]
fn an_old_git_is_explained() {
    let (dir, repo) = repository();
    branch_with(&repo, "feature", &[("feature.txt", "x")]);
    let lines = "echo usage: git merge-tree ^<base-tree^> ^<branch1^> ^<branch2^>>&2\r\n\
                 exit /b 129";
    let app = scripted_git(dir.path(), " merge-tree ", lines);
    for result in [
        app.merge(&repo, "main", FEATURE, false),
        app.rebase(&repo, "main", FEATURE),
    ] {
        assert_fails(&result, &["需要 git 2.38"]);
        assert!(!result.output.contains("usage"), "{}", result.output);
    }
}

#[cfg(windows)]
#[test]
fn a_merge_into_another_branch_than_the_user_sees_is_reported() {
    let (dir, repo) = repository();
    branch_with(&repo, "feature", &[("feature.txt", "x")]);
    branch_with(&repo, "other", &[("side.txt", "x")]);
    let before = head(&repo);
    let app = git_that_first_runs("switch other", " merge --", dir.path());
    let result = app.merge(&repo, "main", FEATURE, false);
    assert!(dir.path().join("done").exists());
    assert!(!result.ok && result.output.contains("「main」沒有變更"));
    assert_eq!(git(&repo, &["rev-parse", MAIN]), before);
}

#[cfg(windows)]
#[test]
fn a_merge_is_complete_even_if_a_fetch_has_moved_the_other_branch() {
    let (dir, repo) = repository();
    branch_with(&repo, "feature", &[("feature.txt", "x")]);
    git(&repo, &["switch", "--quiet", "feature"]);
    branch_with(&repo, "later", &[("later.txt", "x")]);
    git(&repo, &["switch", "--quiet", "main"]);
    let fetch = "branch --force feature later";
    // Only the last check has the branch in this place.
    let last_check = format!("--is-ancestor {FEATURE}");
    let app = git_that_first_runs(fetch, &last_check, dir.path());
    let result = app.merge(&repo, "main", FEATURE, false);
    assert!(dir.path().join("done").exists());
    assert!(result.ok, "{}", result.output);
    assert_eq!(subjects(&repo), ["feature.txt", "base.txt"]);
}

#[cfg(windows)]
#[test]
fn rebase_moves_no_other_branch_than_the_user_sees() {
    let (dir, repo) = repository();
    branch_with(&repo, "feature", &[("feature.txt", "x")]);
    branch_with(&repo, "other", &[("side.txt", "x")]);
    commit_file(&repo, "main.txt", "x");
    git(&repo, &["switch", "--quiet", "feature"]);
    let before = git(&repo, &["rev-parse", "other"]);
    let app = git_that_first_runs("switch other", " rebase --", dir.path());
    let result = app.rebase(&repo, "feature", MAIN);
    assert!(dir.path().join("done").exists());
    assert!(result.ok, "{}", result.output);
    assert_eq!(git(&repo, &["rev-parse", "other"]), before);
    assert_eq!(subjects(&repo), ["feature.txt", "main.txt", "base.txt"]);
}

#[test]
fn finds_out_what_a_linked_worktree_is_in_the_middle_of() {
    let (dir, repo) = conflicting();
    let tree = dir.path().join("tree");
    let args = [
        "worktree",
        "add",
        "--quiet",
        tree.to_str().unwrap(),
        "feature",
    ];
    git(&repo, &args);
    assert!(!Git::new("").merge(&tree, "feature", MAIN, false).ok);
    assert_eq!(operation(&tree).unwrap().kind, OperationKind::Merge);
    assert_eq!(operation(&repo), None);
}

#[test]
fn applying_patches_is_not_taken_for_a_rebase() {
    let (_dir, repo) = conflicting();
    git(
        &repo,
        &["format-patch", "--quiet", "-2", "-o", ".git", "feature"],
    );
    let patch = ".git/0001-base.txt.patch";
    let mut am = Command::new("git");
    am.arg("-C").arg(&repo).args(["am", "--quiet", patch]);
    assert!(!am.output().unwrap().status.success());
    assert!(repo.join(".git/rebase-apply").exists());
    assert_eq!(operation(&repo), None);
}

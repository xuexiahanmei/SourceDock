//! Checks with the real `git` that switching, merging and rebasing lose nothing that is not
//! committed: uncommitted changes, ignored files and new ones.

mod common;

use std::fs;
use std::path::Path;

use common::*;
use sourcedock_core::git::{Git, OperationKind, Resume};

/// Adds a file to the current branch, `feature`, that no system can write, because its name is too
/// long. When git writes the files of this branch, it fails somewhere in the middle. Goes back to
/// `main`.
fn commit_impossible_file(repo: &Path) -> String {
    // In an existing folder, git would notice it before it starts.
    let name = format!("new folder/{}", "m".repeat(300));
    let blob = git(repo, &["rev-parse", "HEAD:base.txt"]);
    let entry = format!("100644,{blob},{name}");
    git(repo, &["update-index", "--add", "--cacheinfo", &entry]);
    let tree = git(repo, &["write-tree"]);
    let commit = ["commit-tree", &tree, "-p", "HEAD", "-m", "impossible"];
    let commit = git(repo, &commit);
    // Git could not even leave a branch with such a file.
    git(repo, &["update-index", "--force-remove", &name]);
    git(repo, &["switch", "--quiet", "main"]);
    git(repo, &["update-ref", FEATURE, &commit]);
    name
}

/// What nothing may change after an operation that was refused or has failed.
#[derive(Debug, PartialEq)]
struct State {
    head: String,
    branch: String,
    status: String,
    diff: String,
    stashes: String,
}

fn state(repo: &Path) -> State {
    State {
        head: head(repo),
        branch: current(repo),
        status: git(repo, &["status", "--porcelain", "--ignored", "-uall"]),
        diff: git(repo, &["diff", "HEAD"]),
        stashes: git(repo, &["stash", "list"]),
    }
}

/// Fails unless a merge and a rebase are refused with these words, without any change.
#[track_caller]
fn assert_both_refuse(repo: &Path, words: &[&str]) {
    let before = state(repo);
    for name in ["merge", "rebase"] {
        let result = merge_or_rebase(repo, name);
        assert_fails(&result, words);
        assert_fails(&result, &["沒有執行"]);
        assert_eq!(operation(repo), None);
        assert_eq!(state(repo), before);
    }
}

#[test]
fn switching_never_overwrites_local_files() {
    let mut cases = vec![
        ("base.txt", "base.txt", false),
        ("local.cfg", "local.cfg", true),
    ];
    // On Windows, these are the same file. For git, only the letters A to Z have two cases.
    if cfg!(windows) {
        cases.push(("Ä.cfg", "ä.cfg", true));
    }
    for (theirs, mine, ignored) in cases {
        let (_dir, repo) = repository();
        branch_with(&repo, "feature", &[(theirs, "feature\n")]);
        if ignored {
            ignore(&repo, mine);
        }
        write(&repo, mine, "mine\n");
        let before = state(&repo);
        let result = Git::new("").switch_branch(&repo, FEATURE);
        assert_fails(&result, &["沒有執行", "切換分支"]);
        assert!(result.output.to_lowercase().contains(mine));
        assert_eq!(state(&repo), before);
        assert_eq!(content(&repo, mine), "mine\n");
    }
}

#[test]
fn merging_never_overwrites_ignored_files() {
    // A file, a file where a folder has to go, and a folder where a file has to go.
    let mut cases = vec![
        ("[local].cfg", "[local].cfg", "\\[local].cfg", "[local].cfg"),
        ("conf/a.txt", "conf", "conf", "conf"),
        ("conf", "conf/sub/a.txt", "conf", "conf"),
    ];
    // On Windows, these are the same file.
    if cfg!(windows) {
        cases.push(("conf/local.cfg", "Conf/Local.cfg", "Conf", "conf/local.cfg"));
    }
    for (theirs, mine, ignored, listed) in cases {
        let (_dir, repo) = repository();
        branch_with(&repo, "feature", &[(theirs, "feature\n")]);
        // Not only a step forward, for which git has an option.
        commit_file(&repo, "main.txt", "x");
        ignore(&repo, ignored);
        write(&repo, mine, "mine\n");
        assert_both_refuse(&repo, &[&format!("沒有執行：\n- {listed}\n請先把它們移到")]);
        assert_eq!(content(&repo, mine), "mine\n");

        let place = repo.join(ignored.trim_start_matches('\\'));
        fs::rename(place, repo.join("elsewhere")).unwrap();
        assert_works(&merge_or_rebase(&repo, "merge"));
    }
}

#[test]
fn ignored_files_are_safe_where_only_the_result_shows_the_danger() {
    // The other branch adds a file to a folder that has been renamed here.
    let (_dir, repo) = repository();
    write(&repo, "old/a/index.txt", "1\n2\n3\n");
    commit_file(&repo, "old/b/index.txt", "4\n5\n6\n");
    branch_with(&repo, "feature", &[("old/local.cfg", "feature\n")]);
    git(&repo, &["mv", "old", "new"]);
    write(&repo, "new/a/index.txt", "1\n2\n3\nmore\n");
    commit_file(&repo, "new/b/index.txt", "4\n5\n6\nmore\n");
    // Where there are many files, a comparison stops looking for renamed ones. A merge goes on.
    git(&repo, &["config", "diff.renameLimit", "1"]);
    git(&repo, &["config", "merge.renameLimit", "1000"]);
    ignore(&repo, "new/local.cfg");
    write(&repo, "new/local.cfg", "mine\n");
    assert_both_refuse(&repo, &["new/local.cfg"]);
    assert_eq!(content(&repo, "new/local.cfg"), "mine\n");

    // The other branch has renamed a file. Git can list that as one change.
    let (_dir, repo) = repository();
    git(&repo, &["switch", "--quiet", "--create", "feature"]);
    git(&repo, &["mv", "other.txt", "local.cfg"]);
    git(&repo, &["commit", "--quiet", "-m", "rename"]);
    git(&repo, &["switch", "--quiet", "main"]);
    commit_file(&repo, "main.txt", "x");
    ignore(&repo, "local.cfg");
    write(&repo, "local.cfg", "mine\n");
    assert_both_refuse(&repo, &["local.cfg"]);
    assert_eq!(content(&repo, "local.cfg"), "mine\n");

    // Each branch has merged the first commit of the other. Compared to one of these two, the
    // other branch has not changed the file.
    let (_dir, repo) = repository();
    branch_with(&repo, "feature", &[("feature.txt", "x")]);
    commit_file(&repo, "local.cfg", "one\n");
    let first = head(&repo);
    git(&repo, &["merge", "--quiet", "--no-edit", "feature"]);
    git(&repo, &["rm", "--quiet", "--cached", "local.cfg"]);
    git(&repo, &["commit", "--quiet", "-m", "untrack"]);
    fs::remove_file(repo.join("local.cfg")).unwrap();
    git(&repo, &["switch", "--quiet", "feature"]);
    git(&repo, &["merge", "--quiet", "--no-edit", &first]);
    commit_file(&repo, "local.cfg", "feature\n");
    git(&repo, &["switch", "--quiet", "main"]);
    ignore(&repo, "local.cfg");
    write(&repo, "local.cfg", "mine\n");
    assert_both_refuse(&repo, &["local.cfg"]);
    assert_eq!(content(&repo, "local.cfg"), "mine\n");
}

#[test]
fn other_repositories_in_the_folder_are_safe() {
    // A file of a repository that this one ignores.
    let (_dir, repo) = repository();
    branch_with(&repo, "feature", &[("lib/a.txt", "feature\n")]);
    commit_file(&repo, "main.txt", "x");
    ignore(&repo, "lib/");
    write(&repo, "lib/a.txt", "mine\n");
    git(&repo, &["init", "--quiet", "lib"]);
    git(&repo.join("lib"), &["add", "a.txt"]);
    assert_both_refuse(&repo, &["lib/a.txt"]);
    assert_eq!(content(&repo, "lib/a.txt"), "mine\n");

    // An ignored file where the other branch has a submodule.
    let (_dir, repo) = repository();
    git(&repo, &["switch", "--quiet", "--create", "feature"]);
    let entry = format!("160000,{},lib", head(&repo));
    git(&repo, &["update-index", "--add", "--cacheinfo", &entry]);
    git(&repo, &["commit", "--quiet", "-m", "submodule"]);
    git(&repo, &["switch", "--quiet", "main"]);
    let _ = fs::remove_dir(repo.join("lib"));
    commit_file(&repo, "main.txt", "x");
    // With this setting, git does not list submodules.
    git(&repo, &["config", "diff.ignoreSubmodules", "all"]);
    ignore(&repo, "lib");
    write(&repo, "lib", "mine\n");
    assert_both_refuse(&repo, &["lib"]);
    assert_eq!(content(&repo, "lib"), "mine\n");

    // A new file where both branches have a submodule.
    let (_dir, repo) = repository();
    let entry = format!("160000,{},lib", head(&repo));
    git(&repo, &["update-index", "--add", "--cacheinfo", &entry]);
    git(&repo, &["commit", "--quiet", "-m", "submodule"]);
    branch_with(&repo, "feature", &[("feature.txt", "x")]);
    commit_file(&repo, "main.txt", "x");
    let _ = fs::remove_dir(repo.join("lib"));
    write(&repo, "lib", "mine\n");
    assert_both_refuse(&repo, &["lib"]);
    assert_eq!(content(&repo, "lib"), "mine\n");
}

/// What the checks must not take for the user's own files.
#[test]
fn files_that_change_their_kind_or_case_are_not_in_the_way() {
    let operations = ["switch", "merge", "rebase"];
    for_all(operations, |name| {
        let (_dir, repo) = repository();
        write(&repo, "file", "one\n");
        write(&repo, "folder/sub/a.txt", "one\n");
        commit_file(&repo, "Name.txt", "one\n");
        commit_link(&repo, "link", "base.txt");

        git(&repo, &["switch", "--quiet", "--create", "feature"]);
        git(&repo, &["mv", "Name.txt", "NAME.txt"]);
        git(&repo, &["rm", "--quiet", "file", "folder/sub/a.txt"]);
        write(&repo, "file/a.txt", "feature\n");
        write(&repo, "folder", "feature\n");
        git(&repo, &["add", "file", "folder"]);
        commit_link(&repo, "link", "Name.txt");
        git(&repo, &["switch", "--quiet", "main"]);
        commit_file(&repo, "main.txt", "x");

        assert_works(&match name {
            "switch" => Git::new("").switch_branch(&repo, FEATURE),
            _ => merge_or_rebase(&repo, name),
        });
        assert_eq!(git(&repo, &["status", "--porcelain"]), "");
        let files = git(&repo, &["ls-files"]);
        for file in ["NAME.txt", "file/a.txt", "folder", "link"] {
            assert!(files.lines().any(|line| line == file), "{file}: {files}");
        }
        assert_eq!(content(&repo, "folder"), "feature\n");
        assert_eq!(content(&repo, "link"), "Name.txt");
    });
}

#[test]
fn before_the_first_commit_switching_never_overwrites_ignored_files() {
    let server = Server::new();
    server.publish("local.cfg", "theirs\n");
    let repo = server.dir.path().join("empty");
    git(
        server.dir.path(),
        &["init", "--quiet", "-b", "new", "empty"],
    );
    git(&repo, &["config", "core.autocrlf", "false"]);
    git(&repo, &["remote", "add", "origin", "../server.git"]);
    git(&repo, &["fetch", "--quiet", "origin"]);
    ignore(&repo, "local.cfg");
    write(&repo, "local.cfg", "mine\n");
    let app = Git::new("");
    let switch = || app.switch_branch(&repo, "refs/remotes/origin/main");
    assert_fails(&switch(), &["local.cfg", "沒有受 git 管理"]);
    assert_eq!(content(&repo, "local.cfg"), "mine\n");
    fs::remove_file(repo.join("local.cfg")).unwrap();
    // Only the server has this branch. The user has chosen a local one, which is gone.
    let result = app.switch_branch(&repo, MAIN);
    assert!(!result.ok, "{}", result.output);
    assert_works(&switch());
    assert_eq!(content(&repo, "local.cfg"), "theirs\n");
}

#[test]
fn merging_is_possible_after_a_file_is_no_longer_tracked() {
    let app = Git::new("");
    for changed_by_feature in [false, true] {
        let (_dir, repo) = repository();
        commit_file(&repo, "local.cfg", "one\n");
        let file = match changed_by_feature {
            true => "local.cfg",
            false => "feature.txt",
        };
        branch_with(&repo, "feature", &[(file, "feature\n")]);
        git(&repo, &["rm", "--quiet", "--cached", "local.cfg"]);
        git(&repo, &["commit", "--quiet", "-m", "untrack"]);
        ignore(&repo, "local.cfg");
        write(&repo, "local.cfg", "mine\n");
        let result = app.merge(&repo, "main", FEATURE, false);
        // Only a change would bring the file back.
        assert_eq!(result.ok, !changed_by_feature, "{}", result.output);
        assert_eq!(content(&repo, "local.cfg"), "mine\n");
        assert_eq!(operation(&repo), None);
    }
}

#[test]
fn rebase_never_overwrites_files_that_only_exist_on_its_way() {
    let app = Git::new("");
    for changed_only in [false, true] {
        let (_dir, repo) = repository();
        if changed_only {
            commit_file(&repo, "local.cfg", "one\n");
        }
        // Committed by mistake and then no longer tracked. A rebase does both again.
        git(&repo, &["switch", "--quiet", "--create", "feature"]);
        commit_file(&repo, "local.cfg", "feature\n");
        git(&repo, &["rm", "--quiet", "local.cfg"]);
        git(&repo, &["commit", "--quiet", "-m", "untrack"]);
        git(&repo, &["switch", "--quiet", "main"]);
        if changed_only {
            git(&repo, &["rm", "--quiet", "local.cfg"]);
        }
        commit_file(&repo, "main.txt", "x");
        git(&repo, &["switch", "--quiet", "feature"]);
        ignore(&repo, "local.cfg");
        write(&repo, "local.cfg", "mine\n");

        let before = state(&repo);
        let result = app.rebase(&repo, "feature", MAIN);
        assert_fails(&result, &["local.cfg", "沒有執行"]);
        assert_eq!(operation(&repo), None);
        assert_eq!(state(&repo), before);
        assert_eq!(content(&repo, "local.cfg"), "mine\n");

        fs::remove_file(repo.join("local.cfg")).unwrap();
        // Git asks the user about the file that both sides have deleted.
        let result = app.rebase(&repo, "feature", MAIN);
        assert_eq!(result.ok, !changed_only, "{}", result.output);
    }

    // Only a merge has deleted the file. A rebase leaves merges out, so the file comes back.
    let (_dir, repo) = repository();
    commit_file(&repo, "local.cfg", "one\n");
    branch_with(&repo, "side", &[("side.txt", "x")]);
    branch_with(&repo, "feature", &[("feature.txt", "x")]);
    git(
        &repo,
        &["merge", "--quiet", "--no-ff", "--no-commit", "side"],
    );
    git(&repo, &["rm", "--quiet", "local.cfg"]);
    git(&repo, &["commit", "--quiet", "-m", "merge"]);
    ignore(&repo, "local.cfg");
    write(&repo, "local.cfg", "mine\n");
    let result = app.rebase(&repo, "main", FEATURE);
    assert_fails(&result, &["- local.cfg", "沒有執行"]);
    assert_eq!(content(&repo, "local.cfg"), "mine\n");
}

/// To make merges again, git would go back to the commits where their branches began, and with them
/// to files that are private by now.
#[test]
fn a_rebase_leaves_out_merges() {
    let (_dir, repo) = with_old_branch("feature.txt");
    git(&repo, &["config", "rebase.rebaseMerges", "true"]);
    assert_works(&Git::new("").rebase(&repo, "feature", MAIN));
    assert_eq!(content(&repo, "local.cfg"), "mine\n");
    assert!(repo.join("side.txt").exists());
    assert_eq!(git(&repo, &["rev-list", "--merges", "feature"]), "");
}

/// When one side has renamed a folder, git also moves what the other side does in it.
#[test]
fn a_rebase_never_overwrites_files_in_a_renamed_folder() {
    let app = Git::new("");
    for renamed_by in ["main", "feature"] {
        let (_dir, repo) = repository();
        write(&repo, "old/sub/a.txt", "1\n2\n3\n");
        commit_file(&repo, "old/sub/b.txt", "4\n5\n6\n");
        let rename = |old: &str, new: &str| {
            git(&repo, &["mv", old, new]);
            git(&repo, &["commit", "--quiet", "-m", "rename"]);
        };
        git(&repo, &["switch", "--quiet", "--create", "feature"]);
        // At the end, the file is gone or somewhere else.
        if renamed_by == "feature" {
            rename("old", "new");
            rename("new", "newer");
            git(&repo, &["switch", "--quiet", "main"]);
            commit_file(&repo, "old/local.cfg", "main\n");
        } else {
            commit_file(&repo, "old/local.cfg", "feature\n");
            git(&repo, &["rm", "--quiet", "old/local.cfg"]);
            git(&repo, &["commit", "--quiet", "-m", "untrack"]);
            git(&repo, &["switch", "--quiet", "main"]);
            rename("old", "new");
        }
        git(&repo, &["switch", "--quiet", "feature"]);
        ignore(&repo, "new/local.cfg");
        write(&repo, "new/local.cfg", "mine\n");
        let result = app.rebase(&repo, "feature", MAIN);
        assert_fails(&result, &["- new/local.cfg", "沒有執行"]);
        assert_eq!(content(&repo, "new/local.cfg"), "mine\n");

        // Git really writes the file on its way. By default, it then asks the user.
        fs::remove_file(repo.join("new/local.cfg")).unwrap();
        git(&repo, &["config", "merge.directoryRenames", "true"]);
        app.rebase(&repo, "feature", MAIN);
        let log = ["log", "--format=", "--name-only", "--no-renames", "main.."];
        let written = git(&repo, &log);
        assert!(written.contains("new/local.cfg"), "{written}");
    }
}

#[test]
fn refused_operations_leave_uncommitted_work_alone() {
    let (_dir, repo) = repository();
    // When git refuses a merge itself, it loses all changes beside this file.
    commit_file(&repo, "crlf.txt", "one\r\n");
    branch_with(&repo, "feature", &[("base.txt", "feature\n")]);
    commit_file(&repo, "main.txt", "x");
    expect_lf(&repo);
    // Git would put conflict markers into the files.
    git(&repo, &["config", "merge.autoStash", "true"]);
    git(&repo, &["config", "rebase.autoStash", "true"]);
    for file in ["base.txt", "other.txt", "crlf.txt"] {
        write(&repo, file, "mine\r\n");
    }
    assert_both_refuse(&repo, &["- base.txt\n請先提交"]);
}

/// Git leaves these files as they were, so it would start. But when the user then gives up, it
/// resets them.
#[test]
fn uncommitted_work_in_files_with_a_conflict_is_safe() {
    let (_dir, repo) = repository();
    write(&repo, ".gitattributes", "locked -merge\n");
    for file in ["binary", "deleted", "locked", "moved", "renamed"] {
        write(&repo, file, &format!("{file}\n"));
    }
    commit_file(&repo, "binary", "\0one");
    git(&repo, &["switch", "--quiet", "--create", "feature"]);
    git(&repo, &["rm", "--quiet", "deleted", "moved"]);
    git(&repo, &["mv", "renamed", "renamed there"]);
    write(&repo, "binary", "\0feature");
    commit_file(&repo, "locked", "feature\n");
    git(&repo, &["switch", "--quiet", "main"]);
    git(&repo, &["mv", "moved", "moved here"]);
    git(&repo, &["mv", "renamed", "renamed here"]);
    write(&repo, "binary", "\0main");
    write(&repo, "deleted", "main\n");
    commit_file(&repo, "locked", "main\n");

    let files = ["binary", "deleted", "locked", "moved here", "renamed here"];
    for file in files {
        write(&repo, file, "mine\n");
    }
    let listed = format!("沒有執行：\n- {}\n請先提交", files.join("\n- "));
    assert_both_refuse(&repo, &[&listed]);
    git(&repo, &["restore", "."]);
    for name in ["merge", "rebase"] {
        assert_fails(&merge_or_rebase(&repo, name), &["「繼續」"]);
        let conflicts = Git::new("").status(&repo, false).unwrap().conflicted;
        assert!(conflicts >= files.len(), "{conflicts}");
        assert_works(&resume(&repo, Resume::Abort));
        assert_eq!(git(&repo, &["status", "--porcelain"]), "");
    }
}

#[test]
fn staged_changes_only_stay_when_the_branch_moves_forward() {
    let (_dir, repo) = repository();
    branch_with(&repo, "feature", &[("feature.txt", "x")]);
    write(&repo, "other.txt", "mine\n");
    git(&repo, &["add", "other.txt"]);
    let app = Git::new("");
    let before = state(&repo);
    let result = app.merge(&repo, "main", FEATURE, true);
    assert_fails(&result, &["other.txt", "已暫存", "沒有執行"]);
    assert_eq!(state(&repo), before);

    assert_works(&app.merge(&repo, "main", FEATURE, false));
    assert_eq!(git(&repo, &["status", "--porcelain"]), "M  other.txt");

    // Only the name of this file is staged.
    git(&repo, &["reset", "--quiet", "--hard", "HEAD~1"]);
    commit_file(&repo, "main.txt", "x");
    write(&repo, "new.txt", "mine\n");
    git(&repo, &["add", "--intent-to-add", "new.txt"]);
    assert_both_refuse(&repo, &["new.txt", "已暫存"]);
}

#[test]
fn a_folder_in_the_place_of_a_file_stays() {
    let prepare = || {
        let (dir, repo) = repository();
        commit_file(&repo, "cfg", "one\n");
        commit_file(&repo, "docs/a.txt", "one\n");
        branch_with(&repo, "feature", &[("feature.txt", "x")]);
        (dir, repo)
    };
    let replace = |repo: &Path| {
        fs::remove_file(repo.join("cfg")).unwrap();
        write(repo, "cfg/new.txt", "mine\n");
        fs::remove_dir_all(repo.join("docs")).unwrap();
        write(repo, "docs", "mine\n");
    };
    let app = Git::new("");

    // Neither moving forward nor switching touches files that are the same on both sides.
    let (_dir, repo) = prepare();
    replace(&repo);
    assert_works(&app.merge(&repo, "main", FEATURE, false));
    assert_works(&app.switch_branch(&repo, FEATURE));
    assert_eq!(content(&repo, "cfg/new.txt"), "mine\n");
    assert_eq!(content(&repo, "docs"), "mine\n");

    let (_dir, repo) = prepare();
    commit_file(&repo, "main.txt", "x");
    replace(&repo);
    assert_both_refuse(&repo, &["- cfg\n- docs\n"]);
    assert_eq!(content(&repo, "cfg/new.txt"), "mine\n");
    assert_eq!(content(&repo, "docs"), "mine\n");
}

#[cfg(windows)]
#[test]
fn files_behind_a_junction_are_safe() {
    let (dir, repo) = repository();
    commit_file(&repo, "cfg", "one\n");
    commit_file(&repo, "docs/a.txt", "one\n");
    branch_with(&repo, "feature", &[("docs/a.txt", "feature\n")]);
    commit_file(&repo, "main.txt", "x");
    let outside = dir.path().join("outside");
    write(&outside, "a.txt", "mine\n");

    // The user has replaced a file.
    fs::remove_file(repo.join("cfg")).unwrap();
    link_folder(&repo.join("cfg"), &outside);
    for name in ["merge", "rebase"] {
        assert_fails(&merge_or_rebase(&repo, name), &["- cfg\n", "沒有執行"]);
    }
    fs::remove_dir(repo.join("cfg")).unwrap();
    git(&repo, &["restore", "cfg"]);

    // The user has replaced a folder.
    fs::remove_dir_all(repo.join("docs")).unwrap();
    link_folder(&repo.join("docs"), &outside);
    for name in ["merge", "rebase"] {
        assert_fails(&merge_or_rebase(&repo, name), &["- docs\n", "沒有執行"]);
    }
    let result = Git::new("").switch_branch(&repo, FEATURE);
    assert_fails(&result, &["- docs\n", "沒有執行"]);
    assert_eq!(content(&outside, "a.txt"), "mine\n");
    fs::remove_dir(repo.join("docs")).unwrap();
    git(&repo, &["restore", "docs"]);

    // The user has replaced a link, for example because only a junction needs no special rights.
    commit_link(&repo, "link", "docs");
    fs::remove_file(repo.join("link")).unwrap();
    link_folder(&repo.join("link"), &outside);
    for name in ["merge", "rebase"] {
        assert_fails(&merge_or_rebase(&repo, name), &["- link\n", "沒有執行"]);
    }
    assert_eq!(content(&outside, "a.txt"), "mine\n");
}

#[test]
fn work_in_files_that_git_does_not_watch_is_safe() {
    let app = Git::new("");
    for flag in ["--assume-unchanged", "--skip-worktree"] {
        let (_dir, repo) = conflicting();
        let hide = |repo: &Path| {
            git(repo, &["update-index", flag, "other.txt"]);
            write(repo, "other.txt", "mine\n");
        };
        branch_with(&repo, "same", &[("same.txt", "x")]);
        branch_with(&repo, "change", &[("other.txt", "change\n")]);
        hide(&repo);
        // Where the file is the same, nothing happens to it.
        assert_works(&app.switch_branch(&repo, "refs/heads/same"));
        assert_works(&app.switch_branch(&repo, MAIN));
        let before = head(&repo);
        for result in [
            app.switch_branch(&repo, "refs/heads/change"),
            app.merge(&repo, "main", "refs/heads/change", false),
            app.rebase(&repo, "main", "refs/heads/change"),
        ] {
            assert_fails(&result, &["- other.txt", &flag[2..], "沒有執行"]);
        }
        assert_eq!((head(&repo), current(&repo)), (before, "main".into()));

        // Some commands reset the files that are assumed to be unchanged, wherever they are.
        let is_reset = flag == "--assume-unchanged";
        for name in ["merge", "rebase"] {
            let result = merge_or_rebase(&repo, name);
            assert_eq!(result.output.contains("沒有執行"), is_reset);
            if !is_reset {
                assert_works(&resume(&repo, Resume::Abort));
            }
        }
        stops(&repo, &["rebase", "feature"]);
        for how in [Resume::Skip, Resume::Abort] {
            if is_reset {
                assert_fails(&resume(&repo, how), &["- other.txt", "沒有執行"]);
            }
        }
        assert_eq!(content(&repo, "other.txt"), "mine\n");
        if !is_reset {
            assert_works(&resume(&repo, Resume::Abort));
            assert_eq!(content(&repo, "other.txt"), "mine\n");
        }
    }
}

/// While a program has the file open, git can neither replace nor delete it.
#[cfg(windows)]
#[test]
fn files_in_use_are_noticed_before_git_starts() {
    use std::os::windows::fs::OpenOptionsExt;
    const READ_AND_WRITE: u32 = 3;
    let (_dir, repo) = conflicting();
    let open = |name: &str| {
        let mut options = fs::OpenOptions::new();
        let file = options.read(true).share_mode(READ_AND_WRITE);
        file.open(repo.join(name)).unwrap()
    };
    let app = Git::new("");
    branch_with(&repo, "side", &[("base.txt", "side\n")]);
    commit_file(&repo, "main.txt", "x");
    let before = state(&repo);
    let locked = open("base.txt");
    for result in [
        app.switch_branch(&repo, "refs/heads/side"),
        app.merge(&repo, "main", "refs/heads/side", false),
        app.rebase(&repo, "main", "refs/heads/side"),
    ] {
        assert_fails(&result, &["- base.txt", "其他程式", "沒有執行"]);
        assert_eq!(state(&repo), before);
    }
    drop(locked);

    // A rebase puts uncommitted changes aside. A merge does not touch the file.
    write(&repo, "other.txt", "mine\n");
    let before = state(&repo);
    let locked = open("other.txt");
    let result = app.rebase(&repo, "main", "refs/heads/side");
    assert_fails(&result, &["- other.txt", "其他程式", "沒有執行"]);
    assert_eq!(state(&repo), before);
    assert_works(&app.merge(&repo, "main", "refs/heads/side", false));
    assert_eq!(content(&repo, "other.txt"), "mine\n");
    drop(locked);

    // Giving up would only do a part of its work.
    assert!(!app.merge(&repo, "main", FEATURE, false).ok);
    let locked = open("second.txt");
    let result = resume(&repo, Resume::Abort);
    assert_fails(&result, &["- second.txt", "其他程式", "沒有執行"]);
    drop(locked);
    // This one has nothing to do with the merge.
    git(&repo, &["add", "other.txt"]);
    let _open = open("other.txt");
    assert_works(&resume(&repo, Resume::Abort));
    assert!(!repo.join("second.txt").exists());
    assert_eq!(content(&repo, "other.txt"), "mine\n");
}

#[test]
fn a_merge_that_fails_midway_keeps_uncommitted_work() {
    for has_filter in [false, true] {
        let (_dir, repo) = repository();
        commit_file(&repo, "gone.txt", "one\n");
        git(&repo, &["init", "--quiet", "lib"]);
        let lib = repo.join("lib");
        let commit = ["commit", "--quiet", "--allow-empty", "-m", "lib"];
        git(&lib, &[&SETTINGS[..], &commit].concat());
        commit_file(&repo, "crlf.txt", "one\r\n");
        git(&repo, &["switch", "--quiet", "--create", "feature"]);
        commit_file(&repo, "a new.txt", "feature\n");
        if has_filter {
            // As when the server for large files cannot be reached.
            git(&repo, &["config", "filter.broken.smudge", "false"]);
            git(&repo, &["config", "filter.broken.required", "true"]);
            write(&repo, ".git/info/attributes", "*.bin filter=broken\n");
            git(&repo, &["config", "filter.broken.clean", "cat"]);
            commit_file(&repo, "b.bin", "x");
            git(&repo, &["switch", "--quiet", "main"]);
        } else {
            commit_impossible_file(&repo);
        }
        commit_file(&repo, "main.txt", "x");
        expect_lf(&repo);
        write(&repo, "other.txt", "mine\n");
        write(&repo, "crlf.txt", "mine\r\n");
        fs::remove_file(repo.join("gone.txt")).unwrap();
        // The submodule is at another commit, and has changes as well.
        git(&lib, &[&SETTINGS[..], &commit].concat());
        write(&lib, "a.txt", "mine\n");
        git(&lib, &["add", "a.txt"]);

        let before = head(&repo);
        let result = merge_or_rebase(&repo, "merge");
        assert_fails(&result, &["中途失敗", "- a new.txt\n請先排除"]);
        assert_eq!((head(&repo), operation(&repo)), (before, None));
        assert_eq!(content(&repo, "other.txt"), "mine\n");
        assert_eq!(content(&repo, "crlf.txt").trim_end(), "mine");
        assert!(!repo.join("gone.txt").exists());
        assert_eq!(git(&lib, &["status", "--porcelain"]), "A  a.txt");
        assert_eq!(git(&repo, &["stash", "list"]), "");
    }
}

#[test]
fn a_stop_is_not_taken_for_a_failure() {
    let (_dir, repo) = repository();
    commit_file(&repo, "crlf.txt", "one\r\n");
    let files = [("base.txt", "feature\n"), ("crlf.txt", "feature\r\n")];
    branch_with(&repo, "feature", &files);
    commit_file(&repo, "base.txt", "main\n");
    // Now git takes the file for changed as soon as it has written it.
    expect_lf(&repo);
    let result = merge_or_rebase(&repo, "merge");
    assert_fails(&result, &["「繼續」"]);
    assert_eq!(operation(&repo).unwrap().kind, OperationKind::Merge);
    let changes = git(&repo, &["status", "--porcelain"]);
    assert!(changes.contains("MM crlf.txt"), "{changes}");
    assert!(!result.output.contains("中途失敗"), "{}", result.output);
}

/// Another program changes a file at the moment at which git has reset it.
#[cfg(windows)]
#[test]
fn work_that_cannot_be_put_back_after_a_failed_merge_is_in_the_stash() {
    let (dir, repo) = repository();
    commit_file(&repo, "crlf.txt", "one\r\n");
    git(&repo, &["switch", "--quiet", "--create", "feature"]);
    commit_impossible_file(&repo);
    commit_file(&repo, "main.txt", "x");
    expect_lf(&repo);
    write(&repo, "crlf.txt", "mine\r\n");
    write(&repo, "other.txt", "mine\n");
    let lines = "git %*\r\n\
                 echo later> \"%~2\\other.txt\"\r\n\
                 exit /b 1";
    let app = scripted_git(dir.path(), " merge --", lines);
    let result = app.merge(&repo, "main", FEATURE, false);
    assert_fails(&result, &["沒有全部留在檔案裡", "git stash pop"]);
    assert_eq!(content(&repo, "other.txt"), "later\r\n");
    assert_eq!(git(&repo, &["show", "stash@{0}:other.txt"]), "mine");
    assert_eq!(git(&repo, &["show", "stash@{0}:crlf.txt"]), "mine");
}

#[test]
fn a_rebase_that_cannot_start_keeps_uncommitted_work() {
    // Git does not see that this file has no changes.
    let (_dir, repo) = repository();
    commit_file(&repo, "crlf.txt", "one\r\n");
    branch_with(&repo, "feature", &[("feature.txt", "x")]);
    commit_file(&repo, "main.txt", "x");
    expect_lf(&repo);
    write(&repo, "crlf.txt", "one\r\n");
    write(&repo, "other.txt", "mine\n");
    let before = state(&repo);
    assert!(before.status.contains("M crlf.txt"));
    let result = merge_or_rebase(&repo, "rebase");
    assert_fails(&result, &["一直把某些檔案當成已修改", "請先提交"]);
    assert!(!result.output.contains("in the stash"), "{}", result.output);
    assert_eq!(state(&repo), before);
    assert_works(&merge_or_rebase(&repo, "merge"));

    // Git fails on the way to the other branch.
    let (_dir, repo) = repository();
    git(&repo, &["switch", "--quiet", "--create", "feature"]);
    commit_file(&repo, "a new.txt", "feature\n");
    commit_impossible_file(&repo);
    commit_file(&repo, "main.txt", "x");
    write(&repo, "other.txt", "mine\n");
    let before = head(&repo);
    let result = merge_or_rebase(&repo, "rebase");
    // Git has also deleted the file that only the current branch has.
    let listed = "- a new.txt\n- main.txt\n請先排除";
    assert_fails(&result, &["中途失敗", listed]);
    assert_eq!((head(&repo), operation(&repo)), (before, None));
    assert_eq!(content(&repo, "other.txt"), "mine\n");
    assert_eq!(git(&repo, &["stash", "list"]), "");
}

/// Git cannot write a file of the other branch, as when the server for large files cannot be
/// reached. It then waits where it was. Going on would be a success for it, although the branch
/// would stay there.
#[test]
fn a_rebase_that_fails_at_its_start_goes_back() {
    let (_dir, repo) = repository();
    let files = [("a new.txt", "feature\n"), ("b.bin", "x")];
    branch_with(&repo, "feature", &files);
    commit_file(&repo, "main.txt", "x");
    git(&repo, &["config", "filter.broken.smudge", "false"]);
    git(&repo, &["config", "filter.broken.required", "true"]);
    write(&repo, ".git/info/attributes", "*.bin filter=broken\n");
    write(&repo, "other.txt", "mine\n");
    let before = (head(&repo), current(&repo));
    let result = merge_or_rebase(&repo, "rebase");
    assert_fails(&result, &["中途失敗", "- a new.txt\n"]);
    assert_eq!(operation(&repo), None);
    assert_eq!((head(&repo), current(&repo)), before);
    assert_eq!(content(&repo, "other.txt"), "mine\n");
    assert_eq!(git(&repo, &["stash", "list"]), "");
    // Git has also deleted `main.txt`, but going back restores it.
    let changes = git(&repo, &["status", "--porcelain"]);
    assert_eq!(changes, "M other.txt\n?? \"a new.txt\"");
}

/// When git cannot reset a file that is in use, it ends at once. Only a file in a folder that
/// blocks the next rebase then leads to the changes that it has put aside.
#[cfg(windows)]
#[test]
fn a_rebase_that_ends_at_once_keeps_uncommitted_work() {
    let (dir, repo) = repository();
    branch_with(&repo, "feature", &[("feature.txt", "x")]);
    commit_file(&repo, "main.txt", "x");
    write(&repo, "other.txt", "mine\n");
    let before = state(&repo);
    let lines = "mkdir \"%~2\\.git\\rebase-merge\"\r\n\
                 git -C \"%~2\" stash create > \"%~2\\.git\\rebase-merge\\autostash\"\r\n\
                 git -C \"%~2\" reset --quiet --hard\r\n\
                 echo fatal: could not reset --hard>&2\r\n\
                 exit /b 128";
    let app = scripted_git(dir.path(), " rebase --autostash ", lines);
    let result = app.rebase(&repo, "main", FEATURE);
    assert_fails(&result, &["could not reset --hard"]);
    assert!(!result.output.contains("stash"), "{}", result.output);
    assert_eq!(state(&repo), before);
    assert_works(&merge_or_rebase(&repo, "rebase"));
    assert_eq!(content(&repo, "other.txt"), "mine\n");
}

/// The user stashes something else at the moment at which the app brings changes back.
#[cfg(windows)]
#[test]
fn a_stash_of_the_user_is_never_deleted() {
    let (dir, repo) = repository();
    commit_file(&repo, "crlf.txt", "one\r\n");
    branch_with(&repo, "feature", &[("feature.txt", "x")]);
    commit_file(&repo, "main.txt", "x");
    expect_lf(&repo);
    write(&repo, "crlf.txt", "one\r\n");
    write(&repo, "other.txt", "mine\n");
    let lines = "echo later> \"%~2\\base.txt\"\r\n\
                 git -C \"%~2\" stash push --quiet -- base.txt < nul";
    let app = scripted_git(dir.path(), " restore ", lines);
    let result = app.rebase(&repo, "main", FEATURE);
    assert_fails(&result, &["一直把某些檔案當成已修改"]);
    assert_eq!(content(&repo, "other.txt"), "mine\n");
    let stashed = |number: &str| git(&repo, &["show", &format!("stash@{{{number}}}:base.txt")]);
    assert_eq!([stashed("0"), stashed("1")], ["later", "one"]);
}

#[test]
fn work_in_submodules_stays() {
    let server = Server::new();
    let (_dir, repo) = repository();
    let url = server.path();
    let add = ["submodule", "--quiet", "add", url.to_str().unwrap(), "lib"];
    git(
        &repo,
        &[&["-c", "protocol.file.allow=always"], &add[..]].concat(),
    );
    git(&repo, &["commit", "--quiet", "-m", "submodule"]);
    let lib = repo.join("lib");
    let commit = |content| {
        let args = ["commit", "--quiet", "--all", "-m", "change"];
        write(&lib, "readme.txt", content);
        git(&lib, &[&SETTINGS[..], &args].concat());
    };
    git(&repo, &["switch", "--quiet", "--create", "feature"]);
    commit("feature\n");
    commit_file(&repo, "base.txt", "feature\n");
    git(&repo, &["switch", "--quiet", "main"]);
    git(&lib, &["checkout", "--quiet", "HEAD~1"]);
    commit_file(&repo, "base.txt", "main\n");

    // With this setting, git would also go through the submodules.
    git(&repo, &["config", "submodule.recurse", "true"]);
    write(&lib, "readme.txt", "mine\n");
    assert!(!merge_or_rebase(&repo, "merge").ok);
    assert_works(&resume(&repo, Resume::Abort));
    assert_eq!(content(&lib, "readme.txt"), "mine\n");
    let app = Git::new("");
    assert_works(&app.switch_branch(&repo, FEATURE));
    assert_works(&app.create_branch(&repo, Some("feature"), "new"));
    assert_eq!(content(&lib, "readme.txt"), "mine\n");
}

#[test]
fn a_switch_that_is_only_done_in_part_is_no_success() {
    let (_dir, repo) = repository();
    git(&repo, &["switch", "--quiet", "--create", "feature"]);
    commit_file(&repo, "feature.txt", "x");
    let impossible = commit_impossible_file(&repo);
    write(&repo, "other.txt", "mine\n");
    // For git, this is a success.
    let result = Git::new("").switch_branch(&repo, FEATURE);
    let listed = format!(
        "中途失敗，這些檔案只做到一半，內容和目前的分支不一致（不是你改的）：\n- {impossible}\n請"
    );
    assert_fails(&result, &[&listed, "core.longpaths"]);
    assert_eq!(current(&repo), "feature");
    assert_eq!(content(&repo, "other.txt"), "mine\n");
}

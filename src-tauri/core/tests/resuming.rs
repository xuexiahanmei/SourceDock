//! Checks with the real `git` that nothing is lost when a stopped merge or rebase goes on or is given
//! up.

mod common;

use std::fs;
use std::process::Command;

use common::*;
use sourcedock_core::git::{Git, Resume, Side};

#[test]
fn a_new_folder_stays_when_a_rebase_is_given_up_or_a_conflict_resolved() {
    let (_dir, repo) = conflicting();
    git(&repo, &["switch", "--quiet", "feature"]);
    let app = Git::new("");
    assert_stops(&app.rebase(&repo, "feature", MAIN), &["「繼續」"]);
    // First the folder is in the place of a file without a conflict, then of the one with it.
    for file in ["other.txt", "base.txt"] {
        fs::remove_file(repo.join(file)).unwrap();
        write(&repo, &format!("{file}/new.txt"), "mine\n");
        for how in [Resume::Skip, Resume::Abort] {
            assert_fails(&resume(&repo, how), &[file, "沒有執行"]);
        }
        assert_eq!(content(&repo, &format!("{file}/new.txt")), "mine\n");
    }
    for side in [Side::Ours, Side::Theirs] {
        let error = app.resolve(&repo, &strings(&["base.txt"]), Some(side));
        assert!(error.unwrap_err().contains("- base.txt"));
        assert_eq!(content(&repo, "base.txt/new.txt"), "mine\n");
    }
}

#[test]
fn a_stopped_rebase_never_overwrites_ignored_files() {
    let (_dir, repo) = conflicting();
    git(&repo, &["switch", "--quiet", "feature"]);
    let app = Git::new("");
    assert!(!app.rebase(&repo, "feature", MAIN).ok);
    let file = strings(&["base.txt"]);
    // The next commit adds this file, and before the rebase, it was there as well.
    ignore(&repo, "second.txt");
    write(&repo, "second.txt", "mine\n");
    for how in [Resume::Skip, Resume::Abort, Resume::Continue] {
        if how == Resume::Continue {
            app.resolve(&repo, &file, Some(Side::Theirs)).unwrap();
        }
        assert_fails(&resume(&repo, how), &["- second.txt", "沒有執行"]);
        assert_eq!(content(&repo, "second.txt"), "mine\n");
        assert_eq!(operation(&repo).unwrap().progress, Some((1, 2)));
    }
    fs::remove_file(repo.join("second.txt")).unwrap();
    assert_works(&resume(&repo, Resume::Continue));
    assert_eq!(content(&repo, "second.txt"), "x");
}

#[test]
fn giving_up_a_merge_never_overwrites_ignored_files() {
    let (_dir, repo) = repository();
    commit_file(&repo, "local.cfg", "one\n");
    git(&repo, &["switch", "--quiet", "--create", "feature"]);
    git(&repo, &["rm", "--quiet", "local.cfg"]);
    commit_file(&repo, "base.txt", "feature\n");
    git(&repo, &["switch", "--quiet", "main"]);
    commit_file(&repo, "base.txt", "main\n");
    assert!(!merge_or_rebase(&repo, "merge").ok);
    // The merge has deleted the file, and the user has created a new one.
    ignore(&repo, "local.cfg");
    write(&repo, "local.cfg", "mine\n");
    let result = resume(&repo, Resume::Abort);
    assert_fails(&result, &["- local.cfg", "沒有執行"]);
    assert_eq!(content(&repo, "local.cfg"), "mine\n");
}

/// To git, it is a submodule once it is staged. To write the file again, git would delete it with all
/// commits in it.
#[test]
fn giving_up_a_merge_does_not_delete_a_repository_in_the_place_of_a_file() {
    let (_dir, repo) = conflicting();
    assert!(!merge_or_rebase(&repo, "merge").ok);
    fs::remove_file(repo.join("base.txt")).unwrap();
    commit_inside(&repo, "base.txt");
    git(&repo, &["add", "base.txt"]);
    let inside = head(&repo.join("base.txt"));
    let result = resume(&repo, Resume::Abort);
    assert_fails(&result, &["- base.txt", "「放棄」", "沒有執行"]);
    assert_eq!(head(&repo.join("base.txt")), inside);
}

#[test]
fn giving_up_a_merge_keeps_unrelated_work() {
    let (_dir, repo) = repository();
    write(&repo, "other.txt", "mine\n");
    git(&repo, &["stash", "--quiet"]);
    let app = Git::new("");
    let files = with_all_conflicts(&repo);
    git(&repo, &["merge", "--abort"]);
    // There is also a file without a conflict.
    git(&repo, &["switch", "--quiet", "feature"]);
    commit_file(&repo, "second.txt", "x");
    git(&repo, &["switch", "--quiet", "main"]);
    git(&repo, &["stash", "pop", "--quiet"]);
    let before = head(&repo);

    for (resolved, older_git) in [(true, false), (true, true), (false, false)] {
        assert!(!merge_or_rebase(&repo, "merge").ok);
        write(&repo, "notes.txt", "mine\n");
        if resolved {
            app.resolve(&repo, &files, Some(Side::Theirs)).unwrap();
            // The user stages everything before giving up.
            git(&repo, &["add", "--all"]);
        } else {
            // Git has left this file as it was.
            write(&repo, "binary", "\0both");
            git(&repo, &["add", "other.txt", "notes.txt"]);
        }
        if older_git {
            fs::remove_file(repo.join(".git/AUTO_MERGE")).unwrap();
        }
        assert_works(&resume(&repo, Resume::Abort));
        assert_eq!((head(&repo), operation(&repo)), (before.clone(), None));
        assert_eq!(content(&repo, "other.txt"), "mine\n");
        assert_eq!(content(&repo, "notes.txt"), "mine\n");
        // Nothing of the merge is left.
        let changes = git(&repo, &["status", "--porcelain"]);
        assert_eq!(changes, "M other.txt\n?? notes.txt");
    }
}

#[test]
fn giving_up_a_merge_does_not_throw_away_later_changes_unasked() {
    let (_dir, repo) = conflicting();
    assert!(!merge_or_rebase(&repo, "merge").ok);
    write(&repo, "second.txt", "mine\n");
    let result = resume(&repo, Resume::Abort);
    assert_fails(&result, &["second.txt", "沒有放棄"]);
    assert_eq!(content(&repo, "second.txt"), "mine\n");
}

#[test]
fn changes_that_no_longer_fit_at_the_end_are_in_the_stash() {
    let resolved = strings(&["base.txt"]);
    let app = Git::new("");
    // While resolving a conflict, the user changes the file that has been put aside, as a part of
    // the commit.
    let (_dir, repo) = conflicting();
    git(&repo, &["switch", "--quiet", "feature"]);
    write(&repo, "other.txt", "mine\n");
    assert!(!app.rebase(&repo, "feature", MAIN).ok);
    write(&repo, "other.txt", "resolved\n");
    write(&repo, "base.txt", "resolved\n");
    app.resolve(&repo, &resolved, None).unwrap();
    git(&repo, &["add", "other.txt"]);
    // For git, this is a success.
    let result = resume(&repo, Resume::Continue);
    assert_stops(
        &result,
        &["git 已經做完", "有衝突", "再到「Stash」分頁刪除"],
    );
    assert_eq!(current(&repo), "feature");
    assert!(content(&repo, "other.txt").contains("<<<<<<<"));
    assert_eq!(git(&repo, &["show", "stash@{0}:other.txt"]), "mine");

    // This time, the later change is not part of the commit. Only a merge allows that.
    let (_dir, repo) = conflicting();
    write(&repo, "other.txt", "mine\n");
    stops(&repo, &["merge", "--autostash", "feature"]);
    assert!(operation(&repo).unwrap().stashed);
    write(&repo, "other.txt", "later\n");
    app.resolve(&repo, &resolved, Some(Side::Ours)).unwrap();
    let result = resume(&repo, Resume::Continue);
    assert_stops(
        &result,
        &["git 已經做完", "沒有放回", "再到「Stash」分頁放回來"],
    );
    assert_eq!(operation(&repo), None);
    assert_eq!(content(&repo, "other.txt"), "later\n");
    assert_eq!(git(&repo, &["show", "stash@{0}:other.txt"]), "mine");
}

/// Git refuses to bring anything back beside a file that always looks changed to it. The app does
/// not, unless that would replace something else.
#[cfg(windows)]
#[test]
fn only_what_still_fits_comes_back_from_the_stash() {
    let cases = [
        "fits",
        "staged",
        "merged",
        "merged, only staged",
        "merged, dropped",
        "replaced",
    ];
    for_all(cases, |case| {
        let (dir, repo) = conflicting();
        commit_file(&repo, "crlf.txt", "one\r\n");
        if case.starts_with("merged") {
            git(&repo, &["switch", "--quiet", "feature"]);
            commit_file(&repo, "other.txt", "feature\n");
            git(&repo, &["switch", "--quiet", "main"]);
        }
        if case == "merged, dropped" {
            // With this, there is no conflict, but the change is left out.
            git(&repo, &["config", "merge.ours.driver", "true"]);
            write(&repo, ".git/info/attributes", "other.txt merge=ours\n");
        }
        expect_lf(&repo);
        write(&repo, "crlf.txt", "mine\r\n");
        write(&repo, "other.txt", "mine\n");
        if case.ends_with("staged") {
            git(&repo, &["add", "other.txt"]);
        }
        if case == "merged, only staged" {
            // Then only the version that is staged has a conflict.
            git(&repo, &["restore", "--source=HEAD", "other.txt"]);
        }
        stops(&repo, &["merge", "--autostash", "feature"]);
        let file = strings(&["base.txt"]);
        let mut app = Git::new("");
        app.resolve(&repo, &file, Some(Side::Ours)).unwrap();
        // This is what git has left there. With a new date, it looks changed.
        write(&repo, "crlf.txt", "one\r\n");
        assert!(git(&repo, &["status", "--porcelain"]).contains("M crlf.txt"));
        if case == "replaced" {
            // A folder takes the place of the file, after the app has made sure that there is none.
            let lines = "del \"%~2\\other.txt\"\r\n\
                         mkdir \"%~2\\other.txt\"\r\n\
                         echo mine> \"%~2\\other.txt\\new.txt\"";
            app = scripted_git(dir.path(), " merge --continue", lines);
        }

        let result = app.resume(&repo, &operation(&repo).unwrap(), Resume::Continue);
        assert_eq!(operation(&repo), None);
        let in_stash = match case {
            "fits" | "staged" => {
                assert_works(&result);
                assert_eq!(content(&repo, "other.txt"), "mine\n");
                assert_eq!(content(&repo, "crlf.txt").trim_end(), "mine");
                let staged = git(&repo, &["diff", "--cached", "--name-only"]);
                assert_eq!(staged == "other.txt", case == "staged");
                ""
            }
            _ => {
                assert_stops(
                    &result,
                    &["git 已經做完", "沒有放回", "再到「Stash」分頁放回來"],
                );
                "mine"
            }
        };
        match case {
            "fits" | "staged" => {}
            "replaced" => assert_eq!(content(&repo, "other.txt/new.txt"), "mine\r\n"),
            _ => assert_eq!(content(&repo, "other.txt"), "feature\n"),
        }
        let stashes = git(&repo, &["stash", "list"]);
        assert_eq!(stashes.is_empty(), in_stash.is_empty(), "{case}: {stashes}");
        if !stashes.is_empty() {
            let version = match case {
                "merged, only staged" => "stash@{0}^2:other.txt",
                _ => "stash@{0}:other.txt",
            };
            assert_eq!(git(&repo, &["show", version]), in_stash);
        }
    });
}

#[cfg(windows)]
#[test]
fn nothing_comes_back_from_the_stash_through_a_junction() {
    let (dir, repo) = conflicting();
    commit_file(&repo, "docs/a.txt", "one\n");
    commit_file(&repo, "crlf.txt", "one\r\n");
    expect_lf(&repo);
    write(&repo, "crlf.txt", "mine\r\n");
    write(&repo, "docs/a.txt", "mine\n");
    stops(&repo, &["merge", "--autostash", "feature"]);
    let app = Git::new("");
    let file = strings(&["base.txt"]);
    app.resolve(&repo, &file, Some(Side::Ours)).unwrap();
    // As in the test above, git refuses to bring anything back.
    write(&repo, "crlf.txt", "one\r\n");
    // The folder now leads to another copy of the same files.
    let outside = dir.path().join("outside");
    write(&outside, "a.txt", "one\n");
    fs::remove_dir_all(repo.join("docs")).unwrap();
    link_folder(&repo.join("docs"), &outside);
    let result = resume(&repo, Resume::Continue);
    assert_fails(&result, &["- docs", "沒有執行"]);

    // This time, that happens after the app has made sure that it is not so.
    fs::remove_dir(repo.join("docs")).unwrap();
    write(&repo, "docs/a.txt", "one\n");
    let lines = "rmdir /s /q \"%~2\\docs\"\r\n\
                 mklink /j \"%~2\\docs\" \"%~dp0outside\" > nul";
    let app = scripted_git(dir.path(), " merge --continue", lines);
    let result = app.resume(&repo, &operation(&repo).unwrap(), Resume::Continue);
    assert_stops(
        &result,
        &["git 已經做完", "沒有放回", "再到「Stash」分頁放回來"],
    );
    assert_eq!(content(&outside, "a.txt"), "one\n");
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 1);
    assert!(fs::read_link(repo.join("docs")).is_ok());
    assert_eq!(git(&repo, &["show", "stash@{0}:docs/a.txt"]), "mine");
}

/// Both sides have given the file another name. For git, the old name has a conflict as well, and
/// whatever is there belongs to that.
#[test]
fn a_private_file_at_the_old_name_is_safe() {
    let (_dir, repo) = repository();
    commit_file(&repo, "cfg", "one\n");
    let rename = |new: &str| {
        git(&repo, &["mv", "cfg", new]);
        git(&repo, &["commit", "--quiet", "-m", "rename"]);
    };
    git(&repo, &["switch", "--quiet", "--create", "feature"]);
    rename("theirs.cfg");
    git(&repo, &["switch", "--quiet", "main"]);
    rename("ours.cfg");
    ignore(&repo, "cfg");
    write(&repo, "cfg", "mine\n");
    for name in ["merge", "rebase"] {
        let result = merge_or_rebase(&repo, name);
        assert_fails(&result, &["- cfg\n", "沒有執行"]);
        assert_eq!(operation(&repo), None);
    }

    // In a terminal, git starts nevertheless.
    stops(&repo, &["merge", "feature"]);
    assert_fails(&resume(&repo, Resume::Abort), &["- cfg\n", "沒有執行"]);
    let app = Git::new("");
    let names = strings(&["cfg", "ours.cfg", "theirs.cfg"]);
    for side in [None, Some(Side::Ours), Some(Side::Theirs)] {
        let error = app.resolve(&repo, &names, side).unwrap_err();
        assert!(error.contains("- cfg\n"), "{error}");
    }
    assert_eq!(content(&repo, "cfg"), "mine\n");
    fs::remove_file(repo.join("cfg")).unwrap();
    app.resolve(&repo, &names, Some(Side::Ours)).unwrap();
    assert_works(&resume(&repo, Resume::Continue));
    let files = git(&repo, &["ls-files"]);
    assert_eq!(files, "base.txt\nother.txt\nours.cfg");
}

/// The user has replaced a link that is committed by a junction to a folder somewhere else.
#[cfg(windows)]
#[test]
fn files_behind_a_junction_in_the_place_of_a_link_are_safe() {
    let (dir, repo) = repository();
    let outside = dir.path().join("outside");
    write(&outside, "a.txt", "mine\n");
    commit_link(&repo, "link", "base");
    commit_link(&repo, "other link", "base");
    git(&repo, &["switch", "--quiet", "--create", "feature"]);
    commit_link(&repo, "link", "feature");
    git(&repo, &["switch", "--quiet", "main"]);
    commit_link(&repo, "link", "main");
    let app = Git::new("");
    let links = ["link", "other link"];
    for name in ["merge", "rebase"] {
        assert_stops(&merge_or_rebase(&repo, name), &["「繼續」"]);
        for link in links {
            fs::remove_file(repo.join(link)).unwrap();
            link_folder(&repo.join(link), &outside);
        }
        for side in [Side::Ours, Side::Theirs] {
            let error = app.resolve(&repo, &strings(&["link"]), Some(side));
            assert!(error.unwrap_err().contains("- link\n"));
        }
        if name == "rebase" {
            for how in [Resume::Skip, Resume::Abort] {
                let result = resume(&repo, how);
                assert_fails(&result, &["- link\n- other link\n", "沒有執行"]);
            }
        }
        for link in links {
            fs::remove_dir(repo.join(link)).unwrap();
            git(&repo, &["checkout", "--ours", link]);
        }
        assert_works(&resume(&repo, Resume::Abort));
        assert_eq!(content(&outside, "a.txt"), "mine\n");
    }
}

/// Git crosses a commit off its list before it applies it. When it fails on the way, it would go on
/// without that commit.
#[test]
fn a_commit_that_could_not_be_applied_is_not_forgotten() {
    let (_dir, repo) = repository();
    let set_filter = |command: &str| git(&repo, &["config", "filter.big.smudge", command]);
    set_filter("cat");
    git(&repo, &["config", "filter.big.clean", "cat"]);
    git(&repo, &["config", "filter.big.required", "true"]);
    write(&repo, ".git/info/attributes", "*.bin filter=big\n");
    let files = [
        ("base.txt", "feature\n"),
        ("b.bin", "broken\n"),
        ("b.bin", "x\n"),
    ];
    branch_with(&repo, "feature", &files);
    branch_with(&repo, "conflict", &[("base.txt", "main\n")]);
    commit_file(&repo, "main.txt", "x");
    git(&repo, &["switch", "--quiet", "feature"]);
    write(&repo, "other.txt", "mine\n");
    let before = head(&repo);
    let assert_unchanged = || {
        assert_eq!((head(&repo), operation(&repo)), (before.clone(), None));
        assert_eq!(git(&repo, &["status", "--porcelain"]), "M other.txt");
        assert_eq!(content(&repo, "other.txt"), "mine\n");
        assert_eq!(git(&repo, &["stash", "list"]), "");
    };
    let app = Git::new("");
    // Fails for only one of the versions.
    let picky = "grep -v broken";
    set_filter(picky);
    let result = app.rebase(&repo, "feature", MAIN);
    assert_fails(&result, &["smudge filter big failed"]);
    assert!(!result.output.contains("「放棄」"), "{}", result.output);
    assert_unchanged();

    // The way back needs the filter as well.
    set_filter("false");
    let result = app.rebase(&repo, "feature", MAIN);
    let expected = ["中途失敗", "「放棄」", "smudge filter big failed"];
    assert_fails(&result, &expected);
    set_filter(picky);
    assert_works(&resume(&repo, Resume::Abort));
    assert_unchanged();

    // When the user has already resolved conflicts, only the user gives up.
    let result = app.rebase(&repo, "feature", "refs/heads/conflict");
    assert_stops(&result, &["「繼續」"]);
    let file = strings(&["base.txt"]);
    app.resolve(&repo, &file, Some(Side::Theirs)).unwrap();
    let result = resume(&repo, Resume::Continue);
    assert_fails(&result, &expected);
    assert!(!result.output.contains("「繼續」"), "{}", result.output);
    let assert_only_abort_works = || {
        let stopped = operation(&repo).unwrap();
        assert_eq!((stopped.can_continue, stopped.can_skip), (false, false));
        assert_eq!(stopped.subject.as_deref(), Some("b.bin"));
        set_filter("cat");
        let place = head(&repo);
        assert_fails(&resume(&repo, Resume::Continue), &["中途失敗", "「放棄」"]);
        assert_eq!((head(&repo), operation(&repo)), (place, Some(stopped)));
        assert_works(&resume(&repo, Resume::Abort));
        assert_unchanged();
    };
    assert_only_abort_works();

    // In a terminal, a commit can also become a part of the one before.
    set_filter(picky);
    git(&repo, &["config", "rebase.autoStash", "true"]);
    rebase_interactively(&repo, "2s/pick/fixup/");
    assert_only_abort_works();
}

/// Git has changed the files, but could not commit that, as when nobody has confirmed the signature.
/// In a terminal, it does not go on then, even when nothing is in the way anymore.
#[cfg(windows)]
#[test]
fn a_rebase_makes_up_for_a_commit_that_could_not_be_made() {
    let cases = [
        (Resume::Abort, "second", false),
        (Resume::Continue, "second", false),
        (Resume::Continue, "second", true),
        (Resume::Continue, "empty", false),
    ];
    for_all(cases, |(how, commit, is_newer)| {
        let (_dir, repo) = conflicting();
        if is_newer {
            use_newer_format(&repo);
        }
        git(&repo, &["switch", "--quiet", "--create", "other", "main~"]);
        commit_file(&repo, "new.txt", "x");
        git(&repo, &["switch", "--quiet", "feature"]);
        let someone = [
            "--author=Someone <someone@example.com>",
            "--date=2001-02-03T04:05:06Z",
        ];
        let message = ["--cleanup=verbatim", "-m", "second\n\n#2 is fixed\n"];
        let amend = [&["commit", "--quiet", "--amend"], &someone[..], &message].concat();
        git(&repo, &amend);
        git(
            &repo,
            &["commit", "--quiet", "--allow-empty", "-m", "empty"],
        );
        commit_file(&repo, "third.txt", "x");
        write(&repo, "other.txt", "mine\n");
        let before = head(&repo);
        let log = || git(&repo, &["log", "--format=%an %ad%n%B", "other..feature"]);
        let commits = log();

        // As in a rebase, these do not matter.
        for name in ["pre-commit", "commit-msg"] {
            write(&repo, &format!(".git/hooks/{name}"), "#!/bin/sh\nexit 1\n");
        }
        let hook = ".git/hooks/prepare-commit-msg";
        let lines = format!("#!/bin/sh\n! grep -q {commit} \"$1\"\n");
        write(&repo, hook, &lines);
        let result = Git::new("").rebase(&repo, "feature", "refs/heads/other");
        assert_stops(&result, &["hook failed", "如果是別的問題", "「繼續」"]);
        let stopped = operation(&repo).unwrap();
        assert_eq!((stopped.can_continue, stopped.can_skip), (true, false));
        assert_fails(&resume(&repo, Resume::Continue), &["「繼續」", "「放棄」"]);
        let still = operation(&repo).unwrap();
        assert_eq!((still.can_continue, still.can_skip), (true, false));

        if how == Resume::Continue {
            fs::remove_file(repo.join(hook)).unwrap();
        }
        assert_works(&resume(&repo, how));
        assert_eq!((current(&repo), operation(&repo)), ("feature".into(), None));
        assert_eq!(repo.join("new.txt").exists(), how == Resume::Continue);
        assert_eq!(head(&repo) == before, how == Resume::Abort);
        assert_eq!(log(), commits);
        assert_eq!(git(&repo, &["status", "--porcelain"]), "M other.txt");
        assert_eq!(content(&repo, "other.txt"), "mine\n");
    });
}

/// The user has started a rebase that signs all commits, and has not confirmed the first signature.
#[cfg(windows)]
#[test]
fn a_commit_that_is_made_later_is_signed_as_well() {
    let (_dir, repo) = conflicting();
    git(&repo, &["switch", "--quiet", "--create", "other", "main~"]);
    commit_file(&repo, "new.txt", "x");
    git(&repo, &["switch", "--quiet", "feature"]);
    let program = "#!/bin/sh\n\
                   [ -e .git/confirmed ] || exit 1\n\
                   echo '[GNUPG:] SIG_CREATED ' >&2\n\
                   echo '-----BEGIN PGP SIGNATURE-----'\n";
    write(&repo, ".git/sign", program);
    git(&repo, &["config", "gpg.program", ".git/sign"]);
    stops(&repo, &["rebase", "--gpg-sign", "other"]);
    let result = resume(&repo, Resume::Continue);
    assert_fails(&result, &["還是沒辦法建立", "gpg failed to sign"]);
    write(&repo, ".git/confirmed", "");
    assert_works(&resume(&repo, Resume::Continue));
    for commit in ["feature", "feature~"] {
        let commit = git(&repo, &["cat-file", "commit", commit]);
        assert!(commit.contains("\ngpgsig "), "{commit}");
    }
}

/// All commits are there, and git could only not move the branch to them.
#[test]
fn a_rebase_that_has_only_failed_at_its_end_can_go_on() {
    let (_dir, repo) = conflicting();
    git(&repo, &["switch", "--quiet", "feature"]);
    assert!(!Git::new("").rebase(&repo, "feature", MAIN).ok);
    write(&repo, "base.txt", "both\n");
    let file = strings(&["base.txt"]);
    Git::new("").resolve(&repo, &file, None).unwrap();
    // As a git that has been killed leaves it there.
    let lock = ".git/refs/heads/feature.lock";
    write(&repo, lock, "");
    let result = resume(&repo, Resume::Continue);
    assert_stops(&result, &["feature.lock", "「繼續」"]);
    let stopped = operation(&repo).unwrap();
    assert_eq!((stopped.can_continue, stopped.can_skip), (true, false));
    fs::remove_file(repo.join(lock)).unwrap();
    assert_works(&resume(&repo, Resume::Continue));
    assert_eq!((current(&repo), operation(&repo)), ("feature".into(), None));
    assert_eq!(content(&repo, "base.txt"), "both\n");
}

/// Git puts a step back on its list when something is in the way. Then nothing is forgotten.
#[test]
fn a_step_that_has_been_put_back_can_go_on() {
    let (_dir, repo) = repository();
    branch_with(&repo, "feature", &[("a.txt", "x"), ("b.txt", "x")]);
    commit_file(&repo, "main.txt", "x");
    git(&repo, &["switch", "--quiet", "feature"]);
    for (first, second) in [("break", "exec false"), ("exec false", "break")] {
        let before = head(&repo);
        rebase_interactively(&repo, &format!("1a{first}\\n{second}"));
        assert!(operation(&repo).unwrap().can_continue);
        // From now on, git writes only the first letters of all commands.
        let editor = ["-c", "sequence.editor=true"];
        let short = ["-c", "rebase.abbreviateCommands=true"];
        let edit = ["rebase", "--edit-todo"];
        git(&repo, &[&editor[..], &short, &edit].concat());
        match second {
            "break" => drop(git(&repo, &["rebase", "--continue"])),
            _ => stops(&repo, &["rebase", "--continue"]),
        }
        assert!(operation(&repo).unwrap().can_continue);
        let reached = content(&repo, ".git/rebase-merge/done");
        let reached = reached.lines().last().unwrap();
        assert!(["b", "x false"].contains(&reached), "{reached}");

        write(&repo, "b.txt", "mine\n");
        stops(&repo, &["rebase", "--continue"]);
        let stopped = operation(&repo).unwrap();
        assert_eq!((stopped.can_continue, stopped.can_skip), (true, false));
        assert_fails(&resume(&repo, Resume::Continue), &["- b.txt", "沒有執行"]);
        fs::remove_file(repo.join("b.txt")).unwrap();
        // The user makes it stop before that step.
        let editor = ["-c", "sequence.editor=sed -i 1ibreak"];
        git(&repo, &[&editor[..], &edit].concat());
        for _ in 0..2 {
            assert!(operation(&repo).unwrap().can_continue);
            assert_works(&resume(&repo, Resume::Continue));
        }
        assert_eq!(operation(&repo), None);
        assert_eq!(content(&repo, "b.txt"), "x");
        git(&repo, &["reset", "--quiet", "--hard", &before]);
    }
}

#[test]
fn a_step_that_is_tried_again_can_have_conflicts() {
    let (_dir, repo) = repository();
    git(&repo, &["switch", "--quiet", "--create", "feature"]);
    commit_file(&repo, "a.txt", "x");
    write(&repo, "b.txt", "x");
    commit_file(&repo, "base.txt", "feature\n");
    git(&repo, &["switch", "--quiet", "main"]);
    commit_file(&repo, "base.txt", "main\n");
    git(&repo, &["switch", "--quiet", "feature"]);
    rebase_interactively(&repo, "1abreak");
    write(&repo, "b.txt", "mine\n");
    stops(&repo, &["rebase", "--continue"]);
    let left = |progress: Option<(u32, u32)>| progress.map(|(step, all)| all - step);
    let before = operation(&repo).unwrap().progress;

    fs::remove_file(repo.join("b.txt")).unwrap();
    assert_stops(&resume(&repo, Resume::Continue), &["「變更」分頁解決"]);
    let after = operation(&repo).unwrap().progress;
    assert_ne!(after, before);
    assert_eq!(left(after), left(before));
    assert!(content(&repo, "base.txt").contains("<<<<<<<"));
}

/// The user wants to look at the result before the rebase ends. Then nothing is left on git's list.
#[test]
fn a_rebase_that_stops_after_its_last_commit_can_go_on() {
    let (_dir, repo) = repository();
    branch_with(&repo, "feature", &[("feature.txt", "x")]);
    commit_file(&repo, "main.txt", "x");
    git(&repo, &["switch", "--quiet", "feature"]);
    let before = head(&repo);
    for (is_short, step) in [("false", "break"), ("true", "b")] {
        // It also stops at the start. When git writes its list again there, the user's settings can
        // make all commands shorter.
        rebase_interactively(&repo, "1ibreak\n$abreak");
        let settings = format!("rebase.abbreviateCommands={is_short}");
        let edit = ["-c", "sequence.editor=true", "rebase", "--edit-todo"];
        git(&repo, &[&["-c", &settings][..], &edit].concat());
        assert_works(&resume(&repo, Resume::Continue));
        assert!(repo.join("main.txt").exists() && repo.join("feature.txt").exists());
        assert_eq!(content(&repo, ".git/rebase-merge/git-rebase-todo"), "");
        let done = content(&repo, ".git/rebase-merge/done");
        assert_eq!(done.lines().last(), Some(step));

        let stopped = operation(&repo).unwrap();
        assert_eq!((stopped.can_continue, stopped.can_skip), (true, false));
        assert_works(&resume(&repo, Resume::Continue));
        assert_eq!((current(&repo), operation(&repo)), ("feature".into(), None));
        git(&repo, &["reset", "--quiet", "--hard", &before]);
    }
}

/// The user has stopped a rebase to take a file out of a commit, and keeps the file.
#[test]
fn a_file_that_is_no_longer_part_of_a_commit_stays() {
    let (_dir, repo) = repository();
    git(&repo, &["switch", "--quiet", "--create", "feature"]);
    write(&repo, "local.cfg", "mine\n");
    commit_file(&repo, "first.txt", "x");
    commit_file(&repo, "second.txt", "x");
    git(&repo, &["switch", "--quiet", "main"]);
    commit_file(&repo, "main.txt", "x");
    git(&repo, &["switch", "--quiet", "feature"]);
    rebase_interactively(&repo, "1s/pick/edit/");
    git(&repo, &["rm", "--quiet", "--cached", "local.cfg"]);
    git(&repo, &["commit", "--quiet", "--amend", "--no-edit"]);
    ignore(&repo, "local.cfg");
    assert_works(&resume(&repo, Resume::Continue));
    assert_eq!(current(&repo), "feature");
    assert!(repo.join("second.txt").exists());
    assert_eq!(content(&repo, "local.cfg"), "mine\n");
}

/// In a terminal, the user can have told git to make merges again, or to combine changes in another
/// way. Then it can write files that nobody knows about beforehand.
#[test]
fn some_rebases_only_go_on_in_a_terminal() {
    let app = Git::new("");
    let kinds = [
        "--rebase-merges",
        "--strategy=resolve",
        "--strategy-option=patience",
        // The user has added a step to the list, before the first one or after it. Depending on the
        // settings, git writes only the first letter.
        "1imerge side",
        "1amerge side",
        "1am side",
        "1areset side",
        "1at side",
    ];
    for_all(kinds, |kind| {
        let (_dir, repo) = conflicting();
        git(&repo, &["switch", "--quiet", "feature"]);
        branch_with(&repo, "side", &[("side.txt", "x")]);
        git(&repo, &["merge", "--quiet", "--no-ff", "--no-edit", "side"]);
        let before = head(&repo);
        if kind.starts_with("--") {
            stops(&repo, &["rebase", kind, "main"]);
        } else {
            rebase_interactively(&repo, kind);
            let step = &kind[2..];
            let is_short = (step.find(' ') == Some(1)).to_string();
            git(&repo, &["config", "rebase.abbreviateCommands", &is_short]);
            git(&repo, &["config", "sequence.editor", "true"]);
            git(&repo, &["rebase", "--edit-todo"]);
            let list = |name| content(&repo, &format!(".git/rebase-merge/{name}"));
            let steps = list("done") + &list("git-rebase-todo");
            assert!(steps.lines().any(|line| line == step), "{steps}");
        }
        for how in [Resume::Skip, Resume::Continue] {
            if how == Resume::Continue {
                let file = strings(&["base.txt"]);
                app.resolve(&repo, &file, Some(Side::Theirs)).unwrap();
            }
            let stopped = (head(&repo), operation(&repo));
            let result = resume(&repo, how);
            assert_fails(&result, &["沒有執行", "git rebase --continue"]);
            assert_eq!((head(&repo), operation(&repo)), stopped);
        }
        assert_works(&resume(&repo, Resume::Abort));
        assert_eq!((head(&repo), operation(&repo)), (before, None));
    });
}

/// A rebase that was started in a terminal can have other steps than the own commits of the branch.
#[test]
fn no_step_of_a_rebase_overwrites_ignored_files() {
    let app = Git::new("");
    let steps = ["pick", "p", "edit", "e", "fixup", "fixup -C", "f", ""];
    for_all(steps, |step| {
        let (_dir, repo) = repository();
        if step == "pick" {
            // The first commit of another history. With this setting, git does not list its files.
            git(&repo, &["config", "log.showRoot", "false"]);
            git(&repo, &["switch", "--quiet", "--orphan", "side"]);
            commit_file(&repo, "local.cfg", "side\n");
            git(&repo, &["switch", "--quiet", "main"]);
        } else {
            branch_with(&repo, "side", &[("local.cfg", "side\n")]);
        }
        branch_with(&repo, "feature", &[("base.txt", "feature\n")]);
        commit_file(&repo, "base.txt", "main\n");
        git(&repo, &["switch", "--quiet", "feature"]);
        match step {
            // This way to rebase has no list of steps.
            "" => {
                git(&repo, &["cherry-pick", "side"]);
                stops(&repo, &["rebase", "--apply", "main"]);
            }
            // The user has added a commit of another branch to the list.
            command => {
                let foreign = git(&repo, &["rev-parse", "side"]);
                rebase_interactively(&repo, &format!("1a{command} {foreign}"));
                let is_short = (command.len() == 1).to_string();
                git(&repo, &["config", "rebase.abbreviateCommands", &is_short]);
                git(&repo, &["config", "sequence.editor", "true"]);
                git(&repo, &["rebase", "--edit-todo"]);
            }
        }
        let list = repo.join(".git/rebase-merge/git-rebase-todo");
        let list = fs::read_to_string(list).unwrap_or_default();
        let is_next = step.is_empty() || list.starts_with(&format!("{step} "));
        assert!(is_next, "{list}");

        ignore(&repo, "local.cfg");
        write(&repo, "local.cfg", "mine\n");
        for how in [Resume::Skip, Resume::Continue] {
            if how == Resume::Continue {
                let file = strings(&["base.txt"]);
                app.resolve(&repo, &file, Some(Side::Theirs)).unwrap();
            }
            assert_fails(&resume(&repo, how), &["- local.cfg", "沒有執行"]);
            assert_eq!(content(&repo, "local.cfg"), "mine\n");
        }
        fs::remove_file(repo.join("local.cfg")).unwrap();
        assert_works(&resume(&repo, Resume::Continue));
        assert_eq!(content(&repo, "local.cfg"), "side\n");
    });
}

/// At the end, git brings back what it has put aside, wherever that has been.
#[test]
fn what_was_put_aside_overwrites_no_ignored_files() {
    let app = Git::new("");
    for_all(["merge", "rebase"], |name| {
        // The other branch no longer tracks the file.
        let (_dir, repo) = repository();
        commit_file(&repo, "local.cfg", "one\n");
        branch_with(&repo, "feature", &[("base.txt", "feature\n")]);
        git(&repo, &["rm", "--quiet", "local.cfg"]);
        commit_file(&repo, "base.txt", "main\n");
        git(&repo, &["switch", "--quiet", "feature"]);
        write(&repo, "local.cfg", "old\n");
        stops(&repo, &[name, "--autostash", "main"]);
        assert!(!repo.join("local.cfg").exists());
        ignore(&repo, "local.cfg");
        write(&repo, "local.cfg", "mine\n");

        let mut ways = vec![Resume::Abort, Resume::Continue];
        if name == "rebase" {
            ways.push(Resume::Skip);
        }
        for how in ways {
            if how == Resume::Continue {
                let file = strings(&["base.txt"]);
                app.resolve(&repo, &file, Some(Side::Theirs)).unwrap();
            }
            assert_fails(&resume(&repo, how), &["- local.cfg", "沒有執行"]);
            assert!(operation(&repo).unwrap().stashed);
            assert_eq!(content(&repo, "local.cfg"), "mine\n");
        }
    });
}

/// Elsewhere, git would call it a success to go on, although the branch stays where it was, or
/// another one gets its commits.
#[test]
fn a_rebase_only_goes_on_where_it_has_stopped() {
    // The user is still editing the list of steps in a terminal.
    let (dir, repo) = conflicting();
    let before = git(&repo, &["rev-parse", "feature"]);
    for place in ["--detach", "--no-guess"] {
        git(&repo, &["switch", "--quiet", place, "feature"]);
        let branch = current(&repo);
        let copy = dir.path().join("rebase-merge");
        let editor = format!("cp -r .git/rebase-merge '{}'; false #", copy.display());
        let mut rebase = Command::new("git");
        rebase.env("GIT_SEQUENCE_EDITOR", editor.replace('\\', "/"));
        rebase.arg("-C").arg(&repo);
        rebase.args(["rebase", "--interactive", "main"]);
        assert!(!rebase.output().unwrap().status.success());
        fs::rename(&copy, repo.join(".git/rebase-merge")).unwrap();

        let stopped = operation(&repo).unwrap();
        assert_eq!((stopped.progress, stopped.can_skip), (None, false));
        assert!(!stopped.can_continue);
        let result = resume(&repo, Resume::Continue);
        assert_fails(&result, &["還在終端機裡", "請按「放棄」"]);
        assert_works(&resume(&repo, Resume::Abort));
        assert_eq!((head(&repo), current(&repo)), (before.clone(), branch));
        assert_eq!(operation(&repo), None);
    }

    // The user has left the commit at which it has stopped. `git switch` does not allow that.
    assert!(!Git::new("").rebase(&repo, "feature", MAIN).ok);
    git(&repo, &["checkout", "--quiet", "--force", "main"]);
    let main = head(&repo);
    for how in [Resume::Continue, Resume::Skip] {
        assert_fails(&resume(&repo, how), &["「main」", "請按「放棄」"]);
        assert_eq!((head(&repo), current(&repo)), (main.clone(), "main".into()));
    }
    assert_works(&resume(&repo, Resume::Abort));
    assert_eq!((head(&repo), current(&repo)), (before, "feature".into()));
}

/// Neither can git go to the other branch, nor back.
#[cfg(windows)]
#[test]
fn a_rebase_that_cannot_go_back_can_only_be_given_up() {
    let (dir, repo) = repository();
    branch_with(&repo, "feature", &[("b.bin", "x")]);
    commit_file(&repo, "main.txt", "x");
    git(&repo, &["config", "filter.broken.smudge", "false"]);
    git(&repo, &["config", "filter.broken.required", "true"]);
    write(&repo, ".git/info/attributes", "*.bin filter=broken\n");
    write(&repo, "other.txt", "mine\n");
    let before = head(&repo);
    let lines = "echo fatal: no luck>&2\r\nexit /b 128";
    let app = scripted_git(dir.path(), " rebase --abort", lines);
    let result = app.rebase(&repo, "main", FEATURE);
    assert_fails(&result, &["中途失敗", "「放棄」", "no luck"]);
    assert!(!result.output.contains("「繼續」"), "{}", result.output);
    let stopped = operation(&repo).unwrap();
    assert_eq!((stopped.progress, stopped.stashed), (None, true));
    assert_fails(&resume(&repo, Resume::Continue), &["中途失敗", "「放棄」"]);

    assert_works(&resume(&repo, Resume::Abort));
    assert_eq!((head(&repo), operation(&repo)), (before, None));
    assert_eq!(git(&repo, &["status", "--porcelain"]), "M other.txt");
    assert_eq!(content(&repo, "other.txt"), "mine\n");
}

/// Git resets only what is staged. The rest would stay without a word.
#[test]
fn nothing_of_a_merge_is_left_when_it_is_given_up() {
    let (_dir, repo) = repository();
    commit_file(&repo, "gone.txt", "one\n");
    git(&repo, &["switch", "--quiet", "--create", "feature"]);
    git(&repo, &["rm", "--quiet", "gone.txt"]);
    write(&repo, "new.txt", "feature\n");
    write(&repo, "changed.txt", "feature\n");
    commit_file(&repo, "base.txt", "feature\n");
    git(&repo, &["switch", "--quiet", "main"]);
    commit_file(&repo, "base.txt", "main\n");
    assert!(!merge_or_rebase(&repo, "merge").ok);
    let files = ["changed.txt", "gone.txt", "new.txt"];
    git(&repo, &[&["restore", "--staged"], &files[..]].concat());
    let result = resume(&repo, Resume::Abort);
    let listed = format!("「放棄」：\n- {}\n如果不需要", files.join("\n- "));
    assert_fails(&result, &[&listed, "暫存", "一起消失", "沒有執行"]);
    git(&repo, &[&["add"], &files[..]].concat());
    assert_works(&resume(&repo, Resume::Abort));
    assert_eq!(git(&repo, &["status", "--porcelain"]), "");

    // When both sides have made the same change, a merge has nothing to do with the file.
    branch_with(&repo, "same", &[("same.txt", "x")]);
    // Within the same second, git would otherwise create the same commit twice.
    commit_file(&repo, "main.txt", "x");
    commit_file(&repo, "same.txt", "x");
    write(&repo, "same.txt", "mine\n");
    git(&repo, &["merge", "--quiet", "--no-commit", "same"]);
    assert_works(&resume(&repo, Resume::Abort));
    assert_eq!(content(&repo, "same.txt"), "mine\n");
    git(&repo, &["restore", "same.txt"]);
}

/// Git keeps no note of what it has written when it merges several branches at once, or in another
/// way than usual. But there can be a note from something before.
#[test]
fn only_the_files_of_the_merge_belong_to_it() {
    let (_dir, repo) = repository();
    branch_with(&repo, "one", &[("one.txt", "x")]);
    branch_with(&repo, "two", &[("two.txt", "x")]);
    commit_file(&repo, "main.txt", "x");
    write(&repo, "base.txt", "mine\n");
    for options in [
        &["one", "two"][..],
        &["-s", "resolve", "one"],
        &["-s", "ours", "one"],
    ] {
        for how in [Resume::Abort, Resume::Continue] {
            if options == ["one", "two"] {
                write(&repo, "one.txt", "x");
                git(&repo, &["add", "one.txt"]);
            }
            git(&repo, &["stash", "--quiet"]);
            git(&repo, &["stash", "pop", "--quiet"]);
            git(
                &repo,
                &["rm", "--quiet", "--force", "--ignore-unmatch", "one.txt"],
            );
            git(
                &repo,
                &[&["merge", "--quiet", "--no-commit"], options].concat(),
            );
            let note = git(&repo, &["diff", "--name-only", "HEAD", "AUTO_MERGE"]);
            assert!(note.starts_with("base.txt"), "{note}");

            assert_works(&resume(&repo, how));
            assert_eq!(git(&repo, &["status", "--porcelain"]), "M base.txt");
            assert_eq!(content(&repo, "base.txt"), "mine\n");
            let parents = git(&repo, &["show", "--no-patch", "--format=%P"]);
            let is_merge = parents.contains(' ');
            assert_eq!(is_merge, how == Resume::Continue, "{options:?}");
        }
        git(&repo, &["reset", "--quiet", "--keep", "HEAD~"]);
    }
}

/// To go on with it, git asks for a message, and there is no editor here.
#[test]
fn a_commit_without_a_message_can_be_skipped() {
    let (_dir, repo) = conflicting();
    git(&repo, &["switch", "--quiet", "--create", "bare", "main~"]);
    write(&repo, "base.txt", "bare\n");
    git(
        &repo,
        &[
            "commit",
            "--quiet",
            "--all",
            "--allow-empty-message",
            "-m",
            "",
        ],
    );
    commit_file(&repo, "last.txt", "x");
    let app = Git::new("");
    assert_stops(&app.rebase(&repo, "bare", MAIN), &["CONFLICT"]);
    let stopped = operation(&repo).unwrap();
    assert!(stopped.can_skip && stopped.subject.is_some());
    let file = strings(&["base.txt"]);
    app.resolve(&repo, &file, Some(Side::Theirs)).unwrap();
    let result = resume(&repo, Resume::Continue);
    assert_fails(&result, &["empty commit message", "「放棄」"]);
    assert_eq!(operation(&repo), Some(stopped));
    assert_works(&resume(&repo, Resume::Skip));
    assert_eq!((current(&repo), operation(&repo)), ("bare".into(), None));
    assert_eq!(content(&repo, "base.txt"), "main\n");
    assert!(repo.join("last.txt").exists());
}

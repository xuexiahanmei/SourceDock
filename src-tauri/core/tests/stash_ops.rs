//! Checks with the real `git` that uncommitted changes can be put aside and come back, and that
//! nothing gets lost on the way.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use common::*;
use sourcedock_core::git::{Git, OpResult, UnstashResult};
use tempfile::TempDir;

/// Everything that could be lost.
#[derive(Debug, PartialEq)]
struct State {
    head: String,
    files: BTreeMap<String, String>,
    index: String,
    stashes: String,
}

fn state(repo: &Path) -> State {
    State {
        head: git(repo, &["rev-parse", "--symbolic-full-name", "HEAD", "HEAD"]),
        files: files(repo),
        index: git(repo, &["ls-files", "--stage", "-v"]),
        stashes: git(repo, &["stash", "list", "--format=%H %gs"]),
    }
}

/// All files with their content. Does not look behind links.
fn files(folder: &Path) -> BTreeMap<String, String> {
    let mut found = BTreeMap::new();
    for entry in fs::read_dir(folder).unwrap().flatten() {
        let name = entry.file_name().into_string().unwrap();
        let kind = entry.file_type().unwrap();
        if kind.is_dir() && name != ".git" {
            let inside = files(&entry.path()).into_iter();
            found.extend(inside.map(|(file, content)| (format!("{name}/{file}"), content)));
        } else if kind.is_symlink() {
            found.insert(name, "a link".to_owned());
        } else if kind.is_file() {
            let content = fs::read(entry.path()).unwrap();
            found.insert(name, String::from_utf8_lossy(&content).into_owned());
        }
    }
    found
}

fn changes(repo: &Path) -> String {
    git(repo, &["status", "--porcelain", "--untracked-files=all"])
}

/// The newest stash.
fn newest(repo: &Path) -> String {
    git(repo, &["rev-parse", "stash@{0}"])
}

/// Puts all changes aside, new files as well.
#[track_caller]
fn put_aside(repo: &Path) -> String {
    assert_works(&Git::new("").stash(repo, "", true));
    newest(repo)
}

/// Brings the newest stash back and deletes it. Fails when there would be conflicts.
#[track_caller]
fn bring_back(repo: &Path) -> OpResult {
    let UnstashResult { result, conflicts } =
        Git::new("").unstash(repo, &newest(repo), false, false);
    assert!(conflicts.is_empty(), "{conflicts:?}");
    result
}

/// Fails unless the operation was refused with these words, without any change.
#[track_caller]
fn assert_refuses(repo: &Path, words: &[&str], run: impl Fn() -> OpResult) {
    let before = state(repo);
    let result = run();
    assert_fails(&result, words);
    assert_fails(&result, &["沒有執行"]);
    assert_eq!(state(repo), before);
}

/// A repository with every kind of uncommitted change.
fn with_all_changes() -> (TempDir, PathBuf) {
    let (dir, repo) = repository();
    change_everything(&repo);
    (dir, repo)
}

fn change_everything(repo: &Path) {
    let lines = "1\n2\n3\n4\n5\n";
    for name in [
        "gone.txt",
        "kept private.cfg",
        "kept.txt",
        "moved.txt",
        "partly.txt",
        "removed.txt",
        "reverted.txt",
        "script.sh",
    ] {
        write(repo, name, &format!("{name}\n{lines}"));
    }
    commit_file(repo, "binary", "\0one");
    let git = |args: &[&str]| git(repo, args);
    let write = |name: &str, content: &str| write(repo, name, content);

    write("base.txt", "mine");
    write("binary", "\0mine");
    fs::remove_file(repo.join("gone.txt")).unwrap();
    // Staged, some of them with other changes since.
    write("other.txt", "mine\n");
    write("partly.txt", &format!("staged\n{lines}"));
    write("reverted.txt", "staged\n");
    write("added.txt", "staged\n");
    git(&[
        "add",
        "--all",
        "--",
        ".",
        ":!base.txt",
        ":!binary",
        ":!gone.txt",
    ]);
    git(&["rm", "--quiet", "removed.txt"]);
    git(&["mv", "moved.txt", "renamed [1].txt"]);
    git(&["update-index", "--chmod=+x", "script.sh"]);
    write("partly.txt", &format!("staged\n{lines}later\n"));
    write("reverted.txt", &format!("reverted.txt\n{lines}"));
    write("added.txt", "later\n");
    // No longer tracked, but still there.
    git(&["rm", "--quiet", "--cached", "kept.txt", "kept private.cfg"]);
    write("kept private.cfg", "mine\n");
    // New.
    write("new.txt", "one\r\ntwo\n");
    write("new folder/中文 [1].txt", "new");
    write(".git/info/exclude", "*.cfg\n");
    write("private.cfg", "mine\n");
}

#[test]
fn changes_go_away_and_come_back_as_they_were() {
    let (_dir, repo) = with_all_changes();
    let app = Git::new("");
    let before = state(&repo);
    for keep in [true, false] {
        put_aside(&repo);
        assert_eq!(changes(&repo), "");
        let left = files(&repo);
        assert_eq!(left["private.cfg"], "mine\n");
        assert_eq!(
            left.len(),
            git(&repo, &["ls-files"]).lines().count() + 1,
            "{left:?}"
        );

        let UnstashResult { result, conflicts } = app.unstash(&repo, &newest(&repo), keep, false);
        assert_works(&result);
        assert!(conflicts.is_empty());
        let after = state(&repo);
        assert_eq!(after.files, before.files);
        assert_eq!(after.index, before.index);
        // The first one has been kept, the second one has not.
        assert_eq!(after.stashes.lines().count(), 1);
    }
}

/// With a file that always looks changed to git, it does not bring back anything itself.
#[test]
fn a_file_and_a_folder_can_change_places() {
    for_all([false, true], |has_crlf| {
        let (_dir, repo) = repository();
        write(&repo, "crlf.txt", "one\r\n");
        write(&repo, "place", "one\n");
        commit_file(&repo, "folder/a.txt", "one\n");
        fs::remove_file(repo.join("place")).unwrap();
        write(&repo, "place/a.txt", "mine\n");
        fs::remove_dir_all(repo.join("folder")).unwrap();
        write(&repo, "folder", "mine\n");
        git(&repo, &["add", "--all"]);
        if has_crlf {
            expect_lf(&repo);
            write(&repo, "crlf.txt", "mine\n");
        }
        let before = state(&repo);
        put_aside(&repo);
        assert_eq!(content(&repo, "place"), "one\n");
        assert_eq!(content(&repo, "folder/a.txt"), "one\n");
        write(&repo, "crlf.txt", "one\r\n");
        assert_works(&bring_back(&repo));
        if !has_crlf {
            write(&repo, "crlf.txt", "one\r\n");
        }
        assert_eq!(state(&repo), before);
    });
}

/// On Windows, both names are the same file. For git, only the letters A to Z have two cases.
#[cfg(windows)]
#[test]
fn a_name_can_change_only_in_case() {
    let cases = ["renamed", "edited", "gone"];
    let cases = cases.map(|then| [(false, then), (true, then)]);
    let old_names = ["Z.txt", "a.txt", "Файл.txt"];
    let new_names = ["z.txt", "A.txt", "файл.txt"];
    for_all(cases.concat(), |(has_crlf, then)| {
        let (_dir, repo) = repository();
        write(&repo, "crlf.txt", "one\r\n");
        for name in old_names {
            commit_file(&repo, name, &format!("{name}\n"));
        }
        for (old, new) in old_names.into_iter().zip(new_names) {
            git(&repo, &["mv", old, "between.txt"]);
            git(&repo, &["mv", "between.txt", new]);
            if then == "edited" {
                write(&repo, new, "mine\n");
            }
        }
        if has_crlf {
            expect_lf(&repo);
            write(&repo, "crlf.txt", "mine\n");
        }
        let mut before = state(&repo);
        if then == "gone" {
            // Git does not note that, so they come back.
            for name in new_names {
                fs::remove_file(repo.join(name)).unwrap();
            }
        }
        put_aside(&repo);
        let mut names = files(&repo);
        for name in ["base.txt", "crlf.txt", "other.txt"] {
            names.remove(name);
        }
        assert_eq!(names.into_keys().collect::<Vec<_>>(), old_names);
        write(&repo, "crlf.txt", "one\r\n");
        assert_works(&bring_back(&repo));
        let mut after = state(&repo);
        for state in [&mut before, &mut after] {
            state.files.remove("crlf.txt");
        }
        assert_eq!(after, before, "{then}");
    });
}

/// Git then lists files that it tracks as new ones. When they are put aside like those, they are
/// deleted.
#[cfg(windows)]
#[test]
fn a_name_in_another_case_on_the_disk_makes_no_new_file() {
    let cases = [
        ("Файл.txt", "файл.txt", "файл.txt"),
        ("Übung", "übung", "übung/a.txt"),
    ];
    let cases = cases.map(|case| [(case, "edited"), (case, "same"), (case, "staged")]);
    for_all(cases.concat(), |((old, new, file), then)| {
        let (_dir, repo) = repository();
        write(&repo, "Übung/b.txt", "b\n");
        write(&repo, "Übung/a.txt", "a\n");
        commit_file(&repo, "Файл.txt", "a\n");
        // The folder keeps the name that it has on the disk.
        let state = |repo: &Path| {
            let state = state(repo);
            let files = state.files.into_iter();
            let files = files.map(|(name, content)| (name.to_lowercase(), content));
            (files.collect::<BTreeMap<_, _>>(), state.index)
        };
        let committed = state(&repo);
        if then == "staged" {
            git(&repo, &["mv", old, "between"]);
            git(&repo, &["mv", "between", new]);
        } else {
            fs::rename(repo.join(old), repo.join("between")).unwrap();
            fs::rename(repo.join("between"), repo.join(new)).unwrap();
            assert!(changes(&repo).contains("?? "));
        }
        if then == "same" {
            assert_refuses(&repo, &["沒有可以收起來的修改"], || {
                Git::new("").stash(&repo, "", true)
            });
        } else {
            write(&repo, file, "mine\n");
        }
        write(&repo, "übung/new.txt", "new\n");
        let before = state(&repo);
        put_aside(&repo);
        assert_eq!(state(&repo), committed, "{file} {then}");
        assert_works(&bring_back(&repo));
        assert_eq!(state(&repo), before, "{file} {then}");
    });
}

/// In this folder, case matters, as in those that Linux programs make. Returns `false` where Windows
/// does not know such folders.
#[cfg(windows)]
fn make_case_matter(folder: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::{AsRawHandle, RawHandle};
    const FILE_WRITE_ATTRIBUTES: u32 = 0x0100;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_CASE_SENSITIVE_INFO: i32 = 23;
    const FILE_CS_FLAG_CASE_SENSITIVE_DIR: u32 = 1;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetFileInformationByHandle(
            file: RawHandle,
            class: i32,
            information: *const u32,
            size: u32,
        ) -> i32;
    }
    fs::create_dir_all(folder).unwrap();
    let mut options = fs::OpenOptions::new();
    let options = options.access_mode(FILE_WRITE_ATTRIBUTES);
    let options = options.custom_flags(FILE_FLAG_BACKUP_SEMANTICS);
    let folder = options.open(folder).unwrap();
    let done = unsafe {
        SetFileInformationByHandle(
            folder.as_raw_handle(),
            FILE_CASE_SENSITIVE_INFO,
            &FILE_CS_FLAG_CASE_SENSITIVE_DIR,
            size_of::<u32>() as u32,
        )
    };
    done != 0
}

/// Two names that differ only in case can still be two files.
#[cfg(windows)]
#[test]
fn a_new_file_beside_one_with_almost_the_same_name_goes_along() {
    let (_dir, repo) = repository();
    if !make_case_matter(&repo.join("docs")) {
        return;
    }
    git(&repo, &["config", "core.ignoreCase", "false"]);
    commit_file(&repo, "docs/readme", "one\n");
    write(&repo, "docs/README", "new\n");
    assert_eq!(changes(&repo), "?? docs/README");
    for case in ["same", "edited", "gone"] {
        match case {
            "edited" => write(&repo, "docs/readme", "mine\n"),
            "gone" => fs::remove_file(repo.join("docs/readme")).unwrap(),
            _ => {}
        }
        let before = state(&repo);
        put_aside(&repo);
        assert_eq!(changes(&repo), "");
        assert_eq!(content(&repo, "docs/readme"), "one\n");
        assert!(!repo.join("docs/README").exists());
        assert_works(&bring_back(&repo));
        assert_eq!(state(&repo), before, "{case}");
    }
}

/// Git has put the file with the old name back, and then fails. It is the one with the new name.
#[cfg(windows)]
#[test]
fn a_file_with_another_name_is_not_deleted() {
    let (dir, repo) = repository();
    git(&repo, &["mv", "base.txt", "Base.txt"]);
    fs::remove_file(repo.join("Base.txt")).unwrap();
    write(&repo, "other.txt", "mine\n");
    let mut before = state(&repo);
    let hold = || hold(&repo, "other.txt");
    let (result, open) = meanwhile(dir.path(), (" reset --hard", 1), hold, |app| {
        app.stash(&repo, "", true)
    });
    drop(open);
    assert_fails(&result, &["修改沒有收起來，已經放回檔案裡"]);
    before.files.insert("base.txt".into(), "one\n".into());
    assert_eq!(state(&repo), before);
}

/// Git does not note that the user has deleted it.
#[test]
fn a_staged_new_file_that_is_gone_comes_back() {
    let (_dir, repo) = repository();
    write(&repo, "new.txt", "staged\n");
    git(&repo, &["add", "new.txt"]);
    fs::remove_file(repo.join("new.txt")).unwrap();
    put_aside(&repo);
    assert_works(&bring_back(&repo));
    assert_eq!(changes(&repo), "A  new.txt");
    assert_eq!(content(&repo, "new.txt"), "staged\n");
}

#[test]
fn new_files_go_along_only_when_wanted() {
    let (_dir, repo) = repository();
    let app = Git::new("");
    write(&repo, "new.txt", "new\n");
    assert_refuses(&repo, &["沒有可以收起來的修改"], || {
        app.stash(&repo, "", false)
    });
    write(&repo, "base.txt", "mine\n");
    assert_works(&app.stash(&repo, "", false));
    assert_eq!(changes(&repo), "?? new.txt");
    put_aside(&repo);
    assert_eq!(changes(&repo), "");
    let objects = || git(&repo, &["count-objects"]);
    let before = objects();
    assert_refuses(&repo, &["沒有可以收起來的修改"], || {
        app.stash(&repo, "", true)
    });
    // Nor has it saved anything.
    assert_eq!(objects(), before);
    assert_works(&bring_back(&repo));
    assert_eq!(changes(&repo), "?? new.txt");
    assert_works(&bring_back(&repo));
    assert_eq!(changes(&repo), "M base.txt\n?? new.txt");
    assert_eq!(app.status(&repo, false).unwrap().stashes, 0);
}

#[test]
fn nothing_is_put_aside_or_brought_back_without_a_commit() {
    let (_dir, repo) = repository();
    write(&repo, "base.txt", "mine\n");
    let stash = put_aside(&repo);
    git(&repo, &["switch", "--quiet", "--orphan", "new"]);
    write(&repo, "new.txt", "new\n");
    let app = Git::new("");
    let words = ["還沒有任何 commit"];
    // There is no newest commit for `state`.
    let before = (files(&repo), changes(&repo));
    assert_fails(&app.stash(&repo, "", true), &words);
    assert_fails(&app.unstash(&repo, &stash, false, false).result, &words);
    assert_eq!((files(&repo), changes(&repo)), before);
    assert_eq!(newest(&repo), stash);
}

/// `git stash` works then as well.
#[test]
fn nobody_needs_a_name_to_put_new_files_aside() {
    let (_dir, repo) = repository();
    git(&repo, &["config", "user.name", ""]);
    write(&repo, "new.txt", "new\n");
    let before = state(&repo);
    put_aside(&repo);
    assert_works(&bring_back(&repo));
    assert_eq!(state(&repo), before);
}

#[test]
fn every_stash_says_what_is_in_it() {
    let (_dir, repo) = with_all_changes();
    let app = Git::new("");
    assert_eq!(app.stashes(&repo).unwrap(), []);
    let message = "-登入: \"第一版\" %H $x";
    assert_works(&app.stash(&repo, message, true));
    let with_all = newest(&repo);
    // Without a branch and a message.
    git(&repo, &["checkout", "--quiet", "--detach"]);
    write(&repo, "base.txt", "mine\n");
    put_aside(&repo);
    // By another program.
    write(&repo, "base.txt", "mine\n");
    let other = git(&repo, &["stash", "create"]);
    git(&repo, &["stash", "store", "--message", "autostash", &other]);

    let stashes = app.stashes(&repo).unwrap();
    let notes = stashes
        .iter()
        .map(|stash| (stash.branch.as_deref(), stash.message.as_str()));
    let expected = [(None, "autostash"), (None, ""), (Some("main"), message)];
    assert!(notes.eq(expected), "{stashes:?}");
    assert_eq!((&stashes[0].id, &stashes[2].id), (&other, &with_all));
    let now = SystemTime::UNIX_EPOCH.elapsed().unwrap().as_secs() as i64;
    for stash in stashes {
        assert!((now - 600..=now).contains(&stash.time), "{stash:?}");
    }
    assert_eq!(app.status(&repo, false).unwrap().stashes, 3);

    let files = app.stash_files(&repo, &with_all).unwrap();
    let (staged, files): (Vec<_>, Vec<_>) = files.iter().partition(|file| file.staged.is_some());
    // These files are as before, but git was to commit something else.
    let staged = staged.iter().map(|file| {
        assert!(file.unstaged.is_none());
        (file.staged.unwrap(), file.path.as_str())
    });
    assert!(staged.eq([('D', "kept.txt"), ('M', "reverted.txt")]));
    let mut files: Vec<_> = files
        .iter()
        .map(|file| {
            let old = file.orig_path.as_deref().unwrap_or_default();
            (file.unstaged.unwrap(), file.path.as_str(), old)
        })
        .collect();
    files.sort_unstable();
    let expected = [
        ('?', "new folder/中文 [1].txt", ""),
        ('?', "new.txt", ""),
        ('A', "added.txt", ""),
        ('D', "gone.txt", ""),
        ('D', "removed.txt", ""),
        ('M', "base.txt", ""),
        ('M', "binary", ""),
        ('M', "kept private.cfg", ""),
        ('M', "other.txt", ""),
        ('M', "partly.txt", ""),
        ('M', "script.sh", ""),
        ('R', "renamed [1].txt", "moved.txt"),
    ];
    assert_eq!(files, expected);
}

/// To reset a file, git deletes the folder that has taken its place, with everything in it. It also
/// deletes the file that has taken the place of a folder, and follows a link to another folder.
#[cfg(windows)]
#[test]
fn nothing_that_has_taken_the_place_of_a_file_is_deleted() {
    let cases = [
        ("ignored files", "- base.txt"),
        ("new files", "- base.txt"),
        ("file", "- docs"),
        ("link", "- docs"),
    ];
    for_all(cases, |(case, place)| {
        let (dir, repo) = repository();
        commit_file(&repo, "docs/a.txt", "one\n");
        write(&repo, "other.txt", "mine\n");
        let outside = dir.path().join("outside");
        write(&outside, "a.txt", "mine\n");
        match case {
            "file" | "link" => fs::remove_dir_all(repo.join("docs")).unwrap(),
            _ => fs::remove_file(repo.join("base.txt")).unwrap(),
        }
        match case {
            "file" => write(&repo, "docs", "mine\n"),
            "link" => link_folder(&repo.join("docs"), &outside),
            _ => write(&repo, "base.txt/mine.txt", "mine\n"),
        }
        if case == "ignored files" {
            ignore(&repo, "base.txt/mine.txt");
        }
        for with_new in [false, true] {
            assert_refuses(&repo, &[place, "沒有受 git 管理"], || {
                Git::new("").stash(&repo, "", with_new)
            });
        }
        assert_eq!(content(&outside, "a.txt"), "mine\n");
    });
}

/// Git would put the files behind it aside, and delete them.
#[cfg(windows)]
#[test]
fn a_new_link_to_a_folder_is_left_alone() {
    let (dir, repo) = repository();
    let outside = dir.path().join("outside");
    write(&outside, "a.txt", "mine\n");
    link_folder(&repo.join("link"), &outside);
    write(&repo, "base.txt", "mine\n");
    let app = Git::new("");
    assert_refuses(&repo, &["- link"], || app.stash(&repo, "", true));
    assert_works(&app.stash(&repo, "", false));
    assert_eq!(content(&repo, "link/a.txt"), "mine\n");
    assert_works(&bring_back(&repo));
    assert_eq!(content(&repo, "base.txt"), "mine\n");
}

#[test]
fn hidden_changes_are_not_reset() {
    let app = Git::new("");
    for_all(["--assume-unchanged", "--skip-worktree"], |flag| {
        let (_dir, repo) = repository();
        write(&repo, "base.txt", "mine\n");
        write(&repo, "other.txt", "mine\n");
        // This one has both files. Neither may be written once git no longer looks at it.
        git(&repo, &["stash", "push", "--quiet"]);
        let stash = newest(&repo);
        git(&repo, &["update-index", flag, "other.txt"]);
        write(&repo, "other.txt", "hidden\n");
        assert_refuses(&repo, &["- other.txt", &flag[2..], "放回來"], || {
            app.unstash(&repo, &stash, false, false).result
        });

        write(&repo, "base.txt", "mine\n");
        match flag {
            "--assume-unchanged" => assert_refuses(&repo, &["- other.txt", &flag[2..]], || {
                app.stash(&repo, "", false)
            }),
            _ => assert_works(&app.stash(&repo, "", false)),
        }
        assert_eq!(content(&repo, "other.txt"), "hidden\n");
    });
}

/// Git would stop halfway, because the file is neither as in the index nor as in the commit.
#[test]
fn hidden_changes_beside_staged_ones_are_noticed() {
    let (_dir, repo) = repository();
    write(&repo, "base.txt", "staged\n");
    git(&repo, &["add", "base.txt"]);
    git(&repo, &["update-index", "--skip-worktree", "base.txt"]);
    write(&repo, "base.txt", "hidden\n");
    assert_refuses(&repo, &["- base.txt", "--no-skip-worktree"], || {
        Git::new("").stash(&repo, "", false)
    });
}

/// With this, the user tells git to leave out most folders of a large repository. Git then takes it
/// for normal that the files are not there, and can have only the names of the folders in its index.
#[test]
fn files_outside_of_a_sparse_checkout_come_back() {
    // When SourceDock writes files to an index that has only the names of folders, git can lose some
    // of them. That depends on their names, and with deletions, git expands the index before.
    let cases = [
        ("--no-sparse-index", true),
        ("--sparse-index", true),
        ("--sparse-index", false),
    ];
    for_all(cases, |(option, has_deletions)| {
        let (_dir, repo) = repository();
        for name in [
            "in/a.txt",
            "out/deep/b.txt",
            "out/deep/gone.txt",
            "out/z.txt",
        ] {
            write(&repo, name, "one\n");
        }
        commit_file(&repo, "out/deep/removed.txt", "one\n");
        for name in ["in/a.txt", "out/deep/b.txt", "out/added.txt", "out/z.txt"] {
            write(&repo, name, "mine\n");
        }
        git(&repo, &["add", "out/deep/b.txt", "out/added.txt"]);
        if has_deletions {
            git(&repo, &["rm", "--quiet", "out/deep/removed.txt"]);
            fs::remove_file(repo.join("out/deep/gone.txt")).unwrap();
        }
        write(&repo, "out/new.txt", "new\n");
        let before = (changes(&repo), state(&repo));
        put_aside(&repo);
        git(&repo, &["sparse-checkout", "set", "--cone", option, "in"]);
        assert!(!repo.join("out").exists());
        assert_works(&bring_back(&repo));
        assert_eq!(changes(&repo), before.0, "{option} {has_deletions}");
        git(&repo, &["sparse-checkout", "disable"]);
        let after = (changes(&repo), state(&repo));
        assert_eq!(after, before, "{option} {has_deletions}");
    });
}

/// Git could never bring back such a change, and it is none.
#[cfg(windows)]
#[test]
fn two_names_for_one_file_are_noticed() {
    let (_dir, repo) = repository();
    write(&repo, "other.txt", "two\n");
    let blob = git(&repo, &["hash-object", "-w", "other.txt"]);
    let entry = format!("100644,{blob},BASE.txt");
    git(&repo, &["update-index", "--add", "--cacheinfo", &entry]);
    git(&repo, &["commit", "--quiet", "-m", "both"]);
    assert_refuses(&repo, &["- BASE.txt", "只差大小寫"], || {
        Git::new("").stash(&repo, "", false)
    });
}

#[test]
fn a_new_file_that_is_staged_without_its_content_is_noticed() {
    let (_dir, repo) = repository();
    let app = Git::new("");
    write(&repo, "base.txt", "mine\n");
    write(&repo, "new.txt", "new\n");
    git(&repo, &["add", "--intent-to-add", "new.txt"]);
    for with_new in [false, true] {
        assert_refuses(&repo, &["- new.txt", "intent-to-add"], || {
            app.stash(&repo, "", with_new)
        });
    }
    git(&repo, &["add", "new.txt"]);
    put_aside(&repo);
    // It would take the place of the one in the stash.
    write(&repo, "new.txt", "other\n");
    git(&repo, &["add", "--intent-to-add", "new.txt"]);
    assert_refuses(&repo, &["- new.txt"], || bring_back(&repo));
}

/// Git would give up a merge or cherry-pick whose conflicts are resolved, without a word.
#[test]
fn in_the_middle_of_something_else_nothing_happens() {
    let cases = ["merge", "resolved merge", "rebase", "cherry-pick", "revert"];
    let mut cases = cases.map(|case| [(case, false), (case, true)]).concat();
    cases.push(("am", false));
    for_all(cases, |(case, is_newer)| {
        let (dir, repo) = conflicting();
        if is_newer {
            use_newer_format(&repo);
        }
        write(&repo, "other.txt", "mine\n");
        put_aside(&repo);
        match case {
            "merge" | "resolved merge" => stops(&repo, &["merge", "feature"]),
            "rebase" => stops(&repo, &["rebase", "feature"]),
            "cherry-pick" => stops(&repo, &["cherry-pick", "feature~1"]),
            "am" => {
                let mail = git(&repo, &["format-patch", "-1", "--stdout", "feature~1"]);
                write(dir.path(), "mail", &(mail + "\n"));
                stops(&repo, &["am", "--3way", "../mail"]);
            }
            _ => _ = git(&repo, &["revert", "--no-commit", "HEAD"]),
        }
        if case != "merge" {
            write(&repo, "base.txt", "resolved\n");
            git(&repo, &["add", "base.txt"]);
        }
        write(&repo, "new.txt", "new\n");
        let app = Git::new("");
        assert_refuses(&repo, &["還沒完成的操作"], || {
            app.stash(&repo, "", true)
        });
        assert_refuses(&repo, &["還沒完成的操作"], || {
            app.unstash(&repo, &newest(&repo), false, true).result
        });
    });
}

/// Opens a file as most programs do. While it is open, git can neither replace nor delete it.
#[cfg(windows)]
fn hold(repo: &Path, name: &str) -> fs::File {
    const READ_AND_WRITE: u32 = 3;
    open_shared(repo, name, READ_AND_WRITE)
}

/// Opens a file and lets other programs do only what `shared` says.
#[cfg(windows)]
fn open_shared(repo: &Path, name: &str, shared: u32) -> fs::File {
    use std::os::windows::fs::OpenOptionsExt;
    let mut options = fs::OpenOptions::new();
    let options = options.read(true).share_mode(shared);
    options.open(repo.join(name)).unwrap()
}

#[cfg(windows)]
#[test]
fn what_other_programs_use_is_noticed_first() {
    let (_dir, repo) = repository();
    let app = Git::new("");
    write(&repo, "base.txt", "mine\n");
    write(&repo, "new.txt", "new\n");
    for name in ["base.txt", "new.txt"] {
        let _open = hold(&repo, name);
        assert_refuses(&repo, &[&format!("- {name}"), "其他程式"], || {
            app.stash(&repo, "", true)
        });
    }
    let open = hold(&repo, "new.txt");
    assert_works(&app.stash(&repo, "", false));
    drop(open);
    put_aside(&repo);

    // It is the same as in the stash, but nobody can tell while others may not read it.
    write(&repo, "new.txt", "new\n");
    let before = state(&repo);
    let open = open_shared(&repo, "new.txt", 0);
    let result = bring_back(&repo);
    drop(open);
    assert_fails(
        &result,
        &["其他程式", "could not open 'new.txt' for reading"],
    );
    assert_eq!(state(&repo), before);
    assert_works(&bring_back(&repo));
    let open = hold(&repo, "base.txt");
    assert_refuses(&repo, &["- base.txt", "其他程式"], || bring_back(&repo));
    drop(open);
    assert_works(&bring_back(&repo));
    assert_eq!(changes(&repo), "M base.txt\n?? new.txt");
}

/// Runs something while a terminal is open in a folder. Then git cannot delete that.
#[cfg(windows)]
fn with_terminal_in<T>(folder: &Path, run: impl FnOnce() -> T) -> T {
    use std::process::{Command, Stdio};
    // Waits for a line.
    let mut terminal = Command::new("cmd");
    terminal.args(["/c", "set /p line="]).stdin(Stdio::piped());
    let mut terminal = terminal.current_dir(folder).spawn().unwrap();
    let returned = run();
    drop(terminal.stdin.take());
    terminal.wait().unwrap();
    returned
}

/// Git leaves out new files with such a name, and does not call that an error.
#[cfg(windows)]
#[test]
fn new_files_that_git_does_not_allow_stay() {
    let (_dir, repo) = repository();
    let names = ["aux.c", "nul"];
    // Without the start, the second one would be a device for Windows.
    let place = |name| format!(r"\\?\{}\{name}", repo.display());
    for name in names {
        fs::write(place(name), "mine\n").unwrap();
    }
    let result = Git::new("").stash(&repo, "", true);
    assert_fails(&result, &["沒有執行", "- aux.c\n- nul\n"]);
    assert_eq!(git(&repo, &["stash", "list"]), "");

    write(&repo, "base.txt", "mine\n");
    write(&repo, "new.txt", "new\n");
    let result = Git::new("").stash(&repo, "", true);
    let words = ["還留在原來的位置：\n- aux.c\n- nul\n其他修改"];
    assert_stops(&result, &words);
    assert_eq!(changes(&repo), "?? aux.c\n?? nul");
    for name in names {
        assert_eq!(fs::read_to_string(place(name)).unwrap(), "mine\n");
        // Whoever cleans up would not be able to do that.
        fs::remove_file(place(name)).unwrap();
    }
    // With this setting, git would save the new file. For Windows, both names mean the same one.
    git(&repo, &["config", "core.protectNTFS", "false"]);
    ignore(&repo, "private");
    write(&repo, "private", "mine\n");
    fs::write(place("private."), "new\n").unwrap();
    assert_works(&bring_back(&repo));
    let result = Git::new("").stash(&repo, "", true);
    assert_stops(&result, &["還留在原來的位置：\n- private.\n"]);
    assert_eq!(content(&repo, "private"), "mine\n");
    assert_eq!(fs::read_to_string(place("private.")).unwrap(), "new\n");
    fs::remove_file(place("private.")).unwrap();
    assert_works(&bring_back(&repo));
    assert_eq!(changes(&repo), "M base.txt\n?? new.txt");
}

/// Git only warns when it cannot read a folder. Nobody would hear that the files in it are still
/// there.
#[cfg(windows)]
#[test]
fn folders_that_git_cannot_read_are_noticed() {
    let (dir, repo) = repository();
    git(&repo, &["config", "core.longPaths", "false"]);
    let name = "x".repeat(130);
    // Without the start, Windows would refuse such a long path.
    let folder = PathBuf::from(format!(r"\\?\{}\{name}\{name}", repo.display()));
    write(&folder, "a.txt", "mine\n");
    write(&repo, "base.txt", "mine\n");
    write(&repo, "new.txt", "new\n");
    let result = Git::new("").stash(&repo, "", true);
    let words = [
        "讀不到有些資料夾",
        "其他修改都已經收起來了",
        "core.longpaths",
    ];
    assert_stops(&result, &words);
    assert_eq!(changes(&repo), "");
    assert_eq!(content(&folder, "a.txt"), "mine\n");
    assert_works(&bring_back(&repo));
    assert_eq!(changes(&repo), "M base.txt\n?? new.txt");

    // It can also print something else, such as advice on how to make it faster.
    fs::remove_dir_all(folder.parent().unwrap()).unwrap();
    let app = scripted_git(dir.path(), " ls-files --others", "echo hint: x>&2");
    assert_works(&app.stash(&repo, "", true));
}

/// Git saves such a file without a word, but cannot bring it back.
#[cfg(windows)]
#[test]
fn files_that_git_cannot_read_again_are_noticed() {
    let (_dir, repo) = repository();
    write(&repo, "base.txt", "mine\n");
    write(&repo, "new.txt", "new\n");
    let before = state(&repo);
    for name in ["base.txt", "new.txt"] {
        make_too_large(&repo, name);
        let result = Git::new("").stash(&repo, "", true);
        assert_fails(&result, &["4 GB", "沒有執行", &format!("：\n- {name}\n請")]);
        assert!(repo.join(name).metadata().unwrap().len() > u32::MAX.into());
        write(&repo, name, &before.files[name]);
    }
    assert_eq!(state(&repo), before);
    put_aside(&repo);
    assert_eq!(changes(&repo), "");
}

/// `git stash push` would delete what is in it, and not get any further.
#[cfg(windows)]
#[test]
fn a_new_folder_can_be_in_use() {
    let (_dir, repo) = with_all_changes();
    let before = state(&repo);
    let folder = repo.join("new folder");
    with_terminal_in(&folder, || {
        put_aside(&repo);
        assert_eq!(changes(&repo), "");
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
        assert_works(&bring_back(&repo));
    });
    assert_eq!(state(&repo), before);
}

/// Runs an operation, and `during` at the moment at which the app starts a git command with these
/// words for the first or a later time, as other programs could. Returns what that has returned.
#[cfg(windows)]
fn meanwhile<T>(
    dir: &Path,
    (words, time): (&str, usize),
    during: impl FnOnce() -> T,
    operation: impl FnOnce(&Git) -> OpResult + Send,
) -> (OpResult, T) {
    use std::thread;
    use std::time::{Duration, Instant};
    let mut lines = "if exist \"%~dp0reached\" goto run\r\n".to_owned();
    for time in 1..time {
        let _ = fs::remove_file(dir.join(format!("time {time}")));
        let passed = format!("\"%~dp0time {time}\"");
        lines += &format!("if not exist {passed} (echo x> {passed}& goto run)\r\n");
    }
    lines += "echo x> \"%~dp0reached\"\r\n\
              :wait\r\n\
              if not exist \"%~dp0go on\" goto wait";
    let (reached, go_on) = (dir.join("reached"), dir.join("go on"));
    for file in [&reached, &go_on] {
        let _ = fs::remove_file(file);
    }
    /// Also lets git go on when the test fails. The operation would never end otherwise.
    struct GoOn(PathBuf);
    impl Drop for GoOn {
        fn drop(&mut self) {
            fs::write(&self.0, "x").unwrap();
        }
    }
    let app = scripted_git(dir, words, &lines);
    thread::scope(|scope| {
        let operation = scope.spawn(move || operation(&app));
        let go_on = GoOn(go_on);
        let started = Instant::now();
        while !reached.exists() {
            assert!(!operation.is_finished(), "{:?}", operation.join().unwrap());
            assert!(started.elapsed() < Duration::from_secs(60));
            thread::sleep(Duration::from_millis(5));
        }
        let returned = during();
        drop(go_on);
        (operation.join().unwrap(), returned)
    })
}

/// Git then resets other files, but not that one. When it cannot delete a file, it even calls that
/// a success, and nothing is staged any more.
#[cfg(windows)]
#[test]
fn everything_is_back_when_a_file_is_in_use_at_the_last_moment() {
    for_all(["base.txt", "partly.txt", "added.txt"], |name| {
        let (dir, repo) = with_all_changes();
        let mut before = state(&repo);
        let during = || {
            // That does not matter for the others.
            write(&repo, "new.txt", "later\n");
            hold(&repo, name)
        };
        let (result, open) = meanwhile(dir.path(), (" reset --hard", 1), during, |app| {
            app.stash(&repo, "", true)
        });
        drop(open);
        assert_fails(&result, &["修改沒有收起來，已經放回檔案裡"]);
        before.files.insert("new.txt".into(), "later\n".into());
        assert_eq!(state(&repo), before, "{name}");
    });
}

/// Git writes the files first, then the index, and then notes where the branch is. It can fail at
/// each of these steps.
#[cfg(windows)]
#[test]
fn a_reset_that_fails_later_is_undone_as_well() {
    for_all(["files", "branch", "by hand"], |case| {
        let (dir, repo) = repository();
        for name in ["folder/a.txt", "place", "z.txt"] {
            write(&repo, name, "one\n");
        }
        change_everything(&repo);
        fs::remove_file(repo.join("place")).unwrap();
        write(&repo, "place/a.txt", "mine\n");
        fs::remove_dir_all(repo.join("folder")).unwrap();
        write(&repo, "folder", "mine\n");
        git(&repo, &["add", "--all", "--", "folder", "place"]);
        write(&repo, "z.txt", "mine\n");
        let before = state(&repo);
        match case {
            // Of the files, this is the last one.
            "files" => {
                let hold = || hold(&repo, "z.txt");
                let moment = (" reset --hard", 1);
                let (result, open) =
                    meanwhile(dir.path(), moment, hold, |app| app.stash(&repo, "", true));
                drop(open);
                assert_fails(&result, &["修改沒有收起來，已經放回檔案裡", "z.txt"]);
            }
            "branch" => {
                let lock = || write(&repo, ".git/HEAD.lock", "");
                let moment = (" reset --hard", 1);
                let (result, ()) =
                    meanwhile(dir.path(), moment, lock, |app| app.stash(&repo, "", true));
                assert_fails(&result, &["修改沒有收起來，已經放回檔案裡", "HEAD.lock"]);
                fs::remove_file(repo.join(".git/HEAD.lock")).unwrap();
            }
            // As when the computer is switched off before git writes the index.
            _ => {
                let stash = put_aside(&repo);
                git(&repo, &["read-tree", &format!("{stash}^2")]);
                assert_works(&bring_back(&repo));
            }
        }
        assert_eq!(state(&repo), before, "{case}");
    });
}

/// Then nothing has been reset yet.
#[cfg(windows)]
#[test]
fn an_index_that_another_program_uses_does_not_matter_for_the_files() {
    let (dir, repo) = with_all_changes();
    let before = state(&repo);
    let lock = || write(&repo, ".git/index.lock", "");
    lock();
    let result = Git::new("").stash(&repo, "", true);
    assert_fails(&result, &["其他 git 程式", "刪除", "index.lock"]);
    fs::remove_file(repo.join(".git/index.lock")).unwrap();
    assert_eq!(state(&repo), before);

    let (result, ()) = meanwhile(dir.path(), (" reset --hard", 1), lock, |app| {
        app.stash(&repo, "", true)
    });
    fs::remove_file(repo.join(".git/index.lock")).unwrap();
    let words = ["修改沒有收起來，已經放回檔案裡", "index.lock"];
    assert_fails(&result, &words);
    assert_eq!(state(&repo), before);

    // All files come back, and only what was staged is not staged again.
    let stash = put_aside(&repo);
    lock();
    let result = bring_back(&repo);
    fs::remove_file(repo.join(".git/index.lock")).unwrap();
    let words = ["沒辦法像原來那樣暫存", "再放回來一次", "index.lock"];
    assert_stops(&result, &words);
    assert_eq!(files(&repo), before.files);
    assert_eq!(newest(&repo), stash);
    assert_works(&bring_back(&repo));
    assert_eq!(state(&repo), before);
}

/// Another program stashes something at the same moment.
#[cfg(windows)]
#[test]
fn only_its_own_stash_is_undone() {
    let (dir, repo) = repository();
    write(&repo, "other.txt", "of another program\n");
    let other = git(&repo, &["stash", "create"]);
    git(&repo, &["reset", "--quiet", "--hard"]);
    write(&repo, "base.txt", "mine\n");
    let mut before = state(&repo);
    let during = || {
        git(&repo, &["stash", "store", "--message", "theirs", &other]);
        hold(&repo, "base.txt")
    };
    let (result, open) = meanwhile(dir.path(), (" reset --hard", 1), during, |app| {
        app.stash(&repo, "", true)
    });
    drop(open);
    assert_fails(&result, &["修改沒有收起來，已經放回檔案裡"]);
    before.stashes = format!("{other} theirs");
    assert_eq!(state(&repo), before);
}

/// The reason can be another one than that for which git has failed.
#[cfg(windows)]
#[test]
fn it_says_why_nothing_came_back() {
    let (dir, repo) = repository();
    with_filter(&repo);
    commit_file(&repo, "c.bin", "one\n");
    write(&repo, "c.bin", "mine\n");
    git(&repo, &["config", "filter.large.smudge", "false"]);
    let lines = "echo broken>&2\r\nexit /b 1";
    let app = scripted_git(dir.path(), " checkout-index --force", lines);
    let result = app.stash(&repo, "", true);
    let words = ["完整存進 stash", "smudge filter large failed", "broken"];
    assert_fails(&result, &words);
}

/// What is saved may not be older than what is deleted.
#[cfg(windows)]
#[test]
fn a_change_while_git_saves_the_others_is_noticed() {
    let cases = [
        // Already changed, not yet changed, only staged, and new.
        ("base.txt", "- base.txt"),
        ("moved.txt", "- moved.txt"),
        ("other.txt", "- other.txt"),
        ("new.txt", "- new.txt"),
        ("commit", "狀態剛剛改變了"),
    ];
    for_all(cases, |(name, listed)| {
        let (dir, repo) = repository();
        commit_file(&repo, "moved.txt", "one\n");
        write(&repo, "base.txt", "mine\n");
        write(&repo, "other.txt", "mine\n");
        git(&repo, &["add", "other.txt"]);
        write(&repo, "new.txt", "new\n");
        let during = || {
            match name {
                // At this moment, `git commit` could find the index in use.
                "commit" => {
                    let commit = ["commit-tree", "-m", "other", "-p", "HEAD", "HEAD^{tree}"];
                    let commit = git(&repo, &commit);
                    git(&repo, &["update-ref", "HEAD", &commit]);
                }
                _ => write(&repo, name, "later\n"),
            }
            state(&repo)
        };
        let (result, after) = meanwhile(dir.path(), (" update-index -z", 1), during, |app| {
            app.stash(&repo, "", true)
        });
        assert_fails(&result, &[listed, "沒有執行「Stash」"]);
        assert_eq!(state(&repo), after, "{name}");
    });
}

/// A program that writes files, or fetches, all the time would otherwise keep the user from it.
#[cfg(windows)]
#[test]
fn what_comes_while_git_saves_the_others_stays() {
    let (dir, repo) = repository();
    git(&repo, &["branch", "upstream"]);
    git(&repo, &["config", "branch.main.remote", "."]);
    git(
        &repo,
        &["config", "branch.main.merge", "refs/heads/upstream"],
    );
    commit_file(&repo, "second.txt", "two\n");
    write(&repo, "base.txt", "mine\n");
    write(&repo, "folder/new.txt", "new\n");
    write(&repo, "gone.txt", "new\n");
    let during = || {
        write(&repo, "folder/late.txt", "late\n");
        fs::remove_file(repo.join("gone.txt")).unwrap();
        git(&repo, &["branch", "--quiet", "--force", "upstream", "main"]);
    };
    let (result, ()) = meanwhile(dir.path(), (" update-index -z", 1), during, |app| {
        app.stash(&repo, "", true)
    });
    assert_works(&result);
    assert_eq!(changes(&repo), "?? folder/late.txt");
    assert_works(&bring_back(&repo));
    let expected = "M base.txt\n?? folder/late.txt\n?? folder/new.txt";
    assert_eq!(changes(&repo), expected);
}

/// The stash has them, but not as they are now, or nobody can delete them.
#[cfg(windows)]
#[test]
fn a_new_file_that_changes_at_the_last_moment_stays() {
    for_all(["changed", "in use", "gone"], |case| {
        let (dir, repo) = repository();
        for name in ["base.txt", "folder/a.txt", "folder/b.txt"] {
            write(&repo, name, "mine\n");
        }
        let before = state(&repo);
        let during = || {
            match case {
                "changed" => write(&repo, "folder/a.txt", "later\n"),
                "gone" => fs::remove_file(repo.join("folder/a.txt")).unwrap(),
                _ => return Some(hold(&repo, "folder/a.txt")),
            }
            None
        };
        let (result, open) = meanwhile(dir.path(), (" reset --hard", 1), during, |app| {
            app.stash(&repo, "", true)
        });
        drop(open);
        match case {
            "gone" => {
                assert_works(&result);
                assert_eq!(changes(&repo), "");
            }
            _ => {
                let words = ["已經存進 stash", "：\n- folder/a.txt\n", "收起來了"];
                assert_stops(&result, &words);
                assert_eq!(changes(&repo), "?? folder/a.txt");
            }
        }
        if case == "changed" {
            assert_eq!(content(&repo, "folder/a.txt"), "later\n");
            assert_refuses(&repo, &["- folder/a.txt"], || bring_back(&repo));
            fs::remove_file(repo.join("folder/a.txt")).unwrap();
        }
        assert_works(&bring_back(&repo));
        assert_eq!(state(&repo), before);
    });
}

/// `git stash push` would delete all empty folders, and nothing would bring them back.
#[test]
fn only_folders_of_new_files_go_away() {
    let (_dir, repo) = repository();
    commit_file(&repo, "docs/a.txt", "one\n");
    ignore(&repo, "out/a.log");
    write(&repo, "out/a.log", "log\n");
    fs::create_dir_all(repo.join("empty/inner")).unwrap();
    for name in ["docs/new.txt", "out/new.txt", "one/two/new.txt"] {
        write(&repo, name, "new\n");
    }
    // Windows needs to be asked twice to delete this one.
    let mut permissions = fs::metadata(repo.join("one/two/new.txt"))
        .unwrap()
        .permissions();
    permissions.set_readonly(true);
    fs::set_permissions(repo.join("one/two/new.txt"), permissions).unwrap();
    let before = state(&repo);
    put_aside(&repo);
    assert_eq!(changes(&repo), "");
    assert!(repo.join("empty/inner").is_dir());
    assert!(!repo.join("one").exists());
    assert_eq!(content(&repo, "out/a.log"), "log\n");
    assert_works(&bring_back(&repo));
    assert_eq!(state(&repo), before);
}

/// Some of the files have their changes then. That may not keep the user from trying again.
#[cfg(windows)]
#[test]
fn what_could_not_come_back_comes_with_the_next_try() {
    let (before, during) = (
        (" status --porcelain=v2", 2),
        (" checkout-index --force", 1),
    );
    let cases = [
        ("base.txt", during),
        ("partly.txt", during),
        ("gone.txt", before),
        ("removed.txt", before),
    ];
    for_all(cases, |(name, moment)| {
        let (dir, repo) = with_all_changes();
        let before = state(&repo);
        let stash = put_aside(&repo);
        let hold = || hold(&repo, name);
        let (result, open) = meanwhile(dir.path(), moment, hold, |app| {
            app.unstash(&repo, &stash, false, false).result
        });
        assert_fails(&result, &["沒有全部放回來", "其他程式", name]);
        assert_eq!(newest(&repo), stash);
        drop(open);
        assert_works(&bring_back(&repo));
        assert_eq!(state(&repo), before, "{name}");
    });
}

/// A filter for `*.bin` that git cannot do without, as for large files.
fn with_filter(repo: &Path) {
    write(repo, ".git/info/attributes", "*.bin filter=large\n");
    for (name, value) in [("clean", "cat"), ("smudge", "cat"), ("required", "true")] {
        git(repo, &["config", &format!("filter.large.{name}"), value]);
    }
}

/// As when the server for large files cannot be reached.
#[test]
fn a_stash_that_cannot_be_finished_has_everything() {
    for_all([false, true], |has_other| {
        let (_dir, repo) = repository();
        with_filter(&repo);
        commit_file(&repo, "c.bin", "one\n");
        for name in ["base.txt", "c.bin", "other.txt"] {
            write(&repo, name, "mine\n");
        }
        git(&repo, &["add", "base.txt", "other.txt"]);
        write(&repo, "base.txt", "later\n");
        write(&repo, "new.txt", "new\n");
        let before = state(&repo);
        git(&repo, &["config", "filter.large.smudge", "false"]);
        let result = Git::new("").stash(&repo, "", true);
        assert_fails(&result, &["完整存進 stash", "smudge filter", "放回來"]);

        git(&repo, &["config", "filter.large.smudge", "cat"]);
        let first = newest(&repo);
        // Some of the files still have their changes.
        let others = has_other && Git::new("").stash(&repo, "", true).ok;
        assert_works(&Git::new("").unstash(&repo, &first, false, false).result);
        let after = state(&repo);
        assert_eq!((after.files, after.index), (before.files, before.index));
        assert_eq!(after.stashes.lines().count(), others as usize);
    });
}

/// The same on the way back.
#[test]
fn a_stash_that_did_not_come_back_can_be_tried_again() {
    let (_dir, repo) = repository();
    with_filter(&repo);
    commit_file(&repo, "c.bin", "one\n");
    for name in ["base.txt", "c.bin", "new.bin", "new.txt", "staged.bin"] {
        write(&repo, name, "mine\n");
    }
    git(&repo, &["add", "staged.bin"]);
    let before = state(&repo);
    let stash = put_aside(&repo);
    git(&repo, &["config", "filter.large.smudge", "false"]);
    for _ in 0..2 {
        let result = bring_back(&repo);
        assert_fails(
            &result,
            &["沒有全部放回來", "smudge filter", "再放回來一次"],
        );
        assert_eq!(newest(&repo), stash);
    }
    git(&repo, &["config", "filter.large.smudge", "cat"]);
    assert_works(&bring_back(&repo));
    assert_eq!(state(&repo), before);
}

/// Then some files have the changes of the stash, and the user cannot tell which.
#[test]
fn conflicts_that_did_not_come_can_be_tried_again() {
    let (_dir, repo) = repository();
    with_filter(&repo);
    commit_file(&repo, "z.bin", "one\n");
    for name in ["base.txt", "new.txt", "z.bin"] {
        write(&repo, name, "mine\n");
    }
    let stash = put_aside(&repo);
    commit_file(&repo, "base.txt", "later\n");
    git(&repo, &["config", "filter.large.smudge", "false"]);
    let app = Git::new("");
    let result = app.unstash(&repo, &stash, false, true).result;
    let words = ["沒有全部放回來", "smudge filter", "用「Stash」把它們收起來"];
    assert_fails(&result, &words);
    git(&repo, &["config", "filter.large.smudge", "cat"]);
    app.stash(&repo, "", true);
    assert_eq!(changes(&repo), "");
    let result = app.unstash(&repo, &stash, false, true).result;
    assert_stops(&result, &["「變更」分頁解決"]);
    for name in ["new.txt", "z.bin"] {
        assert_eq!(content(&repo, name), "mine\n");
    }
}

/// Git overwrites ignored files, and with conflicts also files with uncommitted changes.
#[test]
fn what_comes_back_never_replaces_anything_else() {
    let mut cases = vec![
        // What is put aside, and what is there afterwards.
        ("new.cfg", "ignored", "- new.cfg"),
        ("new.txt", "new", "- new.txt"),
        ("new/a.txt", "file for folder", "- new"),
        ("new", "folder for file", "- new"),
        ("staged.cfg", "ignored", "- staged.cfg"),
        ("staged.txt", "new", "- staged.txt"),
        ("staged.txt", "staged since", "- staged.txt"),
        ("base.txt", "changed", "- base.txt"),
        ("base.txt", "staged", "- base.txt"),
        ("base.txt", "only staged", "- base.txt"),
        ("base.txt", "no longer tracked", "- base.txt"),
        ("base.txt", "deleted and ignored", "- base.txt"),
        // Of this one, only the staged version is different.
        ("reverted.txt", "staged", "- reverted.txt"),
    ];
    if cfg!(windows) {
        cases.push(("docs/a.txt", "link", "- docs"));
    }
    for_all(cases, |(name, now, listed)| {
        let (dir, repo) = repository();
        write(&repo, "reverted.txt", "one\n");
        commit_file(&repo, "docs/a.txt", "one\n");
        write(&repo, ".git/info/exclude", "*.cfg\n");
        write(&repo, name, "mine\n");
        if name.starts_with("staged") {
            git(&repo, &["add", "--force", name]);
        } else if name == "reverted.txt" {
            git(&repo, &["add", name]);
            write(&repo, name, "one\n");
        } else if name.starts_with("new") {
            // Without this, git would not put the ignored one aside.
            write(&repo, ".git/info/exclude", "");
        }
        put_aside(&repo);
        write(&repo, ".git/info/exclude", "*.cfg\n");
        match now {
            "file for folder" => write(&repo, "new", "other\n"),
            "folder for file" => write(&repo, "new/a.txt", "other\n"),
            "no longer tracked" => _ = git(&repo, &["rm", "--quiet", "--cached", name]),
            "deleted and ignored" => {
                git(&repo, &["rm", "--quiet", name]);
                git(&repo, &["commit", "--quiet", "-m", "delete"]);
                ignore(&repo, name);
                write(&repo, name, "other\n");
            }
            // The file has the change of the stash, but another one is staged.
            "staged since" => {
                write(&repo, name, "other\n");
                git(&repo, &["add", name]);
                write(&repo, name, "mine\n");
            }
            "link" => {
                let outside = dir.path().join("outside");
                write(&outside, "a.txt", "one\n");
                fs::remove_dir_all(repo.join("docs")).unwrap();
                #[cfg(windows)]
                link_folder(&repo.join("docs"), &outside);
            }
            _ => write(&repo, name, "other\n"),
        }
        if matches!(now, "staged" | "only staged") {
            git(&repo, &["add", name]);
        }
        if now == "only staged" {
            write(&repo, name, "one\n");
        }
        assert_refuses(&repo, &[listed, "放回來"], || {
            Git::new("")
                .unstash(&repo, &newest(&repo), false, true)
                .result
        });
    });
}

/// What is staged is known to git, but not what has been changed since.
#[test]
fn something_staged_in_the_same_place_is_noticed() {
    let mut cases = vec![("thing", "thing/a.txt"), ("thing/a.txt", "thing")];
    if cfg!(windows) {
        cases.push(("thing.txt", "Thing.txt"));
    }
    let cases = cases
        .iter()
        .flat_map(|names| [(names, false), (names, true)]);
    for_all(cases, |((aside, now), is_edited)| {
        let (_dir, repo) = repository();
        write(&repo, aside, "mine\n");
        git(&repo, &["add", aside]);
        put_aside(&repo);
        write(&repo, now, "staged\n");
        git(&repo, &["add", now]);
        if is_edited {
            write(&repo, now, "later\n");
        }
        assert_refuses(&repo, &[&format!("- {now}")], || bring_back(&repo));
    });
}

/// Git merges a stash into what is staged now. When that has moved a folder, new files in it would
/// have a conflict.
#[test]
fn a_folder_that_is_renamed_now_does_not_matter() {
    let (_dir, repo) = repository();
    commit_file(&repo, "old/a.txt", "one\n");
    write(&repo, "old/new.txt", "mine\n");
    git(&repo, &["add", "old"]);
    put_aside(&repo);
    git(&repo, &["mv", "old", "new"]);
    assert_works(&bring_back(&repo));
    let expected = "R  old/a.txt -> new/a.txt\nA  old/new.txt";
    assert_eq!(changes(&repo), expected);
    assert_eq!(content(&repo, "old/new.txt"), "mine\n");
}

/// Git refuses to write new files that are already there, even if they are the same.
#[test]
fn the_same_new_files_are_no_obstacle() {
    let (_dir, repo) = with_all_changes();
    let before = state(&repo);
    put_aside(&repo);
    let there = ["new.txt", "added.txt", "renamed [1].txt"];
    for name in &there[..2] {
        write(&repo, name, &before.files[*name]);
        assert_works(
            &Git::new("")
                .unstash(&repo, &newest(&repo), true, false)
                .result,
        );
        assert_eq!(state(&repo).files, before.files);
        assert_eq!(state(&repo).index, before.index);
        git(&repo, &["reset", "--quiet", "--hard"]);
        git(&repo, &["clean", "--quiet", "--force", "-d"]);
    }
    for name in there {
        write(&repo, name, &before.files[name]);
    }
    assert_works(&bring_back(&repo));
    assert_eq!(state(&repo), before);
}

#[test]
fn what_is_staged_now_stays_so() {
    let (_dir, repo) = repository();
    commit_file(&repo, "third.txt", "one\n");
    write(&repo, "base.txt", "mine\n");
    git(&repo, &["add", "base.txt"]);
    write(&repo, "base.txt", "later\n");
    write(&repo, "other.txt", "mine\n");
    put_aside(&repo);
    write(&repo, "third.txt", "staged\n");
    git(&repo, &["add", "third.txt"]);
    write(&repo, "third.txt", "now\n");
    assert_works(&bring_back(&repo));
    assert_eq!(
        changes(&repo),
        "MM base.txt\n M other.txt\nMM third.txt".trim()
    );
    let staged = |name: &str| git(&repo, &["show", &format!(":{name}")]);
    assert_eq!(
        [staged("base.txt"), staged("third.txt")],
        ["mine", "staged"]
    );
    assert_eq!(content(&repo, "base.txt"), "later\n");
    assert_eq!(content(&repo, "third.txt"), "now\n");
}

#[test]
fn conflicts_are_announced_first() {
    let (_dir, repo) = repository();
    let app = Git::new("");
    for name in ["both.txt", "gone here.txt", "gone there.txt"] {
        write(&repo, name, "one\n");
    }
    commit_file(&repo, "binary", "\0one");
    for name in ["both.txt", "gone here.txt", "both new.txt", "other.txt"] {
        write(&repo, name, "mine\n");
    }
    write(&repo, "binary", "\0mine");
    fs::remove_file(repo.join("gone there.txt")).unwrap();
    git(&repo, &["add", "both new.txt"]);
    write(&repo, "new.txt", "new\n");
    let stash = put_aside(&repo);
    for name in ["both.txt", "gone there.txt", "both new.txt"] {
        write(&repo, name, "later\n");
    }
    fs::remove_file(repo.join("gone here.txt")).unwrap();
    commit_file(&repo, "binary", "\0later");

    let conflicts = [
        "binary",
        "both new.txt",
        "both.txt",
        "gone here.txt",
        "gone there.txt",
    ];
    // Something else that has been changed does not matter. But if it was staged, nobody could tell
    // it from what git stages now.
    write(&repo, "base.txt", "now\n");
    git(&repo, &["add", "base.txt"]);
    let refuses = |words: &[&str]| {
        for with_conflicts in [false, true] {
            assert_refuses(&repo, words, || {
                app.unstash(&repo, &stash, false, with_conflicts).result
            });
        }
    };
    refuses(&["- base.txt", "已暫存"]);
    git(&repo, &["reset", "--quiet"]);
    // Git does not look whether a file has the change already.
    write(&repo, "other.txt", "mine\n");
    refuses(&["：\n- other.txt\n請先提交這些修改"]);
    git(&repo, &["restore", "other.txt"]);
    let before = state(&repo);
    let asked = app.unstash(&repo, &stash, false, false);
    let listed = format!("還沒有執行：\n- {}\n", conflicts.join("\n- "));
    assert_stops(&asked.result, &[&listed, "再按一次「放回來」"]);
    assert_eq!(asked.conflicts, conflicts);
    assert_eq!(state(&repo), before);

    let UnstashResult {
        result,
        conflicts: asked,
    } = app.unstash(&repo, &stash, false, true);
    assert_stops(&result, &["「變更」分頁解決", "還留著"]);
    assert!(asked.is_empty());
    let unresolved = git(&repo, &["diff", "--name-only", "--diff-filter=U"]);
    assert!(unresolved.lines().eq(conflicts), "{unresolved}");
    assert_eq!(newest(&repo), stash);
    assert_eq!(content(&repo, "other.txt"), "mine\n");
    assert_eq!(content(&repo, "new.txt"), "new\n");
    assert_eq!(content(&repo, "base.txt"), "now\n");
    assert!(content(&repo, "both.txt").contains("<<<<<<<"));
}

/// The changes of the commits that were there when it was made do not come along.
#[test]
fn a_stash_fits_on_another_branch() {
    let (_dir, repo) = repository();
    let lines = |first: &str, last: &str| format!("{first}\n2\n3\n4\n5\n6\n{last}\n");
    commit_file(&repo, "both.txt", &lines("1", "7"));
    git(&repo, &["switch", "--quiet", "--create", "feature"]);
    commit_file(&repo, "feature.txt", "feature\n");
    commit_file(&repo, "other.txt", "feature\n");
    write(&repo, "both.txt", &lines("staged", "7"));
    git(&repo, &["add", "both.txt"]);
    write(&repo, "both.txt", &lines("mine", "7"));
    write(&repo, "base.txt", "mine\n");
    put_aside(&repo);
    git(&repo, &["switch", "--quiet", "main"]);
    commit_file(&repo, "both.txt", &lines("1", "main"));
    assert_works(&bring_back(&repo));
    assert_eq!(changes(&repo), "M base.txt\nMM both.txt");
    assert_eq!(content(&repo, "both.txt"), lines("mine", "main"));
    let staged = git(&repo, &["show", ":both.txt"]);
    assert_eq!(staged + "\n", lines("staged", "main"));
}

/// By such a setting, a merge can drop one side without a word.
#[test]
fn what_does_not_come_back_stays_in_the_stash() {
    let (_dir, repo) = repository();
    let lines = |first: &str, last: &str| format!("{first}\n2\n3\n4\n5\n6\n{last}\n");
    for name in ["base.txt", "gone.txt", "old.txt", "same.txt"] {
        commit_file(&repo, name, &lines("1", "7"));
    }
    for name in ["base.txt", "old.txt", "same.txt"] {
        write(&repo, name, &lines("mine", "7"));
    }
    fs::remove_file(repo.join("gone.txt")).unwrap();
    write(&repo, "new.txt", "new\n");
    let stash = put_aside(&repo);
    let unstash = |with_conflicts| {
        let git = Git::new("");
        git.unstash(&repo, &stash, true, with_conflicts).result
    };
    let assert_others_are_back = || {
        assert_eq!(content(&repo, "moved.txt"), lines("mine", "7"));
        assert_eq!(content(&repo, "new.txt"), "new\n");
        assert!(!repo.join("gone.txt").exists());
        git(&repo, &["reset", "--quiet", "--hard"]);
        fs::remove_file(repo.join("new.txt")).unwrap();
    };
    let listed = |result: &OpResult| {
        let lines = result.output.lines();
        let files = lines.filter_map(|line| line.strip_prefix("- "));
        files.map(str::to_owned).collect::<Vec<_>>()
    };

    // Here one of the changes comes with the new name of a file, and one is already there.
    git(&repo, &["mv", "old.txt", "moved.txt"]);
    write(&repo, "same.txt", &lines("mine", "main"));
    commit_file(&repo, "base.txt", &lines("1", "main"));
    assert_works(&unstash(false));
    assert_eq!(content(&repo, "base.txt"), lines("mine", "main"));
    assert_others_are_back();

    git(&repo, &["config", "merge.ours.driver", "true"]);
    let result = unstash(false);
    assert_stops(&result, &["修改放回來了", "一樣", "stash 還留著"]);
    assert_eq!(listed(&result), ["same.txt"]);
    assert_others_are_back();

    commit_file(&repo, ".gitattributes", "base.txt merge=ours\n");
    let result = unstash(false);
    assert_stops(&result, &["修改放回來了", "merge=ours", "stash 還留著"]);
    assert_eq!(listed(&result), ["base.txt", "same.txt"]);
    assert_eq!(content(&repo, "base.txt"), lines("1", "main"));
    assert_others_are_back();

    // Beside a conflict, that is easy to miss.
    commit_file(&repo, "gone.txt", &lines("main", "7"));
    let result = unstash(true);
    assert_stops(&result, &["有些檔案有衝突", "merge=ours", "stash 還留著"]);
    assert_eq!(listed(&result), ["base.txt", "same.txt"]);
    assert_eq!(newest(&repo), stash);
}

/// `git stash apply --index` gives up when the lines around a change have changed.
#[test]
fn what_was_staged_is_staged_again_after_new_commits() {
    let (_dir, repo) = repository();
    let lines = |second: &str, fourth: &str| format!("1\n{second}\n3\n{fourth}\n5\n");
    commit_file(&repo, "near.txt", &lines("2", "4"));
    write(&repo, "near.txt", &lines("staged", "4"));
    git(&repo, &["add", "near.txt"]);
    write(&repo, "near.txt", &lines("mine", "4"));
    write(&repo, "base.txt", "staged\n");
    git(&repo, &["add", "base.txt"]);
    write(&repo, "base.txt", "main\n");
    put_aside(&repo);
    commit_file(&repo, "near.txt", &lines("2", "main"));
    assert_works(
        &Git::new("")
            .unstash(&repo, &newest(&repo), true, false)
            .result,
    );
    assert_eq!(changes(&repo), "MM base.txt\nMM near.txt");
    let staged = git(&repo, &["show", ":near.txt"]);
    assert_eq!(staged + "\n", lines("staged", "main"));
    assert_eq!(content(&repo, "near.txt"), lines("mine", "main"));
    git(&repo, &["reset", "--quiet", "--hard"]);

    // Here only the staged version would have a conflict.
    commit_file(&repo, "base.txt", "main\n");
    let result = bring_back(&repo);
    assert_stops(&result, &["修改都放回檔案裡了", "沒辦法像原來那樣暫存"]);
    assert_eq!(content(&repo, "near.txt"), lines("mine", "main"));
    assert_eq!(git(&repo, &["stash", "list"]).lines().count(), 1);

    // The same, but there is nothing to merge, so git prints nothing.
    git(&repo, &["reset", "--quiet", "--hard"]);
    write(&repo, "base.txt", "staged\n");
    git(&repo, &["add", "base.txt"]);
    write(&repo, "base.txt", "main\n");
    write(&repo, "other.txt", "mine\n");
    put_aside(&repo);
    commit_file(&repo, "base.txt", "later\n");
    let result = bring_back(&repo);
    assert_stops(&result, &["沒辦法像原來那樣暫存"]);
    assert!(result.output.ends_with("分頁刪除。"), "{}", result.output);
    assert_eq!(changes(&repo), "M other.txt");
}

/// Git takes such a file for changed as soon as anything has written it, and then refuses to bring
/// back anything.
#[test]
fn files_that_always_look_changed_do_not_matter() {
    let (_dir, repo) = repository();
    write(&repo, "a.crlf", "one\r\n");
    write(&repo, "b.crlf", "one\r\n");
    commit_file(&repo, "staged.crlf", "one\r\n");
    change_everything(&repo);
    write(&repo, ".git/info/attributes", "*.crlf text eol=lf\n");
    write(&repo, "a.crlf", "mine\r\n");
    write(&repo, "b.crlf", "one\r\n");
    write(&repo, "staged.crlf", "mine\r\n");
    git(&repo, &["add", "staged.crlf"]);
    assert!(changes(&repo).contains("M b.crlf"));
    let before = state(&repo);
    put_aside(&repo);
    write(&repo, "a.crlf", "one\r\n");
    write(&repo, "staged.crlf", "one\r\n");
    assert!(changes(&repo).contains("M a.crlf"));
    assert!(changes(&repo).contains("M staged.crlf"));
    write(&repo, "a.crlf", "other\r\n");
    assert_refuses(&repo, &["- a.crlf"], || bring_back(&repo));
    write(&repo, "a.crlf", "one\r\n");
    assert_works(&bring_back(&repo));
    let mut after = state(&repo);
    assert_eq!(after.files["a.crlf"], "mine\n");
    for name in ["a.crlf", "b.crlf", "staged.crlf"] {
        after.files.insert(name.into(), before.files[name].clone());
    }
    assert_eq!(after, before);
}

/// Starting git for each of them would take minutes. So it has to be clear where each of them starts
/// in what git prints.
#[cfg(windows)]
#[test]
fn files_that_always_look_changed_are_compared_at_once() {
    let (dir, repo) = repository();
    let names = ["a.txt", "b c.txt", "d.txt", "e.txt"];
    // Not even git writes them as they were committed.
    let one = |name: &str| format!("{name}\r\none\n\n{name}");
    for name in names {
        write(&repo, name, &one(name));
    }
    commit_file(&repo, "z.txt", "one\r\ntwo\n");
    for name in names.iter().chain(&["added.txt", "z.txt"]) {
        write(&repo, name, "mine\n");
    }
    git(&repo, &["add", "added.txt"]);
    let before = state(&repo);
    put_aside(&repo);
    write(&repo, ".git/info/attributes", "*.txt text eol=crlf\n");
    for name in names {
        write(&repo, name, &one(name).replace("one\n\n", "one\r\n\r\n"));
    }
    write(&repo, "z.txt", "one\r\ntwo\r\n");
    let listed = " M a.txt\n M \"b c.txt\"\n M d.txt\n M e.txt\n M z.txt";
    assert_eq!(changes(&repo), listed.trim_start());

    // Only these are of the user. One of them is not even in the newest commit.
    write(&repo, "added.txt", "mine\r\n");
    git(&repo, &["add", "added.txt"]);
    write(&repo, "added.txt", "other\r\n");
    write(&repo, "d.txt", "other\r\n");
    let words = ["：\n- added.txt\n- d.txt\n請"];
    assert_refuses(&repo, &words, || bring_back(&repo));
    git(&repo, &["rm", "--quiet", "--force", "added.txt"]);
    write(
        &repo,
        "d.txt",
        &one("d.txt").replace("one\n\n", "one\r\n\r\n"),
    );

    let count = "echo x>>\"%~dp0count\"";
    let app = scripted_git(dir.path(), " cat-file ", count);
    assert_works(&app.unstash(&repo, &newest(&repo), false, false).result);
    assert_eq!(content(dir.path(), "count").lines().count(), 1);
    let mut after = state(&repo);
    for content in after.files.values_mut() {
        *content = content.replace("mine\r\n", "mine\n");
    }
    assert_eq!(after, before);
}

/// Git has written the file before somebody has changed the attributes. Now it would write it in
/// another way.
#[test]
fn a_file_from_before_the_attributes_has_no_changes() {
    let (_dir, repo) = repository();
    commit_file(&repo, "mixed.txt", "one\r\ntwo\n");
    write(&repo, "mixed.txt", "mine\n");
    put_aside(&repo);
    write(&repo, ".git/info/attributes", "*.txt text eol=crlf\n");
    write(&repo, "mixed.txt", "one\r\ntwo\n");
    assert_eq!(changes(&repo), "M mixed.txt");
    assert_works(&bring_back(&repo));
    assert_eq!(content(&repo, "mixed.txt"), "mine\r\n");
}

/// Git has already written them with the line endings of this computer, but could not write another.
#[cfg(windows)]
#[test]
fn line_endings_do_not_make_another_file() {
    let (dir, repo) = repository();
    commit_file(&repo, "old.txt", "one\r\n");
    git(&repo, &["config", "core.autocrlf", "true"]);
    git(&repo, &["mv", "old.txt", "a name.txt"]);
    write(&repo, "new.txt", "one\r\n");
    write(&repo, "z.txt", "one\r\n");
    let before = state(&repo);
    let stash = put_aside(&repo);
    let place = || write(&repo, "z.txt", "other\r\n");
    let moment = (" checkout-index --no-force", 1);
    let (result, ()) = meanwhile(dir.path(), moment, place, |app| {
        app.unstash(&repo, &stash, false, false).result
    });
    assert_fails(&result, &["沒有全部放回來", "z.txt already exists"]);
    assert_eq!(content(&repo, "a name.txt"), "one\r\n");
    assert_eq!(content(&repo, "new.txt"), "one\r\n");
    fs::remove_file(repo.join("z.txt")).unwrap();
    assert_works(&bring_back(&repo));
    assert_eq!(state(&repo), before);
}

/// What git writes into a file depends on `.gitattributes`, and that can be part of the changes, as
/// after `git lfs track`. When it is gone now, the version in the index counts, but not when the
/// changes have removed it.
#[test]
fn files_come_back_with_their_new_attributes() {
    let cases = [
        "new",
        "new, in the folder",
        "staged",
        "changed",
        "gone",
        "removed",
        "removed, staged",
        "removed, half back",
    ];
    for_all(cases, |case| {
        let (_dir, repo) = repository();
        // Git keeps something else than what is in the files.
        git(
            &repo,
            &["config", "filter.large.clean", "sed s/large/small/"],
        );
        git(
            &repo,
            &["config", "filter.large.smudge", "sed s/small/large/"],
        );
        // As git writes it by the attributes of this commit.
        let mut one = "small one\n";
        match case {
            "new" | "new, in the folder" | "staged" => {}
            "changed" => write(&repo, ".gitattributes", "*.jpg filter=large\n"),
            _ => {
                write(&repo, ".gitattributes", "*.bin filter=large\n");
                one = "large one\n";
            }
        }
        commit_file(&repo, "folder/a.bin", one);
        let committed = files(&repo);
        let is_removed = case.starts_with("removed");
        let attributes = match case {
            "new, in the folder" => "folder/.gitattributes",
            _ => ".gitattributes",
        };
        match is_removed {
            true => fs::remove_file(repo.join(attributes)).unwrap(),
            false => write(&repo, attributes, "*.bin filter=large\n"),
        }
        for name in ["folder/a.bin", "folder/new.bin", "folder/staged.bin"] {
            write(&repo, name, if is_removed { "small\n" } else { "large\n" });
        }
        git(&repo, &["add", "folder/staged.bin"]);
        if case.ends_with("staged") {
            git(&repo, &["add", ".gitattributes"]);
        }
        let before = state(&repo);
        assert_eq!(git(&repo, &["show", ":folder/staged.bin"]), "small");
        put_aside(&repo);
        assert_eq!((changes(&repo).as_str(), files(&repo)), ("", committed));
        if case == "gone" || case.ends_with("half back") {
            fs::remove_file(repo.join(".gitattributes")).unwrap();
        }
        assert_works(&bring_back(&repo));
        if case == "gone" {
            git(&repo, &["restore", ".gitattributes"]);
        }
        assert_eq!(state(&repo), before, "{case}");
    });
}

/// A repository with changes in the attributes and in files that depend on them.
#[cfg(windows)]
fn with_other_attributes(case: &str) -> (TempDir, PathBuf) {
    let (dir, repo) = repository();
    for (name, value) in [("clean", "large/small"), ("smudge", "small/large")] {
        let filter = [&format!("filter.large.{name}"), &format!("sed s/{value}/")];
        git(&repo, &["config", filter[0], filter[1]]);
    }
    match case {
        "new" | "new, in use" => {}
        "removed" => write(&repo, ".gitattributes", "*.bin filter=large\n"),
        _ => write(&repo, ".gitattributes", "*.jpg filter=large\n"),
    }
    // By its name, git would write the second one before the attributes. But when these are gone,
    // it would save it by the old ones.
    let name = ["(1).bin", "a.bin"][(case == "removed") as usize];
    write(&repo, name, "one\n");
    commit_file(&repo, "z.bin", "one\n");
    match case {
        "removed" => fs::remove_file(repo.join(".gitattributes")).unwrap(),
        _ => write(&repo, ".gitattributes", "*.bin filter=large\n"),
    }
    match case {
        "new" => write(&repo, "new folder/.gitattributes", "*.jpg filter=large\n"),
        "staged" => _ = git(&repo, &["add", ".gitattributes"]),
        _ => {}
    }
    for name in [name, "new.bin", "z.bin"] {
        write(&repo, name, "large\n");
    }
    (dir, repo)
}

/// The same when git has reset only some of them. The others still depend on the new attributes,
/// but those are already gone.
#[cfg(windows)]
#[test]
fn files_that_were_reset_get_their_new_attributes_back() {
    let cases = ["new", "new, in use", "changed", "staged", "removed"];
    for_all(cases, |case| {
        let (dir, repo) = with_other_attributes(case);
        let before = state(&repo);
        // While another program uses the new attributes, they stay as well.
        let (moment, names) = match case {
            "new, in use" => (" stash store", &["z.bin", ".gitattributes"][..]),
            _ => (" reset --hard", &["z.bin"][..]),
        };
        let hold = || -> Vec<_> { names.iter().map(|name| hold(&repo, name)).collect() };
        let (result, open) = meanwhile(dir.path(), (moment, 1), hold, |app| {
            app.stash(&repo, "", true)
        });
        drop(open);
        assert_fails(&result, &["修改沒有收起來，已經放回檔案裡"]);
        assert_eq!(state(&repo), before, "{case}");
    });
}

/// Another program creates such a file at the moment at which it is gone. Then that of the user is
/// only in the stash.
#[cfg(windows)]
#[test]
fn new_attributes_that_cannot_come_back_stay_in_the_stash() {
    let (dir, repo) = with_other_attributes("new");
    let before = state(&repo);
    let place = || {
        write(&repo, ".gitattributes", "# later\n");
        write(&repo, ".git/HEAD.lock", "");
    };
    let (result, ()) = meanwhile(dir.path(), (" reset --hard", 1), place, |app| {
        app.stash(&repo, "", true)
    });
    fs::remove_file(repo.join(".git/HEAD.lock")).unwrap();
    assert_fails(
        &result,
        &["完整存進 stash", "\n.gitattributes: ", "HEAD.lock"],
    );
    assert_eq!(content(&repo, ".gitattributes"), "# later\n");
    let refused = bring_back(&repo);
    assert_fails(&refused, &["移到別的地方", "- .gitattributes\n"]);
    // By these attributes, nobody can tell that the other one is the same as in the stash.
    for name in [".gitattributes", "new.bin"] {
        fs::remove_file(repo.join(name)).unwrap();
    }
    assert_works(&bring_back(&repo));
    assert_eq!(state(&repo), before);
}

/// Some files are back by then. By the attributes in the index, they would look changed.
#[cfg(windows)]
#[test]
fn files_that_are_back_do_not_need_the_old_attributes() {
    for_all(["changed", "removed"], |case| {
        let (dir, repo) = with_other_attributes(case);
        let before = state(&repo);
        let stash = put_aside(&repo);
        let moment = (" checkout-index --no-force", 1);
        let place = || write(&repo, "new.bin", "other\n");
        let (result, ()) = meanwhile(dir.path(), moment, place, |app| {
            app.unstash(&repo, &stash, false, false).result
        });
        assert_fails(&result, &["沒有全部放回來", "new.bin already exists"]);
        assert_eq!(content(&repo, "z.bin"), "large\n");
        fs::remove_file(repo.join("new.bin")).unwrap();

        // This one is of the user.
        write(&repo, "z.bin", "other\n");
        assert_refuses(&repo, &["：\n- z.bin\n請"], || bring_back(&repo));
        write(&repo, "z.bin", "large\n");
        assert_works(&bring_back(&repo));
        assert_eq!(state(&repo), before, "{case}");
    });
}

/// The new attributes are back, but this file is still as git has written it by the old ones. So it
/// looks changed.
#[cfg(windows)]
#[test]
fn a_file_that_is_not_back_yet_has_no_changes() {
    let (dir, repo) = repository();
    write(&repo, ".gitattributes", "*.crlf text eol=crlf\n");
    commit_file(&repo, "a.crlf", "one\r\n");
    write(&repo, ".gitattributes", "*.crlf -text\n");
    write(&repo, "a.crlf", "mine\n");
    let before = state(&repo);
    let stash = put_aside(&repo);
    let hold = || hold(&repo, "a.crlf");
    let moment = (" checkout-index --force", 1);
    let (result, open) = meanwhile(dir.path(), moment, hold, |app| {
        app.unstash(&repo, &stash, false, false).result
    });
    drop(open);
    assert_fails(&result, &["沒有全部放回來", "a.crlf"]);
    // Git does not look at it again before it has been written.
    write(&repo, "a.crlf", "one\r\n");
    assert_eq!(changes(&repo), "M .gitattributes\n M a.crlf");
    assert_works(&bring_back(&repo));
    assert_eq!(state(&repo), before);
}

/// With conflicts, git has to write the files itself, and refuses when one of them looks changed.
#[test]
fn conflicts_beside_a_file_that_always_looks_changed_are_explained() {
    let (_dir, repo) = repository();
    write(&repo, "crlf.txt", "one\r\n");
    commit_file(&repo, "gone.txt", "one\n");
    expect_lf(&repo);
    write(&repo, "crlf.txt", "mine\r\n");
    write(&repo, "base.txt", "mine\n");
    write(&repo, "gone.txt", "mine\n");
    let stash = put_aside(&repo);
    write(&repo, "base.txt", "later\n");
    git(&repo, &["commit", "--quiet", "-m", "later", "base.txt"]);
    write(&repo, "crlf.txt", "one\r\n");
    let app = Git::new("");
    let before = state(&repo);
    for with_conflicts in [false, true] {
        let result = app.unstash(&repo, &stash, false, with_conflicts).result;
        assert_fails(&result, &["一直把這些檔案當成已修改", "- crlf.txt"]);
        assert_eq!(state(&repo), before);
    }
    // Once it has been committed, it can come back. Git also writes one that is missing.
    git(&repo, &["commit", "--quiet", "-m", "crlf", "crlf.txt"]);
    fs::remove_file(repo.join("gone.txt")).unwrap();
    let asked = app.unstash(&repo, &stash, false, false);
    assert_eq!(asked.conflicts, ["base.txt", "crlf.txt"]);
    let result = app.unstash(&repo, &stash, false, true).result;
    assert_stops(&result, &["「變更」分頁解決"]);
    assert_eq!(content(&repo, "gone.txt"), "mine\n");
}

/// Git can repeat how the user has resolved a conflict before, and stage that. Then it would look as
/// if there had been none.
#[test]
fn a_conflict_that_git_resolves_itself_is_still_one() {
    let (_dir, repo) = repository();
    for name in ["enabled", "autoUpdate"] {
        git(&repo, &["config", &format!("rerere.{name}"), "true"]);
    }
    write(&repo, "base.txt", "mine\n");
    let stash = put_aside(&repo);
    commit_file(&repo, "base.txt", "later\n");
    let app = Git::new("");
    for content in ["resolved\n", "again\n"] {
        let result = app.unstash(&repo, &stash, false, true).result;
        assert_stops(&result, &["「變更」分頁解決"]);
        let unresolved = git(&repo, &["diff", "--name-only", "--diff-filter=U"]);
        assert_eq!(unresolved, "base.txt");
        write(&repo, "base.txt", content);
        git(&repo, &["add", "base.txt"]);
        git(&repo, &["rerere"]);
        git(&repo, &["reset", "--quiet", "--hard"]);
    }
}

/// Git gives such a file another name, with the id of a commit that nobody knows.
#[test]
fn a_conflict_between_a_file_and_a_folder_has_a_readable_name() {
    let (_dir, repo) = repository();
    write(&repo, "thing", "mine\n");
    git(&repo, &["add", "thing"]);
    let stash = put_aside(&repo);
    commit_file(&repo, "thing/a.txt", "later\n");
    let asked = Git::new("").unstash(&repo, &stash, false, false);
    assert_eq!(asked.conflicts, ["thing"]);
    assert_stops(&asked.result, &["：\n- thing\n"]);
}

/// The user saves a file just before the changes come back, or while they do.
#[cfg(windows)]
#[test]
fn a_change_at_the_last_moment_is_not_overwritten() {
    let (before, during) = (
        (" status --porcelain=v2", 2),
        (" checkout-index --force", 1),
    );
    let last = (" checkout-index --no-force", 1);
    let cases = [
        ("base.txt", before, "剛剛又改變了", "- base.txt"),
        ("gone.txt", before, "剛剛又改變了", "- gone.txt"),
        ("commit", before, "狀態剛剛改變了", ""),
        ("added.txt", before, "沒有全部放回來", "- added.txt"),
        ("new.txt", before, "沒有全部放回來", "- new.txt"),
        ("new.txt", during, "沒有全部放回來", "- new.txt"),
        // From here on, only git can notice it.
        (
            "added.txt",
            last,
            "沒有全部放回來",
            "added.txt already exists",
        ),
        ("new.txt", last, "沒有全部放回來", "new.txt already exists"),
        (
            "new.txt/now.txt",
            last,
            "沒有全部放回來",
            "new.txt already exists",
        ),
        (
            "new folder",
            last,
            "沒有全部放回來",
            "create directory at 'new folder'",
        ),
    ];
    for_all(cases, |(name, moment, words, listed)| {
        let (dir, repo) = with_all_changes();
        let expected = state(&repo);
        let stash = put_aside(&repo);
        let during = || {
            match name {
                "commit" => _ = git(&repo, &["commit", "--quiet", "--allow-empty", "-m", "x"]),
                _ => write(&repo, name, "now\n"),
            }
            state(&repo)
        };
        let (result, now) = meanwhile(dir.path(), moment, during, |app| {
            app.unstash(&repo, &stash, false, false).result
        });
        assert_fails(&result, &[words, listed]);
        if words == "沒有全部放回來" {
            assert_fails(&result, &["移到別的地方"]);
            assert_eq!(content(&repo, name), "now\n");
            assert_eq!(newest(&repo), stash);
            fs::remove_file(repo.join(name)).unwrap();
            // There can be an empty folder now.
            let _ = fs::remove_dir(repo.join("new.txt"));
            assert_works(&bring_back(&repo));
            assert_eq!(state(&repo), expected);
        } else {
            assert_eq!(state(&repo), now);
        }
    });
}

#[test]
fn a_stash_is_deleted_by_its_id() {
    let (_dir, repo) = repository();
    let app = Git::new("");
    let ids = ["one", "two", "three"].map(|message| {
        write(&repo, "base.txt", message);
        assert_works(&app.stash(&repo, message, false));
        newest(&repo)
    });
    let list = || app.stashes(&repo).unwrap();
    let mut others = list();
    let deleted = others.remove(1);
    let result = app.drop_stash(&repo, &ids[1]);
    assert_works(&result);
    assert_eq!(list(), others);
    let gone = app.drop_stash(&repo, &ids[1]);
    assert_fails(&gone, &["已經不在清單上"]);
    // The window can still show one that the user has just deleted in a terminal.
    assert_works(&app.unstash(&repo, &ids[1], false, false).result);
    assert_eq!(content(&repo, "base.txt"), "two");
    assert_eq!(list(), others);

    // It says how to get it back, and then it is as before.
    let command = result.output.lines().last().unwrap();
    let command: Vec<_> = command.split(' ').skip(1).collect();
    git(&repo, &command);
    assert_eq!(list()[0], deleted);
    assert_eq!(list()[1..], others);
    assert!(!app.drop_stash(&repo, &head(&repo)).ok);
    assert!(!app.unstash(&repo, &head(&repo), false, false).result.ok);
}

/// The user stashes something else at the moment at which the app deletes a stash.
#[cfg(windows)]
#[test]
fn another_stash_is_never_deleted() {
    for_all([false, true], |brings_back| {
        let (dir, repo) = repository();
        write(&repo, "base.txt", "mine\n");
        let stash = put_aside(&repo);
        write(&repo, "other.txt", "mine\n");
        let other = || git(&repo, &["stash", "push", "--quiet", "--message", "two"]);
        let moment = (" stash drop", 1);
        let (result, _) = meanwhile(dir.path(), moment, other, |app| match brings_back {
            true => app.unstash(&repo, &stash, false, false).result,
            false => app.drop_stash(&repo, &stash),
        });
        let reason = "剛剛改變了，所以沒有刪除";
        match brings_back {
            true => assert_stops(&result, &["修改已經放回來，但 stash 沒有刪除", reason]),
            false => assert_fails(&result, &[reason]),
        }
        let stashes = Git::new("").stashes(&repo).unwrap();
        let messages = stashes.iter().map(|stash| stash.message.as_str());
        assert!(messages.eq(["two", ""]), "{stashes:?}");
        assert_eq!(stashes[1].id, stash);
    });
}

#[test]
fn settings_of_the_user_do_not_matter() {
    let (_dir, repo) = with_all_changes();
    for (name, value) in [
        ("apply.whitespace", "error"),
        ("color.ui", "always"),
        ("commit.gpgSign", "true"),
        ("core.quotePath", "true"),
        ("diff.external", "false"),
        ("diff.ignoreSubmodules", "all"),
        ("diff.mnemonicPrefix", "true"),
        ("diff.noprefix", "true"),
        ("diff.renames", "copies"),
        ("gpg.program", "false"),
        ("log.date", "relative"),
        ("log.decorate", "full"),
        ("log.showSignature", "true"),
        ("merge.conflictStyle", "zdiff3"),
        ("stash.index", "true"),
        ("stash.showIncludeUntracked", "true"),
        ("status.showStash", "false"),
        ("status.showUntrackedFiles", "no"),
        ("submodule.recurse", "true"),
    ] {
        git(&repo, &["config", name, value]);
    }
    let app = Git::new("");
    let before = state(&repo);
    // Git says that when there is nothing to put aside.
    assert_works(&app.stash(&repo, "No local changes to save", true));
    let stash = newest(&repo);
    assert_eq!(app.status(&repo, false).unwrap().stashes, 1);
    let stashes = app.stashes(&repo).unwrap();
    assert_eq!((&stashes[0].id, stashes.len()), (&stash, 1));
    assert_eq!(app.stash_files(&repo, &stash).unwrap().len(), 14);
    assert_works(&bring_back(&repo));
    assert_eq!(state(&repo), before);
}

#[test]
fn all_worktrees_have_the_same_stashes() {
    let (dir, repo) = repository();
    let app = Git::new("");
    let second = dir.path().join("second");
    let add = ["worktree", "add", "--quiet", second.to_str().unwrap()];
    git(&repo, &add);
    write(&second, "base.txt", "mine\n");
    write(&second, "new.txt", "new\n");
    let stash = put_aside(&second);
    assert_eq!(app.status(&repo, false).unwrap().stashes, 1);
    assert_eq!(
        app.stashes(&repo).unwrap()[0].branch.as_deref(),
        Some("second")
    );
    assert_works(&app.unstash(&repo, &stash, false, false).result);
    assert_eq!(changes(&repo), "M base.txt\n?? new.txt");
    assert_eq!(changes(&second), "");
    assert_eq!(app.status(&second, false).unwrap().stashes, 0);
}

#[test]
fn repositories_inside_are_left_alone() {
    let (_dir, repo) = repository();
    let app = Git::new("");
    git(&repo, &["init", "--quiet", "nested"]);
    let lib = repo.join("lib");
    commit_inside(&repo, "lib");
    git(&repo, &["add", "lib"]);
    git(&repo, &["commit", "--quiet", "-m", "lib"]);
    write(&repo, "nested/a.txt", "mine\n");
    write(&lib, "a.txt", "mine\n");
    // Git does not put that aside.
    commit_inside(&repo, "lib");
    assert_refuses(&repo, &["沒有可以收起來的修改"], || {
        app.stash(&repo, "", true)
    });

    // Each time, there is something else besides.
    for name in ["new.txt", "base.txt", "lib"] {
        match name {
            "lib" => _ = git(&repo, &["add", "lib"]),
            _ => write(&repo, name, "mine\n"),
        }
        let before = (state(&repo), head(&lib));
        put_aside(&repo);
        assert_eq!(changes(&repo), "M lib\n?? nested/");
        assert_works(&bring_back(&repo));
        assert_eq!((state(&repo), head(&lib)), before);
    }

    // A new submodule.
    let new = repo.join("new");
    commit_inside(&repo, "new");
    write(&new, "a.txt", "mine\n");
    git(&repo, &["add", "new"]);
    let before = (state(&repo), head(&new));
    put_aside(&repo);
    assert_eq!(changes(&repo), "M lib\n?? nested/\n?? new/");
    assert_works(&bring_back(&repo));
    assert_eq!((state(&repo), head(&new)), before);
}

/// To git, a folder that is a repository is a submodule as soon as it is staged. When it has taken
/// the place of a file, git deletes it to write that again, with all commits in it.
#[test]
fn a_repository_in_the_place_of_a_file_is_not_deleted() {
    for_all([false, true], |staged| {
        let (_dir, repo) = repository();
        write(&repo, "other.txt", "mine\n");
        fs::remove_file(repo.join("base.txt")).unwrap();
        commit_inside(&repo, "base.txt");
        write(&repo, "base.txt/work.txt", "mine\n");
        if staged {
            git(&repo, &["add", "base.txt"]);
        }
        let inside = head(&repo.join("base.txt"));
        for with_new in [false, true] {
            assert_refuses(&repo, &["- base.txt", "沒有受 git 管理"], || {
                Git::new("").stash(&repo, "", with_new)
            });
        }
        assert_eq!(head(&repo.join("base.txt")), inside);
    });
}

/// The other way round, git does not even save the file.
#[test]
fn a_file_in_the_place_of_a_repository_is_not_deleted() {
    let (_dir, repo) = repository();
    commit_inside(&repo, "lib");
    git(&repo, &["add", "lib"]);
    git(&repo, &["commit", "--quiet", "-m", "lib"]);
    fs::remove_dir_all(repo.join("lib")).unwrap();
    write(&repo, "lib", "mine\n");
    write(&repo, "other.txt", "mine\n");
    assert_refuses(&repo, &["- lib", "沒有受 git 管理"], || {
        Git::new("").stash(&repo, "", true)
    });
    // Once it is staged, it is a file like all others.
    git(&repo, &["add", "lib"]);
    let before = state(&repo);
    put_aside(&repo);
    assert_eq!(changes(&repo), "");
    assert_works(&bring_back(&repo));
    assert_eq!(state(&repo), before);
}

/// `git stash push` would delete its `.git` folder, because it takes that for one with new files.
#[test]
fn a_damaged_repository_inside_keeps_its_commits() {
    let (_dir, repo) = repository();
    commit_inside(&repo, "inner");
    let inner = repo.join("inner/.git");
    write(&repo, "inner/work.txt", "mine\n");
    write(&inner, "HEAD", "");
    write(&repo, "moved/.git", "gitdir: ../gone\n");
    write(&repo, "moved/work.txt", "mine\n");
    let before = (state(&repo), files(&inner));
    put_aside(&repo);
    assert_eq!(changes(&repo), "");
    assert_eq!(files(&inner), before.1);
    assert_works(&bring_back(&repo));
    assert_eq!((state(&repo), files(&inner)), before);
}

/// A submodule that git no longer tracks, with and without its folder.
#[test]
fn a_removed_submodule_can_be_put_aside() {
    for_all([false, true], |is_kept| {
        let (_dir, repo) = repository();
        commit_inside(&repo, "lib");
        git(&repo, &["add", "lib"]);
        git(&repo, &["commit", "--quiet", "-m", "lib"]);
        git(&repo, &["rm", "--quiet", "--cached", "lib"]);
        let lib = repo.join("lib");
        if !is_kept {
            fs::remove_dir_all(&lib).unwrap();
        }
        write(&repo, "other.txt", "mine\n");
        let before = (state(&repo), lib.exists());
        put_aside(&repo);
        assert_eq!(changes(&repo), "");
        assert_works(&bring_back(&repo));
        assert_eq!((state(&repo), lib.exists()), before);
    });
}

/// Git saves nothing when only submodules have changed. Then the files would go away, but not what
/// is staged.
#[test]
fn a_submodule_can_become_a_folder_with_plain_files() {
    let (_dir, repo) = repository();
    commit_inside(&repo, "lib");
    git(&repo, &["add", "lib"]);
    git(&repo, &["commit", "--quiet", "-m", "lib"]);
    git(&repo, &["rm", "--quiet", "--cached", "lib"]);
    fs::remove_dir_all(repo.join("lib/.git")).unwrap();
    write(&repo, "lib/a.txt", "mine\n");
    assert_eq!(changes(&repo), "D  lib\n?? lib/a.txt");
    let before = state(&repo);
    put_aside(&repo);
    assert_eq!(changes(&repo), "");
    assert!(repo.join("lib").is_dir());
    assert_works(&bring_back(&repo));
    assert_eq!(state(&repo), before);

    // Some of the files can already be staged.
    git(&repo, &["add", "lib"]);
    write(&repo, "lib/b.txt", "mine\n");
    let before = state(&repo);
    put_aside(&repo);
    assert_eq!(changes(&repo), "");
    assert_works(&bring_back(&repo));
    assert_eq!(state(&repo), before);
}

/// Git leaves submodules as they are, but not a file that becomes one. Only in a terminal, such a
/// change can be put aside.
#[test]
fn a_submodule_does_not_replace_a_changed_file() {
    let (_dir, repo) = repository();
    fs::remove_file(repo.join("base.txt")).unwrap();
    commit_inside(&repo, "base.txt");
    git(&repo, &["add", "base.txt"]);
    git(&repo, &["stash", "push", "--quiet"]);
    write(&repo, "base.txt", "mine\n");
    assert_refuses(&repo, &["- base.txt"], || bring_back(&repo));
    git(&repo, &["add", "base.txt"]);
    assert_refuses(&repo, &["- base.txt"], || bring_back(&repo));
}

/// Without its folder, git would take it for deleted. The folder is not there in another worktree,
/// for example.
#[test]
fn a_new_submodule_comes_back_with_its_folder() {
    for_all([false, true], |is_kept| {
        let (_dir, repo) = repository();
        commit_inside(&repo, "lib");
        git(&repo, &["add", "lib"]);
        write(&repo, "other.txt", "mine\n");
        put_aside(&repo);
        assert_eq!(changes(&repo), "?? lib/");
        let lib = repo.join("lib");
        let commit = head(&lib);
        if !is_kept {
            fs::remove_dir_all(&lib).unwrap();
        }
        assert_works(&bring_back(&repo));
        assert_eq!(changes(&repo), "A  lib\n M other.txt");
        assert!(lib.is_dir());
        assert_eq!(lib.join(".git").exists(), is_kept);
        assert!(!is_kept || head(&lib) == commit);
    });
}

/// The commit of a submodule that is staged now would no longer be. The one that is checked out in
/// it stays, whatever happens.
#[test]
fn another_commit_of_a_submodule_stays() {
    let (_dir, repo) = repository();
    let lib = repo.join("lib");
    commit_inside(&repo, "lib");
    git(&repo, &["add", "lib"]);
    git(&repo, &["commit", "--quiet", "-m", "lib"]);
    commit_inside(&repo, "lib");
    git(&repo, &["add", "lib"]);
    let staged = head(&lib);
    // Like git, do nothing when there is nothing else.
    let words = ["沒有可以收起來的修改"];
    assert_refuses(&repo, &words, || Git::new("").stash(&repo, "", true));
    write(&repo, "other.txt", "mine\n");
    put_aside(&repo);
    commit_inside(&repo, "lib");
    let now = head(&lib);
    git(&repo, &["add", "lib"]);
    assert_refuses(&repo, &["- lib"], || bring_back(&repo));
    git(&repo, &["reset", "--quiet"]);
    assert_works(&bring_back(&repo));
    assert_eq!(changes(&repo), "MM lib\n M other.txt");
    assert_eq!(git(&repo, &["rev-parse", ":lib"]), staged);
    assert_eq!(head(&lib), now);
}

/// Bringing changes back is no operation that could be given up.
#[test]
fn conflicts_from_a_stash_are_no_operation() {
    let (_dir, repo) = conflicting();
    write(&repo, "base.txt", "mine\n");
    let stash = put_aside(&repo);
    commit_file(&repo, "base.txt", "later\n");
    // While the window asks about the conflicts, the user can delete it in a terminal.
    git(&repo, &["stash", "drop", "--quiet"]);
    let result = Git::new("").unstash(&repo, &stash, false, true).result;
    assert_stops(&result, &["「變更」分頁解決"]);
    assert!(!result.output.contains("還留著"), "{}", result.output);
    let status = Git::new("").status(&repo, true).unwrap();
    assert_eq!((status.operation, status.conflicted), (None, 1));
    write(&repo, "base.txt", "resolved\n");
    let file = strings(&["base.txt"]);
    Git::new("").resolve(&repo, &file, None).unwrap();
    assert_works(&Git::new("").commit(&repo, Some("main"), "resolved"));
    assert_eq!(changes(&repo), "");
}

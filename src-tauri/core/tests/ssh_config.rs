//! Runs the stored SSH commands with the real `ssh` and an SSH config of our own. `ssh -G`
//! prints what it would do, without connecting.
//!
//! Only on Windows: elsewhere ssh does not look for its config in `HOME`.
#![cfg(windows)]

use std::env;
use std::fs;
use std::path::Path;
use std::process::Command;

use sourcedock_core::git::Git;

const KEY: &str = r"C:\my keys\it's 100% 鑰匙";
const CONFIG: &str = "\
Host alias
  HostName server.invalid
  Port 2222
  IdentityFile C:/keys/other
Host plain.invalid
  IdentityFile C:/keys/other
Host legacy.invalid
  HostKeyAlgorithms ssh-rsa
Host behind
  HostName inner.invalid
  ProxyJump first.invalid,me@bastion:2200
";

fn git(repo: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap()
}

/// What ssh would do when git passes it these arguments from this repository.
fn settings(repo: &Path, args: &str) -> Vec<String> {
    let command = git(repo, &["config", "core.sshCommand"]);
    let command = format!("alias.print-settings=!{} -G", command.trim());
    let mut call = vec!["-c", &command, "print-settings"];
    call.extend(args.split(' '));
    let printed = git(repo, &call);
    // Git adds the arguments to the call, Git LFS adds them to the text of the command.
    let command = format!("{command} {args} #");
    assert_eq!(git(repo, &["-c", &command, "print-settings"]), printed);
    printed.lines().map(str::to_owned).collect()
}

fn assert_has(settings: &[String], expected: &[&str]) {
    for line in expected {
        assert!(settings.iter().any(|l| l == line), "{line}: {settings:#?}");
    }
    let keys = settings.iter().filter(|l| l.starts_with("identityfile "));
    assert_eq!(
        keys.collect::<Vec<_>>(),
        ["identityfile C:/my keys/it's 100%% 鑰匙"]
    );
    assert!(settings.iter().any(|l| l == "identitiesonly yes"));
}

/// One test, because it changes the environment of the whole process.
#[test]
fn a_repository_uses_its_own_key_only() {
    let dir = tempfile::tempdir().unwrap();
    let repo = &dir.path().join("repo");
    fs::create_dir_all(dir.path().join(".ssh")).unwrap();
    fs::write(dir.path().join(".ssh/config"), CONFIG).unwrap();
    // SAFETY: no other thread is running yet that uses the environment.
    unsafe {
        env::set_var("HOME", dir.path());
        env::remove_var("GIT_SSH_COMMAND");
    }
    let app = Git::new("");
    git(dir.path(), &["init", "--quiet", "-b", "main", "repo"]);
    git(repo, &["remote", "add", "origin", "git@alias:me/r.git"]);

    // The config is in use at all.
    git(repo, &["config", "core.sshCommand", "ssh"]);
    let default = settings(repo, "git@alias");
    assert!(default.contains(&"identityfile C:/keys/other".to_owned()));

    // An alias still leads to its server, but no longer brings its key.
    assert_eq!(app.set_key(repo, Some(KEY)).unwrap(), None);
    let status = app.status(repo, false).unwrap();
    assert_eq!(status.key_path.as_deref(), Some(KEY));
    assert_eq!(status.remote_url.as_deref(), Some("git@alias:me/r.git"));
    assert_has(
        &settings(repo, "git@alias"),
        &["hostname server.invalid", "port 2222", "user git"],
    );
    // Git passes the port of a URL like this. It has to win over the one in the config.
    assert_has(
        &settings(repo, "-p 2200 git@alias"),
        &["hostname server.invalid", "port 2200", "user git"],
    );
    // When the remote is changed later, nothing may lead to the old server.
    assert_has(
        &settings(repo, "git@elsewhere.invalid"),
        &["hostname elsewhere.invalid", "port 22"],
    );

    // Two names of one server, of which only one has a port.
    git(
        repo,
        &["remote", "add", "second", "git@server.invalid:org/r.git"],
    );
    assert_eq!(app.set_key(repo, Some(KEY)).unwrap(), None);
    for (name, port) in [
        ("git@alias", "port 2222"),
        ("git@server.invalid", "port 22"),
    ] {
        assert_has(&settings(repo, name), &["hostname server.invalid", port]);
    }
    git(repo, &["remote", "remove", "second"]);

    // The port in the URL is removed after the key was assigned.
    let url = "ssh://git@alias:2200/me/r.git";
    git(repo, &["remote", "set-url", "origin", url]);
    assert_eq!(app.set_key(repo, Some(KEY)).unwrap(), None);
    for (args, port) in [
        ("-p 2200 git@alias", "port 2200"),
        ("git@alias", "port 2222"),
    ] {
        assert_has(&settings(repo, args), &["hostname server.invalid", port]);
    }

    // The jump host can be an alias, which only the user's settings explain.
    git(
        repo,
        &["remote", "set-url", "origin", "git@behind:me/r.git"],
    );
    assert_eq!(app.set_key(repo, Some(KEY)).unwrap(), None);
    let jump = r#"proxycommand ssh -J first.invalid -W "[%h]:%p" ssh://me@bastion:2200"#;
    assert_has(
        &settings(repo, "git@behind"),
        &["hostname inner.invalid", jump],
    );

    // A host whose own entry in the config has another key.
    let url = "git@plain.invalid:me/r.git";
    git(repo, &["remote", "set-url", "origin", url]);
    assert_eq!(app.set_key(repo, Some(KEY)).unwrap(), None);
    assert_has(
        &settings(repo, "git@plain.invalid"),
        &["hostname plain.invalid", "port 22"],
    );

    // Old servers need settings that ssh does not use by default.
    let url = "ssh://git@legacy.invalid:2200/r.git";
    git(repo, &["remote", "set-url", "origin", url]);
    assert_eq!(app.set_key(repo, Some(KEY)).unwrap(), None);
    assert_has(
        &settings(repo, "git@legacy.invalid"),
        &["hostkeyalgorithms ssh-rsa"],
    );

    // The environment variable must not replace the key of the repository, but it stays in
    // force for the others.
    let leave_mark = |name: &str| {
        let file = dir.path().join(name).display().to_string();
        format!("touch '{}' && false", file.replace('\\', "/"))
    };
    git(repo, &["config", "core.sshCommand", &leave_mark("own")]);
    // SAFETY: as above.
    unsafe { env::set_var("GIT_SSH_COMMAND", leave_mark("variable")) };
    let used = |name: &str| dir.path().join(name).exists();
    assert!(!app.pull(repo).result.ok);
    assert!(used("own") && !used("variable"));
    app.set_key(repo, None).unwrap();
    assert!(!app.pull(repo).result.ok);
    assert!(used("variable"));

    // A broken SSH config is reported, not hidden.
    fs::write(dir.path().join(".ssh/config"), "NoSuchOption 1\n").unwrap();
    let error = app.set_key(repo, Some(KEY)).unwrap_err();
    assert!(error.contains("nosuchoption"), "{error}");
}

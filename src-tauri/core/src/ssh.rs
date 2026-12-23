//! Builds and reads the `core.sshCommand` values that tie a repository to one SSH key.

use std::env;

/// The host that git passes to ssh for a URL: `host` or `user@host`, where the host can be an alias
/// from the SSH config. `None` for URLs that git does not open with SSH.
pub fn destination(url: &str) -> Option<&str> {
    if let Some((scheme, rest)) = url.split_once("://") {
        if !matches!(scheme, "ssh" | "git+ssh" | "ssh+git") {
            return None;
        }
        let authority = rest.split('/').next()?;
        match authority.rsplit_once(':') {
            Some((destination, port)) if port.parse::<u16>().is_ok() => Some(destination),
            _ => Some(authority),
        }
    } else {
        // [user@]host:path. One letter before the colon is a Windows drive.
        let (destination, _) = url.split_once(':')?;
        (destination.len() > 1 && !destination.contains(['/', '\\'])).then_some(destination)
    }
}

/// What `ssh -G` prints about a destination.
pub struct Settings {
    /// With the SSH settings of the user and the system.
    pub configured: String,
    /// With ssh's own defaults only.
    pub default: String,
}

/// The settings about reaching and trusting a host.
///
/// Left out is everything that could bring in another key or account, such as `IdentityFile`,
/// `CertificateFile` and shared connections (`ControlPath`).
const COPIED: [&str; 19] = [
    "HostName",
    "User",
    "Port",
    "ProxyJump",
    "ProxyCommand",
    "AddressFamily",
    "BindAddress",
    "ConnectTimeout",
    "ServerAliveInterval",
    "ServerAliveCountMax",
    "HostKeyAlias",
    "HostKeyAlgorithms",
    "KexAlgorithms",
    "Ciphers",
    "MACs",
    "PubkeyAcceptedAlgorithms",
    "IdentityAgent",
    "StrictHostKeyChecking",
    "UserKnownHostsFile",
];

impl Settings {
    /// The options (name and value) with which ssh reaches the host in the same way without its
    /// config files.
    fn options(&self) -> Vec<(&'static str, String)> {
        let mut options = Vec::new();
        for name in COPIED {
            let value = setting(&self.configured, name);
            let Some(value) = value.filter(|_| value != setting(&self.default, name)) else {
                continue;
            };
            options.push(match name {
                // `%` starts a placeholder here.
                "HostName" => (name, value.replace('%', "%%")),
                "ProxyJump" => ("ProxyCommand", jump_command(value)),
                _ => (name, value.to_owned()),
            });
        }
        options
    }
}

/// What ssh itself runs for a `ProxyJump` setting, but without passing on `-F none`. The jump
/// hosts can be aliases from the user's settings, and have their own keys there.
fn jump_command(hosts: &str) -> String {
    match hosts.rsplit_once(',') {
        // The last host is the nearest to the target.
        Some((before, last)) => format!("ssh -J {before} -W \"[%h]:%p\" ssh://{last}"),
        None => format!("ssh -W \"[%h]:%p\" ssh://{hosts}"),
    }
}

/// Builds the command that lets ssh use only `key`.
///
/// `-F none` makes ssh ignore the settings of the user and the system. Otherwise it would also
/// offer the keys that those name for a host, even with `IdentitiesOnly=yes`: after the chosen
/// key, or before it when an agent holds them. The server would then log in another account.
/// What the settings say about reaching the hosts is copied into the command.
pub fn command(key: &str, hosts: &[(&str, Settings)]) -> String {
    let path = if cfg!(windows) {
        key.replace('\\', "/")
    } else {
        key.to_owned()
    };
    // Not `-i`: when that file is missing, ssh only prints a warning and goes on with the user's
    // default keys, which may belong to another account.
    // The value is read like a line of an SSH config, where `%` starts a placeholder.
    let key = quote(&format!("IdentityFile=\"{}\"", path.replace('%', "%%")));
    let ssh = format!("ssh -F none -o {key} -o IdentitiesOnly=yes");

    // Each host gets its own settings only. Given to every host, they could send a push to the
    // old server after the user has changed the remote.
    let mut cases = String::new();
    for (destination, settings) in hosts {
        let options = settings.options();
        let mut add_case = |arguments: String, with_port: bool| {
            let options = options.iter().filter(|(n, _)| with_port || *n != "Port");
            let options: String = options
                .map(|(name, value)| format!("-o {} ", quote(&format!("{name}={value}"))))
                .collect();
            cases += &format!("{arguments}) set -- {options}\"$@\" ;; ");
        };
        let host = quote(&format!(" {destination} "));
        if options.iter().any(|(name, _)| *name == "Port") {
            // Git passes a port in the URL as `-p`, which would lose against a port before it.
            add_case(format!("*' -p '*{host}*"), false);
        }
        if !options.is_empty() {
            add_case(format!("*{host}*"), true);
        }
    }
    if cases.is_empty() {
        return ssh;
    }
    // Git takes the first word for the name of the program. If that is not `ssh`, it tries the
    // command out before every connection. Hence the name of this function and the space.
    format!(r#"ssh () {{ case " $* " in {cases}esac; exec {ssh} "$@"; }}; ssh"#)
}

/// The key that a `core.sshCommand` value is tied to. `None` when ssh may also use other keys,
/// as with a handwritten `ssh -i KEY`.
pub fn key_in_command(command: &str) -> Option<String> {
    let words = split(command);
    let pairs: Vec<(&str, &str)> = words
        .windows(2)
        .map(|pair| (pair[0].as_str(), pair[1].as_str()))
        .collect();
    if !pairs.contains(&("-F", "none")) || !pairs.contains(&("-o", "IdentitiesOnly=yes")) {
        return None;
    }
    let file = pairs.iter().find_map(|(option, value)| {
        let value = value.strip_prefix("IdentityFile=");
        value.filter(|_| *option == "-o")
    })?;
    Some(native_path(&file.trim_matches('"').replace("%%", "%")))
}

/// Turns the spellings used in SSH settings (`~/.ssh/id`, `/c/Users/me/id`, `C:/Users/me/id`)
/// into one that can be shown and compared.
pub fn native_path(path: &str) -> String {
    let mut path = path.to_owned();
    if let (Some(rest), Some(home)) = (path.strip_prefix("~/"), env::home_dir()) {
        path = format!("{}/{rest}", home.display());
    }
    if cfg!(windows) {
        if let [b'/', drive, b'/', ..] = path.as_bytes()
            && drive.is_ascii_alphabetic()
        {
            path = format!("{}:{}", drive.to_ascii_uppercase() as char, &path[2..]);
        }
        path = path.replace('/', "\\");
    }
    path
}

/// Finds a setting in the output of `ssh -G`, which has a name and a value on each line.
fn setting<'a>(settings: &'a str, name: &str) -> Option<&'a str> {
    settings
        .lines()
        .filter_map(|line| line.split_once(' '))
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value)
}

/// Quotes a word for the POSIX shell that git runs the command with.
fn quote(word: &str) -> String {
    if word.contains(|c: char| !c.is_ascii_alphanumeric() && !"-_.=:/@".contains(c)) {
        format!("'{}'", word.replace('\'', r"'\''"))
    } else {
        word.to_owned()
    }
}

/// Splits a shell command into words. Handles quotes and escapes, not expansions.
fn split(command: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    let mut chars = command.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) if c == q => quote = None,
            Some('\'') => word.get_or_insert_default().push(c),
            None if c == '\'' || c == '"' => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            None if c.is_whitespace() => words.extend(word.take()),
            // Between double quotes a backslash only escapes these characters.
            _ if c == '\\'
                && (quote.is_none() || matches!(chars.peek(), Some('"' | '\\' | '$' | '`'))) =>
            {
                word.get_or_insert_default().extend(chars.next())
            }
            _ => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_ssh_urls() {
        for (url, expected) in [
            ("git@github.com:org/repo.git", Some("git@github.com")),
            ("github-xue:org/repo.git", Some("github-xue")),
            ("ssh://git@host:2222/repo", Some("git@host")),
            ("ssh://host/repo", Some("host")),
            ("https://github.com/org/repo.git", None),
            ("file:///D:/repos/x", None),
            (r"D:\repos\x", None),
            ("D:/repos/x", None),
            ("../relative:path", None),
            ("", None),
        ] {
            assert_eq!(destination(url), expected, "{url}");
        }
    }

    fn host<'a>(name: &'a str, configured: &str, default: &str) -> (&'a str, Settings) {
        let settings = Settings {
            configured: configured.to_owned(),
            default: default.to_owned(),
        };
        (name, settings)
    }

    #[test]
    fn command_names_only_the_key_for_an_ordinary_host() {
        let settings = "user git\nhostname github.com\nport 22\n";
        let github = host("git@github.com", settings, settings);
        let expected = "ssh -F none -o 'IdentityFile=\"/keys/a\"' -o IdentitiesOnly=yes";
        assert_eq!(command("/keys/a", &[github]), expected);
        assert_eq!(command("/keys/a", &[]), expected);
    }

    #[test]
    fn command_keeps_how_to_reach_each_host() {
        let default = "user me\nhostname x\nport 22\nidentityfile ~/.ssh/id_rsa\n";
        let alias = host(
            "github-xue",
            "user git\nhostname github.com\nport 443\nidentityfile ~/.ssh/b\n\
             proxycommand nc %h %p\n",
            default,
        );
        let other = host("git@other", "hostname 10.0.0.1\n", default);
        let plain = host("git@plain", default, default);
        assert_eq!(
            command("/keys/a", &[alias, other, plain]),
            "ssh () { case \" $* \" in \
             *' -p '*' github-xue '*) set -- -o HostName=github.com -o User=git \
             -o 'ProxyCommand=nc %h %p' \"$@\" ;; \
             *' github-xue '*) set -- -o HostName=github.com -o User=git -o Port=443 \
             -o 'ProxyCommand=nc %h %p' \"$@\" ;; \
             *' git@other '*) set -- -o HostName=10.0.0.1 \"$@\" ;; \
             esac; \
             exec ssh -F none -o 'IdentityFile=\"/keys/a\"' -o IdentitiesOnly=yes \"$@\"; }; ssh"
        );
    }

    #[test]
    fn jump_hosts_are_looked_up_in_the_settings() {
        for (jump, expected) in [
            ("bastion", r#"ssh -W "[%h]:%p" ssh://bastion"#),
            ("a,me@b:2222", r#"ssh -J a -W "[%h]:%p" ssh://me@b:2222"#),
            ("a,b:1,c", r#"ssh -J a,b:1 -W "[%h]:%p" ssh://c"#),
        ] {
            let settings = Settings {
                configured: format!("proxyjump {jump}\n"),
                default: String::new(),
            };
            assert_eq!(settings.options(), [("ProxyCommand", expected.to_owned())]);
        }
    }

    #[cfg(windows)]
    #[test]
    fn reads_the_key_back_from_a_command() {
        let alias = || {
            let default = "hostname github-xue\n";
            host("git@github-xue", "hostname github.com\n", default)
        };
        for key in [r"C:\keys\a", r"C:\my keys\it's 100% 鑰匙"] {
            for command in [command(key, &[]), command(key, &[alias()])] {
                assert_eq!(key_in_command(&command).as_deref(), Some(key), "{command}");
            }
        }
        // These may end up using another key.
        for command in [
            "ssh -i C:/keys/a -o IdentitiesOnly=yes",
            "ssh -F none -i C:/keys/a -o IdentitiesOnly=yes",
            "ssh -F none -o IdentityFile=C:/keys/a",
            "ssh -o IdentityFile=C:/keys/a -o IdentitiesOnly=yes",
            "plink -batch",
        ] {
            assert_eq!(key_in_command(command), None, "{command}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn paths_are_shown_in_one_spelling() {
        for path in [r"C:\keys\a", "C:/keys/a", "/c/keys/a"] {
            assert_eq!(native_path(path), r"C:\keys\a");
        }
        let key = env::home_dir().unwrap().join(r".ssh\id_test");
        assert_eq!(native_path("~/.ssh/id_test"), key.to_str().unwrap());
    }
}

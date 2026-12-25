//! Parser for `git status --porcelain=v2 --branch -z`.

use serde::Serialize;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Status {
    /// Commit id of HEAD; `None` before the first commit.
    pub head: Option<String>,
    /// `None` when HEAD is detached.
    pub branch: Option<String>,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    /// Only with `--show-stash`, and not from a git before 2.35.
    pub stashes: usize,
    pub files: Vec<FileChange>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileChange {
    pub path: String,
    /// Previous path of a renamed or copied file.
    pub orig_path: Option<String>,
    /// Status letter of the staged change, if any.
    pub staged: Option<char>,
    /// Status letter of the change that is not staged, if any. `?` means untracked.
    pub unstaged: Option<char>,
    pub conflicted: bool,
    /// Whether it is a submodule and nothing else: not a file in the newest commit, for example,
    /// that has been replaced by one. Only `git status` tells.
    pub submodule: bool,
}

pub fn parse(output: &[u8]) -> Status {
    let text = String::from_utf8_lossy(output);
    let mut records = text.split('\0');
    let mut status = Status::default();

    while let Some(record) = records.next() {
        let Some((kind, rest)) = record.split_once(' ') else {
            continue;
        };
        // The path is always the last field and may itself contain spaces.
        let path_field = match kind {
            "#" => {
                parse_header(rest, &mut status);
                continue;
            }
            "?" => {
                status.files.push(FileChange {
                    path: rest.to_owned(),
                    unstaged: Some('?'),
                    ..Default::default()
                });
                continue;
            }
            "1" => 7,
            "2" => 8,
            "u" => 9,
            _ => continue,
        };
        let mut fields = rest.splitn(path_field + 1, ' ');
        let mut letters = fields.next().unwrap_or_default().chars();
        let mut letter = || letters.next().filter(|c| *c != '.');
        let (staged, unstaged) = (letter(), letter());
        // After a field about the state of a submodule come the modes: in the newest commit, in the
        // index and on the disk. A conflict has one for each version instead of the first two.
        let modes = if kind == "u" { 4 } else { 3 };
        let mut modes = fields.by_ref().skip(1).take(modes);
        let submodule = modes.all(|mode| matches!(mode, "160000" | "000000"));
        status.files.push(FileChange {
            path: fields.last().unwrap_or_default().to_owned(),
            orig_path: (kind == "2")
                .then(|| records.next().map(str::to_owned))
                .flatten(),
            staged,
            unstaged,
            conflicted: kind == "u",
            submodule,
        });
    }
    status
}

fn parse_header(header: &str, status: &mut Status) {
    let Some((name, value)) = header.split_once(' ') else {
        return;
    };
    match name {
        "branch.oid" if value != "(initial)" => status.head = Some(value.to_owned()),
        "branch.head" if value != "(detached)" => status.branch = Some(value.to_owned()),
        "branch.upstream" => status.upstream = Some(value.to_owned()),
        "stash" => status.stashes = value.parse().unwrap_or_default(),
        "branch.ab" => {
            let mut counts = value
                .split(' ')
                .map(|n| n.trim_start_matches(['+', '-']).parse().unwrap_or(0));
            status.ahead = counts.next().unwrap_or(0);
            status.behind = counts.next().unwrap_or(0);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IDS: &str = "N... 100644 100644 100644 1111111 2222222";

    #[test]
    fn reads_branch_headers() {
        let status = parse(
            b"# branch.oid abc123\0# branch.head dev\0# branch.upstream origin/dev\0# branch.ab +2 -13\0\
              # stash 4\0",
        );
        assert_eq!(status.head.as_deref(), Some("abc123"));
        assert_eq!(status.branch.as_deref(), Some("dev"));
        assert_eq!(status.upstream.as_deref(), Some("origin/dev"));
        assert_eq!((status.ahead, status.behind), (2, 13));
        assert_eq!(status.stashes, 4);
        assert!(status.files.is_empty());
    }

    #[test]
    fn detached_and_unborn_heads_have_no_name() {
        assert_eq!(
            parse(b"# branch.oid (initial)\0# branch.head (detached)\0"),
            Status::default()
        );
    }

    #[test]
    fn reads_every_kind_of_file_entry() {
        let output = format!(
            "1 M. {IDS} staged file.txt\0\
             1 .D {IDS} gone.txt\0\
             1 MM {IDS} 中文 檔名.txt\0\
             2 R. {IDS} R100 new name.txt\0old name.txt\0\
             u UU N... 100644 100644 100644 100644 1 2 3 both sides.txt\0\
             1 .M SC.. 160000 160000 160000 1111111 1111111 a submodule\0\
             1 .D S... 160000 160000 000000 1111111 1111111 an old submodule\0\
             1 T. S... 100644 160000 160000 1111111 2222222 a file before\0\
             1 .T S... 160000 160000 100644 1111111 1111111 a file now\0\
             ? new dir/[id].tsx\0"
        );
        let file = |path: &str, staged, unstaged| FileChange {
            path: path.to_owned(),
            staged,
            unstaged,
            ..Default::default()
        };
        assert_eq!(
            parse(output.as_bytes()).files,
            [
                file("staged file.txt", Some('M'), None),
                file("gone.txt", None, Some('D')),
                file("中文 檔名.txt", Some('M'), Some('M')),
                FileChange {
                    orig_path: Some("old name.txt".to_owned()),
                    ..file("new name.txt", Some('R'), None)
                },
                FileChange {
                    conflicted: true,
                    ..file("both sides.txt", Some('U'), Some('U'))
                },
                FileChange {
                    submodule: true,
                    ..file("a submodule", None, Some('M'))
                },
                FileChange {
                    submodule: true,
                    ..file("an old submodule", None, Some('D'))
                },
                file("a file before", Some('T'), None),
                file("a file now", None, Some('T')),
                file("new dir/[id].tsx", None, Some('?')),
            ]
        );
    }
}

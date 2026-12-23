//! The commits of a repository and the lines between them, ready to be drawn.

use serde::Serialize;

/// The fields of a commit for `git log --format`. The subject comes last, because it can contain
/// anything.
pub const FORMAT: &str = "%H%x1f%P%x1f%ct%x1f%D%x1f%aN%x1f%s";

#[derive(Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Graph {
    /// One per row, children before their parents.
    pub commits: Vec<Commit>,
    pub edges: Vec<Edge>,
    pub columns: usize,
    /// Whether there are older commits, which were left out.
    pub more: bool,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Commit {
    pub id: String,
    pub subject: String,
    pub author: String,
    /// In seconds since 1970.
    pub time: i64,
    pub refs: Vec<Ref>,
    pub column: usize,
}

/// A name that points to a commit.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Ref {
    pub kind: RefKind,
    pub name: String,
    /// Whether this is what is checked out.
    pub current: bool,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RefKind {
    /// HEAD itself, when no branch is checked out.
    Head,
    Branch,
    Remote,
    Tag,
}

/// The line from a commit to one of its parents. Between the two rows it stays in its lane.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Edge {
    /// Row of the commit.
    pub from: usize,
    /// Row of the parent, or `None` when it was left out.
    pub to: Option<usize>,
    /// The column in which the line runs.
    pub lane: usize,
}

/// A column that is taken by lines to a commit further down.
struct Lane<'a> {
    parent: &'a str,
    edges: Vec<usize>,
}

/// Reads the output of `git log -z` with [`FORMAT`] and `--decorate=full`, and lays out the first
/// `limit` commits.
pub fn parse(output: &[u8], limit: usize) -> Graph {
    let text = String::from_utf8_lossy(output);
    let mut graph = Graph::default();
    let mut lanes: Vec<Option<Lane>> = Vec::new();

    for (row, record) in text.split_terminator('\0').enumerate() {
        if row == limit {
            graph.more = true;
            break;
        }
        let mut fields = record.splitn(6, '\x1f');
        let mut field = || fields.next().unwrap_or_default();
        let (id, parents, time, refs, author, subject) =
            (field(), field(), field(), field(), field(), field());

        // The lines of all children end here. The commit takes the place of the leftmost.
        let mut column = None;
        for (index, lane) in lanes.iter_mut().enumerate() {
            if let Some(ended) = lane.take_if(|lane| lane.parent == id) {
                column.get_or_insert(index);
                for edge in ended.edges {
                    graph.edges[edge].to = Some(row);
                }
            }
        }
        let column = column.unwrap_or_else(|| free_lane(&mut lanes));

        for (number, parent) in parents.split_whitespace().enumerate() {
            let lane = if number == 0 {
                // The first parent is the branch the commit was made on, so it goes straight down.
                column
            } else {
                // A merged branch may already have a line of its own.
                let on_the_way =
                    |lane: &Option<Lane>| lane.as_ref().is_some_and(|l| l.parent == parent);
                let lane = lanes.iter().position(on_the_way);
                lane.unwrap_or_else(|| free_lane(&mut lanes))
            };
            let edges = &mut lanes[lane]
                .get_or_insert(Lane {
                    parent,
                    edges: Vec::new(),
                })
                .edges;
            edges.push(graph.edges.len());
            graph.edges.push(Edge {
                from: row,
                to: None,
                lane,
            });
        }

        graph.commits.push(Commit {
            id: id.to_owned(),
            subject: subject.to_owned(),
            author: author.to_owned(),
            time: time.parse().unwrap_or_default(),
            refs: parse_refs(refs),
            column,
        });
    }
    graph.columns = lanes.len();
    graph
}

/// The leftmost column without a line.
fn free_lane(lanes: &mut Vec<Option<Lane>>) -> usize {
    lanes.iter().position(Option::is_none).unwrap_or_else(|| {
        lanes.push(None);
        lanes.len() - 1
    })
}

/// Reads names such as `HEAD -> refs/heads/main, tag: refs/tags/v1, refs/remotes/origin/main`.
fn parse_refs(refs: &str) -> Vec<Ref> {
    let parse_ref = |name: &str| {
        let (name, current) = match name.strip_prefix("HEAD -> ") {
            Some(name) => (name, true),
            None => (name, name == "HEAD"),
        };
        let name = name.strip_prefix("tag: ").unwrap_or(name);
        let (kind, name) = if name == "HEAD" {
            (RefKind::Head, name)
        } else if let Some(name) = name.strip_prefix("refs/heads/") {
            (RefKind::Branch, name)
        } else if let Some(name) = name.strip_prefix("refs/tags/") {
            (RefKind::Tag, name)
        } else {
            let name = name.strip_prefix("refs/remotes/")?;
            // Only says which branch a clone starts with.
            if name.ends_with("/HEAD") {
                return None;
            }
            (RefKind::Remote, name)
        };
        Some(Ref {
            kind,
            name: name.to_owned(),
            current,
        })
    };
    // A name cannot contain a space.
    refs.split(", ").filter_map(parse_ref).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lays out commits that are written as `id: parents`.
    fn layout(commits: &[&str], limit: usize) -> Graph {
        let record = |commit: &&str| {
            let (id, parents) = commit.split_once(':').unwrap();
            format!("{id}\x1f{}\x1f0\x1f\x1fTest\x1f{id}\0", parents.trim())
        };
        let output: String = commits.iter().map(record).collect();
        parse(output.as_bytes(), limit)
    }

    fn columns(graph: &Graph) -> Vec<usize> {
        graph.commits.iter().map(|commit| commit.column).collect()
    }

    /// The lines as (from, to, lane).
    fn lines(graph: &Graph) -> Vec<(usize, Option<usize>, usize)> {
        let line = |edge: &Edge| (edge.from, edge.to, edge.lane);
        graph.edges.iter().map(line).collect()
    }

    #[test]
    fn a_single_branch_is_a_straight_line() {
        let graph = layout(&["c: b", "b: a", "a:"], 10);
        assert_eq!(columns(&graph), [0, 0, 0]);
        assert_eq!(lines(&graph), [(0, Some(1), 0), (1, Some(2), 0)]);
        assert_eq!((graph.columns, graph.more), (1, false));
    }

    #[test]
    fn a_merged_branch_gets_a_lane_until_it_forks_off() {
        // m merges f; f and b both start from a.
        let graph = layout(&["m: b f", "f: a", "b: a", "a:"], 10);
        assert_eq!(columns(&graph), [0, 1, 0, 0]);
        assert_eq!(
            lines(&graph),
            [
                (0, Some(2), 0),
                (0, Some(1), 1),
                (1, Some(3), 1),
                (2, Some(3), 0)
            ]
        );
        assert_eq!(graph.columns, 2);
    }

    #[test]
    fn merging_a_branch_that_goes_on_joins_its_line() {
        // n continues the branch that m has merged.
        let graph = layout(&["n: f", "m: b f", "f: a", "b: a", "a:"], 10);
        assert_eq!(columns(&graph), [0, 1, 0, 1, 0]);
        assert_eq!(
            lines(&graph)[..3],
            [(0, Some(2), 0), (1, Some(3), 1), (1, Some(2), 0)]
        );
        assert_eq!(graph.columns, 2);
    }

    #[test]
    fn a_free_lane_is_used_again() {
        // Two branches that never overlap, beside a main line that runs all the way.
        let graph = layout(&["e: d", "y: d", "d: c", "x: c", "c:"], 10);
        assert_eq!(columns(&graph), [0, 1, 0, 1, 0]);
        assert_eq!(graph.columns, 2);
    }

    #[test]
    fn no_line_runs_through_another_commit() {
        let graph = layout(
            &[
                "k: j g", "z: h", "j: i h", "i: e", "h: f", "g: d f", "f: d", "e: d", "d: b c",
                "c: a", "b: a", "a:",
            ],
            20,
        );
        for edge in &graph.edges {
            let rows = edge.from + 1..edge.to.unwrap();
            for row in rows {
                assert_ne!(graph.commits[row].column, edge.lane, "{edge:?}, row {row}");
            }
        }
    }

    #[test]
    fn lines_to_commits_that_were_left_out_stay_open() {
        let graph = layout(&["c: b", "x: a", "b: a", "a:"], 2);
        assert_eq!(graph.commits.len(), 2);
        assert_eq!(lines(&graph), [(0, None, 0), (1, None, 1)]);
        assert!(graph.more);
        // Exactly as many as allowed.
        assert!(!layout(&["b: a", "a:"], 2).more);
        assert_eq!(layout(&[], 2), Graph::default());
    }

    #[test]
    fn reads_the_fields_of_a_commit() {
        let output = "abc\x1f\x1f1766480000\x1fHEAD -> refs/heads/功能/登入, tag: refs/tags/v1,x, \
                      refs/remotes/origin/HEAD, refs/remotes/origin/main, refs/stash\x1f王 小明\x1f\
                      修正 a, b\x1fc\0";
        let graph = parse(output.as_bytes(), 10);
        let commit = &graph.commits[0];
        assert_eq!((commit.id.as_str(), commit.time), ("abc", 1766480000));
        assert_eq!(commit.author, "王 小明");
        assert_eq!(commit.subject, "修正 a, b\x1fc");
        let expected = [
            (RefKind::Branch, "功能/登入", true),
            (RefKind::Tag, "v1,x", false),
            (RefKind::Remote, "origin/main", false),
        ];
        let expected = expected.map(|(kind, name, current)| Ref {
            kind,
            name: name.to_owned(),
            current,
        });
        assert_eq!(commit.refs, expected);
    }

    #[test]
    fn shows_head_when_no_branch_is_checked_out() {
        let names = |refs| {
            let refs = parse_refs(refs).into_iter();
            refs.map(|r| (r.name, r.current)).collect::<Vec<_>>()
        };
        assert_eq!(
            names("HEAD, refs/heads/main"),
            [("HEAD".to_owned(), true), ("main".to_owned(), false)]
        );
        assert_eq!(names(""), []);
    }
}

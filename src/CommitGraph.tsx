import { useEffect, useMemo, useRef, useState } from "react";
import { api, type Commit, type CommitRef, type Graph, type RepoStatus } from "./api";
import { dateTime } from "./util";

/** How many commits are read at first, and how many more each time the user asks. */
const STEP = 1000;

/** Height of a row. The style sheet has it as well. */
const ROW = 26;
/** Width of a column. They get narrower when there are so many that no text would fit. */
const COLUMN = 14;
const MAX_WIDTH = 240;
/** Colors in the style sheet. Neighboring columns have different ones. */
const COLORS = 8;

/** Rows drawn above the visible ones, so that nothing is missing while scrolling. */
const SPARE = 15;

const y = (row: number) => (row + 0.5) * ROW;

interface Props {
  path: string;
  /** Read again after everything that may have changed the repository. */
  status: RepoStatus;
  /** Whether the graph can be seen. It is not read again while it cannot. */
  visible: boolean;
}

export function CommitGraph({ path, status, visible }: Props) {
  const [limit, setLimit] = useState(STEP);
  const [graph, setGraph] = useState<Graph | null>(null);
  const [error, setError] = useState<string | null>(null);
  /** The number of the latest request, and of the one whose answer is shown. */
  const requests = useRef({ latest: 0, shown: 0 });

  useEffect(() => {
    if (!visible) return;
    const id = ++requests.current.latest;
    const show = (graph: Graph | null, error: string | null) => {
      // An older answer is better than none while the newest is on its way, but must not replace
      // a newer one.
      if (id < requests.current.shown) return;
      requests.current.shown = id;
      if (graph) setGraph(graph);
      setError(error);
    };
    api.commitGraph(path, limit).then(
      (graph) => show(graph, null),
      (e) => show(null, String(e)),
    );
  }, [path, status, visible, limit]);

  if (error) return <pre className="log bad">{error}</pre>;
  if (!graph) return <p className="muted">讀取線圖中</p>;
  if (graph.commits.length === 0) return <p className="muted">還沒有任何 commit。</p>;
  return <Drawing graph={graph} onMore={() => setLimit(limit + STEP)} />;
}

interface DrawingProps {
  graph: Graph;
  onMore: () => void;
}

function Drawing({ graph, onMore }: DrawingProps) {
  const { commits, columns } = graph;
  const scroller = useRef<HTMLDivElement>(null);
  /** Only the rows around the visible ones are drawn, because there can be thousands. */
  const [top, setTop] = useState(0);
  /** How many commits there were when the user asked for more. */
  const [asked, setAsked] = useState(0);
  const first = Math.max(0, top - SPARE);
  const last = Math.min(commits.length, top + Math.ceil(screen.height / ROW) + SPARE);

  const column = Math.min(COLUMN, MAX_WIDTH / columns);
  const width = Math.ceil(column * columns) + 8;
  const lines = useMemo(() => layLines(graph, column), [graph, column]);

  const paths = Array.from({ length: COLORS }, () => "");
  for (const line of lines) {
    if (line.from < last && line.to >= first) paths[line.lane % COLORS] += line.path;
  }

  return (
    <div
      className="graph"
      ref={scroller}
      // Lets the keyboard scroll it.
      tabIndex={0}
      aria-label="線圖"
      onScroll={() => setTop(Math.floor(scroller.current!.scrollTop / ROW))}
    >
      <div className="rows" style={{ height: commits.length * ROW }}>
        <ul style={{ top: first * ROW }}>
          {commits.slice(first, last).map((commit) => (
            <Row key={commit.id} commit={commit} indent={width} />
          ))}
        </ul>
        <svg width={width} height={commits.length * ROW} aria-hidden="true">
          {paths.map((path, color) => path && <path key={color} className={`lane-${color}`} d={path} />)}
          {commits.slice(first, last).map((commit, index) => (
            <circle
              key={commit.id}
              className={`lane-${commit.column % COLORS} ${isCurrent(commit) ? "current" : ""}`}
              cx={center(commit.column, column)}
              cy={y(first + index)}
              r={Math.min(isCurrent(commit) ? 5 : 4, column / 2)}
            />
          ))}
        </svg>
      </div>
      {graph.more && (
        <button
          className="more"
          disabled={asked === commits.length}
          onClick={() => {
            setAsked(commits.length);
            onMore();
          }}
        >
          {asked === commits.length ? "讀取中" : "載入更早的 commit"}
        </button>
      )}
    </div>
  );
}

function Row({ commit, indent }: { commit: Commit; indent: number }) {
  return (
    <li className={isCurrent(commit) ? "current" : ""} style={{ paddingLeft: indent }}>
      <span className="subject" title={commit.subject}>
        {commit.refs.map((ref) => (
          <span
            key={`${ref.kind} ${ref.name}`}
            className={`ref ref-${ref.kind} ${ref.current ? "current" : ""}`}
            title={`${ref.current ? "目前的" : ""}${REF_KINDS[ref.kind]} ${ref.name}`}
          >
            {ref.name}
          </span>
        ))}
        {commit.subject}
      </span>
      <span className="author" title={commit.author}>
        {commit.author}
      </span>
      <time>{dateTime(commit.time)}</time>
      <code title={commit.id}>{commit.id.slice(0, 8)}</code>
    </li>
  );
}

const REF_KINDS: Record<CommitRef["kind"], string> = {
  head: "位置（不在分支上）",
  branch: "分支",
  remote: "遠端分支",
  tag: "標籤",
};

/** Whether the commit is the one that is checked out. */
const isCurrent = (commit: Commit) => commit.refs.some((ref) => ref.current);

const center = (index: number, column: number) => 4 + (index + 0.5) * column;

/** The lines from the commits to their parents, as SVG paths, with the rows they span. */
function layLines({ commits, edges }: Graph, column: number) {
  const x = (index: number) => center(index, column);
  /** Goes one row down and changes the column on the way. */
  const step = (from: number, to: number, row: number) => {
    const middle = y(row + 0.5);
    return from === to
      ? `V${y(row + 1)}`
      : `C${x(from)} ${middle} ${x(to)} ${middle} ${x(to)} ${y(row + 1)}`;
  };
  return edges.map(({ from, to, lane }) => {
    const start = commits[from].column;
    // The line to a commit that was left out goes on below the last row.
    const end = to === null ? lane : commits[to].column;
    const bottom = to ?? commits.length;
    let path = `M${x(start)} ${y(from)}`;
    if (bottom === from + 1) {
      path += step(start, end, from);
    } else {
      path += `${step(start, lane, from)}V${y(bottom - 1)}${step(lane, end, bottom - 1)}`;
    }
    return { path, lane, from, to: bottom };
  });
}

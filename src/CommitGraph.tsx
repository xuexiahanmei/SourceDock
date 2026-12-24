import { useEffect, useMemo, useRef, useState, type MouseEvent } from "react";
import type { Commit, CommitRef, Graph, RepoStatus } from "./api";
import type { BranchAction } from "./dialogs/BranchDialog";
import { dateTime, localName } from "./util";

/** How many commits are read at first, and how many more each time the user asks. */
export const GRAPH_STEP = 1000;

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
  /** What was read last, which can be older than the status. */
  graph?: Graph;
  /** Why it could not be read again. */
  error?: string;
  /** Read again after everything that may have changed the repository. */
  status: RepoStatus;
  /** Whether the graph can be seen. It is not read again while it cannot. */
  visible: boolean;
  /** Reads the graph, with `more` commits than before. Must not change between renderings. */
  onRead: (path: string, more?: number) => void;
  /** Whether something can be done with another branch now. */
  can: (action: BranchAction) => boolean;
  /** Called when the user chooses that for a branch, with its full name. */
  onBranch: (action: BranchAction, other: string) => void;
}

export function CommitGraph(props: Props) {
  const { path, graph, error, status, visible, onRead } = props;
  useEffect(() => {
    if (visible) onRead(path);
  }, [path, status, visible, onRead]);

  if (error) return <pre className="log bad">{error}</pre>;
  if (!graph) return <p className="muted">讀取線圖中</p>;
  if (graph.commits.length === 0) return <p className="muted">還沒有任何 commit。</p>;
  return (
    <Drawing
      graph={graph}
      branch={status.branch}
      onMore={() => onRead(path, GRAPH_STEP)}
      can={props.can}
      onBranch={props.onBranch}
    />
  );
}

interface DrawingProps extends Pick<Props, "can" | "onBranch"> {
  graph: Graph;
  /** The current branch. */
  branch: string | null;
  onMore: () => void;
}

/** A label that the user has clicked, and where it is. */
interface Clicked {
  label: CommitRef;
  place: DOMRect;
}

function Drawing({ graph, branch, onMore, can, onBranch }: DrawingProps) {
  const { commits, columns } = graph;
  const scroller = useRef<HTMLDivElement>(null);
  /** Only the rows around the visible ones are drawn, because there can be thousands. */
  const [top, setTop] = useState(0);
  /** How many commits there were when the user asked for more. */
  const [asked, setAsked] = useState(0);
  const [clicked, setClicked] = useState<Clicked | null>(null);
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
      onScroll={() => {
        setTop(Math.floor(scroller.current!.scrollTop / ROW));
        setClicked(null);
      }}
    >
      <div className="rows" style={{ height: commits.length * ROW }}>
        <ul style={{ top: first * ROW }}>
          {commits.slice(first, last).map((commit) => (
            <Row key={commit.id} commit={commit} indent={width} onLabel={setClicked} />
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
      {clicked && (
        <BranchMenu
          key={`${clicked.label.kind} ${clicked.label.name}`}
          {...clicked}
          branch={branch}
          can={can}
          onChoose={onBranch}
          // The user may have clicked another label, which closes this menu and opens a new one.
          onClose={() => setClicked((now) => (now === clicked ? null : now))}
        />
      )}
    </div>
  );
}

interface MenuProps extends Clicked {
  branch: string | null;
  can: Props["can"];
  onChoose: Props["onBranch"];
  onClose: () => void;
}

/** What can be done with the branch of a label. */
function BranchMenu({ label, place, branch, can, onChoose, onClose }: MenuProps) {
  const menu = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const element = menu.current!;
    element.showPopover();
    // Below the label, as far as there is room.
    const { width, height } = element.getBoundingClientRect();
    element.style.left = `${Math.min(place.left, innerWidth - width - 8)}px`;
    element.style.top = `${Math.min(place.bottom + 2, innerHeight - height - 8)}px`;
    element.querySelector<HTMLButtonElement>("button:enabled")?.focus();
    return () => element.hidePopover();
    // Not again for a second click on the label, which closes the menu.
  }, []);
  const { name } = label;
  const isRemote = label.kind === "remote";
  const item = (action: BranchAction, text: string, possible = true) => (
    <button
      disabled={!possible || !can(action)}
      onClick={() => {
        onClose();
        onChoose(action, `refs/${isRemote ? "remotes" : "heads"}/${name}`);
      }}
    >
      {text}
    </button>
  );
  return (
    <div
      ref={menu}
      className="menu"
      popover="auto"
      aria-label={name}
      onToggle={(e) => e.newState === "closed" && onClose()}
    >
      {item("switch", `切換到「${name}」`, (isRemote ? localName(name) : name) !== branch)}
      {item("merge", `把「${name}」merge 進目前的分支`)}
      {item("rebase", `把目前的分支 rebase 到「${name}」`)}
    </div>
  );
}

interface RowProps {
  commit: Commit;
  indent: number;
  onLabel: (clicked: Clicked) => void;
}

function Row({ commit, indent, onLabel }: RowProps) {
  return (
    <li className={isCurrent(commit) ? "current" : ""} style={{ paddingLeft: indent }}>
      <span className="subject" title={commit.subject}>
        {commit.refs.map((ref) => {
          const key = `${ref.kind} ${ref.name}`;
          const label = {
            className: `ref ref-${ref.kind} ${ref.current ? "current" : ""}`,
            title: `${ref.current ? "目前的" : ""}${REF_KINDS[ref.kind]} ${ref.name}`,
            children: ref.name,
          };
          const isOther = (ref.kind === "branch" || ref.kind === "remote") && !ref.current;
          if (!isOther) return <span key={key} {...label} />;
          label.title += "，按一下可以切換、merge 或 rebase";
          const open = (e: MouseEvent) => {
            e.preventDefault();
            onLabel({ label: ref, place: e.currentTarget.getBoundingClientRect() });
          };
          return <button key={key} {...label} onClick={open} onContextMenu={open} />;
        })}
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

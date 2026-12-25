import { useEffect, useRef, useState, type FormEvent } from "react";
import { api, type Branch, type Comparison, type RepoStatus } from "../api";
import type { Run } from "../App";
import { MAX_ROWS } from "../FileList";
import { dateTime, isBranchName, localName, samePath } from "../util";
import { Modal } from "./Modal";

/** What can be done with another branch. */
export type BranchAction = "switch" | "merge" | "rebase";

export const ACTIONS: Record<BranchAction, { name: string; hint: string }> = {
  switch: { name: "切換分支", hint: "切換到其他分支，或開新分支" },
  merge: { name: "Merge", hint: "把另一個分支合併進目前的分支" },
  rebase: { name: "Rebase", hint: "把目前分支自己的 commit 改接到另一個分支之後" },
};

/** The choice to create a branch. The others are the full names of branches. */
const NEW = "new";

interface Props {
  path: string;
  status: RepoStatus;
  action: BranchAction;
  /** The full name of the branch that the user has already pointed at. */
  initial?: string;
  onRun: Run;
  onClose: () => void;
}

export function BranchDialog({ path, status, action, initial, onRun, onClose }: Props) {
  const { branch } = status;
  const [branches, setBranches] = useState<Branch[] | null>(null);
  const [text, setText] = useState("");
  const [chosen, setChosen] = useState<string | null>(null);
  const [comparison, setComparison] = useState<(Comparison & { other: string }) | null>(null);
  const [alwaysCommit, setAlwaysCommit] = useState(false);
  const [listError, setListError] = useState<string | null>(null);
  const [compareError, setCompareError] = useState<string | null>(null);
  const error = listError ?? compareError;
  const search = useRef<HTMLInputElement>(null);
  const list = useRef<HTMLDivElement>(null);
  useEffect(() => search.current!.focus(), []);
  const isRead = !!branches;
  useEffect(() => {
    if (!isRead) return;
    // The dialog keeps its size while the user looks for a branch.
    list.current!.style.height = `${list.current!.offsetHeight}px`;
    // The suggested branch can be far down.
    list.current!.querySelector(":checked")?.scrollIntoView({ block: "nearest" });
  }, [isRead]);

  /** Until the user chooses: the branch pointed at, or the upstream if it has something new. */
  function suggest(all: Branch[]) {
    const upstream = status.behind > 0 && action !== "switch" ? status.upstream : null;
    const first = all.find(({ fullName, name }) =>
      initial ? fullName === initial : name === upstream,
    );
    const follower = (other: Branch) => !other.remote && other.name === localName(first!.name);
    const local = action === "switch" && first?.remote ? all.find(follower) : undefined;
    return (local ?? first)?.fullName ?? null;
  }

  // The status is read again after everything that may have changed the branches.
  useEffect(() => {
    let wanted = true;
    api.branches(path).then(
      (all) => {
        if (!wanted) return;
        setListError(null);
        setBranches(all);
        setChosen((chosen) => chosen ?? suggest(all));
      },
      (e) => wanted && setListError(String(e)),
    );
    return () => {
      wanted = false;
    };
  }, [path, status]);

  const typed = text.trim();
  const locals = new Set(branches?.flatMap((b) => (b.remote ? [] : b.name.toLowerCase())));
  const found = (branches ?? []).filter(({ name, remote }) => {
    if (!name.toLowerCase().includes(typed.toLowerCase())) return false;
    if (!remote) return name !== branch;
    // To switch, the user chooses the local branch if there is one.
    return action !== "switch" || !locals.has(localName(name).toLowerCase());
  });
  const exact = found.find(({ name }) => samePath(name, typed))?.fullName;
  const shown = found.filter(
    ({ fullName }, i) => i < MAX_ROWS || fullName === chosen || fullName === exact,
  );
  const canCreate =
    action === "switch" && !!branches && isBranchName(typed) && !isTaken(typed, branches);

  const choices = [...(canCreate ? [NEW] : []), ...shown.map((other) => other.fullName)];
  const only = typed && choices.length === 1 ? choices[0] : undefined;
  /** Whether the chosen branch has just been deleted. Then no other one takes its place. */
  const isGone =
    !!chosen && chosen !== NEW && !branches?.some(({ fullName }) => fullName === chosen);
  // A choice that cannot be seen does not count.
  const choice = choices.find((one) => one === chosen) ?? (isGone ? undefined : (exact ?? only));
  const target = shown.find((other) => other.fullName === choice);

  const other = action === "switch" ? undefined : target?.fullName;
  useEffect(() => {
    if (!other) return;
    let wanted = true;
    setCompareError(null);
    api.compareBranch(path, other).then(
      (result) => wanted && setComparison({ ...result, other }),
      (e) => wanted && setCompareError(String(e)),
    );
    return () => {
      wanted = false;
    };
  }, [path, status, other]);
  const compared = comparison?.other === other ? comparison : null;
  /** Whether the branch only gets the commits of the other one. */
  const movesForward = action === "merge" && !alwaysCommit && compared?.ours === 0;
  /** Why it is no longer possible, if something has changed since the dialog was opened. */
  const problem = status.operation
    ? "這個 repo 有還沒完成的操作，請先處理完。"
    : action !== "switch" && !branch && `目前不在分支上，所以不能 ${ACTIONS[action].name}。`;

  function submit(e: FormEvent) {
    e.preventDefault();
    const { name } = ACTIONS[action];
    if (choice === NEW) onRun("開新分支", () => api.createBranch(path, branch, typed));
    else if (!target) return;
    else if (action === "switch") onRun(name, () => api.switchBranch(path, target.fullName));
    else if (!branch) return;
    else if (action === "rebase") onRun(name, () => api.rebase(path, branch, target.fullName));
    else onRun(name, () => api.merge(path, branch, target.fullName, alwaysCommit));
    onClose();
  }

  const choiceItem = (value: string, name: string, other?: Branch) => (
    <li key={value}>
      <label title={other?.subject}>
        <input
          type="radio"
          name="branch"
          checked={value === choice}
          onChange={() => setChosen(value)}
        />
        <span className="name">{name}</span>
        {other && <time className="muted">{dateTime(other.time)}</time>}
      </label>
    </li>
  );
  const items = (remote: boolean) =>
    shown.filter((b) => b.remote === remote).map((b) => choiceItem(b.fullName, b.name, b));
  const [local, remote] = [items(false), items(true)];

  function nothingFound() {
    if (!typed) return "沒有其他分支。";
    if (branch && samePath(typed, branch)) return `目前就在「${branch}」上。`;
    return `沒有符合的分支${action === "switch" ? "，也不能用這個名稱開新分支" : ""}。`;
  }

  return (
    <Modal title={ACTIONS[action].name} onClose={onClose}>
      <form onSubmit={submit}>
        <label className="field">
          {action === "switch" ? "找分支，或輸入新分支的名稱" : "找分支"}
          <input
            ref={search}
            value={text}
            spellCheck={false}
            onChange={(e) => setText(e.target.value)}
          />
        </label>
        <div className="choices branches" ref={list} role="radiogroup" aria-label="分支">
          {!branches && !error && <p className="muted">讀取分支中</p>}
          {branches && choices.length === 0 && <p className="muted">{nothingFound()}</p>}
          {canCreate && <ul>{choiceItem(NEW, `開新分支「${typed}」`)}</ul>}
          {local.length > 0 && <h3>本機分支</h3>}
          <ul>{local}</ul>
          {remote.length > 0 && (
            <h3>
              遠端分支 <span className="muted">上次 fetch 時的狀態</span>
            </h3>
          )}
          <ul>{remote}</ul>
          {found.length > shown.length && (
            <p className="muted">還有 {found.length - shown.length} 個沒有列出，請輸入名稱來找。</p>
          )}
        </div>

        {action === "switch" && choice && (
          <SwitchEffect status={status} target={target} newName={typed} />
        )}
        {other && !compared && !error && <p className="muted">比較中</p>}
        {branch && target && compared && (
          <HistoryEffect
            action={action}
            branch={branch}
            other={target.name}
            status={status}
            comparison={compared}
            alwaysCommit={alwaysCommit}
          />
        )}
        {isStaged(status) && !!compared?.theirs && !movesForward && (
          <p className="warn">
            {`有已暫存的修改，所以 ${ACTIONS[action].name} 會被拒絕。請先提交、取消暫存，或用「Stash」收起來。`}
          </p>
        )}
        {action === "merge" && compared && compared.theirs > 0 && compared.ours === 0 && (
          <label className="option">
            <input
              type="checkbox"
              checked={alwaysCommit}
              onChange={(e) => setAlwaysCommit(e.target.checked)}
            />
            仍然產生一個 merge commit
          </label>
        )}
        {problem && <p className="warn">{problem}</p>}
        {error && <pre className="log bad">{error}</pre>}
        <footer>
          <button
            className="primary"
            // When the other branch has nothing new, there is nothing to do.
            disabled={!!problem || !choice || (action !== "switch" && !compared?.theirs)}
          >
            {choice === NEW ? "開新分支" : action === "switch" ? "切換" : ACTIONS[action].name}
          </button>
        </footer>
      </form>
    </Modal>
  );
}

/** Whether a new branch could not have the name, or would only be confused with another one. */
const isTaken = (name: string, branches: Branch[]) =>
  branches.some((other) => {
    if (other.remote) return samePath(localName(other.name), name);
    // For git, the names are files: `a` leaves no room for `a/b`.
    const [a, b] = [other.name, name].map((name) => `${name}/`.toLowerCase());
    return a.startsWith(b) || b.startsWith(a);
  });

/** Whether files that git tracks have changes that are not committed. */
const isChanged = ({ files }: RepoStatus) => files?.some((file) => file.unstaged !== "?");

const isStaged = ({ files }: RepoStatus) => files?.some((file) => file.staged);

interface SwitchEffectProps {
  status: RepoStatus;
  /** Missing when a new branch will be created. */
  target?: Branch;
  newName: string;
}

function SwitchEffect({ status, target, newName }: SwitchEffectProps) {
  const start = status.branch ? `「${status.branch}」` : "目前的 commit ";
  return (
    <p>
      {!target && `會從${start}開出新分支「${newName}」，並切換過去。`}
      {target && `會切換到「${target.remote ? localName(target.name) : target.name}」。`}
      {target?.remote && `這是新的本機分支，上游是「${target.name}」。`}
      {isChanged(status) && "還沒提交的修改會一起帶過去；如果會被蓋掉，就不會切換。"}
      {target && status.head && !status.branch && (
        <span className="warn">
          目前不在分支上。如果這裡有自己的 commit，請先開新分支，不然之後很難找回來。
        </span>
      )}
    </p>
  );
}

interface HistoryEffectProps {
  action: BranchAction;
  branch: string;
  other: string;
  status: RepoStatus;
  comparison: Comparison;
  alwaysCommit: boolean;
}

function HistoryEffect(props: HistoryEffectProps) {
  const { action, branch, other, status, comparison, alwaysCommit } = props;
  const { theirs, ours, pushed, merges, applied } = comparison;
  if (theirs === 0) {
    return (
      <p>
        「{branch}」已經包含「{other}」的所有 commit，不需要 {action}。
      </p>
    );
  }
  if (ours === 0 && !alwaysCommit) {
    return (
      <p>
        「{branch}」沒有自己的 commit，會直接往前移 {theirs} 個 commit，和「{other}」一樣。
      </p>
    );
  }
  if (action === "merge") {
    return (
      <p>
        會把「{other}」的 {theirs} 個 commit 合併進「{branch}」，並產生一個 merge commit。
      </p>
    );
  }
  const moved = ours - merges - applied;
  return (
    <>
      <p>
        {moved > 0
          ? `會把「${branch}」自己的 ${moved} 個 commit 改接到「${other}」之後。它們會變成新的 commit。`
          : `「${branch}」沒有需要改接的 commit，會變成和「${other}」一樣。`}
        {applied > 0 && `有 ${applied} 個 commit 的修改在「${other}」裡已經有了，會略過。`}
        {merges > 0 && `有 ${merges} 個 merge commit，不會保留。`}
        {isChanged(status) && !isStaged(status) && "還沒提交的修改會先收起來，結束後放回來。"}
      </p>
      {pushed > 0 && (
        <p className="warn">
          「{branch}」自己的 commit 有 {pushed} 個已經推送過。Rebase 之後，一般的推送會被拒絕，
          要在終端機執行 <code>git push --force-with-lease</code>。如果別人也在用這些 commit，請改用
          merge。
        </p>
      )}
    </>
  );
}

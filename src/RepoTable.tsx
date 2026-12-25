import { Fragment, useEffect, useState } from "react";
import type { KeyEntry, RepoEntry, RepoStatus } from "./api";
import type { RepoState, SyncState } from "./App";
import { baseName, keyName, seconds, SYNC, type RepoGroup } from "./util";

interface Props {
  groups: RepoGroup[];
  repos: Record<string, RepoState>;
  keys: KeyEntry[];
  current: string | null;
  /** Leaves room for the detail panel. */
  compact: boolean;
  onSelect: (path: string) => void;
  onCheck: (paths: string[], checked: boolean) => void;
  onCollapse: (group: RepoGroup, collapsed: boolean) => void;
  /** An empty name brings the automatic one back. */
  onRename: (group: RepoGroup, name: string) => void;
}

export function RepoTable(props: Props) {
  const { groups, repos, compact, onCheck } = props;
  return (
    <div className={compact ? "repos compact" : "repos"}>
      <table>
        <thead>
          <tr>
            <th className="check">
              <CheckAll
                label="全部勾選"
                entries={groups.flatMap((group) => group.entries)}
                onCheck={onCheck}
              />
            </th>
            <th>Repo</th>
            {!compact && <th className="branch">分支</th>}
            <th className="changes">變更</th>
            {!compact && <th className="key">鑰匙</th>}
            <th className="result">結果</th>
          </tr>
        </thead>
        {groups.map((group) => (
          <tbody key={group.folder}>
            <GroupRow
              group={group}
              states={group.entries.map((entry) => repos[entry.path] ?? {})}
              compact={compact}
              onCheck={onCheck}
              onCollapse={(collapsed) => props.onCollapse(group, collapsed)}
              onRename={(name) => props.onRename(group, name)}
            />
            {!group.collapsed &&
              group.entries.map((entry) => (
                <RepoRow
                  key={entry.path}
                  entry={entry}
                  state={repos[entry.path] ?? {}}
                  keys={props.keys}
                  isCurrent={entry.path === props.current}
                  compact={compact}
                  onSelect={() => props.onSelect(entry.path)}
                  onCheck={onCheck}
                />
              ))}
          </tbody>
        ))}
      </table>
    </div>
  );
}

interface CheckAllProps {
  label: string;
  entries: RepoEntry[];
  onCheck: Props["onCheck"];
}

function CheckAll({ label, entries, onCheck }: CheckAllProps) {
  const checked = entries.filter((entry) => entry.checked).length;
  return (
    <input
      type="checkbox"
      aria-label={label}
      checked={checked === entries.length}
      ref={(box) => {
        if (box) box.indeterminate = checked > 0 && checked < entries.length;
      }}
      onChange={(e) =>
        onCheck(
          entries.map((entry) => entry.path),
          e.target.checked,
        )
      }
    />
  );
}

interface GroupRowProps {
  group: RepoGroup;
  states: RepoState[];
  compact: boolean;
  onCheck: Props["onCheck"];
  onCollapse: (collapsed: boolean) => void;
  onRename: (name: string) => void;
}

function GroupRow({ group, states, compact, onCheck, onCollapse, onRename }: GroupRowProps) {
  const { name, folder, collapsed, entries } = group;
  /** What the user is typing as the new name. */
  const [draft, setDraft] = useState<string | null>(null);

  function rename(name: string) {
    setDraft(null);
    if (name.trim() !== group.name) onRename(name.trim());
  }

  const sum = (count: (status: RepoStatus) => number) =>
    states.reduce((total, { status }) => total + (status ? count(status) : 0), 0);
  const changed = sum((status) => status.changed);
  const conflicted = sum((status) => status.conflicted);
  const stashes = sum((status) => status.stashes);
  const title = (
    <td className="name" colSpan={collapsed ? 1 : compact ? 3 : 5}>
      <div className="title">
        {draft === null ? (
          <>
            <button className="link" aria-expanded={!collapsed}>
              <span className="arrow" aria-hidden="true" />
              {name}
            </button>
            <span className="muted">{entries.length}</span>
            <button
              className="link rename"
              aria-label={`改名 ${name}`}
              onClick={(e) => {
                e.stopPropagation();
                setDraft(name);
              }}
            >
              改名
            </button>
          </>
        ) : (
          <input
            aria-label="群組名稱"
            autoFocus
            value={draft}
            placeholder="留空表示自動命名"
            onClick={(e) => e.stopPropagation()}
            onFocus={(e) => e.target.select()}
            onChange={(e) => setDraft(e.target.value)}
            onBlur={() => rename(draft)}
            onKeyDown={(e) => {
              // While Chinese is being typed, these keys belong to the input method.
              if (e.nativeEvent.isComposing) return;
              if (e.key === "Enter") rename(draft);
              if (e.key === "Escape") setDraft(null);
            }}
          />
        )}
      </div>
      <div className="path" title={folder}>
        {folder}
      </div>
      {collapsed && compact && <Distance ahead={sum((s) => s.ahead)} behind={sum((s) => s.behind)} />}
    </td>
  );

  return (
    <tr className="group" onClick={() => onCollapse(!collapsed)}>
      <td className="check" onClick={(e) => e.stopPropagation()}>
        <CheckAll label={`勾選 ${name} 的全部 repo`} entries={entries} onCheck={onCheck} />
      </td>
      {title}
      {/* The rows below say all this themselves. */}
      {collapsed && (
        <>
          {!compact && (
            <td>
              <Distance ahead={sum((s) => s.ahead)} behind={sum((s) => s.behind)} />
            </td>
          )}
          <td>
            <Changes changed={changed} conflicted={conflicted} stashes={stashes} />
          </td>
          {!compact && <td />}
          <td className="result">
            <GroupResult states={states} />
          </td>
        </>
      )}
    </tr>
  );
}

/** What the rows of a collapsed group would show as results. */
function GroupResult({ states }: { states: RepoState[] }) {
  const syncs = states.flatMap(({ sync }) => sync ?? []);
  const results = syncs.flatMap((sync) => (sync.phase === "done" ? sync.result : []));
  const failed = results.filter((result) => !result.ok).length;
  const unreadable = states.filter(({ error }) => error).length;
  return (
    <>
      {results.length < syncs.length ? (
        <span className="running">
          進行中 {results.length}/{syncs.length}
        </span>
      ) : (
        results.length > failed && <span className="good">{results.length - failed} 個成功</span>
      )}
      {failed > 0 && <div className="bad">{failed} 個失敗</div>}
      {unreadable > 0 && <div className="bad">{unreadable} 個無法讀取</div>}
    </>
  );
}

interface RepoRowProps {
  entry: RepoEntry;
  state: RepoState;
  keys: KeyEntry[];
  isCurrent: boolean;
  compact: boolean;
  onSelect: () => void;
  onCheck: Props["onCheck"];
}

function RepoRow({ entry, state, keys, isCurrent, compact, onSelect, onCheck }: RepoRowProps) {
  const { path, checked } = entry;
  const { status, error, sync } = state;
  const problem = error ?? (sync?.phase === "done" && !sync.result.ok ? sync.result.output : null);
  const key = status && keyName(status, keys);
  const branch = status && (
    <>
      {status.branch ?? status.operation?.branch ?? <span className="muted">未在分支上</span>}
      {status.operation && <span className="warn"> {status.operation.kind} 還沒完成</span>}
      <Distance ahead={status.ahead} behind={status.behind} />
    </>
  );
  return (
    <Fragment>
      <tr className={isCurrent ? "repo current" : "repo"} onClick={onSelect}>
        <td className="check" onClick={(e) => e.stopPropagation()}>
          <input
            type="checkbox"
            aria-label={`勾選 ${baseName(path)}`}
            checked={checked}
            onChange={(e) => onCheck([path], e.target.checked)}
          />
        </td>
        <td className="name">
          <button className="link" aria-current={isCurrent} title={path}>
            {baseName(path)}
          </button>
          {compact && <div className="branch">{branch}</div>}
        </td>
        {!compact && <td className="branch">{branch}</td>}
        <td className="changes">{status && <Changes {...status} />}</td>
        {!compact && <td>{key ?? <span className="muted">{status && "預設"}</span>}</td>}
        <td className="result">
          <SyncResult sync={sync} />
        </td>
      </tr>
      {problem && (
        <tr className="problem">
          <td />
          <td colSpan={compact ? 3 : 5}>
            <pre>{problem}</pre>
          </td>
        </tr>
      )}
    </Fragment>
  );
}

function Distance({ ahead, behind }: { ahead: number; behind: number }) {
  return (
    <>
      {ahead > 0 && <span title="還沒推送的 commit"> ↑{ahead}</span>}
      {behind > 0 && <span title="還沒 pull 的 commit（以上次連線時為準）"> ↓{behind}</span>}
    </>
  );
}

type ChangesProps = Pick<RepoStatus, "changed" | "conflicted" | "stashes">;

function Changes({ changed, conflicted, stashes }: ChangesProps) {
  return (
    <>
      {changed > 0 && `${changed} 個檔案`}
      {conflicted > 0 && <div className="bad">{conflicted} 個衝突</div>}
      {stashes > 0 && (
        <div className="muted" title="收起來的修改，可以在「Stash」分頁放回來或刪除">
          {stashes} 個 stash
        </div>
      )}
    </>
  );
}

function SyncResult({ sync }: { sync?: SyncState }) {
  if (!sync) return null;
  const { name } = SYNC[sync.kind];
  if (sync.phase === "queued") return <span className="muted">等待 {name}</span>;
  if (sync.phase === "running") return <Running name={name} since={sync.startedAt} />;
  const { ok, updated, durationMs } = sync.result;
  const time = seconds(durationMs);
  if (!ok) {
    return (
      <span className="bad">
        {name} 失敗，{time}
      </span>
    );
  }
  const outcome = sync.kind === "fetch" ? "已 fetch" : updated ? "已更新" : "已是最新";
  return (
    <span className="good">
      {outcome}，{time}
    </span>
  );
}

function Running({ name, since }: { name: string; since: number }) {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 100);
    return () => clearInterval(timer);
  }, []);
  return (
    <span className="running">
      {name} 中，{seconds(Math.max(0, now - since))}
    </span>
  );
}

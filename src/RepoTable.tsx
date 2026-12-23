import { Fragment, useEffect, useState } from "react";
import type { KeyEntry, RepoEntry } from "./api";
import type { RepoState, SyncState } from "./App";
import { baseName, keyName, seconds, SYNC } from "./util";

interface Props {
  entries: RepoEntry[];
  repos: Record<string, RepoState>;
  keys: KeyEntry[];
  current: string | null;
  onSelect: (path: string) => void;
  onCheck: (paths: string[], checked: boolean) => void;
}

export function RepoTable({ entries, repos, keys, current, onSelect, onCheck }: Props) {
  const checkedCount = entries.filter((entry) => entry.checked).length;
  return (
    <div className="repos">
      <table>
        <thead>
          <tr>
            <th className="check">
              <input
                type="checkbox"
                aria-label="全部勾選"
                checked={checkedCount === entries.length}
                ref={(box) => {
                  if (box) box.indeterminate = checkedCount > 0 && checkedCount < entries.length;
                }}
                onChange={(e) =>
                  onCheck(
                    entries.map((entry) => entry.path),
                    e.target.checked,
                  )
                }
              />
            </th>
            <th>Repo</th>
            <th>分支</th>
            <th>變更</th>
            <th>鑰匙</th>
            <th>結果</th>
          </tr>
        </thead>
        <tbody>
          {entries.map(({ path, checked }) => {
            const { status, error, sync } = repos[path] ?? {};
            const problem =
              error ?? (sync?.phase === "done" && !sync.result.ok ? sync.result.output : null);
            const key = status && keyName(status, keys);
            return (
              <Fragment key={path}>
                <tr className={path === current ? "current" : ""} onClick={() => onSelect(path)}>
                  <td className="check" onClick={(e) => e.stopPropagation()}>
                    <input
                      type="checkbox"
                      aria-label={`勾選 ${baseName(path)}`}
                      checked={checked}
                      onChange={(e) => onCheck([path], e.target.checked)}
                    />
                  </td>
                  <td className="name">
                    <button className="link" aria-current={path === current}>
                      {baseName(path)}
                    </button>
                    <div className="path" title={path}>
                      {path}
                    </div>
                  </td>
                  <td>
                    {status && (status.branch ?? <span className="muted">未在分支上</span>)}
                    {!!status?.ahead && <span title="還沒推送的 commit"> ↑{status.ahead}</span>}
                    {!!status?.behind && (
                      <span title="還沒 pull 的 commit（以上次連線時為準）"> ↓{status.behind}</span>
                    )}
                  </td>
                  <td>
                    {!!status?.changed && `${status.changed} 個檔案`}
                    {!!status?.conflicted && <div className="bad">{status.conflicted} 個衝突</div>}
                  </td>
                  <td>{key ?? <span className="muted">{status && "預設"}</span>}</td>
                  <td className="result">
                    <SyncResult sync={sync} />
                  </td>
                </tr>
                {problem && (
                  <tr className="problem">
                    <td />
                    <td colSpan={5}>
                      <pre>{problem}</pre>
                    </td>
                  </tr>
                )}
              </Fragment>
            );
          })}
        </tbody>
      </table>
    </div>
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

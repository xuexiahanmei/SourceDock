import { useState } from "react";
import type { FileChange, KeyEntry, RepoStatus } from "./api";
import type { RepoState } from "./App";
import { CommitGraph } from "./CommitGraph";
import { baseName, keyName, samePath, SYNC, type SyncKind } from "./util";

interface Props {
  path: string;
  state: RepoState;
  keys: KeyEntry[];
  disabled: boolean;
  onReadGraph: (path: string, more?: number) => void;
  onSync: (kind: SyncKind) => void;
  onPush: (remote: string, branch: string, setUpstream: boolean) => void;
  onStage: (files: FileChange[]) => void;
  onUnstage: (paths: string[]) => void;
  /** Called while the user writes a commit message. */
  onDraft: (message: string) => void;
  onCommit: (message: string) => void;
  onSetKey: (key: string | null) => void;
  onRemove: () => void;
  onClose: () => void;
}

export function RepoDetail(props: Props) {
  const { path, state, keys, disabled } = props;
  const { status, error, log, draft = "" } = state;
  const [tab, setTab] = useState<"graph" | "changes">("graph");

  const files = status?.files ?? [];
  const staged = files.filter((file) => file.staged && !file.conflicted);
  const unstaged = files.filter((file) => file.unstaged && !file.conflicted);
  const conflicted = files.filter((file) => file.conflicted);
  const stageable = unstaged.filter((file) => !isNestedRepo(file));

  // A push goes to the branch of the same name, even if the upstream is another one.
  const { remote, branch, upstream }: Partial<RepoStatus> = status ?? {};
  const target = remote && branch && `${remote}/${branch}`;
  const isNew = target !== upstream;
  const push = () => remote && branch && props.onPush(remote, branch, isNew);
  const canCommit = !disabled && staged.length > 0 && conflicted.length === 0 && !!draft.trim();
  const commit = () => canCommit && props.onCommit(draft);

  return (
    <aside className="detail" aria-label={baseName(path)}>
      <header>
        <h2>{baseName(path)}</h2>
        <button className="link" onClick={props.onRemove} disabled={disabled} title="不會刪除檔案">
          從清單移除
        </button>
        <button aria-label="收起面板" title="收起面板" onClick={props.onClose}>
          ✕
        </button>
      </header>

      {error && <pre className="log bad">{error}</pre>}
      {status && (
        <>
          <dl>
            <dt>分支</dt>
            <dd>
              {status.branch ?? "未在分支上"}
              {status.upstream && <span className="muted"> → {status.upstream}</span>}
            </dd>
            <dt>遠端</dt>
            <dd className="url">{status.remoteUrl ?? <span className="muted">沒有設定</span>}</dd>
            <dt>
              <label htmlFor="repo-key">SSH 鑰匙</label>
            </dt>
            <dd>
              <KeySelect
                keys={keys}
                sshCommand={status.sshCommand}
                keyPath={status.keyPath}
                name={keyName(status, keys)}
                disabled={disabled}
                onChange={props.onSetKey}
              />
            </dd>
          </dl>

          <div className="actions">
            <button
              title={SYNC.fetch.hint}
              onClick={() => props.onSync("fetch")}
              disabled={disabled || !remote}
            >
              {SYNC.fetch.name}
            </button>
            <button
              title={SYNC.pull.hint}
              onClick={() => props.onSync("pull")}
              disabled={disabled || !upstream}
            >
              {SYNC.pull.name}
              {status.behind > 0 && ` ${status.behind}`}
            </button>
            <button onClick={push} disabled={disabled || !target}>
              {target && isNew ? `推送並建立 ${target}` : "推送"}
              {status.ahead > 0 && ` ${status.ahead}`}
            </button>
          </div>

          {log && (
            <div className="log" role="status">
              <strong className={log.ok ? "" : "bad"}>
                {log.title}
                {log.ok ? "" : "失敗"}
              </strong>
              {log.output && <pre>{log.output}</pre>}
            </div>
          )}

          <div className="tabs" role="tablist">
            <button role="tab" aria-selected={tab === "graph"} onClick={() => setTab("graph")}>
              線圖
            </button>
            <button role="tab" aria-selected={tab === "changes"} onClick={() => setTab("changes")}>
              變更 {status.changed > 0 && status.changed}
            </button>
          </div>

          {/* Both stay, so that the graph keeps its place while the user looks at the changes. */}
          <div className="panel" role="tabpanel" aria-label="線圖" hidden={tab !== "graph"}>
            <CommitGraph
              path={path}
              graph={state.graph}
              error={state.graphError}
              status={status}
              visible={tab === "graph"}
              onRead={props.onReadGraph}
            />
          </div>
          <div className="panel" role="tabpanel" aria-label="變更" hidden={tab !== "changes"}>
            {conflicted.length > 0 && (
              <section>
                <h3>衝突 {conflicted.length}</h3>
                <p className="muted">SourceDock 還不能處理衝突，請先用其他工具解決。</p>
                <FileList files={conflicted} letter={() => "U"} />
              </section>
            )}
            {!status.files && <p className="muted">讀取檔案清單中</p>}
            <section hidden={!status.files}>
              <h3>
                已暫存 {staged.length}
                {staged.length > 0 && (
                  <button
                    disabled={disabled}
                    // Both names of a renamed file have to go back.
                    onClick={() => props.onUnstage(staged.flatMap(bothPaths))}
                  >
                    全部取消暫存
                  </button>
                )}
              </h3>
              <FileList
                files={staged}
                letter={(file) => file.staged}
                action="取消暫存"
                disabled={disabled}
                onAction={(file) => props.onUnstage(bothPaths(file))}
              />
            </section>
            <section hidden={!status.files}>
              <h3>
                未暫存 {unstaged.length}
                {stageable.length > 0 && (
                  <button disabled={disabled} onClick={() => props.onStage(stageable)}>
                    全部暫存
                  </button>
                )}
              </h3>
              <FileList
                files={unstaged}
                letter={(file) => file.unstaged}
                action="暫存"
                disabled={disabled}
                onAction={(file) => props.onStage([file])}
              />
            </section>

            <div className="commit">
              <textarea
                aria-label="提交訊息"
                placeholder="提交訊息"
                rows={3}
                value={draft}
                onChange={(e) => props.onDraft(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && e.ctrlKey) commit();
                }}
              />
              <button className="primary" disabled={!canCommit} onClick={commit} title="Ctrl+Enter">
                提交 {staged.length} 個檔案
              </button>
            </div>
          </div>
        </>
      )}
    </aside>
  );
}

const bothPaths = (file: FileChange) =>
  file.origPath && file.staged === "R" ? [file.path, file.origPath] : [file.path];

/** Staging it would only record its commit id, without any of its files. */
const isNestedRepo = (file: FileChange) => file.unstaged === "?" && file.path.endsWith("/");

const LETTERS: Record<string, string> = {
  M: "修改",
  A: "新增",
  D: "刪除",
  R: "改名",
  C: "複製",
  T: "類型改變",
  U: "衝突",
  "?": "新檔案",
};

/** Longer lists are cut off, because showing every row would make the window slow. */
const MAX_ROWS = 500;

interface FileListProps {
  files: FileChange[];
  letter: (file: FileChange) => string | null;
  action?: string;
  disabled?: boolean;
  onAction?: (file: FileChange) => void;
}

function FileList({ files, letter, action, disabled, onAction }: FileListProps) {
  return (
    <ul className="files">
      {files.slice(0, MAX_ROWS).map((file) => {
        const kind = letter(file) ?? "";
        const moved = file.origPath && (kind === "R" || kind === "C");
        const name = moved ? `${file.origPath} → ${file.path}` : file.path;
        return (
          <li key={file.path}>
            <span className={`letter letter-${kind === "?" ? "new" : kind}`} title={LETTERS[kind]}>
              {kind}
            </span>
            <span className="file" title={name}>
              {name}
            </span>
            {action && isNestedRepo(file) && <span className="muted">另一個 repo</span>}
            {action && !isNestedRepo(file) && (
              <button
                disabled={disabled}
                aria-label={`${action} ${file.path}`}
                onClick={() => onAction?.(file)}
              >
                {action}
              </button>
            )}
          </li>
        );
      })}
      {files.length > MAX_ROWS && (
        <li className="muted">還有 {files.length - MAX_ROWS} 個檔案沒有列出</li>
      )}
    </ul>
  );
}

interface KeySelectProps {
  keys: KeyEntry[];
  sshCommand: string | null;
  keyPath: string | null;
  name: string | null;
  disabled: boolean;
  onChange: (key: string | null) => void;
}

function KeySelect({ keys, sshCommand, keyPath, name, disabled, onChange }: KeySelectProps) {
  const known = keys.find((key) => keyPath && samePath(key.path, keyPath));
  const custom = sshCommand && !known;
  return (
    <>
      <select
        id="repo-key"
        disabled={disabled}
        value={known?.path ?? (custom ? "custom" : "")}
        onChange={(e) => onChange(e.target.value || null)}
      >
        <option value="">預設（依 SSH 設定）</option>
        {custom && (
          <option value="custom" disabled>
            {name}
          </option>
        )}
        {keys.map((key) => (
          <option key={key.path} value={key.path}>
            {key.name}
          </option>
        ))}
      </select>
      {keys.length === 0 && (
        <p className="muted">清單還沒有鑰匙，請先按上方的「SSH 鑰匙」加入。</p>
      )}
      {custom && (
        <p className="muted url">
          目前的設定不是用清單中的鑰匙指定的，改選其他項目會取代它：
          <br />
          {sshCommand}
        </p>
      )}
    </>
  );
}

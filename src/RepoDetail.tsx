import { useEffect, useRef, useState } from "react";
import type { FileChange, KeyEntry, RepoStatus } from "./api";
import type { RepoState, Run } from "./App";
import { CommitGraph } from "./CommitGraph";
import { Conflicts, StoppedOperation } from "./Conflicts";
import { ACTIONS, BranchDialog, type BranchAction } from "./dialogs/BranchDialog";
import { StashDialog, whyNotStash } from "./dialogs/StashDialog";
import { FileList, isNestedRepo } from "./FileList";
import { Stashes } from "./Stashes";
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
  onRun: Run;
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
  const [tab, setTab] = useState<"graph" | "changes" | "stashes">("graph");
  /** What the user is about to do with another branch, and its full name if it is known. */
  const [branchDialog, setBranchDialog] = useState<{ action: BranchAction; other?: string }>();
  const [stashDialog, setStashDialog] = useState(false);

  const files = status?.files ?? [];
  const staged = files.filter((file) => file.staged && !file.conflicted);
  const unstaged = files.filter((file) => file.unstaged && !file.conflicted);
  const conflicted = files.filter((file) => file.conflicted);
  const stageable = unstaged.filter((file) => !isNestedRepo(file));

  // A push goes to the branch of the same name, even if the upstream is another one.
  const { remote, branch, upstream, operation }: Partial<RepoStatus> = status ?? {};
  const target = remote && branch && `${remote}/${branch}`;
  const isNew = target !== upstream;
  const push = () => remote && branch && props.onPush(remote, branch, isNew);
  const canCommit = !disabled && staged.length > 0 && conflicted.length === 0 && !!draft.trim();
  const commit = () => canCommit && props.onCommit(draft);

  const isStopped = !!operation;
  // Those from a stash belong to no operation.
  const hasOtherConflicts = !isStopped && !!status?.conflicted;
  useEffect(() => {
    // What has come of an operation can be seen in the graph.
    if (!isStopped) setTab((tab) => (tab === "changes" ? "graph" : tab));
  }, [isStopped]);
  useEffect(() => {
    // Conflicts are resolved among the changes.
    if (isStopped || hasOtherConflicts) setTab("changes");
  }, [isStopped, hasOtherConflicts]);
  const logBox = useRef<HTMLDivElement>(null);
  useEffect(() => {
    // The button may be far down in a long list.
    if (log && (!log.ok || log.output)) logBox.current?.scrollIntoView({ block: "nearest" });
  }, [log]);

  const notStashable = status && whyNotStash(status);
  /** A new branch needs no commit to start from, but there is nothing to merge before the first. */
  const can = (action: BranchAction) =>
    !disabled && !isStopped && (action === "switch" || !!(branch && status?.head));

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

      {error && (
        <pre className="log bad">
          {status && "讀不到最新的狀態，下面是上次讀到的。\n"}
          {error}
        </pre>
      )}
      {status && (
        <>
          <dl>
            <dt>分支</dt>
            <dd>
              {branch ?? operation?.branch ?? "未在分支上"}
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

          {operation && (
            <StoppedOperation
              path={path}
              operation={operation}
              conflicts={conflicted.length}
              disabled={disabled}
              onRun={props.onRun}
            />
          )}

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
              disabled={disabled || !upstream || isStopped}
            >
              {SYNC.pull.name}
              {status.behind > 0 && ` ${status.behind}`}
            </button>
            <button onClick={push} disabled={disabled || !target}>
              {target && isNew ? `推送並建立 ${target}` : "推送"}
              {status.ahead > 0 && ` ${status.ahead}`}
            </button>
            {(["switch", "merge", "rebase"] as const).map((action) => (
              <button
                key={action}
                title={ACTIONS[action].hint}
                disabled={!can(action)}
                onClick={() => setBranchDialog({ action })}
              >
                {ACTIONS[action].name}
              </button>
            ))}
            <button
              title={notStashable ?? "把還沒提交的修改先收起來，之後再放回來"}
              disabled={disabled || !!notStashable}
              onClick={() => setStashDialog(true)}
            >
              Stash
            </button>
          </div>

          {log && (
            <div className="log" role="status" ref={logBox}>
              <strong className={log.ok ? "" : log.stopped ? "warn" : "bad"}>
                {log.title}
                {log.ok ? "" : log.stopped ? "：還沒完成" : "：失敗"}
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
            <button role="tab" aria-selected={tab === "stashes"} onClick={() => setTab("stashes")}>
              Stash {status.stashes > 0 && status.stashes}
            </button>
          </div>

          {/* All stay, so that the graph keeps its place while the user looks at the changes. */}
          <div className="panel" role="tabpanel" aria-label="線圖" hidden={tab !== "graph"}>
            <CommitGraph
              path={path}
              graph={state.graph}
              error={state.graphError}
              status={status}
              visible={tab === "graph"}
              onRead={props.onReadGraph}
              can={can}
              onBranch={(action, other) => setBranchDialog({ action, other })}
            />
          </div>
          <div className="panel" role="tabpanel" aria-label="變更" hidden={tab !== "changes"}>
            {conflicted.length > 0 && (
              <Conflicts
                path={path}
                files={conflicted}
                kind={operation?.kind}
                disabled={disabled}
                onRun={props.onRun}
              />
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
                actions={(file) => [
                  { name: "取消暫存", run: () => props.onUnstage(bothPaths(file)) },
                ]}
                disabled={disabled}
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
                actions={(file) => [{ name: "暫存", run: () => props.onStage([file]) }]}
                disabled={disabled}
              />
            </section>

            {/* In a rebase, this would add a commit of its own between the others. */}
            <div className="commit" hidden={operation?.kind === "rebase"}>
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
          <div className="panel" role="tabpanel" aria-label="Stash" hidden={tab !== "stashes"}>
            <Stashes
              path={path}
              status={status}
              visible={tab === "stashes"}
              disabled={disabled}
              onRun={props.onRun}
            />
          </div>

          {branchDialog && (
            <BranchDialog
              path={path}
              status={status}
              action={branchDialog.action}
              initial={branchDialog.other}
              onRun={props.onRun}
              onClose={() => setBranchDialog(undefined)}
            />
          )}
          {stashDialog && (
            <StashDialog
              path={path}
              status={status}
              onRun={props.onRun}
              onClose={() => setStashDialog(false)}
            />
          )}
        </>
      )}
    </aside>
  );
}

const bothPaths = (file: FileChange) =>
  file.origPath && file.staged === "R" ? [file.path, file.origPath] : [file.path];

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

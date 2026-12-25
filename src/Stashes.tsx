import { useEffect, useState } from "react";
import { api, type FileChange, type RepoStatus, type Stash } from "./api";
import type { Run } from "./App";
import { Modal } from "./dialogs/Modal";
import { FileList, MAX_ROWS } from "./FileList";
import { dateTime } from "./util";

const titleOf = ({ message }: Stash) =>
  // Git's own name for what it puts aside before a merge or rebase.
  message === "autostash" ? "git 自動收起來的修改（autostash）" : message || "（沒有說明）";
const originOf = ({ branch, time }: Stash) => (branch ? `${branch}，` : "") + dateTime(time);

interface Props {
  path: string;
  /** It is read again after everything that may have changed the list. */
  status: RepoStatus;
  /** The list is read only while the user can see it. */
  visible: boolean;
  disabled: boolean;
  onRun: Run;
}

/** The changes that have been put aside, and what can be done with them. */
export function Stashes({ path, status, visible, disabled, onRun }: Props) {
  const [read, setRead] = useState<{ stashes: Stash[]; status: RepoStatus } | null>(null);
  const [error, setError] = useState<string | null>(null);
  /** What the user is asked about: to delete a stash, or to bring it back with `conflicts`. */
  const [question, setQuestion] = useState<{ stash: Stash; conflicts?: string[] } | null>(null);

  useEffect(() => {
    if (!visible) return;
    let wanted = true;
    api.stashes(path).then(
      (stashes) => {
        if (!wanted) return;
        setError(null);
        setRead({ stashes, status });
      },
      (e) => wanted && setError(String(e)),
    );
    return () => {
      wanted = false;
    };
  }, [path, status, visible]);

  async function bringBack(stash: Stash, keep: boolean) {
    let conflicts: string[] = [];
    await onRun("放回來", async () => {
      const result = await api.unstash(path, stash.id, keep, false);
      conflicts = result.conflicts;
      return result;
    });
    // When the user has opened another repository by now, nobody can be asked. What was reported is
    // still there later, and says how to go on.
    if (conflicts.length > 0) setQuestion({ stash, conflicts });
  }

  function answer(title: string, run: Parameters<Run>[1]) {
    setQuestion(null);
    onRun(title, run);
  }

  const stashes = read?.stashes ?? [];
  // One that has just been brought back is still in the list until that is read again.
  const isOld = read?.status !== status && stashes.length !== status.stashes;
  const { conflicts = [] } = question ?? {};
  // Another tab can be behind the question.
  const subject = question && (
    <div>
      <strong>{titleOf(question.stash)}</strong>
      <p className="muted">{originOf(question.stash)}</p>
    </div>
  );
  return (
    <>
      {error && <pre className="log bad">{error}</pre>}
      {!read && !error && <p className="muted">讀取中</p>}
      {read && stashes.length === 0 && (
        <p className="muted">
          目前沒有 stash。用上方的「Stash」，可以把還沒提交的修改先收起來，之後再放回來。
        </p>
      )}
      <ul className="stashes">
        {stashes.map((stash) => (
          <Item
            key={stash.id}
            path={path}
            stash={stash}
            actions={[
              {
                name: "放回來",
                hint: "放回檔案裡，並從這個清單刪除",
                disabled: !!status.operation,
                run: () => void bringBack(stash, false),
              },
              {
                name: "放回來並保留",
                hint: "放回檔案裡，這個清單上也留著",
                disabled: !!status.operation,
                run: () => void bringBack(stash, true),
              },
              { name: "刪除", run: () => setQuestion({ stash }) },
            ]}
            disabled={disabled || isOld}
          />
        ))}
      </ul>

      {question && !question.conflicts && (
        <Modal title="刪除 stash" onClose={() => setQuestion(null)}>
          {subject}
          <p>裡面的修改會消失，不會放回檔案。</p>
          <footer>
            <button
              className="primary"
              onClick={() => answer("刪除 stash", () => api.dropStash(path, question.stash.id))}
            >
              刪除
            </button>
          </footer>
        </Modal>
      )}
      {question?.conflicts && (
        <Modal title="放回來會有衝突" onClose={() => setQuestion(null)}>
          {subject}
          <p>
            這些檔案和收起來時已經不一樣，git 沒辦法自動合併。放回來的話，要在「變更」分頁解決衝突：
          </p>
          <ul className="choices url">
            {conflicts.slice(0, MAX_ROWS).map((file) => (
              <li key={file}>{file}</li>
            ))}
            {conflicts.length > MAX_ROWS && (
              <li className="muted">還有 {conflicts.length - MAX_ROWS} 個檔案沒有列出</li>
            )}
          </ul>
          <p>
            這一份 stash 會留在清單上，確認沒問題後再自己刪除。和 merge
            不同，開始之後不能放棄，只能把衝突解決完。
          </p>
          <footer>
            <button
              className="primary"
              disabled={disabled}
              onClick={() =>
                answer("放回來", () => api.unstash(path, question.stash.id, true, true))
              }
            >
              仍然放回來
            </button>
          </footer>
        </Modal>
      )}
    </>
  );
}

interface Action {
  name: string;
  hint?: string;
  disabled?: boolean;
  run: () => void;
}

interface ItemProps {
  path: string;
  stash: Stash;
  actions: Action[];
  disabled: boolean;
}

function Item({ path, stash, actions, disabled }: ItemProps) {
  const [isOpen, setIsOpen] = useState(false);
  const [files, setFiles] = useState<FileChange[] | null>(null);
  const [error, setError] = useState<string | null>(null);

  function toggle() {
    setIsOpen(!isOpen);
    // They never change.
    if (isOpen || files) return;
    setError(null);
    api.stashFiles(path, stash.id).then(setFiles, (e) => setError(String(e)));
  }

  return (
    <li>
      <div className="summary">
        <div>
          <button className="link" aria-expanded={isOpen} onClick={toggle}>
            <span className="arrow" aria-hidden="true" />
            <span className={stash.message ? "" : "muted"}>{titleOf(stash)}</span>
          </button>
          <p className="muted">{originOf(stash)}</p>
        </div>
        <span className="buttons">
          {actions.map((action) => (
            <button
              key={action.name}
              title={action.hint}
              aria-label={`${action.name} ${titleOf(stash)}`}
              disabled={disabled || action.disabled}
              onClick={action.run}
            >
              {action.name}
            </button>
          ))}
        </span>
      </div>
      {isOpen && error && <pre className="log bad">{error}</pre>}
      {isOpen && !files && !error && <p className="muted">讀取檔案清單中</p>}
      {isOpen && files?.length === 0 && <p className="muted">沒有檔案</p>}
      {isOpen && files && (
        <FileList
          files={files}
          letter={(file) => file.unstaged ?? file.staged}
          note={(file) => (file.staged ? "只在暫存區" : "")}
          actions={() => []}
          disabled
        />
      )}
    </li>
  );
}

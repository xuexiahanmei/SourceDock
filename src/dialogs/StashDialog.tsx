import { useEffect, useRef, useState, type FormEvent } from "react";
import { api, type FileChange, type RepoStatus } from "../api";
import type { Run } from "../App";
import { isNestedRepo } from "../FileList";
import { Modal } from "./Modal";

/** What can be put aside: whether files that git tracks have changes, and how many are new. */
function stashable({ files }: RepoStatus) {
  const isNew = (file: FileChange) => file.unstaged === "?";
  return {
    changed: !!files?.some((file) => !isNew(file) && !file.submodule),
    added: files?.filter((file) => isNew(file) && !isNestedRepo(file)).length ?? 0,
  };
}

/** Why nothing can be put aside now, if that is so. */
export function whyNotStash(status: RepoStatus) {
  const { changed, added } = stashable(status);
  if (status.operation || status.conflicted > 0) {
    return "這個 repo 有還沒解決的衝突，或還沒完成的操作，所以現在不能收起來。";
  }
  if (!status.head) return "還沒有任何 commit，所以不能收起來。";
  return changed || added > 0 ? null : "沒有可以收起來的修改。";
}

interface Props {
  path: string;
  status: RepoStatus;
  onRun: Run;
  onClose: () => void;
}

export function StashDialog({ path, status, onRun, onClose }: Props) {
  const [message, setMessage] = useState("");
  const [withNew, setWithNew] = useState(false);
  const input = useRef<HTMLInputElement>(null);
  useEffect(() => input.current!.focus(), []);

  // All of this can change while the dialog is open.
  const problem = whyNotStash(status);
  const { changed, added } = stashable(status);
  const effect = changed
    ? "會把還沒提交的修改收起來，檔案回到最新 commit 的樣子。"
    : `會把所有還沒提交的修改收起來，包括 ${added} 個新檔案，它們會從資料夾裡移走。`;

  function submit(e: FormEvent) {
    e.preventDefault();
    // When there is nothing else, there is nothing to choose either.
    onRun("Stash", () => api.stash(path, message.trim(), withNew || !changed));
    onClose();
  }

  return (
    <Modal title="Stash" onClose={onClose}>
      <form onSubmit={submit}>
        <p>{problem ?? `${effect}之後可以在「Stash」分頁放回來。`}</p>
        <label className="field">
          說明（可以不填）
          <input ref={input} value={message} onChange={(e) => setMessage(e.target.value)} />
        </label>
        {changed && added > 0 && (
          <label className="option">
            <input
              type="checkbox"
              checked={withNew}
              onChange={(e) => setWithNew(e.target.checked)}
            />
            也收起 {added} 個新檔案
            <span className="muted">不勾選的話，會留在原來的位置</span>
          </label>
        )}
        <footer>
          <button className="primary" disabled={!!problem}>
            收起來
          </button>
        </footer>
      </form>
    </Modal>
  );
}

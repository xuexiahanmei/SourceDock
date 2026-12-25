import { useState } from "react";
import { api, type FileChange, type Operation, type Side } from "./api";
import type { Run } from "./App";
import { Modal } from "./dialogs/Modal";
import { FileList } from "./FileList";

interface StoppedProps {
  path: string;
  operation: Operation;
  /** How many files still have conflicts. */
  conflicts: number;
  disabled: boolean;
  onRun: Run;
}

/** Shows that a merge or rebase waits for the user, and offers the ways to end it. */
export function StoppedOperation({ path, operation, conflicts, disabled, onRun }: StoppedProps) {
  const { kind, branch, subject, progress, stashed, canContinue, canSkip } = operation;
  /** What the user is asked about. In the meantime, the rebase can go on in a terminal. */
  const [question, setQuestion] = useState<{ how: "skip" | "abort"; shown: Operation } | null>(
    null,
  );
  const isRebase = kind === "rebase";
  const name = isRebase ? "Rebase" : "Merge";
  const state = !canContinue
    ? progress
      ? "Git 可能還在終端機裡執行，也可能已經中途失敗。如果失敗了，繼續的話會漏掉這個 commit，所以在這裡只能放棄。"
      : "還沒開始處理任何 commit：git 可能還在執行、已經失敗，或者步驟清單還在終端機裡編輯。在這裡只能放棄。"
    : conflicts > 0
      ? `還有 ${conflicts} 個檔案有衝突，請在「變更」分頁解決。`
      : "沒有衝突，可以繼續。";

  function end(title: string) {
    const { how, shown } = question!;
    setQuestion(null);
    onRun(title, () => api.resume(path, shown, how));
  }

  return (
    <section className="stopped" aria-label={`${name} 還沒完成`}>
      <strong>
        {name}
        {branch ? `「${branch}」` : " "}還沒完成
        {progress && `：第 ${progress[0]} 個 commit，共 ${progress[1]} 個`}
      </strong>
      {subject && <p className="muted">{subject}</p>}
      <p>
        {state}
        {stashed && "開始前還沒提交的修改已經先收起來，結束或放棄時會放回來。"}
      </p>
      <div className="actions">
        {canContinue && (
          <button
            className="primary"
            disabled={disabled || conflicts > 0}
            onClick={() => onRun(`繼續 ${name}`, () => api.resume(path, operation, "continue"))}
          >
            繼續
          </button>
        )}
        {canSkip && (
          <button
            disabled={disabled}
            onClick={() => setQuestion({ how: "skip", shown: operation })}
          >
            跳過這個 commit
          </button>
        )}
        <button disabled={disabled} onClick={() => setQuestion({ how: "abort", shown: operation })}>
          放棄
        </button>
      </div>

      {question?.how === "skip" && (
        <Modal title="跳過這個 commit" onClose={() => setQuestion(null)}>
          <p>
            「{question.shown.subject}」的修改不會留在
            {question.shown.branch ? `「${question.shown.branch}」` : "結果"}裡。
          </p>
          <p>停下來之後對檔案做的修改，包括已經解決的衝突，都會消失，無法復原。</p>
          <footer>
            <button className="primary" onClick={() => end("跳過")}>
              跳過
            </button>
          </footer>
        </Modal>
      )}
      {question?.how === "abort" && (
        <Modal title={`放棄 ${name}`} onClose={() => setQuestion(null)}>
          <p>
            會回到開始之前的樣子。
            {isRebase
              ? "開始之後對檔案做的修改，包括已經解決的衝突，都會消失，無法復原。"
              : "已經解決的衝突會消失，無法復原。和這次 merge 無關的修改會留著。"}
          </p>
          <footer>
            <button className="primary" onClick={() => end(`放棄 ${name}`)}>
              放棄 {name}
            </button>
          </footer>
        </Modal>
      )}
    </section>
  );
}

/** Where the two versions of a file come from. Compared to a merge, a rebase swaps them. */
const SIDES: Record<Operation["kind"] | "other", Record<Side, string>> = {
  merge: { ours: "目前分支", theirs: "另一個分支" },
  // The space separates it from the Chinese text that follows.
  rebase: { ours: "另一個分支", theirs: "自己的 commit " },
  other: { ours: "目前分支", theirs: "另一邊" },
};

/** By the letters git uses for a conflict: which sides have a version of the file. */
const VERSIONS: Record<string, Side[]> = {
  UU: ["ours", "theirs"],
  AA: ["ours", "theirs"],
  AU: ["ours"],
  UD: ["ours"],
  UA: ["theirs"],
  DU: ["theirs"],
  DD: [],
};

const versions = (file: FileChange) => VERSIONS[`${file.staged}${file.unstaged}`] ?? [];

interface ConflictsProps {
  path: string;
  files: FileChange[];
  /** Missing when the conflicts come from something else, such as a stash. */
  kind?: Operation["kind"];
  disabled: boolean;
  onRun: Run;
}

export function Conflicts({ path, files, kind, disabled, onRun }: ConflictsProps) {
  const sides = SIDES[kind ?? "other"];
  /** The choice that would throw away what the user has done by hand. */
  const [question, setQuestion] = useState<{ title: string; file: FileChange; side: Side } | null>(
    null,
  );
  const resolve = (title: string, files: FileChange[], side: Side | null) => {
    const paths = files.map((file) => file.path);
    onRun(title, () => api.resolve(path, paths, side));
  };

  async function choose(title: string, file: FileChange, side: Side) {
    const edited = await api.editedConflicts(path, [file.path]).catch(() => [file.path]);
    if (edited.length > 0) setQuestion({ title, file, side });
    else resolve(title, [file], side);
  }

  function note(file: FileChange) {
    const [side, other] = versions(file);
    if (other) return "兩邊都改過";
    return side ? `只有${sides[side]}還有這個檔案` : "兩邊都刪除或移走了";
  }

  const actions = (file: FileChange) => [
    { name: "標記為已解決", run: () => resolve("標記為已解決", [file], null) },
    ...(["ours", "theirs"] as const).map((side) => {
      const name = versions(file).includes(side)
        ? `用${sides[side]}的版本`
        : `刪除，和${sides[side]}一樣`;
      return { name, run: () => void choose(name, file, side) };
    }),
  ];

  return (
    <section className="conflicts">
      <h3>
        衝突 {files.length}
        <button disabled={disabled} onClick={() => resolve("標記為已解決", files, null)}>
          全部標記為已解決
        </button>
      </h3>
      <p className="muted">
        在編輯器改好並存檔，再標記為已解決；也可以直接用其中一邊的版本。
        {!kind && "另一邊是套用進來的修改，例如 stash。"}
      </p>
      <FileList
        files={files}
        letter={() => "U"}
        note={note}
        actions={actions}
        disabled={disabled}
      />
      {question && (
        <Modal title={question.title} onClose={() => setQuestion(null)}>
          <p>你在衝突發生之後改過「{question.file.path}」。這些修改會消失，無法復原。</p>
          <footer>
            <button
              className="primary"
              onClick={() => {
                setQuestion(null);
                resolve(question.title, [question.file], question.side);
              }}
            >
              {question.title}
            </button>
          </footer>
        </Modal>
      )}
    </section>
  );
}

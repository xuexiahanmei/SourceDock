import type { FileChange } from "./api";

/** Staging it would only record its commit id, without any of its files. */
export const isNestedRepo = (file: FileChange) => file.unstaged === "?" && file.path.endsWith("/");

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
export const MAX_ROWS = 500;

export interface FileAction {
  name: string;
  run: () => void;
}

interface Props {
  files: FileChange[];
  letter: (file: FileChange) => string | null;
  note?: (file: FileChange) => string;
  actions: (file: FileChange) => FileAction[];
  disabled: boolean;
}

export function FileList({ files, letter, note, actions, disabled }: Props) {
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
            {note && <span className="muted">{note(file)}</span>}
            {isNestedRepo(file) ? (
              <span className="muted">另一個 repo</span>
            ) : (
              <span className="buttons">
                {actions(file).map((action) => (
                  <button
                    key={action.name}
                    disabled={disabled}
                    aria-label={`${action.name} ${file.path}`}
                    onClick={action.run}
                  >
                    {action.name}
                  </button>
                ))}
              </span>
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

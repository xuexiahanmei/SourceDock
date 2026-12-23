import { useState, type FormEvent } from "react";
import { api, type KeyEntry } from "../api";
import { baseName, parentDir } from "../util";
import { Modal } from "./Modal";
import { PathField } from "./PathField";

interface Props {
  keys: KeyEntry[];
  /** A repository whose folder is a likely place for the new one. */
  nextTo?: string;
  onCloned: (paths: string[], warning: string) => void;
  onClose: () => void;
}

export function CloneDialog({ keys, nextTo, onCloned, onClose }: Props) {
  const [url, setUrl] = useState("");
  const [parent, setParent] = useState(nextTo ? parentDir(nextTo) : "");
  /** Null until the user types a name; the URL suggests one. */
  const [typedName, setTypedName] = useState<string | null>(null);
  const [key, setKey] = useState("");
  const [running, setRunning] = useState(false);
  const [progress, setProgress] = useState("");
  const [error, setError] = useState<string | null>(null);

  const name = typedName ?? nameFromUrl(url);
  const usesSsh = !/^https?:/i.test(url.trim());

  async function clone(e: FormEvent) {
    e.preventDefault();
    const dest = `${parent.trim().replace(/[\\/]+$/, "")}\\${name.trim()}`;
    setError(null);
    setProgress("連線中");
    setRunning(true);
    try {
      const result = await api.cloneRepo(url.trim(), dest, (usesSsh && key) || null, setProgress);
      if (result.ok) {
        onCloned(await api.findRepos(dest), result.output);
        onClose();
        return;
      }
      setError(result.output);
    } catch (e) {
      setError(String(e));
    }
    setRunning(false);
  }

  return (
    <Modal title="Clone" locked={running} onClose={onClose}>
      <form onSubmit={clone}>
        <label className="field">
          網址
          <input
            value={url}
            placeholder="git@github.com:帳號/repo.git"
            disabled={running}
            spellCheck={false}
            onChange={(e) => setUrl(e.target.value)}
          />
        </label>
        <PathField
          label="放在哪個資料夾"
          directory
          value={parent}
          disabled={running}
          onChange={setParent}
        />
        <label className="field">
          資料夾名稱
          <input
            value={name}
            disabled={running}
            spellCheck={false}
            onChange={(e) => setTypedName(e.target.value)}
          />
        </label>
        <label className="field">
          SSH 鑰匙
          <select
            value={usesSsh ? key : ""}
            disabled={running || !usesSsh}
            onChange={(e) => setKey(e.target.value)}
          >
            <option value="">{usesSsh ? "預設（依 SSH 設定）" : "https 網址用不到"}</option>
            {keys.map((key) => (
              <option key={key.path} value={key.path}>
                {key.name}
              </option>
            ))}
          </select>
        </label>
        {running && (
          <p className="progress" role="status">
            {progress}
          </p>
        )}
        {error && <pre className="log bad">{error}</pre>}
        <footer>
          <button
            className="primary"
            disabled={running || !url.trim() || !parent.trim() || !name.trim()}
          >
            {running ? "Clone 中" : "Clone"}
          </button>
        </footer>
      </form>
    </Modal>
  );
}

/** `git@github.com:org/repo.git` -> `repo` */
function nameFromUrl(url: string) {
  return baseName(url.trim().replace(/:/g, "/")).replace(/\.git$/, "");
}

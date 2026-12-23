import { homeDir, join } from "@tauri-apps/api/path";
import { useState, type FormEvent } from "react";
import { api, type KeyEntry, type RepoStatus } from "../api";
import { baseName, runPool, samePath } from "../util";
import { Modal } from "./Modal";
import { PathField } from "./PathField";

interface Props {
  keys: KeyEntry[];
  /** Paths of the checked repositories. */
  checked: string[];
  statuses: RepoStatus[];
  onChange: (keys: KeyEntry[]) => void;
  /** Resolves to what the user should know about it, if anything. */
  onAssign: (repo: string, key: string) => Promise<string | null>;
  onClose: () => void;
}

export function KeysDialog(props: Props) {
  const { keys, checked, statuses, onChange, onAssign, onClose } = props;
  const [path, setPath] = useState("");
  const [name, setName] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [assigning, setAssigning] = useState(false);
  const [report, setReport] = useState<string | null>(null);

  const usedBy = (key: KeyEntry) =>
    statuses.filter((status) => status.keyPath && samePath(status.keyPath, key.path)).length;

  async function add(e: FormEvent) {
    e.preventDefault();
    setError(null);
    try {
      const checkedPath = await api.checkKey(path);
      if (keys.some((key) => samePath(key.path, checkedPath))) throw "這把鑰匙已經在清單中。";
      onChange([...keys, { name: name.trim() || baseName(checkedPath), path: checkedPath }]);
      setPath("");
      setName("");
    } catch (e) {
      setError(String(e));
    }
  }

  async function assign(key: KeyEntry) {
    setAssigning(true);
    setReport(`正在指定給 ${checked.length} 個 repo`);
    const messages: string[] = [];
    await runPool(checked, 8, async (repo) => {
      const message = await onAssign(repo, key.path);
      if (message) messages.push(`${baseName(repo)}：${message}`);
    });
    setReport([`已處理 ${checked.length} 個 repo。`, ...messages].join("\n"));
    setAssigning(false);
  }

  return (
    <Modal title="SSH 鑰匙" onClose={onClose}>
      <p className="muted">
        只記錄鑰匙檔的位置，不會讀取或複製內容。指定後會寫入該 repo 的 core.sshCommand，連線時只用這把鑰匙。
      </p>
      {keys.length > 0 && (
        <ul className="keys">
          {keys.map((key) => (
            <li key={key.path}>
              <div>
                <strong>{key.name}</strong>
                <span className="muted">，{usedBy(key)} 個 repo 使用中</span>
                <div className="path" title={key.path}>
                  {key.path}
                </div>
              </div>
              <button disabled={assigning || checked.length === 0} onClick={() => assign(key)}>
                指定給勾選的 {checked.length} 個 repo
              </button>
              <button
                title="只從清單移除，不會刪除鑰匙檔，也不會改變 repo 的設定"
                onClick={() => onChange(keys.filter((other) => other !== key))}
              >
                移除
              </button>
            </li>
          ))}
        </ul>
      )}
      {report && <pre className="log">{report}</pre>}
      <form onSubmit={add}>
        <h3>加入鑰匙</h3>
        <PathField
          label="私鑰檔"
          value={path}
          onChange={setPath}
          startIn={async () => join(await homeDir(), ".ssh")}
        />
        <label className="field">
          名稱
          <input
            value={name}
            placeholder={path ? baseName(path) : "例如 GitHub 帳號"}
            onChange={(e) => setName(e.target.value)}
          />
        </label>
        {error && <pre className="log bad">{error}</pre>}
        <footer>
          <button className="primary" disabled={!path.trim()}>
            加入
          </button>
        </footer>
      </form>
    </Modal>
  );
}

import { useEffect, useState, type FormEvent } from "react";
import { api } from "../api";
import { Modal } from "./Modal";
import { PathField } from "./PathField";

interface Props {
  gitPath: string;
  onSave: (gitPath: string) => Promise<void>;
  onClose: () => void;
}

export function SettingsDialog({ gitPath, onSave, onClose }: Props) {
  const [path, setPath] = useState(gitPath);
  const [version, setVersion] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    api.gitVersion(gitPath).then(setVersion, (e) => setError(String(e)));
  }, [gitPath]);

  async function save(e: FormEvent) {
    e.preventDefault();
    setError(null);
    try {
      // Refuse a path that does not work instead of breaking every operation.
      await api.gitVersion(path.trim());
      await onSave(path.trim());
      onClose();
    } catch (e) {
      setError(String(e));
    }
  }

  return (
    <Modal title="設定" onClose={onClose}>
      <form onSubmit={save}>
        <PathField
          label="git 執行檔"
          value={path}
          placeholder="留空表示使用 PATH 裡的 git"
          onChange={setPath}
        />
        {version && <p className="muted">目前使用：{version}</p>}
        {error && <pre className="log bad">{error}</pre>}
        <footer>
          <button className="primary">儲存</button>
        </footer>
      </form>
    </Modal>
  );
}

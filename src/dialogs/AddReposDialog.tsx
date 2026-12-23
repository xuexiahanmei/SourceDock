import { useRef, useState, type FormEvent } from "react";
import { api } from "../api";
import { baseName, samePath } from "../util";
import { Modal } from "./Modal";
import { PathField } from "./PathField";

interface Props {
  /** Repositories that are already in the list. */
  known: string[];
  onAdd: (paths: string[]) => void;
  onClose: () => void;
}

export function AddReposDialog({ known, onAdd, onClose }: Props) {
  const [folder, setFolder] = useState("");
  const [found, setFound] = useState<string[] | null>(null);
  const [skipped, setSkipped] = useState<string[]>([]);
  const [error, setError] = useState<string | null>(null);
  const searchId = useRef(0);

  const isKnown = (path: string) => known.some((other) => samePath(other, path));
  const fresh = found?.filter((path) => !isKnown(path)) ?? [];
  const chosen = fresh.filter((path) => !skipped.includes(path));

  function changeFolder(folder: string) {
    // The answer of a search that is still running belongs to the previous folder.
    searchId.current++;
    setFolder(folder);
    setFound(null);
    setSkipped([]);
    setError(null);
  }

  async function search(folder: string) {
    changeFolder(folder);
    const id = searchId.current;
    try {
      const repos = await api.findRepos(folder);
      if (id === searchId.current) setFound(repos);
    } catch (e) {
      if (id === searchId.current) setError(String(e));
    }
  }

  function submit(e: FormEvent) {
    e.preventDefault();
    if (!found) return void search(folder);
    onAdd(chosen);
    onClose();
  }

  return (
    <Modal title="加入 repo" onClose={onClose}>
      <form onSubmit={submit}>
        <PathField
          label="Repo，或放了很多 repo 的資料夾"
          directory
          value={folder}
          onChange={changeFolder}
          onChoose={search}
        />
        {error && <pre className="log bad">{error}</pre>}
        {found && (
          <ul className="choices">
            {found.map((path) => (
              <li key={path}>
                <label title={path}>
                  <input
                    type="checkbox"
                    disabled={isKnown(path)}
                    checked={isKnown(path) || !skipped.includes(path)}
                    onChange={(e) =>
                      setSkipped((all) =>
                        e.target.checked ? all.filter((p) => p !== path) : [...all, path],
                      )
                    }
                  />
                  {baseName(path)}
                  {isKnown(path) && <span className="muted">（已在清單中）</span>}
                </label>
              </li>
            ))}
          </ul>
        )}
        <footer>
          {found ? (
            <button className="primary" disabled={chosen.length === 0}>
              加入 {chosen.length} 個
            </button>
          ) : (
            <button className="primary" disabled={!folder.trim()}>
              尋找
            </button>
          )}
        </footer>
      </form>
    </Modal>
  );
}

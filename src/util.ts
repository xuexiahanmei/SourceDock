import type { KeyEntry, RepoStatus } from "./api";

export const UPDATE_HINT = "只往前更新（fast-forward），不會自動合併";

export function baseName(path: string) {
  return path.split(/[\\/]/).filter(Boolean).pop() ?? path;
}

export function parentDir(path: string) {
  return path.replace(/[\\/][^\\/]*[\\/]?$/, "");
}

export function samePath(a: string, b: string) {
  return a.toLowerCase() === b.toLowerCase();
}

export function seconds(ms: number) {
  return `${(ms / 1000).toFixed(1)} 秒`;
}

/** The name of a repository's own key, or null when it uses the SSH defaults. */
export function keyName(status: RepoStatus, keys: KeyEntry[]) {
  if (!status.sshCommand) return null;
  const { keyPath } = status;
  return keys.find((key) => keyPath && samePath(key.path, keyPath))?.name ?? "自訂";
}

/** Runs `task` for every item, at most `limit` at the same time. */
export async function runPool<T>(items: T[], limit: number, task: (item: T) => Promise<unknown>) {
  const queue = items.values();
  const worker = async () => {
    // The workers share one iterator, so each item is taken once.
    for (const item of queue) await task(item);
  };
  await Promise.all(Array.from({ length: Math.min(limit, items.length) }, worker));
}

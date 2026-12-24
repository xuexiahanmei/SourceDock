import type { GroupEntry, KeyEntry, RepoEntry, RepoStatus } from "./api";

/** The two ways to get the news from the server. */
export type SyncKind = "fetch" | "pull";

export const SYNC: Record<SyncKind, { name: string; hint: string }> = {
  fetch: { name: "Fetch", hint: "只下載遠端的新 commit，不會改變本機的分支和檔案" },
  pull: { name: "Pull", hint: "先 fetch，再把目前的分支往前更新（fast-forward），不會自動合併" },
};

export function baseName(path: string) {
  return path.split(/[\\/]/).filter(Boolean).pop() ?? path;
}

export function parentDir(path: string) {
  return path.replace(/[\\/][^\\/]*[\\/]?$/, "");
}

/** `feature/login` for `origin/feature/login`. */
export function localName(remoteBranch: string) {
  return remoteBranch.slice(remoteBranch.indexOf("/") + 1);
}

/** Whether git accepts the name for a new branch. On Windows, it also has to be a file name. */
export function isBranchName(name: string) {
  const forbidden =
    /^-|^HEAD$|^@$|@\{|\.\.|[\x00-\x20\x7f~^:?*[\\"<>|]|(^|\/)(\.|\/|$)|\.(lock)?(\/|$)/;
  return !forbidden.test(name);
}

export function samePath(a: string, b: string) {
  return a.toLowerCase() === b.toLowerCase();
}

export function seconds(ms: number) {
  return `${(ms / 1000).toFixed(1)} 秒`;
}

export function dateTime(secondsSince1970: number) {
  const date = new Date(secondsSince1970 * 1000);
  const two = (n: number) => String(n).padStart(2, "0");
  const day = `${date.getFullYear()}/${two(date.getMonth() + 1)}/${two(date.getDate())}`;
  return `${day} ${two(date.getHours())}:${two(date.getMinutes())}`;
}

/** The repositories of one folder. */
export interface RepoGroup {
  folder: string;
  name: string;
  collapsed: boolean;
  entries: RepoEntry[];
}

export function groupRepos(entries: RepoEntry[], settings: GroupEntry[]): RepoGroup[] {
  const groups: RepoGroup[] = [];
  for (const entry of entries) {
    const folder = parentDir(entry.path);
    const group = groups.find((group) => samePath(group.folder, folder));
    if (group) group.entries.push(entry);
    else groups.push({ folder, name: "", collapsed: false, entries: [entry] });
  }
  for (const group of groups) {
    const own = settings.find(({ folder }) => samePath(folder, group.folder));
    group.name = own?.name || defaultName(group);
    group.collapsed = own?.collapsed ?? false;
  }
  return groups;
}

/** `shop` for `shop-web` and `shop-api`, or the name of the folder if they have nothing in common. */
function defaultName({ folder, entries }: RepoGroup) {
  const names = entries.map((entry) => baseName(entry.path).split(/[-_]/));
  const [first, ...others] = names;
  const different = first.findIndex((part, i) => others.some((name) => name[i] !== part));
  const common = different < 0 ? first : first.slice(0, different);
  const name = baseName(entries[0].path).slice(0, common.join("-").length);
  return (others.length > 0 && name) || baseName(folder);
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

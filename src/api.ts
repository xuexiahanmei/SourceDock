// Typed access to the commands in src-tauri/src/main.rs.
import { Channel, invoke } from "@tauri-apps/api/core";

export interface RepoEntry {
  path: string;
  /** Whether the repository takes part when all checked ones are fetched or pulled. */
  checked: boolean;
}

export interface KeyEntry {
  name: string;
  path: string;
}

export interface GroupEntry {
  folder: string;
  /** Empty means a name made from those of the repositories. */
  name: string;
  collapsed: boolean;
}

export interface Config {
  /** Empty means `git` from PATH. */
  gitPath: string;
  repos: RepoEntry[];
  keys: KeyEntry[];
  /** How groups are shown, if the user has changed that. */
  groups: GroupEntry[];
}

export interface LoadedConfig {
  config: Config;
  /** A problem found while loading. */
  notice: string | null;
}

export interface FileChange {
  path: string;
  origPath: string | null;
  staged: string | null;
  unstaged: string | null;
  conflicted: boolean;
}

export interface RepoStatus {
  head: string | null;
  branch: string | null;
  upstream: string | null;
  ahead: number;
  behind: number;
  changed: number;
  conflicted: number;
  /** Null unless the files were requested. */
  files: FileChange[] | null;
  remote: string | null;
  remoteUrl: string | null;
  sshCommand: string | null;
  /** The key, if `sshCommand` cannot use any other. */
  keyPath: string | null;
}

export interface CommitRef {
  /** `head` is HEAD itself, when no branch is checked out. */
  kind: "head" | "branch" | "remote" | "tag";
  name: string;
  /** Whether this is what is checked out. */
  current: boolean;
}

export interface Commit {
  id: string;
  subject: string;
  author: string;
  /** In seconds since 1970. */
  time: number;
  refs: CommitRef[];
  column: number;
}

/** The line from a commit to one of its parents. */
export interface Edge {
  /** Row of the commit. */
  from: number;
  /** Row of the parent, or null when it was left out. */
  to: number | null;
  /** The column in which the line runs between the two rows. */
  lane: number;
}

export interface Graph {
  /** One per row, children before their parents. */
  commits: Commit[];
  edges: Edge[];
  columns: number;
  /** Whether there are older commits, which were left out. */
  more: boolean;
}

export interface OpResult {
  ok: boolean;
  durationMs: number;
  output: string;
}

export interface PullResult extends OpResult {
  /** Whether the current branch has moved. */
  updated: boolean;
}

export const api = {
  getConfig: () => invoke<LoadedConfig>("get_config"),
  saveConfig: (config: Config) => invoke<void>("save_config", { config }),
  gitVersion: (gitPath: string) => invoke<string>("git_version", { gitPath }),
  checkKey: (path: string) => invoke<string>("check_key", { path }),
  findRepos: (path: string) => invoke<string[]>("find_repos", { path }),
  repoStatus: (repo: string, withFiles: boolean) =>
    invoke<RepoStatus>("repo_status", { repo, withFiles }),
  /** The newest commits of all branches, at most `limit`. */
  commitGraph: (repo: string, limit: number) => invoke<Graph>("commit_graph", { repo, limit }),
  stage: (repo: string, files: FileChange[]) => {
    const paths = (untracked: boolean) =>
      files.filter((file) => (file.unstaged === "?") === untracked).map((file) => file.path);
    return invoke<void>("stage", { repo, tracked: paths(false), untracked: paths(true) });
  },
  unstage: (repo: string, paths: string[]) => invoke<void>("unstage", { repo, paths }),
  /** Fails unless `branch` is the current branch. */
  commit: (repo: string, branch: string | null, message: string) =>
    invoke<OpResult>("commit", { repo, branch, message }),
  /** Changes neither the local branches nor the files. */
  fetch: (repo: string) => invoke<OpResult>("fetch", { repo }),
  pull: (repo: string) => invoke<PullResult>("pull", { repo }),
  /** Pushes to the branch of the same name, which is created if necessary. */
  push: (repo: string, remote: string, branch: string, setUpstream: boolean) =>
    invoke<OpResult>("push", { repo, remote, branch, setUpstream }),
  /** Resolves to a warning when the key will not be used as expected. */
  setKey: (repo: string, key: string | null) =>
    invoke<string | null>("set_key", { repo, key }),
  /** When it worked, the output is empty or a warning. */
  cloneRepo: (
    url: string,
    dest: string,
    key: string | null,
    showProgress: (line: string) => void,
  ) => {
    const onProgress = new Channel<string>();
    onProgress.onmessage = showProgress;
    return invoke<OpResult>("clone_repo", { url, dest, key, onProgress });
  },
};

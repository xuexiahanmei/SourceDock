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
  /** Only known for the files of a status. */
  submodule: boolean;
}

export interface RepoStatus {
  head: string | null;
  branch: string | null;
  upstream: string | null;
  ahead: number;
  behind: number;
  changed: number;
  conflicted: number;
  /** How many times changes have been put aside and not been deleted since. */
  stashes: number;
  /** Null unless the files were requested. */
  files: FileChange[] | null;
  remote: string | null;
  remoteUrl: string | null;
  sshCommand: string | null;
  /** The key, if `sshCommand` cannot use any other. */
  keyPath: string | null;
  operation: Operation | null;
}

/** A merge or rebase that has stopped before its end, usually because of conflicts. */
export interface Operation {
  kind: "merge" | "rebase";
  /** The branch that is being rebased. None is checked out until that has ended. */
  branch: string | null;
  /** The first line of the merge message, or of the commit that the rebase has reached. */
  subject: string | null;
  /** The number of that commit, and how many the rebase has to apply. Missing before the first. */
  progress: [number, number] | null;
  /** Whether uncommitted changes have been put aside. They come back at the end. */
  stashed: boolean;
  /**
   * Whether it waits for the user. Otherwise git has failed on the way or is still at work, or the
   * user is editing the steps of a rebase in a terminal. All that can be done here is to give up.
   */
  canContinue: boolean;
  /** Whether the rebase waits at a commit that it could leave out. */
  canSkip: boolean;
}

/** One of the two versions of a file with a conflict. A rebase swaps them. */
export type Side = "ours" | "theirs";

export interface Branch {
  /** Such as `refs/heads/main` or `refs/remotes/origin/main`. */
  fullName: string;
  /** Such as `main` or `origin/main`. */
  name: string;
  remote: boolean;
  /** When its newest commit was made, in seconds since 1970. */
  time: number;
  /** The first line of that commit's message. */
  subject: string;
}

/** The commits that the current branch and another one do not have in common. */
export interface Comparison {
  /** How many only the other branch has. */
  theirs: number;
  /** How many only the current branch has. */
  ours: number;
  /** How many of `ours` are on a server already. */
  pushed: number;
  /** How many of `ours` are merges. A rebase normally leaves them out. */
  merges: number;
  /** How many of `ours` make a change that the other branch has as well. A rebase skips them. */
  applied: number;
}

/** Uncommitted changes that have been put aside. */
export interface Stash {
  id: string;
  /** What the user has written about them. Empty when there is nothing. */
  message: string;
  /** The branch that they were made on, if git has noted one. */
  branch: string | null;
  /** In seconds since 1970. */
  time: number;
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
  /** Whether it now waits for the user, for example to resolve conflicts. Otherwise, one that is
   * not `ok` has failed or was not carried out. */
  stopped: boolean;
  durationMs: number;
  output: string;
}

export interface PullResult extends OpResult {
  /** Whether the current branch has moved. */
  updated: boolean;
}

export interface UnstashResult extends OpResult {
  /** The files that would have conflicts. Nothing has been done then, because the user has to be
   * asked first. */
  conflicts: string[];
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
  branches: (repo: string) => invoke<Branch[]>("list_branches", { repo }),
  // `branch` is the short name of the current branch, which has to be checked out. Other branches
  // are given by their full names.
  compareBranch: (repo: string, other: string) =>
    invoke<Comparison>("compare_branch", { repo, other }),
  /** For a branch of a remote, creates the local branch that follows it. */
  switchBranch: (repo: string, branch: string) =>
    invoke<OpResult>("switch_branch", { repo, branch }),
  createBranch: (repo: string, current: string | null, name: string) =>
    invoke<OpResult>("create_branch", { repo, current, name }),
  merge: (repo: string, branch: string, other: string, alwaysCommit: boolean) =>
    invoke<OpResult>("merge", { repo, branch, other, alwaysCommit }),
  rebase: (repo: string, branch: string, onto: string) =>
    invoke<OpResult>("rebase", { repo, branch, onto }),
  /** Goes on with a merge or rebase that has stopped, or ends it. Fails if that is no longer as
   * in `operation`, which is what the user has seen. */
  resume: (repo: string, operation: Operation, how: "continue" | "skip" | "abort") =>
    invoke<OpResult>("resume", { repo, operation, how }),
  /** Those of the files that the user has changed since git has left the conflicts in them. */
  editedConflicts: (repo: string, paths: string[]) =>
    invoke<string[]>("edited_conflicts", { repo, paths }),
  /** Marks conflicts as resolved, with the files as they are or with the version of one side. */
  resolve: (repo: string, paths: string[], side: Side | null) =>
    invoke<void>("resolve", { repo, paths, side }),
  /** The newest one comes first. */
  stashes: (repo: string) => invoke<Stash[]>("list_stashes", { repo }),
  /** The files that a stash changes, as changes that are not staged. */
  stashFiles: (repo: string, stash: string) => invoke<FileChange[]>("stash_files", { repo, stash }),
  /** Puts all uncommitted changes aside. New files stay, unless `withNew`. */
  stash: (repo: string, message: string, withNew: boolean) =>
    invoke<OpResult>("stash", { repo, message, withNew }),
  /** Brings a stash back and, unless `keep`, deletes it. When there would be conflicts, does so
   * only `withConflicts`, and always keeps it. */
  unstash: (repo: string, stash: string, keep: boolean, withConflicts: boolean) =>
    invoke<UnstashResult>("unstash", { repo, stash, keep, withConflicts }),
  dropStash: (repo: string, stash: string) => invoke<OpResult>("drop_stash", { repo, stash }),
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

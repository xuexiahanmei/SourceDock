import { getCurrentWindow } from "@tauri-apps/api/window";
import { useCallback, useEffect, useRef, useState } from "react";
import {
  api,
  type Config,
  type Graph,
  type GroupEntry,
  type LoadedConfig,
  type OpResult,
  type RepoStatus,
} from "./api";
import { GRAPH_STEP } from "./CommitGraph";
import { AddReposDialog } from "./dialogs/AddReposDialog";
import { CloneDialog } from "./dialogs/CloneDialog";
import { KeysDialog } from "./dialogs/KeysDialog";
import { SettingsDialog } from "./dialogs/SettingsDialog";
import { RepoDetail } from "./RepoDetail";
import { RepoTable } from "./RepoTable";
import {
  groupRepos,
  runPool,
  samePath,
  seconds,
  SYNC,
  type RepoGroup,
  type SyncKind,
} from "./util";

/** How many repositories are worked on at the same time. */
const MAX_PARALLEL = 8;

/** A fetch or pull, and how far it is. */
export type SyncState = { kind: SyncKind } & (
  | { phase: "queued" }
  | { phase: "running"; startedAt: number }
  /** Only a pull tells whether the branch was `updated`. */
  | { phase: "done"; result: OpResult & { updated?: boolean } }
);

export interface RepoState {
  /** What was read last. It stays when it could not be read again. */
  status?: RepoStatus;
  /** Why the status could not be read the last time. */
  error?: string;
  /** What was read last. It is shown at once while a newer one is being read. */
  graph?: Graph;
  /** Why the graph could not be read the last time. */
  graphError?: string;
  sync?: SyncState;
  /** An operation from the detail panel is running. */
  busy?: boolean;
  /** What that operation reported. A merge or rebase that waits for the user has `stopped`. */
  log?: { title: string; ok: boolean; stopped?: boolean; output: string };
  /** The commit message the user is writing. */
  draft?: string;
}

/** Runs an operation of the open repository and shows what it reports. */
export type Run = (title: string, run: () => Promise<OpResult | void>) => void;

/** Whether something is changing the repository, or is about to. */
const isBusy = ({ busy, sync }: RepoState = {}) =>
  !!busy || sync?.phase === "queued" || sync?.phase === "running";

/** Repositories that are fetched or pulled together. */
interface Batch {
  kind: SyncKind;
  paths: string[];
  /** Set when all of them have finished. */
  ms?: number;
}

const failure = (error: unknown): OpResult => ({ ok: false, durationMs: 0, output: String(error) });

export default function App() {
  const [loaded, setLoaded] = useState<LoadedConfig | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    api.getConfig().then(setLoaded, (e) => setError(String(e)));
  }, []);

  if (error) return <pre className="log bad">無法讀取設定：{error}</pre>;
  // Show nothing before the settings are known: an empty list could be saved over the real one.
  return loaded && <Workspace {...loaded} />;
}

function Workspace(initial: LoadedConfig) {
  const [config, setConfig] = useState(initial.config);
  const [repos, setRepos] = useState<Record<string, RepoState>>({});
  const [current, setCurrent] = useState<string | null>(null);
  const [batch, setBatch] = useState<Batch | null>(null);
  const [dialog, setDialog] = useState<"add" | "clone" | "keys" | "settings" | null>(null);
  const [notice, setNotice] = useState(initial.notice);

  // Work that finishes later needs the newest values, not those it started with.
  const latest = useRef({ config, repos, current });
  latest.current = { config, repos, current };
  const refreshIds = useRef<Record<string, number>>({});
  /** For each graph: how many commits to read, the latest request, and the one that is shown. */
  const graphReads = useRef<Record<string, { limit: number; latest: number; shown: number }>>({});
  /** The repositories that `refreshAll` is reading, and whether to read them once more. */
  const reading = useRef(new Map<string, boolean>());

  const patch = useCallback((path: string, changes: Partial<RepoState>) => {
    setRepos((all) => ({ ...all, [path]: { ...all[path], ...changes } }));
  }, []);

  const refresh = useCallback(
    async (path: string, withFiles = path === latest.current.current) => {
      const id = (refreshIds.current[path] ?? 0) + 1;
      refreshIds.current[path] = id;
      let changes: Partial<RepoState>;
      try {
        changes = { status: await api.repoStatus(path, withFiles), error: undefined };
      } catch (e) {
        changes = { error: String(e) };
      }
      // A slow, older answer must not replace a newer one.
      if (refreshIds.current[path] === id) patch(path, changes);
      return changes.status;
    },
    [patch],
  );

  const readGraph = useCallback(
    async (path: string, more = 0) => {
      const reads = (graphReads.current[path] ??= { limit: GRAPH_STEP, latest: 0, shown: 0 });
      reads.limit += more;
      const id = ++reads.latest;
      let changes: Partial<RepoState>;
      try {
        changes = { graph: await api.commitGraph(path, reads.limit), graphError: undefined };
      } catch (e) {
        changes = { graphError: String(e) };
      }
      // An older answer is better than none while the newest is on its way, but must not replace
      // a newer one.
      if (id < reads.shown) return;
      reads.shown = id;
      patch(path, changes);
    },
    [patch],
  );

  const refreshAll = useCallback(async () => {
    const paths = latest.current.config.repos.map((repo) => repo.path);
    await runPool(paths, MAX_PARALLEL, async (path) => {
      // Every operation reads the new status itself when it ends.
      if (isBusy(latest.current.repos[path])) return;
      if (reading.current.has(path)) {
        // The file that has just changed may already have been looked at.
        reading.current.set(path, true);
        return;
      }
      do {
        reading.current.set(path, false);
        await refresh(path);
      } while (reading.current.get(path));
      reading.current.delete(path);
    });
  }, [refresh]);

  useEffect(() => {
    api
      .gitVersion(latest.current.config.gitPath)
      .catch((e) => setNotice(`${e}。請到「設定」指定 git 的位置。`));
    void refreshAll();
    // The files usually change in an editor, so look again when the user comes back.
    const listening = getCurrentWindow().onFocusChanged(({ payload: focused }) => {
      if (focused) void refreshAll();
    });
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key !== "F5" && !(e.ctrlKey && e.key.toLowerCase() === "r")) return;
      // The browser would load the page again and lose what the user is typing.
      e.preventDefault();
      void refreshAll();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => {
      void listening.then((stop) => stop());
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [refreshAll]);

  async function changeConfig(change: (config: Config) => Partial<Config>) {
    const next = { ...latest.current.config, ...change(latest.current.config) };
    latest.current.config = next;
    setConfig(next);
    await api.saveConfig(next).catch((e) => setNotice(String(e)));
  }

  function select(path: string) {
    setCurrent(path);
    void refresh(path, true);
  }

  function addRepos(paths: string[]) {
    const known = latest.current.config.repos;
    const added = paths.filter((path) => !known.some((repo) => samePath(repo.path, path)));
    void changeConfig(({ repos }) => ({
      repos: [...repos, ...added.map((path) => ({ path, checked: true }))],
    }));
    void runPool(added, MAX_PARALLEL, (path) => refresh(path));
  }

  function removeRepo(path: string) {
    if (current === path) setCurrent(null);
    void changeConfig(({ repos }) => ({ repos: repos.filter((repo) => repo.path !== path) }));
  }

  function changeGroup({ folder }: RepoGroup, changes: Partial<GroupEntry>) {
    void changeConfig(({ groups }) => {
      const isIt = (group: GroupEntry) => samePath(group.folder, folder);
      const old = groups.find(isIt) ?? { folder, name: "", collapsed: false };
      return { groups: [...groups.filter((group) => !isIt(group)), { ...old, ...changes }] };
    });
  }

  async function sync(kind: SyncKind, paths: string[]) {
    const startedAt = performance.now();
    const batch: Batch = { kind, paths };
    setBatch(batch);
    paths.forEach((path) => patch(path, { sync: { kind, phase: "queued" } }));

    await runPool(paths, MAX_PARALLEL, async (path) => {
      patch(path, { sync: { kind, phase: "running", startedAt: Date.now() } });
      const result = await api[kind](path).catch(failure);
      patch(path, { sync: { kind, phase: "done", result } });
      // The next repository does not have to wait for this one's new status.
      void refresh(path).then(() => {
        // So that the graph is there when the user opens the repository. The one that is open
        // reads its graph itself.
        if (path !== latest.current.current) void readGraph(path);
      });
    });

    const ms = performance.now() - startedAt;
    // The user may have started another one in the meantime.
    setBatch((shown) => (shown === batch ? { ...batch, ms } : shown));
  }

  /** Runs an operation of the detail panel. Resolves to what it reported, if anything. */
  async function act(path: string, title: string, run: () => Promise<OpResult | void>) {
    // The buttons are off then, but the keys dialog works on several repositories.
    if (isBusy(latest.current.repos[path])) {
      return { title, ...failure("這個 repo 正在執行其他操作，所以沒有變更。請稍後再試一次。") };
    }
    const before = JSON.stringify(latest.current.repos[path]?.status?.operation);
    patch(path, { busy: true, log: undefined });
    let log: RepoState["log"];
    try {
      const result = await run();
      if (result) log = { title, ...result };
    } catch (e) {
      log = { title, ...failure(e) };
    }
    const operation = (await refresh(path))?.operation;
    const isWaiting = operation?.canContinue && JSON.stringify(operation) !== before;
    if (log && !log.ok) log.stopped = isWaiting;
    patch(path, { busy: false, log });
    return log;
  }

  function setKey(path: string, key: string | null) {
    return act(path, "設定鑰匙", async () => {
      const warning = await api.setKey(path, key);
      if (warning) return { ok: true, durationMs: 0, output: warning };
    });
  }

  async function commit(path: string, branch: string | null, message: string) {
    const log = await act(path, "提交", () => api.commit(path, branch, message));
    // The user may already be writing the next message.
    if (log?.ok && latest.current.repos[path]?.draft === message) patch(path, { draft: "" });
  }

  const checked = config.repos.filter((repo) => repo.checked).map((repo) => repo.path);
  const ready = checked.filter((path) => !isBusy(repos[path]));
  const currentState = (current && repos[current]) || {};
  const branch = currentState.status?.branch ?? null;
  const closeDialog = () => setDialog(null);

  return (
    <div className="app">
      <header className="toolbar">
        {(["fetch", "pull"] as const).map((kind) => (
          <button
            key={kind}
            className="primary"
            title={SYNC[kind].hint}
            disabled={ready.length === 0}
            onClick={() => sync(kind, ready)}
          >
            {SYNC[kind].name} 勾選的 {checked.length} 個
          </button>
        ))}
        <button title="F5" disabled={config.repos.length === 0} onClick={() => refreshAll()}>
          重新整理狀態
        </button>
        {batch && <BatchSummary batch={batch} repos={repos} />}
        <span className="spacer" />
        <button onClick={() => setDialog("add")}>加入 repo</button>
        <button onClick={() => setDialog("clone")}>Clone</button>
        <button onClick={() => setDialog("keys")}>SSH 鑰匙</button>
        <button onClick={() => setDialog("settings")}>設定</button>
      </header>

      {notice && (
        <div className="notice" role="alert">
          <span>{notice}</span>
          <button onClick={() => setNotice(null)}>知道了</button>
        </div>
      )}

      <main>
        {config.repos.length === 0 ? (
          <div className="empty">
            <p>還沒有任何 repo。</p>
            <p className="muted">
              選一個 repo，或選擇放了很多 repo 的上層資料夾，一次全部加入。
            </p>
            <button className="primary" onClick={() => setDialog("add")}>
              加入 repo
            </button>
          </div>
        ) : (
          <RepoTable
            groups={groupRepos(config.repos, config.groups)}
            repos={repos}
            keys={config.keys}
            current={current}
            compact={current !== null}
            onSelect={select}
            onCheck={(paths, checked) =>
              changeConfig(({ repos }) => ({
                repos: repos.map((repo) => (paths.includes(repo.path) ? { ...repo, checked } : repo)),
              }))
            }
            onCollapse={(group, collapsed) => changeGroup(group, { collapsed })}
            onRename={(group, name) => changeGroup(group, { name })}
          />
        )}
        {current && (
          <RepoDetail
            // Every repository starts with its graph.
            key={current}
            path={current}
            state={currentState}
            keys={config.keys}
            disabled={isBusy(currentState)}
            onReadGraph={readGraph}
            onSync={(kind) => sync(kind, [current])}
            onPush={(remote, branch, setUpstream) =>
              act(current, "推送", () => api.push(current, remote, branch, setUpstream))
            }
            onStage={(files) => act(current, "暫存", () => api.stage(current, files))}
            onUnstage={(paths) => act(current, "取消暫存", () => api.unstage(current, paths))}
            onRun={(title, run) => act(current, title, run)}
            onDraft={(draft) => patch(current, { draft })}
            onCommit={(message) => commit(current, branch, message)}
            onSetKey={(key) => setKey(current, key)}
            onRemove={() => removeRepo(current)}
            onClose={() => setCurrent(null)}
          />
        )}
      </main>

      {dialog === "add" && (
        <AddReposDialog
          known={config.repos.map((repo) => repo.path)}
          onAdd={addRepos}
          onClose={closeDialog}
        />
      )}
      {dialog === "clone" && (
        <CloneDialog
          keys={config.keys}
          nextTo={current ?? config.repos[0]?.path}
          onCloned={(paths, warning) => {
            addRepos(paths);
            if (warning) setNotice(warning);
          }}
          onClose={closeDialog}
        />
      )}
      {dialog === "keys" && (
        <KeysDialog
          keys={config.keys}
          checked={checked}
          statuses={config.repos.flatMap((repo) => repos[repo.path]?.status ?? [])}
          onChange={(keys) => changeConfig(() => ({ keys }))}
          onAssign={async (repo, key) => (await setKey(repo, key))?.output ?? null}
          onClose={closeDialog}
        />
      )}
      {dialog === "settings" && (
        <SettingsDialog
          gitPath={config.gitPath}
          onSave={async (gitPath) => {
            // The notice may have been about git. A new one appears if saving fails.
            setNotice(null);
            await changeConfig(() => ({ gitPath }));
            void refreshAll();
          }}
          onClose={closeDialog}
        />
      )}
    </div>
  );
}

function BatchSummary({ batch, repos }: { batch: Batch; repos: Record<string, RepoState> }) {
  const syncs = batch.paths.map((path) => repos[path]?.sync);
  const results = syncs.flatMap((sync) => (sync?.phase === "done" ? sync.result : []));
  const { name } = SYNC[batch.kind];
  const failed = results.filter((result) => !result.ok).length;
  if (batch.ms === undefined) {
    return (
      <span role="status">
        {name} 中 {results.length}/{batch.paths.length}
      </span>
    );
  }
  return (
    <span role="status">
      {name}：{results.length - failed} 個成功
      {failed > 0 && <span className="bad">、{failed} 個失敗</span>}，共 {seconds(batch.ms)}
    </span>
  );
}

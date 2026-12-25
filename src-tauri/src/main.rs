//! The SourceDock window. Exposes `sourcedock-core` to the web UI as Tauri commands.

// Without this, release builds would open a console window as well.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::env;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::Serialize;
use sourcedock_core::config::Config;
use sourcedock_core::git::{
    Branch, Comparison, Git, OpResult, Operation, PullResult, RepoStatus, Resume, Side, Stash,
    UnstashResult,
};
use sourcedock_core::graph::Graph;
use sourcedock_core::ssh;
use sourcedock_core::status::FileChange;
use tauri::ipc::Channel;
use tauri::{Manager, State};

struct AppState {
    config_dir: PathBuf,
    config: Mutex<Config>,
    /// A problem found while loading the settings.
    notice: Option<String>,
}

impl AppState {
    fn git(&self) -> Git {
        Git::new(&self.config.lock().unwrap().git_path)
    }
}

/// Runs git work on a thread that may block, so that the window stays responsive.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|e| e.to_string())
}

#[derive(Serialize)]
struct LoadedConfig {
    config: Config,
    notice: Option<String>,
}

#[tauri::command]
fn get_config(state: State<AppState>) -> LoadedConfig {
    LoadedConfig {
        config: state.config.lock().unwrap().clone(),
        notice: state.notice.clone(),
    }
}

#[tauri::command]
fn save_config(state: State<AppState>, config: Config) -> Result<(), String> {
    let mut current = state.config.lock().unwrap();
    *current = config;
    current.save(&state.config_dir)
}

#[tauri::command]
async fn git_version(git_path: String) -> Result<String, String> {
    blocking(move || Git::new(&git_path).version()).await?
}

/// Checks a key file the user chose and returns its path in the form the app stores.
/// The file is not opened.
#[tauri::command]
async fn check_key(path: String) -> Result<String, String> {
    blocking(move || {
        let path = ssh::native_path(path.trim());
        if !Path::new(&path).is_file() {
            Err(format!("找不到檔案：{path}"))
        } else if path.to_lowercase().ends_with(".pub") {
            Err("這是公鑰（.pub），請選擇同名、沒有 .pub 的私鑰檔。".to_owned())
        } else {
            Ok(path)
        }
    })
    .await?
}

#[tauri::command]
async fn find_repos(state: State<'_, AppState>, path: String) -> Result<Vec<String>, String> {
    let git = state.git();
    blocking(move || git.find_repos(Path::new(path.trim()))).await?
}

#[tauri::command]
async fn repo_status(
    state: State<'_, AppState>,
    repo: PathBuf,
    with_files: bool,
) -> Result<RepoStatus, String> {
    let git = state.git();
    blocking(move || git.status(&repo, with_files)).await?
}

#[tauri::command]
async fn commit_graph(
    state: State<'_, AppState>,
    repo: PathBuf,
    limit: usize,
) -> Result<Graph, String> {
    let git = state.git();
    blocking(move || git.graph(&repo, limit)).await?
}

#[tauri::command]
async fn stage(
    state: State<'_, AppState>,
    repo: PathBuf,
    tracked: Vec<String>,
    untracked: Vec<String>,
) -> Result<(), String> {
    let git = state.git();
    blocking(move || git.stage(&repo, &tracked, &untracked)).await?
}

#[tauri::command]
async fn unstage(
    state: State<'_, AppState>,
    repo: PathBuf,
    paths: Vec<String>,
) -> Result<(), String> {
    let git = state.git();
    blocking(move || git.unstage(&repo, &paths)).await?
}

#[tauri::command]
async fn commit(
    state: State<'_, AppState>,
    repo: PathBuf,
    branch: Option<String>,
    message: String,
) -> Result<OpResult, String> {
    let git = state.git();
    blocking(move || git.commit(&repo, branch.as_deref(), &message)).await
}

#[tauri::command]
async fn fetch(state: State<'_, AppState>, repo: PathBuf) -> Result<OpResult, String> {
    let git = state.git();
    blocking(move || git.fetch(&repo)).await
}

#[tauri::command]
async fn pull(state: State<'_, AppState>, repo: PathBuf) -> Result<PullResult, String> {
    let git = state.git();
    blocking(move || git.pull(&repo)).await
}

#[tauri::command]
async fn push(
    state: State<'_, AppState>,
    repo: PathBuf,
    remote: String,
    branch: String,
    set_upstream: bool,
) -> Result<OpResult, String> {
    let git = state.git();
    blocking(move || git.push(&repo, &remote, &branch, set_upstream)).await
}

#[tauri::command]
async fn list_branches(state: State<'_, AppState>, repo: PathBuf) -> Result<Vec<Branch>, String> {
    let git = state.git();
    blocking(move || git.branches(&repo)).await?
}

#[tauri::command]
async fn compare_branch(
    state: State<'_, AppState>,
    repo: PathBuf,
    other: String,
) -> Result<Comparison, String> {
    let git = state.git();
    blocking(move || git.compare(&repo, &other)).await?
}

#[tauri::command]
async fn switch_branch(
    state: State<'_, AppState>,
    repo: PathBuf,
    branch: String,
) -> Result<OpResult, String> {
    let git = state.git();
    blocking(move || git.switch_branch(&repo, &branch)).await
}

#[tauri::command]
async fn create_branch(
    state: State<'_, AppState>,
    repo: PathBuf,
    current: Option<String>,
    name: String,
) -> Result<OpResult, String> {
    let git = state.git();
    blocking(move || git.create_branch(&repo, current.as_deref(), &name)).await
}

#[tauri::command]
async fn merge(
    state: State<'_, AppState>,
    repo: PathBuf,
    branch: String,
    other: String,
    always_commit: bool,
) -> Result<OpResult, String> {
    let git = state.git();
    blocking(move || git.merge(&repo, &branch, &other, always_commit)).await
}

#[tauri::command]
async fn rebase(
    state: State<'_, AppState>,
    repo: PathBuf,
    branch: String,
    onto: String,
) -> Result<OpResult, String> {
    let git = state.git();
    blocking(move || git.rebase(&repo, &branch, &onto)).await
}

#[tauri::command]
async fn resume(
    state: State<'_, AppState>,
    repo: PathBuf,
    operation: Operation,
    how: Resume,
) -> Result<OpResult, String> {
    let git = state.git();
    blocking(move || git.resume(&repo, &operation, how)).await
}

#[tauri::command]
async fn edited_conflicts(
    state: State<'_, AppState>,
    repo: PathBuf,
    paths: Vec<String>,
) -> Result<Vec<String>, String> {
    let git = state.git();
    blocking(move || git.edited(&repo, &paths)).await
}

#[tauri::command]
async fn resolve(
    state: State<'_, AppState>,
    repo: PathBuf,
    paths: Vec<String>,
    side: Option<Side>,
) -> Result<(), String> {
    let git = state.git();
    blocking(move || git.resolve(&repo, &paths, side)).await?
}

#[tauri::command]
async fn list_stashes(state: State<'_, AppState>, repo: PathBuf) -> Result<Vec<Stash>, String> {
    let git = state.git();
    blocking(move || git.stashes(&repo)).await?
}

#[tauri::command]
async fn stash_files(
    state: State<'_, AppState>,
    repo: PathBuf,
    stash: String,
) -> Result<Vec<FileChange>, String> {
    let git = state.git();
    blocking(move || git.stash_files(&repo, &stash)).await?
}

#[tauri::command]
async fn stash(
    state: State<'_, AppState>,
    repo: PathBuf,
    message: String,
    with_new: bool,
) -> Result<OpResult, String> {
    let git = state.git();
    blocking(move || git.stash(&repo, &message, with_new)).await
}

#[tauri::command]
async fn unstash(
    state: State<'_, AppState>,
    repo: PathBuf,
    stash: String,
    keep: bool,
    with_conflicts: bool,
) -> Result<UnstashResult, String> {
    let git = state.git();
    blocking(move || git.unstash(&repo, &stash, keep, with_conflicts)).await
}

#[tauri::command]
async fn drop_stash(
    state: State<'_, AppState>,
    repo: PathBuf,
    stash: String,
) -> Result<OpResult, String> {
    let git = state.git();
    blocking(move || git.drop_stash(&repo, &stash)).await
}

#[tauri::command]
async fn set_key(
    state: State<'_, AppState>,
    repo: PathBuf,
    key: Option<String>,
) -> Result<Option<String>, String> {
    let git = state.git();
    blocking(move || git.set_key(&repo, key.as_deref())).await?
}

#[tauri::command]
async fn clone_repo(
    state: State<'_, AppState>,
    url: String,
    dest: PathBuf,
    key: Option<String>,
    on_progress: Channel<String>,
) -> Result<OpResult, String> {
    let git = state.git();
    blocking(move || {
        git.clone_repo(&url, &dest, key.as_deref(), |line| {
            // Sending only fails when the window is gone; the clone can still finish.
            let _ = on_progress.send(line.to_owned());
        })
    })
    .await
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            // Lets test runs use settings of their own.
            let config_dir = match env::var_os("SOURCEDOCK_CONFIG_DIR") {
                Some(dir) => dir.into(),
                None => app.path().app_config_dir()?,
            };
            let (config, notice) = Config::load(&config_dir);
            app.manage(AppState {
                config_dir,
                config: Mutex::new(config),
                notice,
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_config,
            save_config,
            git_version,
            check_key,
            find_repos,
            repo_status,
            commit_graph,
            stage,
            unstage,
            commit,
            fetch,
            pull,
            push,
            list_branches,
            compare_branch,
            switch_branch,
            create_branch,
            merge,
            rebase,
            resume,
            edited_conflicts,
            resolve,
            list_stashes,
            stash_files,
            stash,
            unstash,
            drop_stash,
            set_key,
            clone_repo,
        ])
        .run(tauri::generate_context!())
        .expect("error while running SourceDock");
}

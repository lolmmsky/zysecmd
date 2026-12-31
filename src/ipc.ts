import { Channel, invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';

export interface ShellProfile {
  name: string;
  command: string;
  args: string[];
  shell_integration: boolean;
}

export interface SpawnResult {
  paneId: string;
  warning: string | null;
}

export interface PromptReadyEvent {
  paneId: string;
}

export interface CommandStartEvent {
  paneId: string;
  seq: number;
  command: string | null;
  startedAt: number;
}

export interface CommandEndEvent {
  paneId: string;
  seq: number;
  exitCode: number | null;
  durationMs: number | null;
  command: string | null;
}

export interface CwdEvent {
  paneId: string;
  cwd: string;
}

export interface PtyExitEvent {
  paneId: string;
  exitCode: number | null;
}

export interface HistoryHit {
  command: string;
  runCount: number;
  failCount: number;
  lastUsed: number;
  lastCwd: string | null;
  score: number;
}

export interface DirHit {
  path: string;
  visitCount: number;
  lastVisit: number;
  score: number;
}

export interface Favorite {
  id: number | null;
  name: string;
  template: string;
  description: string | null;
  tags: string | null;
  shell: string | null;
  sortOrder: number;
}

export interface DirFavorite {
  id: number | null;
  name: string;
  path: string;
  sortOrder: number;
  createdAt: number;
}

export interface LayoutSummary {
  name: string;
  updatedAt: number;
}

export type RestoreSessionMode = 'always' | 'ask' | 'never';
export type CursorStyle = 'block' | 'bar' | 'underline';

export interface GeneralConfig {
  default_profile: string;
  restore_session: RestoreSessionMode;
  confirm_close_running: boolean;
  notify_after_secs: number;
  show_status_bar: boolean;
  minimize_to_tray: boolean;
  global_hotkey: string;
}

export interface AppearanceConfig {
  theme: string;
  font_family: string;
  font_size: number;
  line_height: number;
  opacity: number;
  cursor: CursorStyle;
}

export interface HistoryConfig {
  capture_from_shell: boolean;
  ignore_leading_space: boolean;
  ignore_patterns: string[];
  retention_days: number;
  ctrl_r_takeover: boolean;
}

export interface CustomTheme {
  name: string;
  background: string;
  foreground: string;
  cursor: string;
  selection_background?: string | null;
  black: string;
  red: string;
  green: string;
  yellow: string;
  blue: string;
  magenta: string;
  cyan: string;
  white: string;
  bright_black: string;
  bright_red: string;
  bright_green: string;
  bright_yellow: string;
  bright_blue: string;
  bright_magenta: string;
  bright_cyan: string;
  bright_white: string;
}

export interface AppConfig {
  general: GeneralConfig;
  appearance: AppearanceConfig;
  history: HistoryConfig;
  profiles: ShellProfile[];
  keybindings: Record<string, string>;
  custom_themes: Record<string, CustomTheme>;
}

export interface WindowBootstrap {
  layoutName: string | null;
  initialState: string | null;
  initialCwd: string | null;
}

export interface AppBootstrapPayload {
  config: AppConfig;
  profiles: ShellProfile[];
  bootstrap: WindowBootstrap | null;
  layoutJson: string | null;
  startHidden?: boolean;
  dirFavorites?: DirFavorite[];
  isPrimary?: boolean;
  pendingCwds?: string[];
}

export interface PrimaryChangedEvent {
  isPrimary: boolean;
}

export interface OpenCwdEvent {
  cwd: string;
}

export interface WindowShownEvent {
  suppressDefaultTab: boolean;
}

export interface ContextMenuStatus {
  supported: boolean;
  registered: boolean;
  exePath: string;
}

export interface AutostartStatus {
  supported: boolean;
  enabled: boolean;
  platform: string;
  location: string;
  exePath: string;
}

export interface DriveEntry {
  path: string;
  label: string;
}

export interface DirEntryInfo {
  name: string;
  path: string;
  isHidden: boolean;
}

export interface DirListing {
  currentPath: string;
  parentPath: string | null;
  drives: DriveEntry[];
  homeDir: string | null;
  entries: DirEntryInfo[];
  truncated: boolean;
}

export interface GitInfo {
  branch: string;
  dirty: boolean;
  detached: boolean;
}

export interface DroppedPathInfo {
  path: string;
  isDir: boolean;
}

export interface SshHost {
  id: number | null;
  name: string;
  host: string;
  port: number;
  user: string | null;
  identityFile: string | null;
  proxyJump: string | null;
  extraArgs: string | null;
  groupName: string | null;
  tags: string | null;
  notes: string | null;
  lastConnectedAt: number | null;
  sortOrder: number;
  hasPassword?: boolean;
}

export interface SshKeyUploadResult {
  status: 'saved' | 'exists';
  path: string;
  fileName: string;
  suggestedName: string | null;
  permissionWarning: string | null;
}

export interface SshConfigEntry {
  alias: string;
  hostName: string | null;
  user: string | null;
  port: number | null;
  identityFile: string | null;
  proxyJump: string | null;
  sourceFile: string;
}

export type SshConnectTarget =
  | { kind: 'saved'; id: number }
  | { kind: 'configAlias'; alias: string }
  | { kind: 'quick'; host: string; port: number | null; user: string | null };

export interface SshOverview {
  saved: SshHost[];
  configHosts: SshConfigEntry[];
  sshKeys: string[];
  sshAvailable: boolean;
  sshPath: string | null;
  configPath: string | null;
}

export type BackupImportMode = 'merge' | 'replace';

export interface BackupImportReport {
  configApplied: boolean;
  favoritesCount: number;
  dirFavoritesCount: number;
  layoutsCount: number;
  sshHostsCount: number;
  hotkeyWarning: string | null;
}

function toUint8Array(payload: ArrayBuffer | ArrayBufferView | number[]): Uint8Array {
  if (payload instanceof ArrayBuffer) {
    return new Uint8Array(payload);
  }
  if (ArrayBuffer.isView(payload)) {
    return new Uint8Array(payload.buffer, payload.byteOffset, payload.byteLength);
  }
  return Uint8Array.from(payload);
}

export async function ptySpawn(
  profile: string,
  cwd: string | null,
  cols: number,
  rows: number,
  onChunk: (bytes: Uint8Array) => void,
  paneId: string | null = null,
): Promise<SpawnResult> {
  const onData = new Channel<ArrayBuffer | ArrayBufferView | number[]>();
  onData.onmessage = (payload) => {
    onChunk(toUint8Array(payload));
  };

  return invoke<SpawnResult>('pty_spawn', {
    profile,
    cwd,
    cols,
    rows,
    paneId,
    onData,
  });
}

export async function ptyWrite(paneId: string, data: string): Promise<void> {
  return invoke<void>('pty_write', { paneId, data });
}

export async function ptyResize(paneId: string, cols: number, rows: number): Promise<void> {
  return invoke<void>('pty_resize', { paneId, cols, rows });
}

export async function ptyKill(paneId: string): Promise<void> {
  return invoke<void>('pty_kill', { paneId });
}

export async function ptyHasChildProcess(paneId: string): Promise<boolean> {
  return invoke<boolean>('pty_has_child_process', { paneId });
}

export async function profilesList(): Promise<ShellProfile[]> {
  return invoke<ShellProfile[]>('profiles_list');
}

export async function windowNew(opts?: {
  layoutName?: string;
  initialState?: string;
  initialCwd?: string;
}): Promise<void> {
  return invoke<void>('window_new', {
    layoutName: opts?.layoutName ?? null,
    initialState: opts?.initialState ?? null,
    initialCwd: opts?.initialCwd ?? null,
  });
}

export async function historyRecordBestEffort(params: {
  command: string;
  cwd: string | null;
  shell: string;
}): Promise<void> {
  return invoke<void>('history_record_best_effort', {
    command: params.command,
    cwd: params.cwd,
    shell: params.shell,
  });
}

export async function historySearch(params: {
  query: string;
  cwd: string | null;
  limit: number;
}): Promise<HistoryHit[]> {
  return invoke<HistoryHit[]>('history_search', {
    query: params.query,
    cwd: params.cwd,
    limit: params.limit,
  });
}

export async function historyDelete(command: string): Promise<void> {
  return invoke<void>('history_delete', { command });
}

export async function historyClear(): Promise<void> {
  return invoke<void>('history_clear');
}

export async function dirsSearch(params: {
  query: string;
  limit: number;
}): Promise<DirHit[]> {
  return invoke<DirHit[]>('dirs_search', {
    query: params.query,
    limit: params.limit,
  });
}

export async function favoritesList(): Promise<Favorite[]> {
  return invoke<Favorite[]>('favorites_list');
}

export async function favoritesUpsert(item: Favorite): Promise<Favorite> {
  return invoke<Favorite>('favorites_upsert', { item });
}

export async function favoritesDelete(id: number): Promise<void> {
  return invoke<void>('favorites_delete', { id });
}

export async function dirFavoritesList(): Promise<DirFavorite[]> {
  return invoke<DirFavorite[]>('dir_favorites_list');
}

export async function dirFavoritesUpsert(item: DirFavorite): Promise<DirFavorite> {
  return invoke<DirFavorite>('dir_favorites_upsert', { item });
}

export async function dirFavoritesToggle(
  path: string,
  name: string | null = null,
): Promise<DirFavorite | null> {
  return invoke<DirFavorite | null>('dir_favorites_toggle', { path, name });
}

export async function dirFavoritesDelete(id: number): Promise<void> {
  return invoke<void>('dir_favorites_delete', { id });
}

export async function layoutSave(name: string, json: string): Promise<void> {
  return invoke<void>('layout_save', { name, json });
}

export async function layoutLoad(name: string): Promise<string | null> {
  return invoke<string | null>('layout_load', { name });
}

export async function layoutList(): Promise<LayoutSummary[]> {
  return invoke<LayoutSummary[]>('layout_list');
}

export async function layoutDelete(name: string): Promise<void> {
  return invoke<void>('layout_delete', { name });
}

export async function configGet(): Promise<AppConfig> {
  return invoke<AppConfig>('config_get');
}

export async function configUpdate(config: AppConfig): Promise<AppConfig> {
  return invoke<AppConfig>('config_update', { config });
}

export async function configOpenFile(): Promise<void> {
  return invoke<void>('config_open_file');
}

export async function openExternal(target: string): Promise<void> {
  return invoke<void>('open_external', { target });
}

export async function windowTakeBootstrap(): Promise<WindowBootstrap | null> {
  return invoke<WindowBootstrap | null>('window_take_bootstrap');
}

export async function appBootstrap(): Promise<AppBootstrapPayload> {
  return invoke<AppBootstrapPayload>('app_bootstrap');
}

export async function windowHideToTray(): Promise<void> {
  return invoke<void>('window_hide_to_tray');
}

export async function appQuitNow(): Promise<void> {
  return invoke<void>('app_quit_now');
}

export async function contextMenuStatus(): Promise<ContextMenuStatus> {
  return invoke<ContextMenuStatus>('context_menu_status');
}

export async function contextMenuSet(enabled: boolean): Promise<ContextMenuStatus> {
  return invoke<ContextMenuStatus>('context_menu_set', { enabled });
}

export async function autostartStatus(): Promise<AutostartStatus> {
  return invoke<AutostartStatus>('autostart_status');
}

export async function autostartSet(enabled: boolean): Promise<AutostartStatus> {
  return invoke<AutostartStatus>('autostart_set', { enabled });
}

export async function fsListDir(
  path: string | null = null,
  showHidden = false,
): Promise<DirListing> {
  return invoke<DirListing>('fs_list_dir', { path, showHidden });
}

export async function fsResolveDir(
  path: string,
  baseCwd: string | null = null,
): Promise<string> {
  return invoke<string>('fs_resolve_dir', { path, baseCwd });
}

export async function fsInspectPaths(paths: string[]): Promise<DroppedPathInfo[]> {
  return invoke<DroppedPathInfo[]>('fs_inspect_paths', { paths });
}

export async function gitInfo(cwd: string): Promise<GitInfo | null> {
  return invoke<GitInfo | null>('git_info', { cwd });
}

export async function clinkStatus(): Promise<boolean> {
  return invoke<boolean>('clink_status');
}

export async function sshListAll(): Promise<SshOverview> {
  return invoke<SshOverview>('ssh_list_all');
}

export async function sshListKeys(): Promise<string[]> {
  return invoke<string[]>('ssh_list_keys');
}

export async function sshUploadKey(
  fileName: string,
  content: string,
  overwrite = false,
): Promise<SshKeyUploadResult> {
  return invoke<SshKeyUploadResult>('ssh_upload_key', { fileName, content, overwrite });
}

export async function sshHostUpsert(
  item: SshHost,
  opts?: { password?: string | null; clearPassword?: boolean },
): Promise<SshHost> {
  return invoke<SshHost>('ssh_host_upsert', {
    item,
    password: opts?.password ?? null,
    clearPassword: opts?.clearPassword ?? false,
  });
}

export async function sshHostDelete(id: number): Promise<void> {
  return invoke<void>('ssh_host_delete', { id });
}

export async function ptySpawnSsh(
  target: SshConnectTarget,
  cols: number,
  rows: number,
  onChunk: (bytes: Uint8Array) => void,
  paneId: string | null = null,
): Promise<SpawnResult> {
  const onData = new Channel<ArrayBuffer | ArrayBufferView | number[]>();
  onData.onmessage = (payload) => {
    onChunk(toUint8Array(payload));
  };

  return invoke<SpawnResult>('pty_spawn_ssh', {
    target,
    cols,
    rows,
    paneId,
    onData,
  });
}

export function onSshHostsChanged(handler: (items: SshHost[]) => void): Promise<UnlistenFn> {
  return listen<SshHost[]>('ssh-hosts://changed', (e) => handler(e.payload));
}

export async function backupExport(): Promise<string> {
  return invoke<string>('backup_export');
}

export async function backupImport(
  json: string,
  mode: BackupImportMode,
): Promise<BackupImportReport> {
  return invoke<BackupImportReport>('backup_import', { json, mode });
}

export function onPromptReady(handler: (event: PromptReadyEvent) => void): Promise<UnlistenFn> {
  return listen<PromptReadyEvent>('shell://prompt-ready', (e) => handler(e.payload));
}

export function onCommandStart(handler: (event: CommandStartEvent) => void): Promise<UnlistenFn> {
  return listen<CommandStartEvent>('shell://command-start', (e) => handler(e.payload));
}

export function onCommandEnd(handler: (event: CommandEndEvent) => void): Promise<UnlistenFn> {
  return listen<CommandEndEvent>('shell://command-end', (e) => handler(e.payload));
}

export function onCwd(handler: (event: CwdEvent) => void): Promise<UnlistenFn> {
  return listen<CwdEvent>('shell://cwd', (e) => handler(e.payload));
}

export function onPtyExit(handler: (event: PtyExitEvent) => void): Promise<UnlistenFn> {
  return listen<PtyExitEvent>('pty://exit', (e) => handler(e.payload));
}

export function onConfigChanged(handler: (config: AppConfig) => void): Promise<UnlistenFn> {
  return listen<AppConfig>('config://changed', (e) => handler(e.payload));
}

export function onDirFavoritesChanged(
  handler: (items: DirFavorite[]) => void,
): Promise<UnlistenFn> {
  return listen<DirFavorite[]>('dir-favorites://changed', (e) => handler(e.payload));
}

export function onWindowHidden(handler: () => void): Promise<UnlistenFn> {
  return listen<void>('app://window-hidden', () => handler());
}

export function onWindowShown(
  handler: (event: WindowShownEvent) => void,
): Promise<UnlistenFn> {
  return listen<WindowShownEvent>('app://window-shown', (e) => handler(e.payload));
}

export function onOpenCwd(handler: (event: OpenCwdEvent) => void): Promise<UnlistenFn> {
  return listen<OpenCwdEvent>('app://open-cwd', (e) => handler(e.payload));
}

export function onQuitRequested(handler: () => void): Promise<UnlistenFn> {
  return listen<void>('app://quit-requested', () => handler());
}

export function onPrimaryChanged(
  handler: (event: PrimaryChangedEvent) => void,
): Promise<UnlistenFn> {
  return listen<PrimaryChangedEvent>('app://primary-changed', (e) => handler(e.payload));
}

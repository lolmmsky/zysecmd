import '@xterm/xterm/css/xterm.css';
import { FitAddon } from '@xterm/addon-fit';
import { SearchAddon, type ISearchOptions } from '@xterm/addon-search';
import { Unicode11Addon } from '@xterm/addon-unicode11';
import { WebLinksAddon } from '@xterm/addon-web-links';
import { WebglAddon } from '@xterm/addon-webgl';
import { Terminal, type IDecoration, type IDisposable, type IMarker } from '@xterm/xterm';
import type { UnlistenFn } from '@tauri-apps/api/event';
import {
  historyRecordBestEffort,
  onCommandEnd,
  onCommandStart,
  onCwd,
  onPtyExit,
  openExternal,
  ptyKill,
  ptyResize,
  ptySpawn,
  ptySpawnSsh,
  ptyWrite,
  type CursorStyle,
  type SshConnectTarget,
} from '../ipc';
import { BUILTIN_THEMES, type TerminalTheme } from '../settings/themes';
import { BlockMetaCoordinator, type CommandEndMeta } from './blockMeta';
import { BlockTracker, formatDuration, type BlockRecord } from './blocks';
import { CmdLineCapture, extractPastedCmdLines } from './cmdCapture';

const RESIZE_DEBOUNCE_MS = 50;
const MAX_PTY_DIM = 32767;
const MAX_RETAINED_BLOCKS = 500;
const MAX_INPUT_CHUNK_CHARS = 65_536;
const BLOCK_COLOR_NORMAL = 'rgba(45, 212, 191, 0.45)';
const BLOCK_COLOR_FAILED = '#EF4444';

let fallbackPaneSeq = 0;

function generatePaneId(): string {
  if (typeof globalThis.crypto?.randomUUID === 'function') {
    return globalThis.crypto.randomUUID();
  }
  fallbackPaneSeq += 1;
  return `pane-${Date.now().toString(36)}-${fallbackPaneSeq}`;
}

interface BlockBadgeSpec {
  text: string;
  color: string;
}

interface BlockVisual {
  marker?: IMarker;
  endMarker?: IMarker;
  decoration?: IDecoration;
  renderDisposable?: IDisposable;
  badgeDecoration?: IDecoration;
  badgeRenderDisposable?: IDisposable;
  badgeEl?: HTMLSpanElement;
  failed: boolean;
  badge: BlockBadgeSpec | null;
}

function parseOsc133ExitCode(data: string): number | null {
  if (!data.startsWith('D;')) return null;
  const raw = data.slice(2).split(';')[0].trim();
  if (!raw || !/^-?\d+$/.test(raw)) return null;
  const parsed = Number.parseInt(raw, 10);
  return Number.isSafeInteger(parsed) ? parsed : null;
}

function formatBlockBadge(
  exitCode: number | null,
  durationMs: number | null,
): BlockBadgeSpec | null {
  const duration = formatDuration(durationMs);
  if (exitCode === 0) {
    return {
      text: duration ? `✓ ${duration}` : '✓',
      color: 'rgba(45, 212, 191, 0.8)',
    };
  }
  if (exitCode !== null) {
    return {
      text: duration ? `✗ ${exitCode} · ${duration}` : `✗ ${exitCode}`,
      color: BLOCK_COLOR_FAILED,
    };
  }
  if (duration) {
    return {
      text: duration,
      color: '#94A3B8',
    };
  }
  return null;
}

export interface CommandFinishedInfo {
  exitCode: number | null;
  durationMs: number | null;
  command: string | null;
}

function clampCols(cols: number): number {
  return Math.min(MAX_PTY_DIM, Math.max(2, cols));
}

function clampRows(rows: number): number {
  return Math.min(MAX_PTY_DIM, Math.max(1, rows));
}

export interface AppearanceOptions {
  theme: TerminalTheme;
  fontFamily: string;
  fontSize: number;
  lineHeight: number;
  cursorStyle: CursorStyle;
}

export interface TerminalPaneOptions {
  profile: string;
  isCmdShell?: boolean;
  sshTarget?: SshConnectTarget;
  cwd?: string | null;
  hostEl?: HTMLElement;
  autoFocus?: boolean;
  appearance?: AppearanceOptions;
  onWarning?: (warning: string) => void;
  onExit?: (exitCode: number | null) => void;
  onCwd?: (cwd: string) => void;
  onCommandFinished?: (info: CommandFinishedInfo) => void;
  shouldClaimKey?: (event: KeyboardEvent) => boolean;
}

function toXtermTheme(theme: TerminalTheme) {
  return {
    background: theme.background,
    foreground: theme.foreground,
    cursor: theme.cursor,
    cursorAccent: theme.background,
    selectionBackground: theme.selectionBackground,
    black: theme.black,
    red: theme.red,
    green: theme.green,
    yellow: theme.yellow,
    blue: theme.blue,
    magenta: theme.magenta,
    cyan: theme.cyan,
    white: theme.white,
    brightBlack: theme.brightBlack,
    brightRed: theme.brightRed,
    brightGreen: theme.brightGreen,
    brightYellow: theme.brightYellow,
    brightBlue: theme.brightBlue,
    brightMagenta: theme.brightMagenta,
    brightCyan: theme.brightCyan,
    brightWhite: theme.brightWhite,
  };
}

export class TerminalPane {
  readonly term: Terminal;
  readonly fitAddon: FitAddon;
  readonly searchAddon: SearchAddon;
  readonly hostEl: HTMLElement;

  private readonly options: TerminalPaneOptions;
  private readonly profileName: string;
  private readonly isCmdShell: boolean;
  private readonly cmdCapture: CmdLineCapture | null;
  private readonly blockTracker: BlockTracker;
  private readonly metaCoordinator: BlockMetaCoordinator;
  private readonly blockVisuals = new Map<number, BlockVisual>();
  private inputQueue: string[] = [];
  private flushingInput = false;
  private expectedPaneId: string | null = null;
  private exited = false;
  private webglAddon: WebglAddon | null = null;
  private webglFailed = false;
  private resizeObserver: ResizeObserver | null = null;
  private resizeTimer: ReturnType<typeof setTimeout> | null = null;
  private syncRaf: number | null = null;
  private dataDisposable: IDisposable | null = null;
  private scrollDisposable: IDisposable | null = null;
  private osc133Disposable: IDisposable | null = null;
  private osc6973Disposable: IDisposable | null = null;
  private clinkActive = false;
  private promptMarker: IMarker | null = null;
  private blockPromptMarker: IMarker | null = null;
  private unlistenExit: UnlistenFn | null = null;
  private unlistenCwd: UnlistenFn | null = null;
  private unlistenCommandStart: UnlistenFn | null = null;
  private unlistenCommandEnd: UnlistenFn | null = null;

  private writeQueue: Uint8Array[] = [];
  private writing = false;
  private paneId: string | null = null;
  private currentCwd: string | null;
  private lastCols = 0;
  private lastRows = 0;
  private lastViewportY = 0;
  private wasAtBottom = true;
  private needsScrollRestore = false;
  private active = true;
  private opened = false;
  private mountPromise: Promise<void> | null = null;
  private disposed = false;
  private blockBadgeBg = BUILTIN_THEMES['zyse-dark'].background;
  private blockFontFamily = 'Cascadia Mono, Sarasa Mono SC, Consolas, monospace';

  constructor(options: TerminalPaneOptions) {
    this.options = options;
    this.profileName = options.profile;
    this.isCmdShell = options.isCmdShell ?? false;
    this.cmdCapture = this.isCmdShell ? new CmdLineCapture() : null;
    this.metaCoordinator = new BlockMetaCoordinator(MAX_RETAINED_BLOCKS, (block, meta) => {
      this.applyCommandEndMeta(block, meta);
    });
    this.blockTracker = new BlockTracker(
      MAX_RETAINED_BLOCKS,
      (dropped) => {
        const droppedIds = new Set(dropped.map((b) => b.id));
        this.metaCoordinator.onBlockPruned(droppedIds);
        for (const block of dropped) {
          this.disposeBlockVisual(block.id);
        }
      },
      (closed) => {
        this.metaCoordinator.onBlockAutoClosed(closed);
        this.disposeBlockVisual(closed.id);
      },
    );
    this.currentCwd = options.cwd ?? null;
    if (options.hostEl) {
      this.hostEl = options.hostEl;
    } else {
      const el = document.createElement('div');
      el.className = 'terminal-pane-host';
      el.style.width = '100%';
      el.style.height = '100%';
      el.style.minWidth = '0';
      el.style.minHeight = '0';
      this.hostEl = el;
    }

    const initialTheme = options.appearance?.theme ?? BUILTIN_THEMES['zyse-dark'];
    const initialFontFamily =
      options.appearance?.fontFamily ?? 'Cascadia Mono, Sarasa Mono SC, Consolas, monospace';
    this.blockBadgeBg = initialTheme.background;
    this.blockFontFamily = initialFontFamily;

    this.term = new Terminal({
      allowProposedApi: true,
      scrollback: 10000,
      cursorStyle: options.appearance?.cursorStyle ?? 'bar',
      cursorBlink: true,
      fontFamily: initialFontFamily,
      fontSize: options.appearance?.fontSize ?? 14,
      lineHeight: options.appearance?.lineHeight ?? 1.2,
      theme: toXtermTheme(initialTheme),
    });

    this.fitAddon = new FitAddon();
    const unicode11Addon = new Unicode11Addon();
    const webLinksAddon = new WebLinksAddon((event, uri) => {
      if (this.disposed || !event.ctrlKey) return;
      void openExternal(uri).catch((err) => {
        console.warn('Blocked or failed external link:', uri, err);
      });
    });
    this.searchAddon = new SearchAddon();

    this.term.loadAddon(this.fitAddon);
    this.term.loadAddon(unicode11Addon);
    this.term.unicode.activeVersion = '11';
    this.term.loadAddon(webLinksAddon);
    this.term.loadAddon(this.searchAddon);

    this.term.attachCustomKeyEventHandler((event) => {
      if (event.type === 'keydown' && this.options.shouldClaimKey?.(event)) {
        return false;
      }
      return true;
    });
  }

  isMounted(): boolean {
    return this.mountPromise !== null;
  }

  async mount(container?: HTMLElement): Promise<void> {
    if (this.disposed) return;

    if (container && this.hostEl.parentElement !== container) {
      container.appendChild(this.hostEl);
    }

    if (this.mountPromise) {
      return this.mountPromise;
    }

    this.mountPromise = this.doMount();
    return this.mountPromise;
  }

  private async doMount(): Promise<void> {
    try {
      this.term.open(this.hostEl);
      this.opened = true;
      if (this.active && this.hasVisibleSize()) {
        this.loadWebglAddon();
      }

      if (this.hasVisibleSize()) {
        try {
          this.fitAddon.fit();
        } catch {
          // Container may briefly fail to measure before layout completes.
        }
      }

      const initialCols = clampCols(this.term.cols);
      const initialRows = clampRows(this.term.rows);

      this.osc6973Disposable = this.term.parser.registerOscHandler(6973, (data) => {
        if (this.disposed) return true;
        if (this.isCmdShell && data === 'clink;1') {
          if (!this.clinkActive && (this.blockTracker.getActive() || this.metaCoordinator.hasActiveSkippedCommand())) {
            this.finishBlockSync(null);
          }
          this.clinkActive = true;
          this.cmdCapture?.onOutputClearedOrCommandStart();
          this.clearPromptMarker();
        } else if (this.isCmdShell && data.startsWith('cmd;')) {
          this.clinkActive = true;
          this.cmdCapture?.onOutputClearedOrCommandStart();
          this.clearPromptMarker();
        }
        return true;
      });

      this.osc133Disposable = this.term.parser.registerOscHandler(133, (data) => {
        if (this.disposed) return true;
        const syntheticCmd = this.isCmdShell && !this.clinkActive;
        if (data === 'A' || data.startsWith('A;')) {
          if (syntheticCmd && (this.blockTracker.getActive() || this.metaCoordinator.hasActiveSkippedCommand())) {
            this.finishBlockSync(null);
          }
          this.clearBlockPromptMarker();
          if (this.cmdCapture && !this.clinkActive) {
            this.cmdCapture.onOutputClearedOrCommandStart();
            this.clearPromptMarker();
          }
        } else if (data === 'B' || data.startsWith('B;')) {
          this.captureBlockPromptMarker();
          if (this.cmdCapture && !this.clinkActive) {
            this.capturePromptReadyCursor();
          }
        } else if (data === 'C' || data.startsWith('C;')) {
          if (this.cmdCapture) {
            this.cmdCapture.onOutputClearedOrCommandStart();
            this.clearPromptMarker();
          }
          if (this.isCmdShell && (this.blockTracker.getActive() || this.metaCoordinator.hasActiveSkippedCommand())) {
            // Mirrors backend suppressing duplicate CommandStart on synthetic->Clink transition.
            return true;
          }
          if (!syntheticCmd) {
            if (this.blockTracker.getActive() || this.metaCoordinator.hasActiveSkippedCommand()) {
              this.finishBlockSync(null);
            }
            this.startNonCmdBlockSync();
          }
        } else if (data === 'D' || data.startsWith('D;')) {
          if (!syntheticCmd) {
            this.finishBlockSync(parseOsc133ExitCode(data));
          }
        }
        return true;
      });

      this.dataDisposable = this.term.onData((data) => {
        if (!this.paneId || this.exited || this.disposed) return;

        if (this.cmdCapture && !this.clinkActive) {
          if (data.includes('\x03')) {
            this.cmdCapture.onOutputClearedOrCommandStart();
            this.clearPromptMarker();
          } else if ((data.includes('\r') || data.includes('\n')) && this.cmdCapture.isReady()) {
            const lineY = this.promptMarker ? this.promptMarker.line : undefined;
            const pasted = extractPastedCmdLines(data);
            const bufferCmd =
              this.cmdCapture.getPromptCols() > 0 &&
              this.term.cols !== this.cmdCapture.getPromptCols()
                ? this.cmdCapture.extractCommandAfterPromptPrefix(
                    (y) => this.readFullLogicalLineFromStart(y),
                    lineY,
                  )
                : this.cmdCapture.extractCommandFromColumn(
                    (y, colX) => this.readLogicalLineFromColumn(y, colX),
                    lineY,
                  );
            this.clearPromptMarker();
            this.startCmdBlockFromPrompt();
            const firstCombined =
              bufferCmd !== null
                ? bufferCmd
                : pasted.firstLine.trim().length > 0 &&
                    !pasted.firstLine.includes('\x1b')
                  ? pasted.firstLine.trimEnd()
                  : null;
            const toRecord = [
              ...(firstCombined !== null ? [firstCombined] : []),
              ...pasted.extraLines,
            ];
            for (const cmd of toRecord) {
              void historyRecordBestEffort({
                command: cmd,
                cwd: this.currentCwd,
                shell: this.profileName,
              }).catch(() => {});
            }
          }
        }

        this.enqueuePtyWrite(data);
      });

      this.scrollDisposable = this.term.onScroll((viewportY) => {
        if (!this.disposed && this.hostEl.isConnected && !this.needsScrollRestore) {
          this.lastViewportY = viewportY;
          this.wasAtBottom = viewportY >= this.term.buffer.active.baseY;
        }
      });

      this.resizeObserver = new ResizeObserver(() => {
        this.scheduleResize();
      });
      this.resizeObserver.observe(this.hostEl);

      const expectedPaneId = generatePaneId();
      this.expectedPaneId = expectedPaneId;
      this.exited = false;

      const unlistenExit = await onPtyExit((event) => {
        if (!this.disposed && event.paneId === this.expectedPaneId) {
          this.exited = true;
          this.paneId = null;
          this.clearInputQueue();
          this.options.onExit?.(event.exitCode);
        }
      });
      if (this.disposed) {
        unlistenExit();
        return;
      }
      this.unlistenExit = unlistenExit;

      const unlistenCwd = await onCwd((event) => {
        if (!this.disposed && event.paneId === this.expectedPaneId) {
          this.currentCwd = event.cwd;
          this.options.onCwd?.(event.cwd);
        }
      });
      if (this.disposed) {
        unlistenCwd();
        return;
      }
      this.unlistenCwd = unlistenCwd;

      const unlistenCommandStart = await onCommandStart((event) => {
        if (this.disposed || event.paneId !== this.expectedPaneId) return;
        this.metaCoordinator.onCommandStartEvent(event.seq, event.command);
      });
      if (this.disposed) {
        unlistenCommandStart();
        return;
      }
      this.unlistenCommandStart = unlistenCommandStart;

      const unlistenCommandEnd = await onCommandEnd((event) => {
        if (this.disposed || event.paneId !== this.expectedPaneId) return;
        this.metaCoordinator.onCommandEndEvent(event.seq, {
          exitCode: event.exitCode,
          durationMs: event.durationMs,
          command: event.command,
        });
      });
      if (this.disposed) {
        unlistenCommandEnd();
        return;
      }
      this.unlistenCommandEnd = unlistenCommandEnd;

      const result = this.options.sshTarget
        ? await ptySpawnSsh(
            this.options.sshTarget,
            initialCols,
            initialRows,
            (bytes) => this.enqueueWrite(bytes),
            expectedPaneId,
          )
        : await ptySpawn(
            this.options.profile,
            this.options.cwd ?? null,
            initialCols,
            initialRows,
            (bytes) => this.enqueueWrite(bytes),
            expectedPaneId,
          );

      if (this.disposed) {
        void ptyKill(result.paneId).catch(() => {});
        return;
      }

      if (!this.exited) {
        this.paneId = result.paneId;
        this.lastCols = initialCols;
        this.lastRows = initialRows;
        // Catch any container resize that completed while ptySpawn was in flight.
        this.syncSize();
      }

      if (result.warning) {
        this.options.onWarning?.(result.warning);
      }

      if (this.active && (this.options.autoFocus ?? true)) {
        this.term.focus();
      }
    } catch (err) {
      this.dispose();
      throw err;
    }
  }

  setActive(active: boolean): void {
    if (this.disposed) return;
    const changed = this.active !== active;
    this.active = active;

    if (!active) {
      if (this.opened && !this.needsScrollRestore) {
        this.recordScrollState();
        this.needsScrollRestore = true;
      }
      this.disposeWebglAddon();
      return;
    }

    if (changed || (this.opened && !this.webglAddon)) {
      this.scheduleSyncAndWebgl();
    }
  }

  notifyDetached(): void {
    if (this.disposed || !this.opened) return;
    if (!this.needsScrollRestore && this.hasVisibleSize()) {
      this.recordScrollState();
    }
    this.needsScrollRestore = true;
  }

  notifyAttached(): void {
    if (this.disposed) return;
    this.scheduleSyncAndWebgl();
  }

  focus(): void {
    if (!this.disposed) {
      this.term.focus();
    }
  }

  hasSelection(): boolean {
    return !this.disposed && this.term.hasSelection();
  }

  getSelection(): string {
    return this.disposed ? '' : this.term.getSelection();
  }

  paste(text: string): void {
    if (!this.disposed && text.length > 0) {
      this.term.paste(text);
    }
  }

  findNext(query: string, opts?: ISearchOptions): boolean {
    if (this.disposed || !query) return false;
    return this.searchAddon.findNext(query, opts);
  }

  findPrevious(query: string, opts?: ISearchOptions): boolean {
    if (this.disposed || !query) return false;
    return this.searchAddon.findPrevious(query, opts);
  }

  clearSearch(): void {
    if (!this.disposed) {
      this.searchAddon.clearDecorations();
    }
  }

  jumpPrevBlock(): boolean {
    if (this.disposed || this.term.buffer.active.type === 'alternate') return false;
    const target = this.blockTracker.jumpPrev(this.term.buffer.active.viewportY);
    if (target === null) return false;
    this.term.scrollToLine(Math.min(target, this.term.buffer.active.baseY));
    return true;
  }

  jumpNextBlock(): boolean {
    if (this.disposed || this.term.buffer.active.type === 'alternate') return false;
    const target = this.blockTracker.jumpNext(this.term.buffer.active.viewportY);
    if (target === null) return false;
    this.term.scrollToLine(Math.min(target, this.term.buffer.active.baseY));
    return true;
  }

  getLastBlockOutput(): string | null {
    if (this.disposed || this.term.buffer.active.type === 'alternate') return null;
    const block = this.blockTracker.getLastCompleted();
    if (!block) return null;
    const range = this.blockTracker.getOutputRange(block);
    if (!range) return '';
    const buf = this.term.buffer.active;
    const logicalLines: string[] = [];
    let currentParts: string[] = [];
    for (let y = range.start; y < range.end; y += 1) {
      const line = buf.getLine(y);
      if (!line) {
        if (currentParts.length > 0) {
          logicalLines.push(currentParts.join(''));
          currentParts = [];
        }
        logicalLines.push('');
        continue;
      }
      const next = y + 1 < range.end ? buf.getLine(y + 1) : undefined;
      const continues = Boolean(next?.isWrapped);
      currentParts.push(line.translateToString(!continues));
      if (!continues) {
        logicalLines.push(currentParts.join(''));
        currentParts = [];
      }
    }
    if (currentParts.length > 0) {
      logicalLines.push(currentParts.join(''));
    }
    if (block.endCol && block.endCol > 0 && range.end >= range.start) {
      const endLine = buf.getLine(range.end);
      if (endLine) {
        const partial = endLine.translateToString(true, 0, block.endCol);
        if (partial.length > 0) {
          if (endLine.isWrapped && logicalLines.length > 0) {
            logicalLines[logicalLines.length - 1] += partial;
          } else {
            logicalLines.push(partial);
          }
        }
      }
    }
    let endIdx = logicalLines.length;
    while (endIdx > 0 && logicalLines[endIdx - 1].trim().length === 0) {
      endIdx -= 1;
    }
    return logicalLines.slice(0, endIdx).join('\n');
  }

  getPaneId(): string | null {
    return this.paneId;
  }

  getCwd(): string | null {
    return this.currentCwd;
  }

  getProfileName(): string {
    return this.profileName;
  }

  isCmd(): boolean {
    return this.isCmdShell;
  }

  usesSyntheticCmdHistory(): boolean {
    return this.isCmdShell && !this.clinkActive;
  }

  applyAppearance(opts: AppearanceOptions): void {
    if (this.disposed) return;
    this.term.options.theme = toXtermTheme(opts.theme);
    this.term.options.fontFamily = opts.fontFamily;
    this.term.options.fontSize = opts.fontSize;
    this.term.options.lineHeight = opts.lineHeight;
    this.term.options.cursorStyle = opts.cursorStyle;
    this.blockBadgeBg = opts.theme.background;
    this.blockFontFamily = opts.fontFamily;
    for (const visual of this.blockVisuals.values()) {
      if (visual.badgeEl) {
        visual.badgeEl.style.backgroundColor = this.blockBadgeBg;
        visual.badgeEl.style.fontFamily = this.blockFontFamily;
      }
    }
    this.syncSize();
    if (this.opened && this.term.rows > 0) {
      this.term.refresh(0, Math.max(0, this.term.rows - 1));
    }
  }

  sendInput(text: string): boolean {
    if (this.disposed || !this.paneId || this.exited || text.length === 0) return false;
    if (this.cmdCapture && !this.clinkActive) {
      if (text.includes('\r') && this.cmdCapture.isReady()) {
        this.cmdCapture.onOutputClearedOrCommandStart();
        this.clearPromptMarker();
        this.startCmdBlockFromPrompt();
      } else if (text.includes('\x03')) {
        this.cmdCapture.onOutputClearedOrCommandStart();
        this.clearPromptMarker();
      }
    }
    this.enqueuePtyWrite(text);
    return true;
  }

  private clearInputQueue(): void {
    this.inputQueue.length = 0;
    this.flushingInput = false;
  }

  private enqueuePtyWrite(data: string): void {
    if (this.disposed || this.exited || !this.paneId || data.length === 0) return;
    for (let i = 0; i < data.length; i += MAX_INPUT_CHUNK_CHARS) {
      this.inputQueue.push(data.slice(i, i + MAX_INPUT_CHUNK_CHARS));
    }
    if (!this.flushingInput) {
      void this.flushInputQueue();
    }
  }

  private async flushInputQueue(): Promise<void> {
    if (this.flushingInput) return;
    this.flushingInput = true;
    try {
      while (this.inputQueue.length > 0 && !this.disposed && !this.exited && this.paneId) {
        const chunk = this.inputQueue.shift()!;
        const paneId = this.paneId;
        try {
          await ptyWrite(paneId, chunk);
        } catch (err) {
          console.error('Failed to write to PTY:', err);
          if (this.exited || this.disposed) {
            break;
          }
        }
      }
    } finally {
      this.flushingInput = false;
    }
  }

  syncSize(): void {
    if (this.disposed || !this.hasVisibleSize()) return;
    if (this.resizeTimer !== null) {
      clearTimeout(this.resizeTimer);
      this.resizeTimer = null;
    }
    try {
      this.fitAddon.fit();
    } catch {
      return;
    }

    if (this.active && this.hasVisibleSize()) {
      if (!this.webglAddon && !this.webglFailed) {
        this.loadWebglAddon();
      }
      if (this.needsScrollRestore) {
        const savedViewportY = this.lastViewportY;
        const savedAtBottom = this.wasAtBottom;
        if (savedAtBottom) {
          this.term.scrollToBottom();
        } else {
          this.term.scrollToLine(Math.min(savedViewportY, this.term.buffer.active.baseY));
        }
        this.needsScrollRestore = false;
        this.recordScrollState();
        if (this.term.rows > 0) {
          this.term.refresh(0, Math.max(0, this.term.rows - 1));
        }
      }
    }

    if (this.paneId === null) {
      return;
    }

    const cols = clampCols(this.term.cols);
    const rows = clampRows(this.term.rows);
    if (cols === this.lastCols && rows === this.lastRows) {
      return;
    }

    this.lastCols = cols;
    this.lastRows = rows;
    void ptyResize(this.paneId, cols, rows).catch((err) => {
      console.error('Failed to resize PTY:', err);
    });
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;

    if (this.resizeTimer !== null) {
      clearTimeout(this.resizeTimer);
      this.resizeTimer = null;
    }

    if (this.syncRaf !== null) {
      cancelAnimationFrame(this.syncRaf);
      this.syncRaf = null;
    }

    this.resizeObserver?.disconnect();
    this.resizeObserver = null;

    this.dataDisposable?.dispose();
    this.dataDisposable = null;

    this.scrollDisposable?.dispose();
    this.scrollDisposable = null;

    this.osc133Disposable?.dispose();
    this.osc133Disposable = null;

    this.osc6973Disposable?.dispose();
    this.osc6973Disposable = null;

    this.clearPromptMarker();
    this.clearBlockPromptMarker();

    this.metaCoordinator.reset();
    this.clearInputQueue();
    this.expectedPaneId = null;
    for (const blockId of Array.from(this.blockVisuals.keys())) {
      this.disposeBlockVisual(blockId);
    }

    this.unlistenExit?.();
    this.unlistenExit = null;

    this.unlistenCwd?.();
    this.unlistenCwd = null;

    this.unlistenCommandStart?.();
    this.unlistenCommandStart = null;

    this.unlistenCommandEnd?.();
    this.unlistenCommandEnd = null;

    this.writeQueue.length = 0;
    this.writing = false;

    const paneId = this.paneId;
    this.paneId = null;
    if (paneId) {
      void ptyKill(paneId).catch(() => {});
    }

    this.disposeWebglAddon();
    this.hostEl.remove();

    this.term.dispose();
  }

  private hasVisibleSize(): boolean {
    return (
      this.hostEl.isConnected &&
      this.hostEl.clientWidth > 0 &&
      this.hostEl.clientHeight > 0
    );
  }

  private disposeWebglAddon(): void {
    if (!this.webglAddon) return;
    const addon = this.webglAddon;
    this.webglAddon = null;
    try {
      addon.dispose();
    } catch {
      // Ignore disposal errors when switching tabs or tearing down.
    }
  }

  private loadWebglAddon(): boolean {
    if (this.disposed || !this.active || !this.opened || this.webglAddon || this.webglFailed) {
      return false;
    }
    let webgl: WebglAddon | null = null;
    try {
      webgl = new WebglAddon();
      const instance = webgl;
      instance.onContextLoss(() => {
        try {
          instance.dispose();
        } catch {
          // Ignore disposal errors after context loss.
        }
        if (this.webglAddon === instance) {
          this.webglAddon = null;
        }
      });
      this.term.loadAddon(instance);
      this.webglAddon = instance;
      return true;
    } catch {
      if (webgl) {
        try {
          webgl.dispose();
        } catch {
          // Ignore disposal errors if activation partially failed.
        }
      }
      this.webglAddon = null;
      this.webglFailed = true;
      return false;
    }
  }

  private recordScrollState(): void {
    const buf = this.term.buffer.active;
    if (this.hostEl.isConnected && this.hasVisibleSize()) {
      this.lastViewportY = buf.viewportY;
      this.wasAtBottom = buf.viewportY >= buf.baseY;
    }
  }

  private scheduleSyncAndWebgl(): void {
    if (this.disposed) return;
    if (this.syncRaf !== null) {
      cancelAnimationFrame(this.syncRaf);
    }
    this.syncRaf = requestAnimationFrame(() => {
      this.syncRaf = null;
      if (this.disposed || !this.active || !this.hasVisibleSize()) return;
      const shouldRestoreScroll = this.needsScrollRestore;
      const savedViewportY = this.lastViewportY;
      const savedAtBottom = this.wasAtBottom;

      this.loadWebglAddon();
      this.syncSize();
      if (this.term.rows > 0) {
        this.term.refresh(0, Math.max(0, this.term.rows - 1));
      }
      if (shouldRestoreScroll) {
        if (savedAtBottom) {
          this.term.scrollToBottom();
        } else {
          this.term.scrollToLine(Math.min(savedViewportY, this.term.buffer.active.baseY));
        }
        this.needsScrollRestore = false;
        this.recordScrollState();
      }
    });
  }

  private scheduleResize(): void {
    if (this.disposed) return;
    if (this.resizeTimer !== null) {
      clearTimeout(this.resizeTimer);
    }
    this.resizeTimer = setTimeout(() => {
      this.resizeTimer = null;
      this.syncSize();
    }, RESIZE_DEBOUNCE_MS);
  }

  private clearPromptMarker(): void {
    this.promptMarker?.dispose();
    this.promptMarker = null;
  }

  private clearBlockPromptMarker(): void {
    this.blockPromptMarker?.dispose();
    this.blockPromptMarker = null;
  }

  private captureBlockPromptMarker(): void {
    if (this.disposed) return;
    this.clearBlockPromptMarker();
    if (this.term.buffer.active.type === 'alternate') return;
    try {
      this.blockPromptMarker = this.term.registerMarker(0) ?? null;
    } catch {
      this.blockPromptMarker = null;
    }
  }

  private findOutputStartAfterLine(lineY: number): number {
    const buf = this.term.buffer.active;
    let y = lineY + 1;
    while (buf.getLine(y)?.isWrapped) {
      y += 1;
    }
    return y;
  }

  private startCmdBlockFromPrompt(): void {
    if (this.disposed) return;
    const buf = this.term.buffer.active;
    if (buf.type === 'alternate') {
      this.clearBlockPromptMarker();
      this.metaCoordinator.onSkippedCommandStarted();
      return;
    }
    const takenMarker = this.blockPromptMarker;
    this.blockPromptMarker = null;
    let marker: IMarker | undefined = takenMarker ?? undefined;
    if (!marker || marker.line < 0) {
      takenMarker?.dispose();
      try {
        marker = this.term.registerMarker(0);
      } catch {
        marker = undefined;
      }
    }
    const startLine = marker && marker.line >= 0 ? marker.line : buf.baseY + buf.cursorY;
    this.startBlockAt(startLine, this.findOutputStartAfterLine(startLine), marker);
  }

  private startNonCmdBlockSync(): void {
    if (this.disposed) return;
    const buf = this.term.buffer.active;
    if (buf.type === 'alternate') {
      this.clearBlockPromptMarker();
      this.metaCoordinator.onSkippedCommandStarted();
      return;
    }
    let marker: IMarker | undefined;
    try {
      marker = this.term.registerMarker(0);
    } catch {
      marker = undefined;
    }
    const startLine = marker && marker.line >= 0 ? marker.line : buf.baseY + buf.cursorY;
    const promptLine = this.blockPromptMarker?.line ?? -1;
    this.clearBlockPromptMarker();
    const afterPrompt = promptLine >= 0 ? this.findOutputStartAfterLine(promptLine) : startLine;
    const outputStartLine = promptLine >= 0 && startLine < afterPrompt ? afterPrompt : startLine;
    this.startBlockAt(startLine, outputStartLine, marker);
  }

  private startBlockAt(startLine: number, outputStartLine: number, marker?: IMarker): void {
    const record = this.blockTracker.startBlock(
      startLine,
      undefined,
      marker ? () => marker.line : undefined,
      outputStartLine,
    );
    this.attachBlockDecoration(record.id, marker);
    this.metaCoordinator.onBlockStarted(record);
  }

  private finishBlockSync(exitCode: number | null): void {
    if (this.disposed) return;
    if (!this.blockTracker.getActive()) {
      if (this.metaCoordinator.hasActiveSkippedCommand()) {
        this.metaCoordinator.onSkippedCommandFinished();
      }
      return;
    }
    const buf = this.term.buffer.active;
    let endMarker: IMarker | undefined;
    let endLine: number;
    let endCol: number;
    if (buf.type === 'alternate') {
      const normal = this.term.buffer.normal;
      endLine = normal.baseY + normal.cursorY;
      endCol = normal.cursorX;
      endMarker = undefined;
    } else {
      try {
        endMarker = this.term.registerMarker(0);
      } catch {
        endMarker = undefined;
      }
      endLine = endMarker && endMarker.line >= 0 ? endMarker.line : buf.baseY + buf.cursorY;
      endCol = buf.cursorX;
    }
    const finished = this.blockTracker.finishBlock(
      endLine,
      exitCode,
      null,
      undefined,
      endMarker ? () => endMarker.line : undefined,
      endCol,
    );
    if (!finished) {
      endMarker?.dispose();
      return;
    }
    const visual = this.blockVisuals.get(finished.id);
    if (visual) {
      visual.endMarker = endMarker;
      this.updateBlockVisual(finished);
    } else {
      endMarker?.dispose();
    }

    this.metaCoordinator.onBlockFinished(finished);
  }

  private applyCommandEndMeta(block: BlockRecord, meta: CommandEndMeta): void {
    if (block.exitCode === null && meta.exitCode !== null) {
      block.exitCode = meta.exitCode;
    }
    if (meta.durationMs !== null) {
      block.durationMs = meta.durationMs;
    }
    if (meta.command !== null && meta.command.length > 0) {
      block.command = meta.command;
    }
    this.updateBlockVisual(block);
    // Forward only the backend-redacted command so sensitive text never reaches OS notifications.
    this.options.onCommandFinished?.({
      exitCode: block.exitCode,
      durationMs: block.durationMs,
      command: meta.command,
    });
  }

  private attachBlockDecoration(blockId: number, marker?: IMarker): void {
    const visual: BlockVisual = {
      marker,
      failed: false,
      badge: null,
    };
    if (marker && marker.line >= 0) {
      try {
        const decoration = this.term.registerDecoration({
          marker,
          width: 1,
          layer: 'bottom',
        });
        if (decoration) {
          visual.decoration = decoration;
          visual.renderDisposable = decoration.onRender((el) => {
            this.applyBlockDecorationStyle(el, visual);
          });
          if (decoration.element) {
            this.applyBlockDecorationStyle(decoration.element, visual);
          }
        }
      } catch {
        // Ignore decoration registration errors on edge buffer states.
      }
    }
    this.blockVisuals.set(blockId, visual);
  }

  private updateBlockVisual(block: BlockRecord): void {
    const visual = this.blockVisuals.get(block.id);
    if (!visual) return;
    visual.failed = block.exitCode !== null && block.exitCode !== 0;
    visual.badge = formatBlockBadge(block.exitCode, block.durationMs);
    if (visual.decoration?.element) {
      this.applyBlockDecorationStyle(visual.decoration.element, visual);
    }
    if (!visual.badge) return;
    if (!visual.badgeDecoration && visual.marker && visual.marker.line >= 0) {
      try {
        const badgeDecoration = this.term.registerDecoration({
          marker: visual.marker,
          anchor: 'right',
          x: 1,
          width: 1,
          layer: 'top',
        });
        if (badgeDecoration) {
          visual.badgeDecoration = badgeDecoration;
          visual.badgeRenderDisposable = badgeDecoration.onRender((el) => {
            this.applyBlockBadgeStyle(el, visual);
          });
          if (badgeDecoration.element) {
            this.applyBlockBadgeStyle(badgeDecoration.element, visual);
          }
        }
      } catch {
        // Ignore decoration registration errors on edge buffer states.
      }
    } else if (visual.badgeDecoration?.element) {
      this.applyBlockBadgeStyle(visual.badgeDecoration.element, visual);
    }
  }

  private applyBlockDecorationStyle(el: HTMLElement, visual: BlockVisual): void {
    el.style.borderLeft = `3px solid ${visual.failed ? BLOCK_COLOR_FAILED : BLOCK_COLOR_NORMAL}`;
    el.style.boxSizing = 'border-box';
    el.style.pointerEvents = 'none';
  }

  private applyBlockBadgeStyle(el: HTMLElement, visual: BlockVisual): void {
    el.style.left = 'auto';
    el.style.pointerEvents = 'none';
    el.style.overflow = 'visible';
    if (!visual.badge) {
      el.textContent = '';
      visual.badgeEl = undefined;
      return;
    }
    let pill = visual.badgeEl;
    if (!pill || pill.parentElement !== el) {
      el.textContent = '';
      pill = document.createElement('span');
      pill.style.position = 'absolute';
      pill.style.right = '0';
      pill.style.top = '50%';
      pill.style.transform = 'translateY(-50%)';
      pill.style.whiteSpace = 'nowrap';
      pill.style.pointerEvents = 'none';
      pill.style.padding = '0 6px';
      pill.style.borderRadius = '3px';
      pill.style.backgroundColor = this.blockBadgeBg;
      pill.style.fontSize = '11px';
      pill.style.lineHeight = '1.35';
      pill.style.fontFamily = this.blockFontFamily;
      pill.style.opacity = '0.95';
      el.appendChild(pill);
      visual.badgeEl = pill;
    }
    pill.textContent = visual.badge.text;
    pill.style.color = visual.badge.color;
  }

  private disposeBlockVisual(blockId: number): void {
    const visual = this.blockVisuals.get(blockId);
    if (!visual) return;
    this.blockVisuals.delete(blockId);
    visual.renderDisposable?.dispose();
    visual.decoration?.dispose();
    visual.badgeRenderDisposable?.dispose();
    visual.badgeDecoration?.dispose();
    visual.badgeEl = undefined;
    visual.marker?.dispose();
    visual.endMarker?.dispose();
  }

  private capturePromptReadyCursor(): void {
    if (this.disposed || !this.cmdCapture) return;
    const buf = this.term.buffer.active;
    const lineY = buf.baseY + buf.cursorY;
    const colX = buf.cursorX;
    let startY = lineY;
    while (startY > 0 && buf.getLine(startY)?.isWrapped) {
      startY -= 1;
    }
    const promptParts: string[] = [];
    for (let y = startY; y <= lineY; y += 1) {
      const line = buf.getLine(y);
      if (!line) break;
      promptParts.push(
        y === lineY
          ? line.translateToString(false, 0, colX)
          : line.translateToString(false),
      );
    }
    this.clearPromptMarker();
    this.promptMarker = this.term.registerMarker(0) ?? null;
    this.cmdCapture.onPromptReady(lineY, colX, this.term.cols, promptParts.join(''));
  }

  private readFullLogicalLineFromStart(anyY: number): string {
    const buf = this.term.buffer.active;
    let startY = anyY;
    while (startY > 0 && buf.getLine(startY)?.isWrapped) {
      startY -= 1;
    }
    const parts: string[] = [];
    let y = startY;
    while (true) {
      const current = buf.getLine(y);
      if (!current) break;
      const next = buf.getLine(y + 1);
      const continues = Boolean(next?.isWrapped);
      parts.push(current.translateToString(!continues));
      if (!continues) break;
      y += 1;
    }
    return parts.join('');
  }

  private readLogicalLineFromColumn(startY: number, startCol: number): string {
    const buf = this.term.buffer.active;
    const parts: string[] = [];
    let y = startY;
    let isFirst = true;

    while (true) {
      const current = buf.getLine(y);
      if (!current) break;
      const next = buf.getLine(y + 1);
      const continues = Boolean(next?.isWrapped);
      parts.push(
        isFirst
          ? current.translateToString(!continues, startCol)
          : current.translateToString(!continues),
      );
      if (!continues) break;
      isFirst = false;
      y += 1;
    }

    return parts.join('');
  }

  private enqueueWrite(bytes: Uint8Array): void {
    if (this.disposed || bytes.byteLength === 0) return;
    this.writeQueue.push(bytes);
    if (!this.writing) {
      this.drainWriteQueue();
    }
  }

  private drainWriteQueue(): void {
    if (this.disposed) {
      this.writeQueue.length = 0;
      this.writing = false;
      return;
    }

    const next = this.writeQueue.shift();
    if (!next) {
      this.writing = false;
      return;
    }

    this.writing = true;
    this.term.write(next, () => {
      this.drainWriteQueue();
    });
  }
}

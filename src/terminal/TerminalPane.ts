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
  ptyKill,
  ptyResize,
  ptySpawn,
  ptyWrite,
} from '../ipc';
import { BlockTracker, formatDuration, type BlockRecord } from './blocks';
import { CmdLineCapture } from './cmdCapture';

const RESIZE_DEBOUNCE_MS = 50;
const MAX_PTY_DIM = 32767;
const MAX_RETAINED_BLOCKS = 500;
const BLOCK_COLOR_NORMAL = 'rgba(45, 212, 191, 0.45)';
const BLOCK_COLOR_FAILED = '#EF4444';

interface BlockVisual {
  marker?: IMarker;
  endMarker?: IMarker;
  decoration?: IDecoration;
  renderDisposable?: IDisposable;
  failed: boolean;
  tooltip: string;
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

export interface TerminalPaneOptions {
  profile: string;
  isCmdShell?: boolean;
  cwd?: string | null;
  hostEl?: HTMLElement;
  autoFocus?: boolean;
  onWarning?: (warning: string) => void;
  onExit?: (exitCode: number | null) => void;
  onCwd?: (cwd: string) => void;
  onCommandFinished?: (info: CommandFinishedInfo) => void;
  shouldClaimKey?: (event: KeyboardEvent) => boolean;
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
  private readonly blockVisuals = new Map<number, BlockVisual>();
  private webglAddon: WebglAddon | null = null;
  private webglFailed = false;
  private resizeObserver: ResizeObserver | null = null;
  private resizeTimer: ReturnType<typeof setTimeout> | null = null;
  private syncRaf: number | null = null;
  private dataDisposable: IDisposable | null = null;
  private scrollDisposable: IDisposable | null = null;
  private osc133Disposable: IDisposable | null = null;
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

  constructor(options: TerminalPaneOptions) {
    this.options = options;
    this.profileName = options.profile;
    this.isCmdShell = options.isCmdShell ?? false;
    this.cmdCapture = this.isCmdShell ? new CmdLineCapture() : null;
    this.blockTracker = new BlockTracker(MAX_RETAINED_BLOCKS, (dropped) => {
      for (const block of dropped) {
        this.disposeBlockVisual(block.id);
      }
    });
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

    this.term = new Terminal({
      allowProposedApi: true,
      scrollback: 10000,
      cursorStyle: 'bar',
      cursorBlink: true,
      fontFamily: 'Cascadia Mono, Sarasa Mono SC, Consolas, monospace',
      fontSize: 14,
      lineHeight: 1.2,
      theme: {
        background: '#0F172A',
        foreground: '#E2E8F0',
        cursor: '#2DD4BF',
        cursorAccent: '#0F172A',
        selectionBackground: 'rgba(56, 189, 248, 0.3)',
        black: '#0F172A',
        red: '#F87171',
        green: '#4ADE80',
        yellow: '#FBBF24',
        blue: '#38BDF8',
        magenta: '#C084FC',
        cyan: '#2DD4BF',
        white: '#E2E8F0',
        brightBlack: '#475569',
        brightRed: '#FCA5A5',
        brightGreen: '#86EFAC',
        brightYellow: '#FDE68A',
        brightBlue: '#7DD3FC',
        brightMagenta: '#D8B4FE',
        brightCyan: '#5EEAD4',
        brightWhite: '#F8FAFC',
      },
    });

    this.fitAddon = new FitAddon();
    const unicode11Addon = new Unicode11Addon();
    const webLinksAddon = new WebLinksAddon();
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

      this.osc133Disposable = this.term.parser.registerOscHandler(133, (data) => {
        if (this.disposed) return true;
        if (data === 'A') {
          this.clearBlockPromptMarker();
          if (this.cmdCapture) {
            this.cmdCapture.onOutputClearedOrCommandStart();
            this.clearPromptMarker();
          }
        } else if (data === 'C') {
          if (this.cmdCapture) {
            this.cmdCapture.onOutputClearedOrCommandStart();
            this.clearPromptMarker();
          }
        } else if (data === 'B') {
          this.captureBlockPromptMarker();
          if (this.cmdCapture) {
            this.capturePromptReadyCursor();
          }
        }
        return true;
      });

      this.dataDisposable = this.term.onData((data) => {
        if (!this.paneId || this.disposed) return;

        if (this.cmdCapture) {
          if (data.includes('\x03')) {
            this.cmdCapture.onOutputClearedOrCommandStart();
            this.clearPromptMarker();
          } else if (data.includes('\r') && this.cmdCapture.isReady()) {
            const lineY = this.promptMarker ? this.promptMarker.line : undefined;
            const command = this.cmdCapture.extractCommandFromColumn(
              (y, colX) => this.readLogicalLineFromColumn(y, colX),
              lineY,
            );
            this.clearPromptMarker();
            if (command !== null) {
              void historyRecordBestEffort({
                command,
                cwd: this.currentCwd,
                shell: this.profileName,
              }).catch(() => {});
            }
          }
        }

        void ptyWrite(this.paneId, data).catch((err) => {
          console.error('Failed to write to PTY:', err);
        });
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

      const unlistenExit = await onPtyExit((event) => {
        if (!this.disposed && this.paneId !== null && event.paneId === this.paneId) {
          this.options.onExit?.(event.exitCode);
        }
      });
      if (this.disposed) {
        unlistenExit();
        return;
      }
      this.unlistenExit = unlistenExit;

      const unlistenCwd = await onCwd((event) => {
        if (!this.disposed && this.paneId !== null && event.paneId === this.paneId) {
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
        if (this.disposed || this.paneId === null || event.paneId !== this.paneId) return;
        const buf = this.term.buffer.active;
        let marker: IMarker | undefined;
        try {
          marker = this.term.registerMarker(0);
        } catch {
          marker = undefined;
        }
        const startLine = marker && marker.line >= 0 ? marker.line : buf.baseY + buf.cursorY;
        const promptLine = this.blockPromptMarker?.line ?? -1;
        this.clearBlockPromptMarker();
        const outputStartLine = promptLine === startLine ? startLine + 1 : startLine;
        const record = this.blockTracker.startBlock(
          startLine,
          event.command ?? undefined,
          marker ? () => marker.line : undefined,
          outputStartLine,
        );
        this.attachBlockDecoration(record.id, marker);
      });
      if (this.disposed) {
        unlistenCommandStart();
        return;
      }
      this.unlistenCommandStart = unlistenCommandStart;

      const unlistenCommandEnd = await onCommandEnd((event) => {
        if (this.disposed || this.paneId === null || event.paneId !== this.paneId) return;
        const buf = this.term.buffer.active;
        let endMarker: IMarker | undefined;
        try {
          endMarker = this.term.registerMarker(0);
        } catch {
          endMarker = undefined;
        }
        const endLine = endMarker && endMarker.line >= 0 ? endMarker.line : buf.baseY + buf.cursorY;
        const finished = this.blockTracker.finishBlock(
          endLine,
          event.exitCode,
          event.durationMs,
          event.command ?? undefined,
          endMarker ? () => endMarker.line : undefined,
        );
        if (finished) {
          this.finalizeBlockDecoration(finished, endMarker);
        } else {
          endMarker?.dispose();
        }
        this.options.onCommandFinished?.({
          exitCode: event.exitCode,
          durationMs: event.durationMs,
          command: finished?.command ?? event.command,
        });
      });
      if (this.disposed) {
        unlistenCommandEnd();
        return;
      }
      this.unlistenCommandEnd = unlistenCommandEnd;

      const result = await ptySpawn(
        this.options.profile,
        this.options.cwd ?? null,
        initialCols,
        initialRows,
        (bytes) => this.enqueueWrite(bytes),
      );

      if (this.disposed) {
        void ptyKill(result.paneId).catch(() => {});
        return;
      }

      this.paneId = result.paneId;
      this.lastCols = initialCols;
      this.lastRows = initialRows;
      // Catch any container resize that completed while ptySpawn was in flight.
      this.syncSize();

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
    this.recordScrollState();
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
    if (this.disposed) return false;
    const target = this.blockTracker.jumpPrev(this.term.buffer.active.viewportY);
    if (target === null) return false;
    this.term.scrollToLine(Math.min(target, this.term.buffer.active.baseY));
    return true;
  }

  jumpNextBlock(): boolean {
    if (this.disposed) return false;
    const target = this.blockTracker.jumpNext(this.term.buffer.active.viewportY);
    if (target === null) return false;
    this.term.scrollToLine(Math.min(target, this.term.buffer.active.baseY));
    return true;
  }

  getLastBlockOutput(): string | null {
    if (this.disposed) return null;
    const block = this.blockTracker.getLastCompleted();
    if (!block) return null;
    const buf = this.term.buffer.active;
    return this.blockTracker.extractOutput(
      block,
      (y) => buf.getLine(y)?.translateToString(true) ?? '',
    );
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

  sendInput(text: string): boolean {
    if (this.disposed || !this.paneId || text.length === 0) return false;
    if (this.cmdCapture && (text.includes('\r') || text.includes('\x03'))) {
      this.cmdCapture.onOutputClearedOrCommandStart();
      this.clearPromptMarker();
    }
    void ptyWrite(this.paneId, text).catch((err) => {
      console.error('Failed to write to PTY:', err);
    });
    return true;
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

    this.clearPromptMarker();
    this.clearBlockPromptMarker();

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
    if (this.hostEl.isConnected) {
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
    try {
      this.blockPromptMarker = this.term.registerMarker(0) ?? null;
    } catch {
      this.blockPromptMarker = null;
    }
  }

  private attachBlockDecoration(blockId: number, marker?: IMarker): void {
    const visual: BlockVisual = {
      marker,
      failed: false,
      tooltip: '命令运行中',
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

  private finalizeBlockDecoration(block: BlockRecord, endMarker?: IMarker): void {
    const visual = this.blockVisuals.get(block.id);
    if (!visual) {
      endMarker?.dispose();
      return;
    }
    visual.endMarker = endMarker;
    visual.failed = block.exitCode !== null && block.exitCode !== 0;
    const parts: string[] = [];
    if (block.exitCode !== null) {
      parts.push(`退出码 ${block.exitCode}`);
    }
    const duration = formatDuration(block.durationMs);
    if (duration) {
      parts.push(duration);
    }
    visual.tooltip = parts.join(' · ');
    if (visual.decoration?.element) {
      this.applyBlockDecorationStyle(visual.decoration.element, visual);
    }
  }

  private applyBlockDecorationStyle(el: HTMLElement, visual: BlockVisual): void {
    el.style.borderLeft = `3px solid ${visual.failed ? BLOCK_COLOR_FAILED : BLOCK_COLOR_NORMAL}`;
    el.style.boxSizing = 'border-box';
    el.style.pointerEvents = 'none';
    if (visual.tooltip) {
      el.title = visual.tooltip;
    } else {
      el.removeAttribute('title');
    }
  }

  private disposeBlockVisual(blockId: number): void {
    const visual = this.blockVisuals.get(blockId);
    if (!visual) return;
    this.blockVisuals.delete(blockId);
    visual.renderDisposable?.dispose();
    visual.decoration?.dispose();
    visual.marker?.dispose();
    visual.endMarker?.dispose();
  }

  private capturePromptReadyCursor(): void {
    if (this.disposed || !this.cmdCapture) return;
    const buf = this.term.buffer.active;
    const lineY = buf.baseY + buf.cursorY;
    const colX = buf.cursorX;
    this.clearPromptMarker();
    this.promptMarker = this.term.registerMarker(0) ?? null;
    this.cmdCapture.onPromptReady(lineY, colX);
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

import '@xterm/xterm/css/xterm.css';
import { FitAddon } from '@xterm/addon-fit';
import { SearchAddon } from '@xterm/addon-search';
import { Unicode11Addon } from '@xterm/addon-unicode11';
import { WebLinksAddon } from '@xterm/addon-web-links';
import { WebglAddon } from '@xterm/addon-webgl';
import { Terminal, type IDisposable } from '@xterm/xterm';
import type { UnlistenFn } from '@tauri-apps/api/event';
import { onPtyExit, ptyKill, ptyResize, ptySpawn, ptyWrite } from '../ipc';

const RESIZE_DEBOUNCE_MS = 50;
const MAX_PTY_DIM = 32767;

function clampCols(cols: number): number {
  return Math.min(MAX_PTY_DIM, Math.max(2, cols));
}

function clampRows(rows: number): number {
  return Math.min(MAX_PTY_DIM, Math.max(1, rows));
}

export interface TerminalPaneOptions {
  profile: string;
  cwd?: string | null;
  onWarning?: (warning: string) => void;
  onExit?: (exitCode: number | null) => void;
}

export class TerminalPane {
  readonly term: Terminal;
  readonly fitAddon: FitAddon;
  readonly searchAddon: SearchAddon;

  private readonly options: TerminalPaneOptions;
  private container: HTMLElement | null = null;
  private webglAddon: WebglAddon | null = null;
  private resizeObserver: ResizeObserver | null = null;
  private resizeTimer: ReturnType<typeof setTimeout> | null = null;
  private dataDisposable: IDisposable | null = null;
  private unlistenExit: UnlistenFn | null = null;

  private writeQueue: Uint8Array[] = [];
  private writing = false;
  private paneId: string | null = null;
  private lastCols = 0;
  private lastRows = 0;
  private disposed = false;

  constructor(options: TerminalPaneOptions) {
    this.options = options;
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
  }

  async mount(container: HTMLElement): Promise<void> {
    if (this.disposed) return;

    this.container = container;
    try {
      this.term.open(container);
      this.loadWebglAddon();

      if (this.hasVisibleSize()) {
        try {
          this.fitAddon.fit();
        } catch {
          // Container may briefly fail to measure before layout completes.
        }
      }

      const initialCols = clampCols(this.term.cols);
      const initialRows = clampRows(this.term.rows);

      this.dataDisposable = this.term.onData((data) => {
        if (this.paneId && !this.disposed) {
          void ptyWrite(this.paneId, data).catch((err) => {
            console.error('Failed to write to PTY:', err);
          });
        }
      });

      this.resizeObserver = new ResizeObserver(() => {
        this.scheduleResize();
      });
      this.resizeObserver.observe(container);

      const unlisten = await onPtyExit((event) => {
        if (!this.disposed && this.paneId !== null && event.paneId === this.paneId) {
          this.options.onExit?.(event.exitCode);
        }
      });
      if (this.disposed) {
        unlisten();
        return;
      }
      this.unlistenExit = unlisten;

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

      this.term.focus();
    } catch (err) {
      this.dispose();
      throw err;
    }
  }

  focus(): void {
    if (!this.disposed) {
      this.term.focus();
    }
  }

  getPaneId(): string | null {
    return this.paneId;
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;

    if (this.resizeTimer !== null) {
      clearTimeout(this.resizeTimer);
      this.resizeTimer = null;
    }

    this.resizeObserver?.disconnect();
    this.resizeObserver = null;

    this.dataDisposable?.dispose();
    this.dataDisposable = null;

    this.unlistenExit?.();
    this.unlistenExit = null;

    this.writeQueue.length = 0;
    this.writing = false;

    const paneId = this.paneId;
    this.paneId = null;
    if (paneId) {
      void ptyKill(paneId).catch(() => {});
    }

    this.webglAddon?.dispose();
    this.webglAddon = null;
    this.container = null;

    this.term.dispose();
  }

  private hasVisibleSize(): boolean {
    return (
      this.container !== null &&
      this.container.clientWidth > 0 &&
      this.container.clientHeight > 0
    );
  }

  private loadWebglAddon(): void {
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
    } catch {
      if (webgl) {
        try {
          webgl.dispose();
        } catch {
          // Ignore disposal errors if activation partially failed.
        }
      }
      this.webglAddon = null;
    }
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

  private syncSize(): void {
    if (this.disposed || !this.hasVisibleSize()) return;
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

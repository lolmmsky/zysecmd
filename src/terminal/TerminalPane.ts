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

    this.term.open(container);
    this.loadWebglAddon();

    try {
      this.fitAddon.fit();
    } catch {
      // Container may briefly have zero dimensions before layout completes.
    }

    this.lastCols = Math.max(2, this.term.cols);
    this.lastRows = Math.max(1, this.term.rows);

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
      this.lastCols,
      this.lastRows,
      (bytes) => this.enqueueWrite(bytes),
    );

    if (this.disposed) {
      void ptyKill(result.paneId).catch(() => {});
      return;
    }

    this.paneId = result.paneId;
    if (result.warning) {
      this.options.onWarning?.(result.warning);
    }

    this.term.focus();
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

    this.term.dispose();
  }

  private loadWebglAddon(): void {
    try {
      const webgl = new WebglAddon();
      webgl.onContextLoss(() => {
        webgl.dispose();
        if (this.webglAddon === webgl) {
          this.webglAddon = null;
        }
      });
      this.term.loadAddon(webgl);
      this.webglAddon = webgl;
    } catch {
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
    if (this.disposed) return;
    try {
      this.fitAddon.fit();
    } catch {
      return;
    }

    const cols = Math.max(2, this.term.cols);
    const rows = Math.max(1, this.term.rows);
    if (cols === this.lastCols && rows === this.lastRows) {
      return;
    }

    this.lastCols = cols;
    this.lastRows = rows;
    if (this.paneId) {
      void ptyResize(this.paneId, cols, rows).catch((err) => {
        console.error('Failed to resize PTY:', err);
      });
    }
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

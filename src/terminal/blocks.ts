export interface BlockRecord {
  id: number;
  command?: string;
  startLine: number;
  outputStartLine: number;
  endLine: number | null;
  endCol?: number;
  exitCode: number | null;
  durationMs: number | null;
  getLine: () => number;
  getEndLine?: () => number | null;
}

export function shouldNotify(
  durationMs: number | null,
  notifyAfterSecs: number,
  isTabActive: boolean,
  isWindowFocused: boolean,
): boolean {
  if (
    durationMs === null ||
    !Number.isFinite(durationMs) ||
    notifyAfterSecs <= 0 ||
    durationMs < notifyAfterSecs * 1000 ||
    (isTabActive && isWindowFocused)
  ) {
    return false;
  }
  return true;
}

export function formatDuration(durationMs: number | null): string {
  if (durationMs === null || !Number.isFinite(durationMs)) {
    return '';
  }
  const ms = Math.max(0, Math.round(durationMs));
  if (ms < 1000) {
    return `${ms}ms`;
  }
  if (ms < 59_950) {
    return `${(ms / 1000).toFixed(1)}s`;
  }
  const totalSecs = Math.round(ms / 1000);
  const mins = Math.floor(totalSecs / 60);
  const secs = totalSecs % 60;
  return `${mins}m ${secs}s`;
}

export class BlockTracker {
  private readonly maxBlocks: number;
  private readonly onPrune?: (dropped: BlockRecord[]) => void;
  private readonly onAutoClose?: (closed: BlockRecord) => void;
  private readonly blocks: BlockRecord[] = [];
  private activeBlock: BlockRecord | null = null;
  private nextId = 1;

  constructor(
    maxBlocks = 500,
    onPrune?: (dropped: BlockRecord[]) => void,
    onAutoClose?: (closed: BlockRecord) => void,
  ) {
    this.maxBlocks = Math.max(1, maxBlocks);
    this.onPrune = onPrune;
    this.onAutoClose = onAutoClose;
  }

  getActive(): BlockRecord | null {
    return this.activeBlock;
  }

  startBlock(
    startLine: number,
    command?: string,
    getLine?: () => number,
    outputStartLine?: number,
  ): BlockRecord {
    if (this.activeBlock) {
      const prev = this.activeBlock;
      this.activeBlock = null;
      prev.endLine = Math.max(prev.outputStartLine, startLine);
      this.onAutoClose?.(prev);
    }

    const record: BlockRecord = {
      id: this.nextId++,
      command,
      startLine,
      outputStartLine: outputStartLine ?? startLine,
      endLine: null,
      exitCode: null,
      durationMs: null,
      getLine: getLine ?? (() => startLine),
    };

    this.blocks.push(record);
    this.activeBlock = record;

    if (this.blocks.length > this.maxBlocks) {
      const dropped = this.blocks.splice(0, this.blocks.length - this.maxBlocks);
      if (this.activeBlock && dropped.includes(this.activeBlock)) {
        this.activeBlock = null;
      }
      this.onPrune?.(dropped);
    }

    return record;
  }

  finishBlock(
    endLine: number,
    exitCode: number | null,
    durationMs: number | null,
    command?: string,
    getEndLine?: () => number | null,
    endCol?: number,
  ): BlockRecord | null {
    const block = this.activeBlock;
    if (!block) {
      return null;
    }
    this.activeBlock = null;
    block.endLine = endLine;
    block.endCol = endCol;
    block.exitCode = exitCode;
    block.durationMs = durationMs;
    if (command !== undefined && command.length > 0) {
      block.command = command;
    }
    if (getEndLine) {
      block.getEndLine = getEndLine;
    }
    return block;
  }

  getBlocks(): readonly BlockRecord[] {
    return this.blocks.filter((b) => b.getLine() >= 0);
  }

  jumpPrev(viewportLine: number): number | null {
    let best: number | null = null;
    for (const block of this.getBlocks()) {
      const line = block.getLine();
      if (line < viewportLine && (best === null || line > best)) {
        best = line;
      }
    }
    return best;
  }

  jumpNext(viewportLine: number): number | null {
    let best: number | null = null;
    for (const block of this.getBlocks()) {
      const line = block.getLine();
      if (line > viewportLine && (best === null || line < best)) {
        best = line;
      }
    }
    return best;
  }

  getLastCompleted(): BlockRecord | null {
    for (let i = this.blocks.length - 1; i >= 0; i -= 1) {
      const block = this.blocks[i];
      if (block.endLine !== null && block.getLine() >= 0) {
        return block;
      }
    }
    return null;
  }

  getOutputRange(block: BlockRecord): { start: number; end: number } | null {
    const start = block.getLine();
    if (start < 0) {
      return null;
    }
    const offset = Math.max(0, block.outputStartLine - block.startLine);
    const outStart = start + offset;
    const end = block.getEndLine
      ? block.getEndLine()
      : block.endLine !== null
        ? block.endLine + (start - block.startLine)
        : null;
    if (end === null || end < outStart) {
      return null;
    }
    return { start: outStart, end };
  }

  extractOutput(
    block: BlockRecord,
    readLine: (y: number) => string,
    readPartialLine?: (y: number, endCol: number) => string,
  ): string {
    const range = this.getOutputRange(block);
    if (!range) {
      return '';
    }

    const lines: string[] = [];
    for (let y = range.start; y < range.end; y += 1) {
      lines.push(readLine(y));
    }
    if (block.endCol && block.endCol > 0 && range.end >= range.start) {
      const partial = readPartialLine
        ? readPartialLine(range.end, block.endCol)
        : readLine(range.end).slice(0, block.endCol);
      lines.push(partial);
    }
    let endIdx = lines.length;
    while (endIdx > 0 && lines[endIdx - 1].trim().length === 0) {
      endIdx -= 1;
    }
    return lines.slice(0, endIdx).join('\n');
  }
}

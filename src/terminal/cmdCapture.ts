export interface PastedCmdLines {
  firstLine: string;
  extraLines: string[];
  hasSubmit: boolean;
}

/**
 * Tracks whether a cmd.exe pane is at a ready prompt (after OSC 133;B)
 * and extracts the entered command line on Enter without capturing
 * interactive input while a command is running (e.g., password prompts).
 */
export class CmdLineCapture {
  private state: 'ready' | 'running' = 'running';
  private promptLineY = 0;
  private promptStartCol = 0;
  private promptCols = 0;
  private promptText = '';

  onPromptReady(lineY: number, colX: number, promptCols = 0, promptText = ''): void {
    this.promptLineY = lineY;
    this.promptStartCol = Math.max(0, colX);
    this.promptCols = Math.max(0, promptCols);
    this.promptText = promptText;
    this.state = 'ready';
  }

  getPromptCols(): number {
    return this.promptCols;
  }

  onOutputClearedOrCommandStart(): void {
    this.state = 'running';
  }

  isReady(): boolean {
    return this.state === 'ready';
  }

  extractCommandOnEnter(
    readLogicalLine: (y: number) => string,
    currentLineY?: number,
  ): string | null {
    if (this.state !== 'ready') {
      return null;
    }
    this.state = 'running';

    const lineY = currentLineY ?? this.promptLineY;
    if (lineY < 0) {
      return null;
    }

    const line = readLogicalLine(lineY);
    const sliced = line.slice(this.promptStartCol);
    return normalizeCaptured(sliced);
  }

  /**
   * Like `extractCommandOnEnter`, but lets the caller slice by terminal cell column
   * (so CJK/double-width characters in the prompt do not skew the start offset).
   */
  extractCommandFromColumn(
    readFromColumn: (y: number, colX: number) => string,
    currentLineY?: number,
  ): string | null {
    if (this.state !== 'ready') {
      return null;
    }
    this.state = 'running';

    const lineY = currentLineY ?? this.promptLineY;
    if (lineY < 0) {
      return null;
    }

    const sliced = readFromColumn(lineY, this.promptStartCol);
    return normalizeCaptured(sliced);
  }

  /**
   * Strips the recorded prompt text prefix from the full logical line so terminal
   * resizes/reflows do not skew the start column.
   */
  extractCommandAfterPromptPrefix(
    readFullLogicalLine: (y: number) => string,
    currentLineY?: number,
  ): string | null {
    if (this.state !== 'ready') {
      return null;
    }
    this.state = 'running';

    const lineY = currentLineY ?? this.promptLineY;
    if (lineY < 0) {
      return null;
    }

    const fullLine = readFullLogicalLine(lineY);
    if (this.promptText.length > 0 && fullLine.startsWith(this.promptText)) {
      return normalizeCaptured(fullLine.slice(this.promptText.length));
    }
    return normalizeCaptured(fullLine.slice(this.promptStartCol));
  }
}

function hasUnsafePasteControl(line: string): boolean {
  for (let i = 0; i < line.length; i += 1) {
    const code = line.charCodeAt(i);
    if (code < 0x20 || code === 0x7f) {
      return true;
    }
  }
  return false;
}

/**
 * Splits pasted cmd.exe input on CR/LF (stopping before Ctrl+C `\x03`) so
 * multi-line pastes record every terminated command line while preserving
 * leading whitespace for backend `PrivacyFilter`.
 */
export function extractPastedCmdLines(data: string): PastedCmdLines {
  const ctrlCIdx = data.indexOf('\x03');
  const slice = ctrlCIdx >= 0 ? data.slice(0, ctrlCIdx) : data;
  const parts = slice.split(/\r\n|\r|\n/);
  const hasSubmit = parts.length > 1;
  if (!hasSubmit) {
    return { firstLine: slice, extraLines: [], hasSubmit: false };
  }
  const firstLine = parts[0];
  const extraLines: string[] = [];
  // Only record terminated lines (exclude trailing incomplete line after final CR/LF).
  for (let i = 1; i < parts.length - 1; i += 1) {
    const line = parts[i].trimEnd();
    if (line.trim().length === 0 || hasUnsafePasteControl(line)) {
      continue;
    }
    extraLines.push(line);
  }
  return { firstLine, extraLines, hasSubmit: true };
}

function normalizeCaptured(raw: string): string | null {
  // Preserve leading whitespace so backend PrivacyFilter enforces ignore_leading_space uniformly.
  const withoutTrailing = raw.trimEnd();
  if (withoutTrailing.trim().length === 0) {
    return null;
  }
  return withoutTrailing;
}

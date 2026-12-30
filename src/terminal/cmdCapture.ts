/**
 * Tracks whether a cmd.exe pane is at a ready prompt (after OSC 133;B)
 * and extracts the entered command line on Enter without capturing
 * interactive input while a command is running (e.g., password prompts).
 */
export class CmdLineCapture {
  private state: 'ready' | 'running' = 'running';
  private promptLineY = 0;
  private promptStartCol = 0;

  onPromptReady(lineY: number, colX: number): void {
    this.promptLineY = lineY;
    this.promptStartCol = Math.max(0, colX);
    this.state = 'ready';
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
}

function normalizeCaptured(raw: string): string | null {
  // Preserve leading whitespace so backend PrivacyFilter enforces ignore_leading_space uniformly.
  const withoutTrailing = raw.trimEnd();
  if (withoutTrailing.trim().length === 0) {
    return null;
  }
  return withoutTrailing;
}

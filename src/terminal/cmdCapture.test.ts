import { describe, expect, it } from 'vitest';
import { CmdLineCapture, extractPastedCmdLines } from './cmdCapture';

describe('CmdLineCapture', () => {
  it('returns null before onPromptReady is called', () => {
    const capture = new CmdLineCapture();
    expect(capture.isReady()).toBe(false);
    expect(capture.extractCommandOnEnter(() => 'L:\\aisoft\\rustcmd>dir')).toBeNull();
  });

  it('slices at promptStartCol after onPromptReady and flips isReady to false', () => {
    const capture = new CmdLineCapture();
    capture.onPromptReady(5, 18);
    expect(capture.isReady()).toBe(true);

    const seenLines: number[] = [];
    const cmd = capture.extractCommandOnEnter((y) => {
      seenLines.push(y);
      return 'L:\\aisoft\\rustcmd>cargo test';
    });

    expect(seenLines).toEqual([5]);
    expect(cmd).toBe('cargo test');
    expect(capture.isReady()).toBe(false);
  });

  it('returns null on a second Enter before the next onPromptReady', () => {
    const capture = new CmdLineCapture();
    capture.onPromptReady(5, 18);

    expect(capture.extractCommandOnEnter(() => 'L:\\aisoft\\rustcmd>mysql -u root -p')).toBe(
      'mysql -u root -p',
    );
    expect(capture.isReady()).toBe(false);

    // Interactive password prompt while command is still running must never be recorded.
    expect(capture.extractCommandOnEnter(() => 'Enter password: super-secret')).toBeNull();
  });

  it('sets isReady to false on onOutputClearedOrCommandStart (e.g. Ctrl+C)', () => {
    const capture = new CmdLineCapture();
    capture.onPromptReady(2, 4);
    expect(capture.isReady()).toBe(true);

    capture.onOutputClearedOrCommandStart();
    expect(capture.isReady()).toBe(false);
    expect(capture.extractCommandOnEnter(() => 'C:\\>echo nope')).toBeNull();
  });

  it('preserves leading whitespace so backend PrivacyFilter handles ignore_leading_space', () => {
    const capture = new CmdLineCapture();
    capture.onPromptReady(3, 4);

    const cmd = capture.extractCommandOnEnter(() => 'C:\\> secret cmd   \r\n');
    expect(cmd).toBe(' secret cmd');
    expect(capture.isReady()).toBe(false);
  });

  it('returns null for empty or whitespace-only input and still transitions to running', () => {
    const capture = new CmdLineCapture();
    capture.onPromptReady(1, 4);

    expect(capture.extractCommandOnEnter(() => 'C:\\>    \r\n')).toBeNull();
    expect(capture.isReady()).toBe(false);

    capture.onPromptReady(2, 4);
    expect(capture.extractCommandOnEnter(() => 'C:\\>')).toBeNull();
    expect(capture.isReady()).toBe(false);
  });

  it('supports adjusted currentLineY (e.g. xterm marker after scroll) and wrapped logical lines', () => {
    const capture = new CmdLineCapture();
    capture.onPromptReady(10, 4);

    const rows = new Map<number, { text: string; isWrapped: boolean }>([
      [7, { text: 'C:\\>echo one two three ', isWrapped: false }],
      [8, { text: 'four five six           ', isWrapped: true }],
    ]);

    const readLogicalLine = (startY: number) => {
      const parts: string[] = [];
      let y = startY;
      while (rows.has(y)) {
        const current = rows.get(y)!;
        const continues = Boolean(rows.get(y + 1)?.isWrapped);
        parts.push(continues ? current.text : current.text.trimEnd());
        if (!continues) break;
        y += 1;
      }
      return parts.join('');
    };

    expect(capture.extractCommandOnEnter(readLogicalLine, 7)).toBe(
      'echo one two three four five six',
    );
    expect(capture.isReady()).toBe(false);
  });

  it('returns null and transitions to running when currentLineY is negative (evicted marker)', () => {
    const capture = new CmdLineCapture();
    capture.onPromptReady(10, 4);

    let called = false;
    const cmd = capture.extractCommandOnEnter(() => {
      called = true;
      return 'C:\\>stale';
    }, -1);

    expect(called).toBe(false);
    expect(cmd).toBeNull();
    expect(capture.isReady()).toBe(false);
  });

  it('extractCommandFromColumn passes cell column directly and preserves leading space', () => {
    const capture = new CmdLineCapture();
    capture.onPromptReady(4, 8);

    // Simulates CJK prompt "L:\\测试>" occupying 8 terminal columns (3 + 2 + 2 + 1).
    let capturedArgs: [number, number] | null = null;
    const cmd = capture.extractCommandFromColumn((y, colX) => {
      capturedArgs = [y, colX];
      return ' echo hi  \r\n';
    }, 4);

    expect(capturedArgs).toEqual([4, 8]);
    expect(cmd).toBe(' echo hi');
    expect(capture.isReady()).toBe(false);
  });

  it('strips recorded prompt prefix after terminal resize reflow and parses multi-line pastes', () => {
    const capture = new CmdLineCapture();
    capture.onPromptReady(4, 12, 80, 'L:\\测试\\proj>');
    expect(capture.getPromptCols()).toBe(80);
    expect(
      capture.extractCommandAfterPromptPrefix(() => 'L:\\测试\\proj>cargo check  ', 2),
    ).toBe('cargo check');

    expect(extractPastedCmdLines('echo 1\r\n  echo secret\r\necho 2\r\ntrailing')).toEqual({
      firstLine: 'echo 1',
      extraLines: ['  echo secret', 'echo 2'],
      hasSubmit: true,
    });
    expect(extractPastedCmdLines('echo 1\r\x03echo cancelled\r')).toEqual({
      firstLine: 'echo 1',
      extraLines: [],
      hasSubmit: true,
    });
    expect(extractPastedCmdLines('plain text')).toEqual({
      firstLine: 'plain text',
      extraLines: [],
      hasSubmit: false,
    });
  });
});

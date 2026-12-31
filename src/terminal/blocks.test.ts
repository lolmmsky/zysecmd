import { describe, expect, it } from 'vitest';
import { BlockMetaCoordinator, type CommandEndMeta } from './blockMeta';
import { BlockTracker, formatDuration, shouldNotify, type BlockRecord } from './blocks';

describe('BlockTracker navigation', () => {
  it('navigates prev and next across 3 blocks and returns null at boundaries', () => {
    const tracker = new BlockTracker();
    tracker.startBlock(5, 'first');
    tracker.finishBlock(8, 0, 120);
    tracker.startBlock(12, 'second');
    tracker.finishBlock(16, 0, 240);
    tracker.startBlock(20, 'third');
    tracker.finishBlock(25, 1, 360);

    // jumpPrev: strictly < viewportLine
    expect(tracker.jumpPrev(30)).toBe(20);
    expect(tracker.jumpPrev(20)).toBe(12);
    expect(tracker.jumpPrev(15)).toBe(12);
    expect(tracker.jumpPrev(12)).toBe(5);
    expect(tracker.jumpPrev(5)).toBeNull();
    expect(tracker.jumpPrev(0)).toBeNull();

    // jumpNext: strictly > viewportLine
    expect(tracker.jumpNext(0)).toBe(5);
    expect(tracker.jumpNext(5)).toBe(12);
    expect(tracker.jumpNext(13)).toBe(20);
    expect(tracker.jumpNext(20)).toBeNull();
    expect(tracker.jumpNext(30)).toBeNull();
  });

  it('skips evicted blocks whose getLine returns -1', () => {
    let firstLine = 2;
    let secondLine = 10;
    const tracker = new BlockTracker();
    tracker.startBlock(2, 'old', () => firstLine);
    tracker.finishBlock(5, 0, 50);
    tracker.startBlock(10, 'mid', () => secondLine);
    tracker.finishBlock(14, 0, 60);
    tracker.startBlock(18, 'new', () => 18);
    tracker.finishBlock(22, 0, 70);

    firstLine = -1;
    expect(tracker.getBlocks().map((b) => b.command)).toEqual(['mid', 'new']);
    expect(tracker.jumpPrev(10)).toBeNull();
    expect(tracker.jumpNext(0)).toBe(10);

    secondLine = -1;
    expect(tracker.getBlocks().map((b) => b.command)).toEqual(['new']);
    expect(tracker.jumpPrev(25)).toBe(18);
    expect(tracker.jumpPrev(18)).toBeNull();
    expect(tracker.jumpNext(0)).toBe(18);
  });
});

describe('BlockTracker lifecycle and completion', () => {
  it('updates exitCode and durationMs, preserves command when omitted on finish, and ignores running block', () => {
    const tracker = new BlockTracker();
    expect(tracker.getLastCompleted()).toBeNull();
    expect(tracker.finishBlock(5, 0, 10)).toBeNull();

    const first = tracker.startBlock(1, 'echo hi');
    expect(tracker.getLastCompleted()).toBeNull();

    const finishedFirst = tracker.finishBlock(4, 0, 420);
    expect(finishedFirst).toBe(first);
    expect(finishedFirst?.exitCode).toBe(0);
    expect(finishedFirst?.durationMs).toBe(420);
    expect(finishedFirst?.command).toBe('echo hi');
    expect(tracker.getLastCompleted()).toBe(first);

    // Start a second block that is still running; getLastCompleted should return first.
    tracker.startBlock(5);
    expect(tracker.getLastCompleted()).toBe(first);

    // Finish second block supplying command on end event.
    const finishedSecond = tracker.finishBlock(9, 101, 1500, 'cargo check');
    expect(finishedSecond?.command).toBe('cargo check');
    expect(finishedSecond?.exitCode).toBe(101);
    expect(finishedSecond?.durationMs).toBe(1500);
    expect(tracker.getLastCompleted()).toBe(finishedSecond);
  });

  it('prunes oldest blocks beyond max cap and invokes onPrune', () => {
    const pruned: BlockRecord[] = [];
    const tracker = new BlockTracker(3, (dropped) => {
      pruned.push(...dropped);
    });

    const b1 = tracker.startBlock(1, 'c1');
    tracker.finishBlock(2, 0, 10);
    const b2 = tracker.startBlock(3, 'c2');
    tracker.finishBlock(4, 0, 10);
    tracker.startBlock(5, 'c3');
    tracker.finishBlock(6, 0, 10);
    tracker.startBlock(7, 'c4');
    tracker.finishBlock(8, 0, 10);
    tracker.startBlock(9, 'c5');
    tracker.finishBlock(10, 0, 10);

    expect(pruned.map((b) => b.id)).toEqual([b1.id, b2.id]);
    expect(tracker.getBlocks().map((b) => b.command)).toEqual(['c3', 'c4', 'c5']);
  });

  it('auto-closes a still-active block when startBlock is called twice and notifies onAutoClose', () => {
    const autoClosed: BlockRecord[] = [];
    const tracker = new BlockTracker(10, undefined, (closed) => {
      autoClosed.push(closed);
    });

    const first = tracker.startBlock(2, 'first');
    expect(tracker.getActive()).toBe(first);

    const second = tracker.startBlock(7, 'second');
    expect(autoClosed).toEqual([first]);
    expect(first.endLine).toBe(7);
    expect(tracker.getActive()).toBe(second);

    const finished = tracker.finishBlock(10, 0, 120);
    expect(finished).toBe(second);
    expect(tracker.getActive()).toBeNull();
  });
});

describe('BlockTracker extractOutput', () => {
  it('joins lines between outputStartLine and endLine exclusive and trims trailing blank lines', () => {
    const tracker = new BlockTracker();
    tracker.startBlock(10, 'dir', () => 10, 11);
    const block = tracker.finishBlock(16, 0, 80)!;

    const buffer = [
      'prompt line',
      'file-a.txt',
      '',
      'file-b.txt',
      '   ',
      '',
      'next prompt',
    ];
    const output = tracker.extractOutput(block, (y) => buffer[y - 10] ?? '');
    expect(output).toBe('file-a.txt\n\nfile-b.txt');
  });

  it('returns empty string when marker is evicted (getLine() === -1)', () => {
    const tracker = new BlockTracker();
    let startLine = 10;
    tracker.startBlock(10, 'ls', () => startLine, 11);
    const block = tracker.finishBlock(14, 0, 50)!;

    startLine = -1;
    let called = false;
    const output = tracker.extractOutput(block, () => {
      called = true;
      return 'should not read';
    });
    expect(output).toBe('');
    expect(called).toBe(false);
  });

  it('respects marker drift after scrollback eviction both with and without getEndLine', () => {
    const tracker = new BlockTracker();
    let driftedStart = 10;
    tracker.startBlock(10, 'cmd-no-end-fn', () => driftedStart, 11);
    const blockNoEndFn = tracker.finishBlock(14, 0, 50)!;

    // Buffer shifted up by 5 lines (10 -> 5, outputStart 11 -> 6, end 14 -> 9).
    driftedStart = 5;
    const shiftedBuffer: Record<number, string> = {
      5: 'C:\\>cmd-no-end-fn',
      6: 'line-one',
      7: 'line-two',
      8: '   ',
      9: 'C:\\>',
    };
    expect(tracker.extractOutput(blockNoEndFn, (y) => shiftedBuffer[y] ?? '')).toBe(
      'line-one\nline-two',
    );

    let driftedEnd = 24;
    let start2 = 20;
    tracker.startBlock(20, 'cmd-with-end-fn', () => start2, 21);
    const blockWithEndFn = tracker.finishBlock(24, 0, 50, undefined, () => driftedEnd)!;

    start2 = 4;
    driftedEnd = 7;
    const shiftedBuffer2: Record<number, string> = {
      4: 'PS> cmd-with-end-fn',
      5: 'alpha',
      6: 'beta',
      7: 'PS> ',
    };
    expect(tracker.extractOutput(blockWithEndFn, (y) => shiftedBuffer2[y] ?? '')).toBe(
      'alpha\nbeta',
    );

    // Regression (#25): preserve partial final line when endCol > 0 (no trailing newline).
    tracker.startBlock(30, 'printf', () => 30, 31);
    const partialBlock = tracker.finishBlock(31, 0, 10, undefined, () => 31, 5)!;
    expect(
      tracker.extractOutput(partialBlock, () => 'helloPS> '),
    ).toBe('hello');
  });
});

describe('shouldNotify', () => {
  it('follows the notification truth table', () => {
    // Below threshold
    expect(shouldNotify(9999, 10, false, false)).toBe(false);
    // notifyAfterSecs <= 0 disables notifications
    expect(shouldNotify(60_000, 0, false, false)).toBe(false);
    expect(shouldNotify(60_000, -5, false, false)).toBe(false);
    // null duration never notifies
    expect(shouldNotify(null, 10, false, false)).toBe(false);
    // Active tab + focused window never notifies
    expect(shouldNotify(15_000, 10, true, true)).toBe(false);
    // Inactive tab + focused window notifies
    expect(shouldNotify(10_000, 10, false, true)).toBe(true);
    // Active tab + unfocused window notifies
    expect(shouldNotify(10_000, 10, true, false)).toBe(true);
    // Inactive tab + unfocused window notifies
    expect(shouldNotify(25_000, 10, false, false)).toBe(true);
  });
});

describe('formatDuration', () => {
  it('formats null, ms, s, and m s values cleanly', () => {
    expect(formatDuration(null)).toBe('');
    expect(formatDuration(0)).toBe('0ms');
    expect(formatDuration(420)).toBe('420ms');
    expect(formatDuration(3200)).toBe('3.2s');
    expect(formatDuration(59_990)).toBe('1m 0s');
    expect(formatDuration(72_000)).toBe('1m 12s');
  });
});

describe('BlockMetaCoordinator', () => {
  it('pairs blocks by seq even when finish precedes start, end precedes finish, or alt-screen skips occur', () => {
    const applied: Array<{ id: number; meta: CommandEndMeta }> = [];
    const coord = new BlockMetaCoordinator(10, (block, meta) => {
      applied.push({ id: block.id, meta });
    });
    const tracker = new BlockTracker();

    // Case 1: alternate-screen command skipped between two normal commands (no queue drift).
    const b1 = tracker.startBlock(1);
    coord.onBlockStarted(b1);
    coord.onCommandStartEvent(1, 'echo one');
    tracker.finishBlock(2, 0, null);
    coord.onBlockFinished(b1);
    coord.onCommandEndEvent(1, { exitCode: 0, durationMs: 10, command: 'echo one' });

    coord.onSkippedCommandStarted();
    coord.onCommandStartEvent(2, 'vim');
    coord.onSkippedCommandFinished();
    coord.onCommandEndEvent(2, { exitCode: 0, durationMs: 500, command: 'vim' });

    // Case 2: finishBlockSync happens before CommandStart event arrives.
    const b2 = tracker.startBlock(3);
    coord.onBlockStarted(b2);
    tracker.finishBlock(4, 2, null);
    coord.onBlockFinished(b2);
    coord.onCommandEndEvent(3, { exitCode: 2, durationMs: 25, command: 'false' });
    coord.onCommandStartEvent(3, 'false');

    expect(applied).toEqual([
      { id: b1.id, meta: { exitCode: 0, durationMs: 10, command: 'echo one' } },
      { id: b2.id, meta: { exitCode: 2, durationMs: 25, command: 'false' } },
    ]);
    expect(b2.command).toBe('false');
  });

  it('cleans up pruned and auto-closed blocks without leaking stale slots', () => {
    const applied: number[] = [];
    const coord = new BlockMetaCoordinator(10, (block) => {
      applied.push(block.id);
    });
    const tracker = new BlockTracker();
    const b1 = tracker.startBlock(1);
    coord.onBlockStarted(b1);
    coord.onBlockAutoClosed(b1);
    coord.onCommandStartEvent(1, 'orphan');
    coord.onCommandEndEvent(1, { exitCode: 0, durationMs: 5, command: 'orphan' });

    const b2 = tracker.startBlock(2);
    coord.onBlockStarted(b2);
    coord.onBlockPruned(new Set([b2.id]));
    expect(applied).toEqual([]);
  });
});

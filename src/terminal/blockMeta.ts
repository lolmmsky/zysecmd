import type { BlockRecord } from './blocks';

export interface CommandEndMeta {
  exitCode: number | null;
  durationMs: number | null;
  command: string | null;
}

interface PendingStartMeta {
  seq: number;
  command: string | null;
}

type BlockSlot =
  | { kind: 'block'; block: BlockRecord; seq: number | null; finished: boolean }
  | { kind: 'skipped'; seq: number | null; finished: boolean };

/**
 * Coordinates frontend OSC/synthetic command blocks with backend lifecycle events
 * using monotonic `seq` numbers, safely handling:
 * - Events arriving ahead of block creation or completion
 * - Commands skipped in the alternate screen buffer (no FIFO queue drift)
 * - Auto-closed or pruned blocks
 */
export class BlockMetaCoordinator {
  private readonly maxRetained: number;
  private readonly onApplyEnd: (block: BlockRecord, meta: CommandEndMeta) => void;
  private awaitingStartSlots: BlockSlot[] = [];
  private activeSlot: BlockSlot | null = null;
  private unmatchedStartMeta: PendingStartMeta[] = [];
  private finishedSlotsBySeq = new Map<number, BlockSlot>();
  private unmatchedEndMetaBySeq = new Map<number, CommandEndMeta>();

  constructor(
    maxRetained: number,
    onApplyEnd: (block: BlockRecord, meta: CommandEndMeta) => void,
  ) {
    this.maxRetained = Math.max(1, maxRetained);
    this.onApplyEnd = onApplyEnd;
  }

  onBlockStarted(block: BlockRecord): void {
    const slot: BlockSlot = { kind: 'block', block, seq: null, finished: false };
    this.registerStartedSlot(slot);
  }

  onSkippedCommandStarted(): void {
    const slot: BlockSlot = { kind: 'skipped', seq: null, finished: false };
    this.registerStartedSlot(slot);
  }

  private registerStartedSlot(slot: BlockSlot): void {
    if (this.activeSlot) {
      // Auto-settle stale active slot if a new command starts before finish.
      this.settleFinishedSlot(this.activeSlot);
    }
    this.activeSlot = slot;
    const pending = this.unmatchedStartMeta.shift();
    if (pending) {
      slot.seq = pending.seq;
      if (slot.kind === 'block' && pending.command !== null && pending.command.length > 0) {
        slot.block.command = pending.command;
      }
    } else {
      this.awaitingStartSlots.push(slot);
      if (this.awaitingStartSlots.length > this.maxRetained) {
        this.awaitingStartSlots.shift();
      }
    }
  }

  onBlockFinished(block: BlockRecord | null): void {
    if (this.activeSlot && this.activeSlot.kind === 'block' && (!block || this.activeSlot.block.id === block.id)) {
      const slot = this.activeSlot;
      this.activeSlot = null;
      this.settleFinishedSlot(slot);
      return;
    }
    if (!block) return;
    const pendingIdx = this.awaitingStartSlots.findIndex(
      (s) => s.kind === 'block' && s.block.id === block.id,
    );
    if (pendingIdx >= 0) {
      this.settleFinishedSlot(this.awaitingStartSlots[pendingIdx]);
    }
  }

  onSkippedCommandFinished(): void {
    if (this.activeSlot && this.activeSlot.kind === 'skipped') {
      const slot = this.activeSlot;
      this.activeSlot = null;
      this.settleFinishedSlot(slot);
    }
  }

  private settleFinishedSlot(slot: BlockSlot): void {
    slot.finished = true;
    if (slot.seq === null) {
      // Wait for onCommandStartEvent to bind seq and settle immediately.
      return;
    }
    const endMeta = this.unmatchedEndMetaBySeq.get(slot.seq);
    if (endMeta) {
      this.unmatchedEndMetaBySeq.delete(slot.seq);
      if (slot.kind === 'block') {
        this.onApplyEnd(slot.block, endMeta);
      }
      return;
    }
    this.finishedSlotsBySeq.set(slot.seq, slot);
    this.trimMap(this.finishedSlotsBySeq);
  }

  onCommandStartEvent(seq: number, command: string | null): void {
    const slot = this.awaitingStartSlots.shift();
    if (!slot) {
      this.unmatchedStartMeta.push({ seq, command });
      if (this.unmatchedStartMeta.length > this.maxRetained) {
        this.unmatchedStartMeta.shift();
      }
      return;
    }

    slot.seq = seq;
    if (slot.kind === 'block' && command !== null && command.length > 0) {
      slot.block.command = command;
    }
    if (slot.finished) {
      const endMeta = this.unmatchedEndMetaBySeq.get(seq);
      if (endMeta) {
        this.unmatchedEndMetaBySeq.delete(seq);
        if (slot.kind === 'block') {
          this.onApplyEnd(slot.block, endMeta);
        }
      } else {
        this.finishedSlotsBySeq.set(seq, slot);
        this.trimMap(this.finishedSlotsBySeq);
      }
    }
  }

  onCommandEndEvent(seq: number, meta: CommandEndMeta): void {
    const finishedSlot = this.finishedSlotsBySeq.get(seq);
    if (finishedSlot) {
      this.finishedSlotsBySeq.delete(seq);
      if (finishedSlot.kind === 'block') {
        this.onApplyEnd(finishedSlot.block, meta);
      }
      return;
    }
    this.unmatchedEndMetaBySeq.set(seq, meta);
    this.trimMap(this.unmatchedEndMetaBySeq);
  }

  onBlockPruned(droppedIds: ReadonlySet<number>): void {
    this.awaitingStartSlots = this.awaitingStartSlots.filter(
      (s) => s.kind !== 'block' || !droppedIds.has(s.block.id),
    );
    if (this.activeSlot?.kind === 'block' && droppedIds.has(this.activeSlot.block.id)) {
      this.activeSlot = null;
    }
    for (const [seq, slot] of this.finishedSlotsBySeq.entries()) {
      if (slot.kind === 'block' && droppedIds.has(slot.block.id)) {
        this.finishedSlotsBySeq.delete(seq);
      }
    }
  }

  onBlockAutoClosed(closed: BlockRecord): void {
    this.awaitingStartSlots = this.awaitingStartSlots.filter(
      (s) => s.kind !== 'block' || s.block.id !== closed.id,
    );
    if (this.activeSlot?.kind === 'block' && this.activeSlot.block.id === closed.id) {
      this.activeSlot = null;
    }
    for (const [seq, slot] of this.finishedSlotsBySeq.entries()) {
      if (slot.kind === 'block' && slot.block.id === closed.id) {
        this.finishedSlotsBySeq.delete(seq);
      }
    }
  }

  hasActiveSkippedCommand(): boolean {
    return this.activeSlot?.kind === 'skipped';
  }

  reset(): void {
    this.awaitingStartSlots = [];
    this.activeSlot = null;
    this.unmatchedStartMeta = [];
    this.finishedSlotsBySeq.clear();
    this.unmatchedEndMetaBySeq.clear();
  }

  private trimMap<V>(map: Map<number, V>): void {
    while (map.size > this.maxRetained) {
      const oldestKey = map.keys().next().value;
      if (oldestKey === undefined) break;
      map.delete(oldestKey);
    }
  }
}

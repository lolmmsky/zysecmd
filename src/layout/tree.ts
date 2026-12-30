export type SplitDir = 'h' | 'v';
export type FocusDir = 'left' | 'right' | 'up' | 'down';

export interface LeafNode {
  kind: 'leaf';
  id: string;
  paneId: string;
  profile: string;
  cwd: string;
  title: string;
}

export interface SplitNode {
  kind: 'split';
  id: string;
  dir: SplitDir;
  ratio: number;
  a: PaneNode;
  b: PaneNode;
}

export type PaneNode = SplitNode | LeafNode;

export interface TabState {
  id: string;
  title: string;
  root: PaneNode;
  /** References a `LeafNode.id` in `root`; callers also track `paneId` once spawned. */
  activePaneId: string;
  /** References a zoomed `LeafNode.id` in `root`, or `null` when unzoomed. */
  zoomedPaneId: string | null;
  badge: boolean;
}

export type SerializedPaneNode =
  | { kind: 'leaf'; profile: string; cwd: string; title: string }
  | { kind: 'split'; dir: SplitDir; ratio: number; a: SerializedPaneNode; b: SerializedPaneNode };

export interface SerializedTab {
  title: string;
  root: SerializedPaneNode;
}

const MIN_RATIO = 0.15;
const MAX_RATIO = 0.85;
const DEFAULT_RATIO = 0.5;
const EPS = 1e-9;

function clampRatio(ratio: number, nanFallback = DEFAULT_RATIO): number {
  if (Number.isNaN(ratio)) return nanFallback;
  return Math.min(MAX_RATIO, Math.max(MIN_RATIO, ratio));
}

export function splitLeaf(
  root: PaneNode,
  targetId: string,
  dir: SplitDir,
  newLeaf: LeafNode,
  makeSplitId?: () => string,
): PaneNode {
  if (root.kind === 'leaf') {
    if (root.id !== targetId) return root;
    const id = makeSplitId ? makeSplitId() : `split-${targetId}-${newLeaf.id}`;
    return { kind: 'split', id, dir, ratio: DEFAULT_RATIO, a: root, b: newLeaf };
  }

  const nextA = splitLeaf(root.a, targetId, dir, newLeaf, makeSplitId);
  if (nextA !== root.a) {
    return { ...root, a: nextA };
  }

  const nextB = splitLeaf(root.b, targetId, dir, newLeaf, makeSplitId);
  if (nextB !== root.b) {
    return { ...root, b: nextB };
  }

  return root;
}

export function closeLeaf(root: PaneNode, targetId: string): PaneNode | null {
  if (root.kind === 'leaf') {
    return root.id === targetId ? null : root;
  }

  const nextA = closeLeaf(root.a, targetId);
  if (nextA === null) return root.b;
  if (nextA !== root.a) return { ...root, a: nextA };

  const nextB = closeLeaf(root.b, targetId);
  if (nextB === null) return root.a;
  if (nextB !== root.b) return { ...root, b: nextB };

  return root;
}

export function setSplitRatio(root: PaneNode, splitId: string, ratio: number): PaneNode {
  if (Number.isNaN(ratio) || root.kind === 'leaf') return root;

  if (root.id === splitId) {
    const nextRatio = clampRatio(ratio, root.ratio);
    return nextRatio === root.ratio ? root : { ...root, ratio: nextRatio };
  }

  const nextA = setSplitRatio(root.a, splitId, ratio);
  if (nextA !== root.a) return { ...root, a: nextA };

  const nextB = setSplitRatio(root.b, splitId, ratio);
  if (nextB !== root.b) return { ...root, b: nextB };

  return root;
}

interface AdjustResult {
  node: PaneNode;
  found: boolean;
  adjusted: boolean;
}

function adjustNearestSplit(
  node: PaneNode,
  leafId: string,
  targetDir: SplitDir,
  signedDelta: number,
): AdjustResult {
  if (node.kind === 'leaf') {
    return { node, found: node.id === leafId, adjusted: false };
  }

  const resA = adjustNearestSplit(node.a, leafId, targetDir, signedDelta);
  const resB = resA.found
    ? { node: node.b, found: false, adjusted: false }
    : adjustNearestSplit(node.b, leafId, targetDir, signedDelta);

  if (!resA.found && !resB.found) {
    return { node, found: false, adjusted: false };
  }

  if (resA.adjusted || resB.adjusted) {
    const nextNode =
      resA.node !== node.a
        ? { ...node, a: resA.node }
        : resB.node !== node.b
          ? { ...node, b: resB.node }
          : node;
    return { node: nextNode, found: true, adjusted: true };
  }

  if (node.dir === targetDir) {
    const nextRatio = clampRatio(node.ratio + signedDelta, node.ratio);
    const nextNode = nextRatio === node.ratio ? node : { ...node, ratio: nextRatio };
    return { node: nextNode, found: true, adjusted: true };
  }

  return { node, found: true, adjusted: false };
}

export function adjustActiveSplit(
  root: PaneNode,
  leafId: string,
  dir: FocusDir,
  delta = 0.05,
): PaneNode {
  if (Number.isNaN(delta)) return root;
  const targetDir: SplitDir = dir === 'left' || dir === 'right' ? 'h' : 'v';
  const signedDelta = dir === 'left' || dir === 'up' ? -delta : delta;
  return adjustNearestSplit(root, leafId, targetDir, signedDelta).node;
}

interface LeafRect {
  id: string;
  x: number;
  y: number;
  w: number;
  h: number;
}

function collectLeafRects(
  node: PaneNode,
  x: number,
  y: number,
  w: number,
  h: number,
  out: LeafRect[],
): void {
  if (node.kind === 'leaf') {
    out.push({ id: node.id, x, y, w, h });
    return;
  }

  const ratio = clampRatio(node.ratio);
  if (node.dir === 'h') {
    const wa = w * ratio;
    collectLeafRects(node.a, x, y, wa, h, out);
    collectLeafRects(node.b, x + wa, y, w - wa, h, out);
  } else {
    const ha = h * ratio;
    collectLeafRects(node.a, x, y, w, ha, out);
    collectLeafRects(node.b, x, y + ha, w, h - ha, out);
  }
}

export function moveFocus(root: PaneNode, currentLeafId: string, dir: FocusDir): string {
  const rects: LeafRect[] = [];
  collectLeafRects(root, 0, 0, 1, 1, rects);

  const cur = rects.find((r) => r.id === currentLeafId);
  if (!cur) return currentLeafId;

  const curCx = cur.x + cur.w / 2;
  const curCy = cur.y + cur.h / 2;

  let bestId: string | null = null;
  let bestGap = Infinity;
  let bestOverlap = -1;
  let bestCenterDist = Infinity;

  for (const cand of rects) {
    if (cand.id === cur.id) continue;

    const candCx = cand.x + cand.w / 2;
    const candCy = cand.y + cand.h / 2;

    let gap: number;
    let overlap: number;
    let centerDist: number;

    if (dir === 'right') {
      gap = cand.x - (cur.x + cur.w);
      if (gap < -EPS || candCx <= curCx + EPS) continue;
      overlap = Math.min(cur.y + cur.h, cand.y + cand.h) - Math.max(cur.y, cand.y);
      centerDist = Math.abs(candCy - curCy);
    } else if (dir === 'left') {
      gap = cur.x - (cand.x + cand.w);
      if (gap < -EPS || candCx >= curCx - EPS) continue;
      overlap = Math.min(cur.y + cur.h, cand.y + cand.h) - Math.max(cur.y, cand.y);
      centerDist = Math.abs(candCy - curCy);
    } else if (dir === 'down') {
      gap = cand.y - (cur.y + cur.h);
      if (gap < -EPS || candCy <= curCy + EPS) continue;
      overlap = Math.min(cur.x + cur.w, cand.x + cand.w) - Math.max(cur.x, cand.x);
      centerDist = Math.abs(candCx - curCx);
    } else {
      gap = cur.y - (cand.y + cand.h);
      if (gap < -EPS || candCy >= curCy - EPS) continue;
      overlap = Math.min(cur.x + cur.w, cand.x + cand.w) - Math.max(cur.x, cand.x);
      centerDist = Math.abs(candCx - curCx);
    }

    if (overlap <= EPS) continue;

    const clampedGap = Math.max(0, gap);
    const isBetter =
      clampedGap < bestGap - EPS ||
      (Math.abs(clampedGap - bestGap) <= EPS &&
        (overlap > bestOverlap + EPS ||
          (Math.abs(overlap - bestOverlap) <= EPS && centerDist < bestCenterDist - EPS)));

    if (isBetter) {
      bestId = cand.id;
      bestGap = clampedGap;
      bestOverlap = overlap;
      bestCenterDist = centerDist;
    }
  }

  return bestId ?? currentLeafId;
}

export function listLeaves(root: PaneNode): LeafNode[] {
  if (root.kind === 'leaf') return [root];
  return [...listLeaves(root.a), ...listLeaves(root.b)];
}

export function findLeaf(root: PaneNode, id: string): LeafNode | null {
  if (root.kind === 'leaf') return root.id === id ? root : null;
  return findLeaf(root.a, id) ?? findLeaf(root.b, id);
}

function serializeNode(node: PaneNode): SerializedPaneNode {
  if (node.kind === 'leaf') {
    return {
      kind: 'leaf',
      profile: node.profile,
      cwd: node.cwd,
      title: node.title,
    };
  }
  return {
    kind: 'split',
    dir: node.dir,
    ratio: clampRatio(node.ratio),
    a: serializeNode(node.a),
    b: serializeNode(node.b),
  };
}

export function serializeTab(tab: TabState): SerializedTab {
  return {
    title: tab.title,
    root: serializeNode(tab.root),
  };
}

function hydrateNode(node: SerializedPaneNode, makeId: () => string): PaneNode {
  if (node.kind === 'leaf') {
    return {
      kind: 'leaf',
      id: makeId(),
      paneId: '',
      profile: node.profile,
      cwd: node.cwd,
      title: node.title,
    };
  }
  return {
    kind: 'split',
    id: makeId(),
    dir: node.dir,
    ratio: clampRatio(node.ratio),
    a: hydrateNode(node.a, makeId),
    b: hydrateNode(node.b, makeId),
  };
}

export function hydrateTab(s: SerializedTab, makeId: () => string): TabState {
  const id = makeId();
  const root = hydrateNode(s.root, makeId);
  const firstLeaf = listLeaves(root)[0];
  return {
    id,
    title: s.title,
    root,
    activePaneId: firstLeaf.id,
    zoomedPaneId: null,
    badge: false,
  };
}

/** Moves the tab at `fromIndex` to `toIndex`, returning a new array without mutating `tabs`. */
export function reorderTabs<T>(
  tabs: readonly T[],
  fromIndex: number,
  toIndex: number,
): T[] {
  if (
    fromIndex === toIndex ||
    fromIndex < 0 ||
    toIndex < 0 ||
    fromIndex >= tabs.length ||
    toIndex >= tabs.length
  ) {
    return [...tabs];
  }
  const next = [...tabs];
  const [moved] = next.splice(fromIndex, 1);
  next.splice(toIndex, 0, moved);
  return next;
}

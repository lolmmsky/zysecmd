import { describe, expect, it } from 'vitest';
import {
  adjustActiveSplit,
  closeLeaf,
  findLeaf,
  hydrateTab,
  listLeaves,
  moveFocus,
  reorderTabs,
  serializeTab,
  setSplitRatio,
  splitLeaf,
  type LeafNode,
  type PaneNode,
  type SerializedTab,
  type SplitNode,
  type TabState,
} from './tree';

function leaf(id: string, overrides: Partial<LeafNode> = {}): LeafNode {
  return {
    kind: 'leaf',
    id,
    paneId: `pty-${id}`,
    profile: 'cmd',
    cwd: `C:\\work\\${id}`,
    title: `shell-${id}`,
    ...overrides,
  };
}

describe('layout tree', () => {
  it('splitLeaf wraps the target leaf in a 0.5 split without mutating the input', () => {
    const a = leaf('a');
    const b = leaf('b');
    const result = splitLeaf(a, 'a', 'h', b, () => 's1');

    expect(a.kind).toBe('leaf');
    expect(result).toEqual({
      kind: 'split',
      id: 's1',
      dir: 'h',
      ratio: 0.5,
      a,
      b,
    });
  });

  it('splitLeaf splits nested target and returns original root when target is missing', () => {
    const a = leaf('a');
    const b = leaf('b');
    const c = leaf('c');
    const tree = splitLeaf(a, 'a', 'h', b, () => 's1');
    const nested = splitLeaf(tree, 'b', 'v', c, () => 's2') as SplitNode;

    expect(nested.a).toBe(a);
    expect(nested.b).toEqual({
      kind: 'split',
      id: 's2',
      dir: 'v',
      ratio: 0.5,
      a: b,
      b: c,
    });
    expect(splitLeaf(nested, 'missing', 'h', leaf('x'), () => 's3')).toBe(nested);
  });

  it('splitLeaf generates a split id when makeSplitId is omitted', () => {
    const res = splitLeaf(leaf('a'), 'a', 'v', leaf('b')) as SplitNode;
    expect(res.kind).toBe('split');
    expect(res.id.length).toBeGreaterThan(0);
    expect(res.id).not.toBe('a');
    expect(res.id).not.toBe('b');
  });

  it('closeLeaf returns null for the sole leaf and promotes sibling in nested splits', () => {
    const a = leaf('a');
    expect(closeLeaf(a, 'a')).toBeNull();
    expect(closeLeaf(a, 'missing')).toBe(a);

    const b = leaf('b');
    const c = leaf('c');
    const tree: SplitNode = {
      kind: 'split',
      id: 's1',
      dir: 'h',
      ratio: 0.5,
      a,
      b: {
        kind: 'split',
        id: 's2',
        dir: 'v',
        ratio: 0.5,
        a: b,
        b: c,
      },
    };

    const afterCloseB = closeLeaf(tree, 'b') as SplitNode;
    expect(afterCloseB.a).toBe(a);
    expect(afterCloseB.b).toBe(c);
    expect(closeLeaf(tree, 'a')).toBe(tree.b);
    expect(closeLeaf(tree, 'missing')).toBe(tree);
  });

  it('setSplitRatio clamps to [0.15, 0.85] and ignores NaN', () => {
    const tree: SplitNode = {
      kind: 'split',
      id: 's1',
      dir: 'h',
      ratio: 0.5,
      a: leaf('a'),
      b: leaf('b'),
    };

    expect((setSplitRatio(tree, 's1', -1) as SplitNode).ratio).toBe(0.15);
    expect((setSplitRatio(tree, 's1', 2) as SplitNode).ratio).toBe(0.85);
    expect((setSplitRatio(tree, 's1', 0.4) as SplitNode).ratio).toBe(0.4);
    expect((setSplitRatio(tree, 's1', -Infinity) as SplitNode).ratio).toBe(0.15);
    expect((setSplitRatio(tree, 's1', Infinity) as SplitNode).ratio).toBe(0.85);
    expect(setSplitRatio(tree, 's1', Number.NaN)).toBe(tree);
    expect(setSplitRatio(tree, 'missing', 0.3)).toBe(tree);
    expect(tree.ratio).toBe(0.5);
  });

  it('adjustActiveSplit adjusts the nearest enclosing split matching orientation', () => {
    const tree: SplitNode = {
      kind: 'split',
      id: 'outer-h',
      dir: 'h',
      ratio: 0.5,
      a: leaf('a'),
      b: {
        kind: 'split',
        id: 'inner-v',
        dir: 'v',
        ratio: 0.5,
        a: leaf('b'),
        b: leaf('c'),
      },
    };

    const grownDown = adjustActiveSplit(tree, 'b', 'down') as SplitNode;
    expect(grownDown.ratio).toBe(0.5);
    expect((grownDown.b as SplitNode).ratio).toBeCloseTo(0.55);

    const shrunkUp = adjustActiveSplit(tree, 'c', 'up', 0.1) as SplitNode;
    expect((shrunkUp.b as SplitNode).ratio).toBeCloseTo(0.4);

    const shiftedRight = adjustActiveSplit(tree, 'c', 'right', 0.2) as SplitNode;
    expect(shiftedRight.ratio).toBeCloseTo(0.7);
    expect((shiftedRight.b as SplitNode).ratio).toBe(0.5);

    const clampedLeft = adjustActiveSplit(tree, 'a', 'left', 0.9) as SplitNode;
    expect(clampedLeft.ratio).toBe(0.15);

    expect(adjustActiveSplit(tree, 'a', 'up')).toBe(tree);
    expect(adjustActiveSplit(tree, 'missing', 'right')).toBe(tree);
    expect(adjustActiveSplit(tree, 'b', 'right', Number.NaN)).toBe(tree);
  });

  it('moveFocus navigates 2D horizontal and vertical splits and clamps at boundaries', () => {
    const hTree: SplitNode = {
      kind: 'split',
      id: 's1',
      dir: 'h',
      ratio: 0.5,
      a: leaf('left'),
      b: leaf('right'),
    };
    expect(moveFocus(hTree, 'left', 'right')).toBe('right');
    expect(moveFocus(hTree, 'right', 'left')).toBe('left');
    expect(moveFocus(hTree, 'left', 'left')).toBe('left');
    expect(moveFocus(hTree, 'left', 'up')).toBe('left');

    const vTree: SplitNode = {
      kind: 'split',
      id: 's2',
      dir: 'v',
      ratio: 0.5,
      a: leaf('top'),
      b: leaf('bottom'),
    };
    expect(moveFocus(vTree, 'top', 'down')).toBe('bottom');
    expect(moveFocus(vTree, 'bottom', 'up')).toBe('top');
    expect(moveFocus(vTree, 'top', 'up')).toBe('top');

    // Left: a1 (0..0.3), a2 (0.3..1.0); Right: b1 (0..0.5), b2 (0.5..1.0)
    const grid: PaneNode = {
      kind: 'split',
      id: 'root',
      dir: 'h',
      ratio: 0.5,
      a: {
        kind: 'split',
        id: 'left-col',
        dir: 'v',
        ratio: 0.3,
        a: leaf('a1'),
        b: leaf('a2'),
      },
      b: {
        kind: 'split',
        id: 'right-col',
        dir: 'v',
        ratio: 0.5,
        a: leaf('b1'),
        b: leaf('b2'),
      },
    };
    // a2 overlaps b1 by 0.2 and b2 by 0.5 -> should choose b2
    expect(moveFocus(grid, 'a2', 'right')).toBe('b2');
    // a1 only overlaps b1
    expect(moveFocus(grid, 'a1', 'right')).toBe('b1');
    // b2 overlaps a2 only
    expect(moveFocus(grid, 'b2', 'left')).toBe('a2');
    expect(moveFocus(grid, 'b1', 'down')).toBe('b2');
    expect(moveFocus(grid, 'missing', 'right')).toBe('missing');
  });

  it('listLeaves and findLeaf return leaves in order and locate by id', () => {
    const a = leaf('a');
    const b = leaf('b');
    const c = leaf('c');
    const tree: SplitNode = {
      kind: 'split',
      id: 's1',
      dir: 'h',
      ratio: 0.5,
      a: { kind: 'split', id: 's2', dir: 'v', ratio: 0.5, a, b },
      b: c,
    };

    expect(listLeaves(tree).map((n) => n.id)).toEqual(['a', 'b', 'c']);
    expect(findLeaf(tree, 'b')).toBe(b);
    expect(findLeaf(tree, 'nope')).toBeNull();
  });

  it('serializeTab omits runtime ids, badge, zoom, and scrollback; hydrateTab restores fresh ids and clamps ratios', () => {
    const dirtyLeaf = {
      ...leaf('a', { profile: 'pwsh', cwd: 'D:\\repo', title: 'PS' }),
      scrollback: 'SECRET OUTPUT',
    } as LeafNode;
    const tab: TabState = {
      id: 'tab-1',
      title: 'Workspace',
      activePaneId: 'a',
      zoomedPaneId: 'a',
      badge: true,
      root: {
        kind: 'split',
        id: 's1',
        dir: 'h',
        ratio: 0.4,
        a: dirtyLeaf,
        b: leaf('b', { profile: 'git-bash', cwd: 'D:\\logs', title: 'bash' }),
      },
    };

    const serialized = serializeTab(tab);
    const json = JSON.stringify(serialized);
    expect(json).not.toContain('paneId');
    expect(json).not.toContain('pty-a');
    expect(json).not.toContain('badge');
    expect(json).not.toContain('zoomedPaneId');
    expect(json).not.toContain('scrollback');
    expect(json).not.toContain('SECRET OUTPUT');
    expect(json).not.toContain('"id"');

    const corrupted: SerializedTab = {
      title: 'Restored',
      root: {
        kind: 'split',
        dir: 'v',
        ratio: 5.0,
        a: { kind: 'leaf', profile: 'cmd', cwd: 'C:\\a', title: 'one' },
        b: {
          kind: 'split',
          dir: 'h',
          ratio: Number.NaN,
          a: { kind: 'leaf', profile: 'pwsh', cwd: 'C:\\b', title: 'two' },
          b: { kind: 'leaf', profile: 'wsl:Ubuntu', cwd: '/home/u', title: 'three' },
        },
      },
    };

    let seq = 0;
    const hydrated = hydrateTab(corrupted, () => `id-${++seq}`);
    const leaves = listLeaves(hydrated.root);

    expect(hydrated.title).toBe('Restored');
    expect(hydrated.zoomedPaneId).toBeNull();
    expect(hydrated.badge).toBe(false);
    expect(hydrated.activePaneId).toBe(leaves[0].id);
    expect(hydrated.root.kind).toBe('split');
    expect((hydrated.root as SplitNode).ratio).toBe(0.85);
    expect(((hydrated.root as SplitNode).b as SplitNode).ratio).toBe(0.5);
    expect(leaves.map((l) => l.paneId)).toEqual(['', '', '']);
    expect(leaves.map((l) => l.profile)).toEqual(['cmd', 'pwsh', 'wsl:Ubuntu']);
    expect(leaves.map((l) => l.cwd)).toEqual(['C:\\a', 'C:\\b', '/home/u']);
    expect(new Set([hydrated.id, ...leaves.map((l) => l.id)]).size).toBe(4);
  });

  it('reorderTabs moves items immutably and ignores out-of-range or equal indices', () => {
    const src = ['a', 'b', 'c', 'd'];
    expect(reorderTabs(src, 0, 2)).toEqual(['b', 'c', 'a', 'd']);
    expect(reorderTabs(src, 3, 1)).toEqual(['a', 'd', 'b', 'c']);
    expect(reorderTabs(src, 1, 1)).toEqual(src);
    expect(reorderTabs(src, -1, 2)).toEqual(src);
    expect(reorderTabs(src, 1, 4)).toEqual(src);
    expect(src).toEqual(['a', 'b', 'c', 'd']);
  });
});

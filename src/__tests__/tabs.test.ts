// 标签栏纯模型：增删、去重、关闭后的邻居与环绕切换。
import { describe, expect, it } from 'vitest';
import {
  cycleTab,
  findTabByPath,
  neighborAfterClose,
  patchTab,
  removeTab,
  samePath,
  upsertTab,
  type TabMeta,
} from '../tabs';

const tab = (id: number, path: string | null = null, dirty = false): TabMeta => ({ id, path, dirty });

describe('tabs 模型', () => {
  it('按 id 新增 / 更新，位置不变', () => {
    let tabs = [tab(1, 'a.md'), tab(2, 'b.md')];
    tabs = upsertTab(tabs, tab(3, 'c.md'));
    expect(tabs.map((t) => t.id)).toEqual([1, 2, 3]);

    tabs = upsertTab(tabs, tab(2, 'b2.md', true));
    expect(tabs.map((t) => t.id)).toEqual([1, 2, 3]);
    expect(tabs[1]).toMatchObject({ path: 'b2.md', dirty: true });
  });

  it('按路径查重时统一斜杠与大小写', () => {
    const tabs = [tab(1, 'C:\\Docs\\A.md'), tab(2, 'notes.md')];
    expect(findTabByPath(tabs, 'c:/docs/a.md')?.id).toBe(1);
    expect(findTabByPath(tabs, 'C:\\DOCS\\B.MD')).toBeNull();
    expect(samePath(null, 'a.md')).toBe(false);
    expect(findTabByPath(tabs, null)).toBeNull();
  });

  it('更新与移除都不改原数组', () => {
    const tabs = [tab(1, 'a.md'), tab(2, 'b.md')];
    const patched = patchTab(tabs, 2, { dirty: true, path: 'new.md' });
    expect(patched[1]).toMatchObject({ path: 'new.md', dirty: true });
    expect(tabs[1]).toMatchObject({ path: 'b.md', dirty: false });
    expect(patched).not.toBe(tabs);

    const removed = removeTab(tabs, 1);
    expect(removed.map((t) => t.id)).toEqual([2]);
    expect(tabs.map((t) => t.id)).toEqual([1, 2]);
  });

  it('关闭后的邻居：优先右边，没有就左边', () => {
    const tabs = [tab(1), tab(2), tab(3)];
    expect(neighborAfterClose(tabs, 2)).toBe(3);
    expect(neighborAfterClose(tabs, 3)).toBe(2);
    expect(neighborAfterClose(tabs, 1)).toBe(2);
    expect(neighborAfterClose([tab(1)], 1)).toBeNull();
  });

  it('循环切换标签', () => {
    const tabs = [tab(1), tab(2), tab(3)];
    expect(cycleTab(tabs, 1, 1)).toBe(2);
    expect(cycleTab(tabs, 3, 1)).toBe(1);
    expect(cycleTab(tabs, 1, -1)).toBe(3);
    expect(cycleTab([tab(1)], 1, 1)).toBeNull();
  });
});

// 标签栏的纯数据模型：不碰 DOM、不碰 IPC，Node 里可直接测。
//
// 前端只保存「标签有哪些、哪个活动、各自脏不脏 / 对应哪个路径」这份薄状态；
// 文档正文、撤销栈与光标都在后端各自的 Session 里，标签切换只是换一份快照。
// 把增删改与环绕切换放在这里，是为了让 editor.ts 里的接线保持直白。
'use strict';

/** 一个标签的显示状态。`id` 是后端分配的 doc_id，所有文档级 IPC 都带它。 */
export interface TabMeta {
  id: number;
  /** 文档路径；未命名文档为 null。 */
  path: string | null;
  dirty: boolean;
}

/** 两个路径是否指同一个文件（与 filetree.ts 的 samePath 同一套判据）。 */
export function samePath(a: string | null, b: string | null): boolean {
  if (!a || !b) return false;
  return a.replace(/\\/g, '/').toLowerCase() === b.replace(/\\/g, '/').toLowerCase();
}

/** 按 id 找标签。 */
export function findTab(tabs: readonly TabMeta[], id: number): TabMeta | null {
  return tabs.find((tab) => tab.id === id) ?? null;
}

/** 按路径找已经打开的标签：同一个文件不重复开标签。 */
export function findTabByPath(tabs: readonly TabMeta[], path: string | null): TabMeta | null {
  if (!path) return null;
  return tabs.find((tab) => samePath(tab.path, path)) ?? null;
}

/**
 * 加入一个标签；同 id 已存在时只更新它的路径与脏标记（保持原位置）。
 * 返回新数组，不改入参。
 */
export function upsertTab(tabs: readonly TabMeta[], next: TabMeta): TabMeta[] {
  const index = tabs.findIndex((tab) => tab.id === next.id);
  if (index < 0) return [...tabs, { ...next }];
  return tabs.map((tab, i) => (i === index ? { ...tab, ...next } : tab));
}

/** 移除一个标签，返回新数组。 */
export function removeTab(tabs: readonly TabMeta[], id: number): TabMeta[] {
  return tabs.filter((tab) => tab.id !== id);
}

/** 更新某个标签的局部字段；找不到就原样返回。 */
export function patchTab(
  tabs: readonly TabMeta[],
  id: number,
  patch: Partial<Pick<TabMeta, 'path' | 'dirty'>>,
): TabMeta[] {
  let changed = false;
  const next = tabs.map((tab) => {
    if (tab.id !== id) return tab;
    const merged = { ...tab, ...patch };
    if (merged.path === tab.path && merged.dirty === tab.dirty) return tab;
    changed = true;
    return merged;
  });
  return changed ? next : (tabs as TabMeta[]);
}

/**
 * 关掉当前标签后该切到谁：优先右边的邻居，没有就左边的；窗口里没有标签时
 * 返回 null（由调用方补一份空文档）。
 */
export function neighborAfterClose(tabs: readonly TabMeta[], closedId: number): number | null {
  const index = tabs.findIndex((tab) => tab.id === closedId);
  const rest = tabs.filter((tab) => tab.id !== closedId);
  if (!rest.length) return null;
  if (index < 0) return rest[0].id;
  return rest[Math.min(index, rest.length - 1)].id;
}

/** 循环切换到下一个 / 上一个标签；只有一个标签或找不到当前时返回 null。 */
export function cycleTab(
  tabs: readonly TabMeta[],
  activeId: number,
  delta: number,
): number | null {
  if (tabs.length < 2) return null;
  const index = tabs.findIndex((tab) => tab.id === activeId);
  if (index < 0) return tabs[0].id;
  const next = (index + delta + tabs.length) % tabs.length;
  return tabs[next].id;
}

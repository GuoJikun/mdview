// 文件侧栏的管理操作：新建文件 / 文件夹、重命名、删除、在资源管理器中显示。
// 用真实 DOM + 模拟 IPC，验证输入框提交后带着正确的参数调用宿主命令。
import { expect, it, vi } from 'vitest';

const h = vi.hoisted(() => {
  const calls: { cmd: string; args: Record<string, unknown> }[] = [];
  const root = 'C:\\ws';
  const listingOf = (path: string) => {
    if (path === root) {
      return {
        path: root,
        name: 'ws',
        entries: [
          { name: '子目录', path: `${root}\\子目录`, dir: true },
          { name: 'a.md', path: `${root}\\a.md`, dir: false },
        ],
        truncated: false,
      };
    }
    return {
      path,
      name: path.split('\\').pop(),
      entries: [{ name: '内.md', path: `${root}\\子目录\\内.md`, dir: false }],
      truncated: false,
    };
  };
  return { calls, root, listingOf };
});

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async (cmd: string, args?: Record<string, unknown>) => {
    const payload = (args ?? {}) as Record<string, unknown>;
    h.calls.push({ cmd, args: payload });
    if (cmd === 'open_folder' || cmd === 'read_folder') {
      return h.listingOf(String(payload.path ?? h.root));
    }
    if (cmd === 'create_workspace_file') {
      return { name: '新建.md', path: `${h.root}\\新建.md`, dir: false };
    }
    if (cmd === 'create_workspace_folder') {
      return { name: '新目录', path: `${h.root}\\新目录`, dir: true };
    }
    if (cmd === 'rename_workspace_entry') {
      const newName = String(payload.newName);
      return {
        name: newName.endsWith('.md') ? newName : `${newName}.md`,
        path: `${h.root}\\${newName.endsWith('.md') ? newName : `${newName}.md`}`,
        dir: false,
      };
    }
    if (cmd === 'delete_workspace_entry') return true;
    if (cmd === 'search_workspace') {
      return {
        hits: [
          {
            path: `${h.root}\\a.md`,
            name: 'a.md',
            line: 2,
            column: 3,
            byte: 42,
            preview: '正文关键词在后',
          },
        ],
        truncated: false,
        files_scanned: 1,
      };
    }
    return null;
  }),
}));

it('侧栏可新建、重命名、删除、刷新并在资源管理器中显示', async () => {
  document.body.innerHTML = `
    <aside id="files"></aside>
    <div id="files-scroll"><div id="files-scroll-thumb"></div></div>
  `;
  const files = await import('../files.ts');
  const opened: { path: string; goto?: { byte: number } }[] = [];
  const toasts: string[] = [];
  files.initFileTree({
    open: (path, goto) => opened.push({ path, goto }),
    toast: (text) => toasts.push(text),
  });
  await window.__mdviewOpenWorkspace!(h.root);
  await vi.waitFor(() => {
    expect(document.querySelectorAll('#files .ft-row').length).toBe(2);
  });

  const inputOf = () =>
    document.querySelector<HTMLInputElement>('#files .ft-input')!;
  const pressEnter = () =>
    inputOf().dispatchEvent(
      new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }),
    );
  const clickAction = (selector: string, scope: ParentNode = document) =>
    scope.querySelector<HTMLElement>(selector)!.click();

  // 1. 顶部按钮新建文件：输入名字回车 → 调命令 → 刷新并打开新文件
  clickAction('.ft-head [data-ft-act="new-file"]');
  expect(inputOf()).toBeTruthy();
  inputOf().value = '新建';
  inputOf().dispatchEvent(new Event('input', { bubbles: true }));
  pressEnter();
  await vi.waitFor(() => {
    expect(h.calls.some((c) => c.cmd === 'create_workspace_file')).toBe(true);
  });
  const created = h.calls.find((c) => c.cmd === 'create_workspace_file')!;
  expect(created.args).toMatchObject({ root: h.root, dir: h.root, name: '新建' });
  await vi.waitFor(() => {
    expect(opened).toEqual([{ path: `${h.root}\\新建.md`, goto: undefined }]);
  });

  // 2. 行内重命名：输入框预填原名，回车提交新名字
  const row = Array.from(document.querySelectorAll<HTMLElement>('#files .ft-row')).find(
    (el) => (el.textContent ?? '').includes('a.md'),
  )!;
  clickAction('[data-ft-act="rename"]', row);
  expect(inputOf().value).toBe('a.md');
  inputOf().value = 'b';
  inputOf().dispatchEvent(new Event('input', { bubbles: true }));
  pressEnter();
  await vi.waitFor(() => {
    expect(h.calls.some((c) => c.cmd === 'rename_workspace_entry')).toBe(true);
  });
  expect(h.calls.find((c) => c.cmd === 'rename_workspace_entry')!.args).toMatchObject({
    root: h.root,
    path: `${h.root}\\a.md`,
    newName: 'b',
  });

  // 3. 在资源管理器中显示
  await vi.waitFor(() => {
    const rows = Array.from(document.querySelectorAll<HTMLElement>('#files .ft-row'));
    const target = rows.find((el) => (el.textContent ?? '').includes('a.md'))!;
    if (!target) throw new Error('rows=' + JSON.stringify(rows.map((r) => [r.dataset.path, r.textContent])));
    clickAction('[data-ft-act="reveal"]', target);
  });
  await vi.waitFor(() => {
    expect(h.calls.some((c) => c.cmd === 'reveal_workspace_entry')).toBe(true);
  });
  expect(h.calls.find((c) => c.cmd === 'reveal_workspace_entry')!.args).toEqual({
    path: `${h.root}\\a.md`,
  });

  // 4. 删除：确认交给宿主弹窗，前端只负责拿到结果后刷新并提示
  const target = Array.from(document.querySelectorAll<HTMLElement>('#files .ft-row')).find(
    (el) => (el.textContent ?? '').includes('a.md'),
  )!;
  clickAction('[data-ft-act="delete"]', target);
  await vi.waitFor(() => {
    expect(h.calls.some((c) => c.cmd === 'delete_workspace_entry')).toBe(true);
  });
  expect(h.calls.find((c) => c.cmd === 'delete_workspace_entry')!.args).toEqual({
    root: h.root,
    path: `${h.root}\\a.md`,
  });
  await vi.waitFor(() => {
    expect(toasts.some((t) => t.includes('已删除'))).toBe(true);
  });

  // 5. 新建文件夹：在目录行上点「在此新建文件夹」先展开目录再输入
  const dirRow = Array.from(document.querySelectorAll<HTMLElement>('#files .ft-row')).find(
    (el) => (el.textContent ?? '').includes('子目录'),
  )!;
  clickAction('[data-ft-act="new-folder"]', dirRow);
  await vi.waitFor(() => {
    expect(inputOf()).toBeTruthy();
  });
  inputOf().value = '新目录';
  inputOf().dispatchEvent(new Event('input', { bubbles: true }));
  pressEnter();
  await vi.waitFor(() => {
    expect(h.calls.some((c) => c.cmd === 'create_workspace_folder')).toBe(true);
  });
  expect(h.calls.find((c) => c.cmd === 'create_workspace_folder')!.args).toMatchObject({
    root: h.root,
    dir: `${h.root}\\子目录`,
    name: '新目录',
  });

  // 6. 刷新按钮重新读取根目录
  const before = h.calls.filter((c) => c.cmd === 'read_folder').length;
  clickAction('.ft-head [data-ft-act="refresh"]');
  await vi.waitFor(() => {
    expect(h.calls.filter((c) => c.cmd === 'read_folder').length).toBeGreaterThan(before);
  });

  // 7. 工作区搜索：输入查询回车 → 命中列表 → 点击带字节偏移打开
  const search = document.querySelector<HTMLInputElement>('#files .ft-search')!;
  search.value = '关键词';
  search.dispatchEvent(new Event('input', { bubbles: true }));
  search.dispatchEvent(
    new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }),
  );
  await vi.waitFor(() => {
    expect(document.querySelectorAll('#files .ft-hit').length).toBe(1);
  });
  expect(h.calls.find((c) => c.cmd === 'search_workspace')!.args).toMatchObject({
    root: h.root,
    query: '关键词',
    caseSensitive: false,
  });
  document.querySelector<HTMLElement>('#files .ft-hit')!.click();
  expect(opened[opened.length - 1]).toEqual({
    path: `${h.root}\\a.md`,
    goto: { byte: 42 },
  });
  // 清空搜索回到文件树（子目录展开后多出内.md，共 3 行）
  search.value = '';
  search.dispatchEvent(new Event('input', { bubbles: true }));
  await vi.waitFor(() => {
    expect(document.querySelectorAll('#files .ft-row').length).toBe(3);
  });
});

// 回归：阅读视图可以查找，但“替换当前 / 全部替换”绝不能修改内核文档。
import { expect, it, vi } from 'vitest';

const h = vi.hoisted(() => ({
  source: '正文',
  dispatchCalls: [] as Record<string, unknown>[],
}));

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async (cmd: string, args?: { message?: Record<string, unknown> }) => {
    if (cmd === 'dispatch' && args?.message) {
      h.dispatchCalls.push(args.message);
      return {
        revision: 1,
        dirty: false,
        words: 2,
        caret: null,
        selection: null,
        outline: [],
        path: null,
        source: h.source,
        conflict: false,
        saved: false,
        needs_path: false,
      };
    }
    const snapshot = () => ({
      revision: 1,
      path: null,
      dirty: false,
      stops: 3,
      words: 2,
      blocks: [{
        id: 0,
        base: 0,
        end: 2,
        html: '<section class="blk" data-bb="0" data-be="2">'
          + '<span data-b="0" data-a="1" data-byte="0">正</span>'
          + '<span data-b="1" data-a="1" data-byte="3">文</span>'
          + '<span class="eob" data-b="2" data-byte="6"></span>'
          + '</section>',
      }],
      caret: { stop: 0, char_offset: 0, block: 0, visual: 0 },
      selection: null,
      outline: [],
      source: h.source,
      encoding: 'utf-8',
    });
    if (cmd === 'list_docs') return [{ doc_id: 1, snapshot: snapshot() }];
    if (cmd === 'snapshot') return snapshot();
    if (cmd === 'recent_files') return [];
    if (cmd === 'backup_recovery') return [];
    if (cmd === 'ready') return 1;
    return null;
  }),
}));

vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn(async () => () => {}),
}));

it('阅读视图屏蔽两种替换，源码视图仍可替换', async () => {
  document.body.innerHTML = `
    <div id="vscroll"><div id="vscroll-thumb"></div></div>
    <div id="hscroll"><div id="hscroll-thumb"></div></div>
    <nav id="outline"></nav>
    <div id="outline-scroll"><div id="outline-scroll-thumb"></div></div>
    <div id="doc" tabindex="-1" spellcheck="false"></div>
    <textarea id="source" spellcheck="false"></textarea>
    <div id="caret"></div>
    <div id="preedit"></div>
    <div id="findbar" hidden>
      <button class="find-expand" data-find="toggle-replace"></button>
      <input id="find-input"><span id="find-count"></span>
      <button data-find="prev"></button><button data-find="next"></button>
      <div id="find-replace-row" hidden>
        <input id="replace-input">
        <button data-find="replace"></button>
        <button data-find="replace-all"></button>
      </div>
    </div>
    <div id="find-menu" hidden></div>
    <div id="linkedit" hidden><input id="link-url"><input id="link-text"></div>
    <textarea id="ime" rows="1"></textarea>
    <div id="bar"></div>
    <div id="vue-app"></div>
  `;

  await import('../editor.ts');
  await vi.waitFor(() => {
    expect(document.getElementById('doc')!.children.length).toBe(1);
  });

  const run = window.__mdviewRunAction!;
  run('mode-reading');
  run('replace');
  const query = document.getElementById('find-input') as HTMLInputElement;
  const replacement = document.getElementById('replace-input') as HTMLInputElement;
  query.value = '正文';
  replacement.value = '改后';
  query.dispatchEvent(new Event('input', { bubbles: true }));

  await vi.waitFor(() => {
    expect(document.getElementById('find-count')!.textContent).toBe('1/1');
    expect(h.dispatchCalls.some((message) => message.kind === 'select')).toBe(true);
  });
  h.dispatchCalls.length = 0;

  document.querySelector<HTMLButtonElement>('[data-find="replace"]')!.click();
  document.querySelector<HTMLButtonElement>('[data-find="replace-all"]')!.click();
  expect(
    h.dispatchCalls.filter((message) => ['insertText', 'replaceSource'].includes(String(message.kind))),
  ).toEqual([]);

  // 守卫只针对阅读视图，不能把正常的源码编辑一并禁掉。
  run('mode-source');
  h.dispatchCalls.length = 0;
  document.querySelector<HTMLButtonElement>('[data-find="replace-all"]')!.click();
  await vi.waitFor(() => {
    expect(h.dispatchCalls.some((message) => message.kind === 'replaceSource')).toBe(true);
  });
  const replaced = h.dispatchCalls.find((message) => message.kind === 'replaceSource')!;
  expect(replaced.text).toBe('改后');
});

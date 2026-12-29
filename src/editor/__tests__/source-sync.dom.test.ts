// 回归：源码视图的 120ms 去抖不能成为文件操作的竞态窗口。
//
// 输入后立刻新建 / 打开 / 重载 / 另存为 / 关窗时，宿主必须先收到最新
// replaceSource，再读取 dirty 或写盘；否则旧内容会丢失，甚至写进新会话。
import { expect, it, vi } from 'vitest';

const h = vi.hoisted(() => ({
  source: '旧内容',
  dirty: false,
  path: '/old.md' as string | null,
  revision: 1,
  events: [] as string[],
  hostDirty: {} as Record<string, boolean>,
  savedSource: '',
  confirmDirty: false,
  forceClosed: false,
  listeners: {} as Record<string, () => void>,
}));

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async (cmd: string, args?: {
    message?: { kind: string; text?: string; path?: string };
  }) => {
    const reply = (extra: Record<string, unknown> = {}) => ({
      revision: ++h.revision,
      dirty: h.dirty,
      words: 0,
      caret: { stop: 0, char_offset: 0, block: 0, visual: 0 },
      selection: null,
      outline: [],
      path: h.path,
      source: h.source,
      conflict: false,
      saved: false,
      needs_path: false,
      ...extra,
    });
    const snapshot = () => ({
      revision: h.revision,
      path: h.path,
      dirty: h.dirty,
      stops: 2,
      words: 0,
      blocks: [{
        id: 0,
        base: 0,
        end: 2,
        html: '<section class="blk" data-bb="0" data-be="2">'
          + '<span data-b="0" data-a="1" data-byte="0">旧</span>'
          + '<span class="eob" data-b="1" data-byte="3"></span>'
          + '</section>',
      }],
      caret: { stop: 0, char_offset: 0, block: 0, visual: 0 },
      selection: null,
      outline: [],
      source: h.source,
      encoding: 'utf-8',
    });

    if (cmd !== 'dispatch') h.events.push(cmd);
    switch (cmd) {
      case 'list_docs': return [{ doc_id: 1, snapshot: snapshot() }];
      case 'snapshot': return snapshot();
      case 'dispatch': {
        const message = args!.message!;
        h.events.push(`dispatch:${message.kind}`);
        if (message.kind === 'replaceSource') {
          h.source = message.text!;
          h.dirty = true;
        }
        if (message.kind === 'saveTo') {
          h.savedSource = h.source;
          h.path = message.path!;
          h.dirty = false;
          return reply({ saved: true });
        }
        return reply();
      }
      case 'new_file':
      case 'open_file':
      case 'reload_file':
        h.hostDirty[cmd] = h.dirty;
        return null; // 模拟用户取消，保留当前会话供下一项检查
      case 'pick_save_path': return '/next.md';
      case 'recent_files': return [];
      case 'backup_recovery': return [];
      case 'write_backup': return false;
      case 'ready': return 1;
      case 'confirm_discard':
        h.confirmDirty = h.dirty;
        return true;
      case 'force_close':
        h.forceClosed = true;
        return null;
      default: return null;
    }
  }),
}));

vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn(async (event: string, callback: () => void) => {
    h.listeners[event] = callback;
    return () => {};
  }),
}));

it('源码编辑先于所有换文档、另存为与关窗操作到达宿主', async () => {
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
      <div class="find-row"><input id="find-input"><span id="find-count">0/0</span></div>
      <div id="find-replace-row" hidden><input id="replace-input"></div>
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
    expect(h.listeners['close-requested']).toBeTypeOf('function');
  });

  const run = window.__mdviewRunAction!;
  const src = document.getElementById('source') as HTMLTextAreaElement;
  run('mode-source');
  await vi.waitFor(() => {
    expect(h.events).toContain('dispatch:setMode');
  });

  for (const [action, command] of [
    ['new-file', 'new_file'],
    ['open-file', 'open_file'],
    ['reload-file', 'reload_file'],
  ] as const) {
    h.events.length = 0;
    const text = `${action} 前的最新源码`;
    src.value = text;
    src.dispatchEvent(new Event('input', { bubbles: true }));
    run(action); // 不等待 120ms 去抖，直接触发文件操作

    await vi.waitFor(() => {
      expect(h.events).toContain(command);
    });
    expect(h.events[0]).toBe('dispatch:replaceSource');
    expect(h.events.indexOf('dispatch:replaceSource')).toBeLessThan(h.events.indexOf(command));
    expect(h.hostDirty[command]).toBe(true);
    expect(h.source).toBe(text);
  }

  h.events.length = 0;
  src.value = '另存为必须包含这段文字';
  src.dispatchEvent(new Event('input', { bubbles: true }));
  run('save-as');
  await vi.waitFor(() => {
    expect(h.savedSource).toBe('另存为必须包含这段文字');
  });
  expect(h.events.indexOf('dispatch:replaceSource')).toBeLessThan(
    h.events.indexOf('dispatch:saveTo'),
  );

  h.events.length = 0;
  src.value = '关窗前还没过去 120ms 的编辑';
  src.dispatchEvent(new Event('input', { bubbles: true }));
  h.listeners['close-requested']();
  await vi.waitFor(() => {
    expect(h.forceClosed).toBe(true);
  });
  expect(h.events[0]).toBe('dispatch:replaceSource');
  expect(h.events.indexOf('dispatch:replaceSource')).toBeLessThan(
    h.events.indexOf('confirm_discard'),
  );
  expect(h.confirmDirty).toBe(true);
});

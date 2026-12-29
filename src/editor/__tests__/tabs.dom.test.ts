// 多标签前端接线：所有文档级 IPC 都必须带正确的 docId，标签切换与关闭
// 不能把 A 标签的内容/脏标记串到 B 标签上。
import { expect, it, vi } from 'vitest';

const h = vi.hoisted(() => {
  interface Doc {
    source: string;
    dirty: boolean;
    path: string | null;
    revision: number;
  }
  const docs = new Map<number, Doc>([
    [1, { source: '甲', dirty: false, path: '/a.md', revision: 1 }],
    [2, { source: '乙', dirty: false, path: '/b.md', revision: 1 }],
  ]);
  const dispatchCalls: { docId: number; message: { kind: string; text?: string } }[] = [];
  const snapshotCalls: number[] = [];
  const closeCalls: number[] = [];

  const escaped = (ch: string) =>
    ch.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');

  const buildSnapshot = (docId: number) => {
    const doc = docs.get(docId)!;
    const chars = Array.from(doc.source);
    const spans = chars
      .map(
        (ch, i) =>
          `<span data-b="${i}" data-a="${i + 1}" data-byte="${i}">${escaped(ch)}</span>`,
      )
      .join('');
    const html =
      `<section class="blk" data-bb="0" data-be="${chars.length}">` +
      spans +
      `<span class="eob" data-b="${chars.length}" data-byte="${chars.length}"></span>` +
      `</section>`;
    return {
      revision: doc.revision,
      path: doc.path,
      dirty: doc.dirty,
      stops: chars.length + 1,
      words: chars.length,
      blocks: [{ id: 0, base: 0, end: chars.length, html }],
      caret: { stop: 0, char_offset: 0, block: 0, visual: 0 },
      selection: null,
      outline: [],
      source: doc.source,
      encoding: 'utf-8',
    };
  };

  return { docs, dispatchCalls, snapshotCalls, closeCalls, buildSnapshot };
});

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async (cmd: string, args?: Record<string, unknown>) => {
    if (cmd === 'list_docs') {
      return [1, 2].map((id) => ({ doc_id: id, snapshot: h.buildSnapshot(id) }));
    }
    if (cmd === 'snapshot') {
      const docId = args!.docId as number;
      h.snapshotCalls.push(docId);
      return h.buildSnapshot(docId);
    }
    if (cmd === 'dispatch') {
      const docId = args!.docId as number;
      const message = args!.message as { kind: string; text?: string };
      const doc = h.docs.get(docId)!;
      h.dispatchCalls.push({ docId, message });
      if (message.kind === 'insertText') {
        doc.source += message.text ?? '';
        doc.dirty = true;
        doc.revision += 1;
      } else if (message.kind === 'replaceSource') {
        doc.source = message.text ?? '';
        doc.dirty = true;
        doc.revision += 1;
      }
      return {
        revision: doc.revision,
        dirty: doc.dirty,
        words: doc.source.length,
        full: h.buildSnapshot(docId).blocks,
        caret: { stop: 0, char_offset: 0, block: 0, visual: 0 },
        selection: null,
        outline: [],
        path: doc.path,
        source: doc.source,
        conflict: false,
        saved: false,
        needs_path: false,
      };
    }
    if (cmd === 'close_tab') {
      const docId = args!.docId as number;
      h.closeCalls.push(docId);
      h.docs.delete(docId);
      return { closed: true, replacement: null };
    }
    if (cmd === 'recent_files' || cmd === 'backup_recovery') return [];
    if (cmd === 'ready') return 1;
    if (cmd === 'write_backup') return false;
    return null;
  }),
}));

vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn(async () => () => {}),
}));

it('标签切换与关闭按 docId 走 IPC，两个标签互不串状态', async () => {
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
    <div id="linkedit" hidden><input id="link-url"><input id="link-text"></div>
    <textarea id="ime" rows="1"></textarea>
    <div id="bar"></div>
    <div id="vue-app"></div>
  `;

  await import('../editor.ts');
  await vi.waitFor(() => {
    expect(document.getElementById('doc')!.textContent).toBe('甲');
  });
  expect(document.documentElement.classList.contains('has-tabs')).toBe(true);

  const run = window.__mdviewRunAction!;
  run('tab-select:2');
  await vi.waitFor(() => {
    expect(document.getElementById('doc')!.textContent).toBe('乙');
  });
  expect(h.snapshotCalls).toContain(2);

  // 在标签 2 里输入：dispatch 必须带 docId=2
  window.dispatchEvent(
    new KeyboardEvent('keydown', { key: 'X', bubbles: true, cancelable: true }),
  );
  await vi.waitFor(() => {
    expect(document.getElementById('doc')!.textContent).toBe('乙X');
  });
  const typed = h.dispatchCalls.filter((call) => call.message.kind === 'insertText');
  expect(typed.map((call) => call.docId)).toEqual([2]);
  expect(h.docs.get(2)).toMatchObject({ source: '乙X', dirty: true });
  expect(h.docs.get(1)).toMatchObject({ source: '甲', dirty: false });

  // 切回标签 1：内容没被标签 2 的输入污染
  run('tab-select:1');
  await vi.waitFor(() => {
    expect(document.getElementById('doc')!.textContent).toBe('甲');
  });
  expect(h.docs.get(1)).toMatchObject({ source: '甲', dirty: false });

  // 关闭标签 1 后自动切到右邻居标签 2，且看到的是它自己的内容
  run('tab-close:1');
  await vi.waitFor(() => {
    expect(document.getElementById('doc')!.textContent).toBe('乙X');
  });
  expect(h.closeCalls).toEqual([1]);
  expect(document.documentElement.classList.contains('has-tabs')).toBe(false);
});

// 文件侧栏（工作区）。左侧那一列在「大纲」之上再叠一块：上面跟进工作区里的
// Markdown 目录树，下面仍是大纲——大纲跟当前文档，文件树跟工作区。
//
// 约束：
// 1. **打开文件仍走 `open_file`**：树里点一个文件与「最近打开」「拖放」用的是
//    同一条路径（`initFileTree` 传进来的 `open`），未保存改动的确认完全一致。
// 2. **懒展开**：只有第一次点开某个目录时才向后端要子项，见 `workspace.rs`。
// 3. **工作区只是视图状态**：内核与 `Session` 不知道它的存在，所以根路径记在
//    localStorage，启动时尝试恢复；目录不在了就静静忘掉，不打扰用户。
// 4. **管理操作走宿主命令**：新建 / 重命名 / 删除 / 在资源管理器中显示都在
//    Rust 侧做校验与磁盘操作；这里只负责输入框与刷新树。改名 / 删除由宿主
//    广播 `workspace-changed`，其它窗口的侧栏与标签路径也一起跟上。
import { invoke } from '@tauri-apps/api/core';
import { zh } from './i18n/zh-CN';
import {
  attachChildren,
  findNode,
  flatten,
  fromEntries,
  samePath,
  type Entry,
  type FileNode,
} from './filetree';

/** 后端 `read_folder` / `open_folder` 的返回体。 */
interface Listing {
  path: string;
  name: string;
  entries: Entry[];
  truncated: boolean;
}

/** `workspace-changed` 事件的负载（与 `src-tauri/src/main.rs` 的 WorkspaceChange 同构）。 */
export interface WorkspaceChange {
  action: string;
  old: string;
  new: string | null;
}

export interface FileTreeOptions {
  /** 点开一个文件时怎么打开（editor.ts 传 `openPath`，走同一条 IPC）。 */
  open: (path: string, goto?: { byte: number }) => void;
  /** 出错时的提示（editor.ts 传 toast）。 */
  toast: (text: string) => void;
}

/** 工作区全文搜索的命中项（与 `src-tauri/src/workspace.rs` 的 SearchHit 同构）。 */
interface SearchHit {
  path: string;
  name: string;
  line: number;
  column: number;
  byte: number;
  preview: string;
}

interface SearchResult {
  hits: SearchHit[];
  truncated: boolean;
  files_scanned: number;
}

const STORAGE_KEY = 'mdview.workspace';

const panel = document.getElementById('files') as HTMLElement | null;

let root: FileNode | null = null;
let activePath: string | null = null;
let options: FileTreeOptions = { open: () => {}, toast: () => {} };
/** 有目录因为条目太多被截断：面板底部提一句，不让用户以为文件丢了。 */
let truncated = false;
/** 展开 / 收起时防止连点造成重复请求。 */
const loading = new Set<string>();

/** 侧栏内联编辑状态：新建（在 root 或某个目录下）或重命名某个节点。 */
type InlineState =
  | { kind: 'new-file'; parent: string; value: string }
  | { kind: 'new-folder'; parent: string; value: string }
  | { kind: 'rename'; path: string; dir: boolean; value: string };

let inline: InlineState | null = null;
let inlineBusy = false;

/** 工作区搜索状态：输入框内容、命中、大小写与防抖序号。 */
let searchQuery = '';
let searchHits: SearchHit[] = [];
let searchTruncated = false;
let searchLoading = false;
let searchCase = false;
let searchTimer = 0;
let searchSeq = 0;

function storage(): Storage | null {
  try {
    return window.localStorage;
  } catch {
    return null;   // 隐私模式下 localStorage 可能直接抛，侧栏不该因此挂掉
  }
}

function rememberRoot(path: string | null): void {
  const store = storage();
  if (!store) return;
  if (path) store.setItem(STORAGE_KEY, path);
  else store.removeItem(STORAGE_KEY);
}

function icon(name: string): string {
  return `<svg class="i" aria-hidden="true"><use href="#i-${name}" /></svg>`;
}

function actionButton(action: string, title: string, iconName: string): HTMLButtonElement {
  const button = document.createElement('button');
  button.type = 'button';
  button.className = 'ft-act';
  button.dataset.ftAct = action;
  button.title = title;
  button.setAttribute('aria-label', title);
  button.innerHTML = icon(iconName);
  return button;
}

function note(text: string): HTMLElement {
  const el = document.createElement('div');
  el.className = 'ft-note';
  el.textContent = text;
  return el;
}

/**
 * 内联输入框：新建 / 重命名共用。
 *
 * 输入状态存在 `inline.value` 里，重绘后仍能恢复；Enter 提交、Esc 取消，
 * 失焦时提交（避免用户点别处后输入的东西无声消失）。
 */
function makeInput(state: InlineState, placeholder: string, selectStem: string | null): HTMLInputElement {
  const input = document.createElement('input');
  input.type = 'text';
  input.className = 'ft-input';
  input.autocomplete = 'off';
  input.spellcheck = false;
  input.value = state.value;
  input.placeholder = placeholder;
  input.setAttribute('aria-label', placeholder);
  const captured = state;
  input.addEventListener('input', () => {
    captured.value = input.value;
  });
  input.addEventListener('keydown', (event) => {
    if (event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      cancelInline();
    } else if (event.key === 'Enter') {
      event.preventDefault();
      void commitInline();
    }
  });
  input.addEventListener('blur', () => {
    window.setTimeout(() => {
      // 重绘（取消 / 提交失败 / 外部刷新）后旧输入框已断开，别再触发一次提交
      if (!input.isConnected) return;
      if (inline !== captured || inlineBusy) return;
      builtInputs.delete(input);
      void commitInline();
    }, 0);
  });
  builtInputs.set(input, { selectStem });
  return input;
}

/** 本次 render 造出的输入框 → 聚焦时要选中的范围（文件名主干，不含扩展名）。 */
const builtInputs = new Map<HTMLInputElement, { selectStem: string | null }>();

function focusInline(): void {
  const input = panel?.querySelector<HTMLInputElement>('.ft-input');
  if (!input) return;
  const meta = builtInputs.get(input);
  input.focus({ preventScroll: false });
  if (meta?.selectStem) {
    const stem = meta.selectStem;
    const dot = stem.lastIndexOf('.');
    if (dot > 0) input.setSelectionRange(0, dot);
    else input.select();
  } else {
    input.select();
  }
}

function cancelInline(): void {
  inlineBusy = false;
  inline = null;
  render();
}

/**
 * 提交内联编辑。成功后刷新树；新建文件顺手打开它（空文件开进新标签），
 * 新建文件夹只刷新；重命名的标签改绑由宿主广播的事件处理。
 */
async function commitInline(): Promise<void> {
  if (!inline || inlineBusy) return;
  const state = inline;
  const input = panel?.querySelector<HTMLInputElement>('.ft-input');
  if (input) state.value = input.value;
  const value = state.value.trim();
  if (!value) {
    cancelInline();
    return;
  }
  inlineBusy = true;
  try {
    if (state.kind === 'new-file') {
      const entry = await invoke<Entry>('create_workspace_file', {
        root: root?.path ?? '',
        dir: state.parent,
        name: value,
      });
      inline = null;
      inlineBusy = false;
      await refreshWorkspace();
      options.open(entry.path);
      options.toast(zh.files.created(entry.name));
    } else if (state.kind === 'new-folder') {
      const entry = await invoke<Entry>('create_workspace_folder', {
        root: root?.path ?? '',
        dir: state.parent,
        name: value,
      });
      inline = null;
      inlineBusy = false;
      await refreshWorkspace();
      options.toast(zh.files.created(entry.name));
    } else {
      const entry = await invoke<Entry>('rename_workspace_entry', {
        root: root?.path ?? '',
        path: state.path,
        newName: value,
      });
      inline = null;
      inlineBusy = false;
      if (activePath && samePath(activePath, state.path)) activePath = entry.path;
      await refreshWorkspace();
      options.toast(zh.files.renamed(entry.name));
    }
  } catch (err) {
    inlineBusy = false;
    // 保持输入框与用户输入的内容，让用户可以改个名字再试
    options.toast(zh.files.opFailed(err));
    render();
  }
}

function rowOf(node: FileNode, depth: number): HTMLElement {
  const renameState = inline && inline.kind === 'rename' ? inline : null;
  const editing = !!renameState && samePath(renameState.path, node.path);
  const row = document.createElement('div');
  row.className = node.dir ? 'ft-row ft-dir' : 'ft-row';
  if (node.expanded) row.classList.add('open');
  if (editing) row.classList.add('editing');
  const isActive = !node.dir && activePath && samePath(node.path, activePath);
  if (isActive) row.classList.add('active');
  row.dataset.path = node.path;
  row.title = node.path;
  row.style.paddingLeft = String(6 + depth * 12) + 'px';

  const caret = document.createElement('span');
  caret.className = 'ft-caret';
  // 文件没有展开箭头，但留出同样的占位，文件名才能与目录名左对齐
  if (node.dir) caret.innerHTML = icon('chevron-right');
  row.append(caret);

  if (editing && renameState) {
    const input = makeInput(renameState, node.name, node.dir ? null : node.name);
    row.append(input);
    return row;
  }

  const label = document.createElement('span');
  label.className = 'ft-label';
  label.textContent = node.name;
  row.append(label);

  const actions = document.createElement('span');
  actions.className = 'ft-row-actions';
  if (node.dir) {
    actions.append(
      actionButton('new-file', zh.files.newFileHere, 'file-plus'),
      actionButton('new-folder', zh.files.newFolderHere, 'folder-plus'),
    );
  }
  actions.append(
    actionButton('rename', zh.files.rename, 'pencil'),
    actionButton('reveal', zh.files.reveal, 'folder-open'),
    actionButton('delete', zh.files.delete, 'trash'),
  );
  row.append(actions);
  return row;
}

function editRowFor(state: InlineState, depth: number): HTMLElement {
  const row = document.createElement('div');
  row.className = 'ft-edit-row';
  row.style.paddingLeft = String(6 + depth * 12 + 12) + 'px';
  const placeholder =
    state.kind === 'rename'
      ? zh.files.rename
      : state.kind === 'new-folder'
        ? zh.files.namePlaceholderFolder
        : zh.files.namePlaceholderFile;
  row.append(makeInput(state, placeholder, state.kind === 'rename' && !state.dir ? state.value : null));
  return row;
}

/** 把树（或搜索结果）画出来。整棵重绘：一屏几十行，比做增量 diff 更不容易错。 */
function render(): void {
  builtInputs.clear();
  if (!panel) return;
  if (!root) {
    inline = null;
    panel.replaceChildren();
    document.documentElement.classList.remove('has-workspace');
    window.__mdviewRefreshScrollbar?.();
    return;
  }
  // 搜索框在重绘时会被重建：先记下它有没有焦点与光标位置，画完还回去
  const oldSearch = panel.querySelector<HTMLInputElement>('.ft-search');
  const searchWasFocused = !!oldSearch && document.activeElement === oldSearch;
  const searchCaret = oldSearch?.selectionStart ?? null;
  document.documentElement.classList.add('has-workspace');

  const head = document.createElement('div');
  head.className = 'ft-head';
  const title = document.createElement('span');
  title.className = 'ft-root';
  title.textContent = root.name;
  title.title = root.path;

  const headActions = document.createElement('span');
  headActions.className = 'ft-head-actions';
  headActions.append(
    actionButton('new-file', zh.files.newFile, 'file-plus'),
    actionButton('new-folder', zh.files.newFolder, 'folder-plus'),
    actionButton('refresh', zh.files.refresh, 'refresh'),
    actionButton('reveal-root', zh.files.revealRoot, 'folder-open'),
  );
  const close = document.createElement('button');
  close.type = 'button';
  close.className = 'ft-close';
  close.dataset.ft = 'close';
  close.title = zh.files.collapse;
  close.setAttribute('aria-label', zh.files.collapse);
  close.innerHTML = icon('x');
  head.append(title, headActions, close);

  const searchRow = document.createElement('div');
  searchRow.className = 'ft-search-row';
  const searchInput = document.createElement('input');
  searchInput.type = 'text';
  searchInput.className = 'ft-search';
  searchInput.autocomplete = 'off';
  searchInput.spellcheck = false;
  searchInput.value = searchQuery;
  searchInput.placeholder = zh.files.searchPlaceholder;
  searchInput.setAttribute('aria-label', zh.files.searchPlaceholder);
  searchInput.addEventListener('input', () => {
    searchQuery = searchInput.value;
    scheduleSearch();
  });
  searchInput.addEventListener('keydown', (event) => {
    if (event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      searchClear();
    } else if (event.key === 'Enter') {
      event.preventDefault();
      if (searchTimer) window.clearTimeout(searchTimer);
      searchTimer = 0;
      searchSeq += 1;
      void runSearch(searchSeq);
    }
  });
  const caseBtn = document.createElement('button');
  caseBtn.type = 'button';
  caseBtn.className = 'ft-search-case';
  caseBtn.classList.toggle('on', searchCase);
  caseBtn.textContent = 'Aa';
  caseBtn.title = zh.files.searchCase;
  caseBtn.setAttribute('aria-label', zh.files.searchCase);
  caseBtn.setAttribute('aria-pressed', String(searchCase));
  caseBtn.addEventListener('click', () => {
    searchCase = !searchCase;
    caseBtn.classList.toggle('on', searchCase);
    caseBtn.setAttribute('aria-pressed', String(searchCase));
    if (searchQuery.trim()) {
      searchSeq += 1;
      void runSearch(searchSeq);
    }
  });
  searchRow.append(searchInput, caseBtn);

  const list = document.createElement('div');
  list.className = 'ft-list';
  const query = searchQuery.trim();
  if (query) {
    if (searchLoading && !searchHits.length) list.appendChild(note(zh.files.searching));
    else if (!searchHits.length) list.appendChild(note(zh.files.searchEmpty));
    searchHits.forEach((hit, index) => {
      const row = document.createElement('div');
      row.className = 'ft-hit';
      row.dataset.ftHit = String(index);
      row.title = `${hit.path}:${hit.line}:${hit.column}`;
      const loc = document.createElement('span');
      loc.className = 'ft-hit-loc';
      loc.textContent = `${hit.name}:${hit.line}`;
      const preview = document.createElement('span');
      preview.className = 'ft-hit-text';
      preview.textContent = hit.preview;
      row.append(loc, preview);
      list.appendChild(row);
    });
    if (searchTruncated) list.appendChild(note(zh.files.searchTruncated));
  } else {
    const rows = flatten(root.children ?? []);
    const newHere = inline && inline.kind !== 'rename' ? inline : null;
    let insertedEdit = false;
    if (newHere && samePath(newHere.parent, root.path)) {
      list.appendChild(editRowFor(newHere, 0));
      insertedEdit = true;
    }
    if (!rows.length && !insertedEdit) list.appendChild(note(zh.files.emptyDir));
    for (const { node, depth } of rows) {
      list.appendChild(rowOf(node, depth));
      if (newHere && node.dir && samePath(node.path, newHere.parent)) {
        list.appendChild(editRowFor(newHere, depth + 1));
        insertedEdit = true;
      }
    }
    if (newHere && !insertedEdit) list.appendChild(editRowFor(newHere, 0));
    if (truncated) list.appendChild(note(zh.files.truncated));
  }

  panel.replaceChildren(head, searchRow, list);
  if (inline && !query) focusInline();
  else if (searchWasFocused) {
    searchInput.focus({ preventScroll: true });
    const pos = Math.min(searchCaret ?? searchInput.value.length, searchInput.value.length);
    try {
      searchInput.setSelectionRange(pos, pos);
    } catch {
      /* 某些输入类型不支持 setSelectionRange；失去光标位置不影响搜索 */
    }
  }
  window.__mdviewRefreshScrollbar?.();
}

function searchClear(): void {
  if (searchTimer) window.clearTimeout(searchTimer);
  searchTimer = 0;
  searchSeq += 1;
  searchQuery = '';
  searchHits = [];
  searchTruncated = false;
  searchLoading = false;
  render();
}

function scheduleSearch(): void {
  if (searchTimer) window.clearTimeout(searchTimer);
  searchTimer = 0;
  searchSeq += 1;
  if (!searchQuery.trim()) {
    searchHits = [];
    searchTruncated = false;
    searchLoading = false;
    render();
    return;
  }
  searchLoading = true;
  const token = searchSeq;
  searchTimer = window.setTimeout(() => {
    searchTimer = 0;
    void runSearch(token);
  }, 180);
}

async function runSearch(token: number = searchSeq): Promise<void> {
  const query = searchQuery.trim();
  if (!query || !root) {
    searchHits = [];
    searchTruncated = false;
    searchLoading = false;
    render();
    return;
  }
  searchLoading = true;
  try {
    const res = await invoke<SearchResult>('search_workspace', {
      root: root.path,
      query,
      caseSensitive: searchCase,
    });
    if (token !== searchSeq) return;
    searchHits = Array.isArray(res.hits) ? res.hits : [];
    searchTruncated = !!res.truncated;
    searchLoading = false;
    render();
  } catch (err) {
    if (token !== searchSeq) return;
    searchLoading = false;
    searchHits = [];
    searchTruncated = false;
    options.toast(zh.files.searchFailed(err));
    render();
  }
}

/** 展开 / 收起一个目录。展开时重新拉一遍列表，外部新增的文件能立刻看到。 */
async function toggle(node: FileNode): Promise<void> {
  if (!root) return;
  if (node.expanded) {
    node.expanded = false;
    render();
    return;
  }
  if (loading.has(node.path)) return;
  loading.add(node.path);
  try {
    const listing = await invoke<Listing>('read_folder', { path: node.path });
    attachChildren([root], node.path, listing.entries);
    const fresh = findNode([root], node.path);
    if (fresh) fresh.expanded = true;
    if (listing.truncated) truncated = true;
    render();
  } catch (err) {
    options.toast(zh.files.readFailed(err));
  } finally {
    loading.delete(node.path);
  }
}

/** 重新读取根目录与所有已展开的子目录，保留展开状态（改名/删除/刷新共用）。 */
async function refreshWorkspace(): Promise<void> {
  if (!root) return;
  const expanded: string[] = [];
  const walk = (nodes: FileNode[]): void => {
    for (const node of nodes) {
      if (node.dir && node.expanded) {
        expanded.push(node.path);
        if (node.children) walk(node.children);
      }
    }
  };
  walk(root.children ?? []);
  // 浅层先读：父目录挂上之后，深层目录的 attachChildren 才找得到节点
  expanded.sort((a, b) => a.split(/[\\/]/).length - b.split(/[\\/]/).length);
  const previousActive = activePath;
  try {
    const listing = await invoke<Listing>('read_folder', { path: root.path });
    root = {
      name: listing.name,
      path: listing.path,
      dir: true,
      expanded: true,
      children: fromEntries(listing.entries),
    };
    truncated = listing.truncated;
    for (const dir of expanded) {
      const node = findNode([root], dir);
      if (!node || !node.dir) continue;
      try {
        const sub = await invoke<Listing>('read_folder', { path: dir });
        attachChildren([root], dir, sub.entries);
        node.expanded = true;
        if (sub.truncated) truncated = true;
      } catch {
        // 这个目录可能刚被删掉 / 改名：刷新掉即可
      }
    }
    activePath = previousActive;
    render();
    if (searchQuery.trim()) {
      searchSeq += 1;
      void runSearch(searchSeq);
    }
  } catch (err) {
    options.toast(zh.files.readFailed(err));
  }
}

/** 在当前目录（或根目录）下开始新建：目录没展开的先展开，输入框才挂得上去。 */
async function startNew(node: FileNode | null, kind: 'new-file' | 'new-folder'): Promise<void> {
  if (!root) return;
  if (node && !node.expanded) await toggle(node);
  inline = { kind, parent: node ? node.path : root.path, value: '' };
  inlineBusy = false;
  render();
}

async function reveal(path: string): Promise<void> {
  try {
    await invoke('reveal_workspace_entry', { path });
  } catch (err) {
    options.toast(zh.files.revealFailed(err));
  }
}

async function remove(path: string, name: string): Promise<void> {
  if (!root) return;
  try {
    const deleted = await invoke<boolean>('delete_workspace_entry', {
      root: root.path,
      path,
    });
    if (!deleted) return;
    await refreshWorkspace();
    options.toast(zh.files.deleted(name));
  } catch (err) {
    options.toast(zh.files.opFailed(err));
  }
}

function handleClick(event: MouseEvent): void {
  const target = event.target as HTMLElement | null;
  if (!target || !root) return;
  if (target.closest('.ft-edit-row')) return;

  // 搜索结果：点一下打开对应文件并跳到命中位置
  const hitEl = target.closest<HTMLElement>('[data-ft-hit]');
  if (hitEl) {
    const hit = searchHits[Number(hitEl.dataset.ftHit ?? '-1')];
    if (hit) {
      activePath = hit.path;
      options.open(hit.path, { byte: hit.byte });
    }
    return;
  }

  const headButton = target.closest<HTMLElement>('[data-ft]');
  if (headButton?.dataset.ft === 'close') {
    closeWorkspace();
    return;
  }
  if (headButton?.dataset.ft === 'new-file') {
    void startNew(null, 'new-file');
    return;
  }
  if (headButton?.dataset.ft === 'new-folder') {
    void startNew(null, 'new-folder');
    return;
  }
  if (headButton?.dataset.ft === 'refresh') {
    void refreshWorkspace();
    return;
  }

  const row = target.closest<HTMLElement>('.ft-row');
  if (row) {
    const node = findNode([root], row.dataset.path ?? '');
    if (!node) return;
    const actionEl = target.closest<HTMLElement>('.ft-act');
    const action = actionEl?.dataset.ftAct;
    if (action === 'new-file') {
      void startNew(node, 'new-file');
      return;
    }
    if (action === 'new-folder') {
      void startNew(node, 'new-folder');
      return;
    }
    if (action === 'rename') {
      inline = { kind: 'rename', path: node.path, dir: node.dir, value: node.name };
      inlineBusy = false;
      render();
      return;
    }
    if (action === 'reveal') {
      void reveal(node.path);
      return;
    }
    if (action === 'delete') {
      void remove(node.path, node.name);
      return;
    }
    if (target.closest('.ft-input')) return;
    if (node.dir) {
      void toggle(node);
      return;
    }
    activePath = node.path;
    render();
    options.open(node.path);
    return;
  }

  const actionEl = target.closest<HTMLElement>('.ft-head [data-ft-act]');
  const action = actionEl?.dataset.ftAct;
  if (action === 'new-file') void startNew(null, 'new-file');
  else if (action === 'new-folder') void startNew(null, 'new-folder');
  else if (action === 'refresh') void refreshWorkspace();
  else if (action === 'reveal-root') void reveal(root.path);
}

async function adopt(listing: Listing): Promise<void> {
  if (searchTimer) window.clearTimeout(searchTimer);
  searchTimer = 0;
  searchSeq += 1;
  searchQuery = '';
  searchHits = [];
  searchTruncated = false;
  searchLoading = false;
  root = {
    name: listing.name,
    path: listing.path,
    dir: true,
    expanded: true,
    children: fromEntries(listing.entries),
  };
  activePath = null;
  truncated = listing.truncated;
  inline = null;
  render();
}

/**
 * 打开一个工作区。
 *
 * @param path 传了就打开这个目录（拖放 / 启动恢复 / 自检），不传则弹选择框。
 */
export async function openWorkspace(path?: string): Promise<void> {
  let listing: Listing | null;
  try {
    listing = await invoke<Listing | null>('open_folder', { path: path ?? null });
  } catch (err) {
    options.toast(zh.files.openFailed(err));
    return;
  }
  if (!listing) return;   // 用户取消
  await adopt(listing);
  rememberRoot(listing.path);
}

/** 收起侧栏并忘掉这个工作区（下次启动不再自动打开）。 */
export function closeWorkspace(): void {
  if (searchTimer) window.clearTimeout(searchTimer);
  searchTimer = 0;
  searchSeq += 1;
  searchQuery = '';
  searchHits = [];
  searchTruncated = false;
  searchLoading = false;
  root = null;
  activePath = null;
  truncated = false;
  inline = null;
  rememberRoot(null);
  render();
}

/** 启动时恢复上次的工作区。目录不在了就静默清理，不弹任何提示。 */
export async function restoreWorkspace(): Promise<void> {
  const saved = storage()?.getItem(STORAGE_KEY);
  if (!saved) return;
  try {
    await adopt(await invoke<Listing>('read_folder', { path: saved }));
  } catch {
    rememberRoot(null);
  }
}

/**
 * 标记当前文档，让树里对应的那一行高亮。
 *
 * 文档不在工作区里（另存到别处、单独打开的文件）时不高亮任何一行——比高亮错的
 * 那行强。
 */
export function markActive(path: string | null): void {
  if (activePath === path) return;
  activePath = path;
  if (root) render();
}

/** 当前是否已有工作区。 */
export function hasWorkspace(): boolean {
  return !!root;
}

/** 别的窗口 / 本次操作触发的改名 / 删除：刷新当前工作区的树。 */
export async function handleWorkspaceChange(change: WorkspaceChange): Promise<void> {
  if (!root) return;
  if (change.action === 'renamed' || change.action === 'deleted') {
    await refreshWorkspace();
  }
}

export function initFileTree(opts: FileTreeOptions): void {
  options = opts;
  panel?.addEventListener('click', handleClick);
}

declare global {
  interface Window {
    /** 自检入口：按路径打开一个工作区（不弹对话框）。 */
    __mdviewOpenWorkspace?: (path?: string) => Promise<void>;
  }
}

window.__mdviewOpenWorkspace = openWorkspace;

<template>
  <!-- 标签栏：多标签时出现在标题栏下方。单标签时由 html:not(.has-tabs) 隐藏，
       保持原单文档几何逐像素不变。点击 / 关闭都经 bridge 转回 editor.ts 的动作。 -->
  <div id="tabbar" role="tablist" :aria-label="zh.tabs.label" data-tauri-drag-region>
    <div
      v-for="tab in state.tabs"
      :key="tab.id"
      class="tab"
      :class="{ active: tab.active, dirty: tab.dirty }"
      role="tab"
      :aria-selected="tab.active"
      :title="tab.path || zh.untitled"
      :data-tab="tab.id"
      :tabindex="tab.active ? 0 : -1"
      @click="select(tab.id)"
      @keydown.enter.prevent="select(tab.id)"
      @keydown.space.prevent="select(tab.id)"
      @auxclick.middle.prevent="close(tab.id)"
    >
      <span class="tab-title">{{ name(tab.path) }}</span>
      <span v-if="tab.dirty" class="tab-dot" aria-hidden="true"></span>
      <button
        type="button"
        class="tab-close"
        :title="zh.tabs.close"
        :aria-label="zh.tabs.close"
        @click.stop="close(tab.id)"
      >
        <X :size="12" :stroke-width="2" aria-hidden="true" />
      </button>
    </div>
    <button
      type="button"
      class="tab-new"
      :title="zh.tabs.newTab"
      :aria-label="zh.tabs.newTab"
      @click="newTab"
    >
      <Plus :size="14" :stroke-width="1.8" aria-hidden="true" />
    </button>
  </div>
</template>

<script setup lang="ts">
import { Plus, X } from 'lucide-vue-next';
import { dispatch, state } from '../bridge';
import { zh } from '../i18n/zh-CN';

function name(path: string | null): string {
  if (!path) return zh.untitled;
  const cut = Math.max(path.lastIndexOf('/'), path.lastIndexOf('\\'));
  return cut >= 0 ? path.slice(cut + 1) : path;
}

function select(id: number): void {
  dispatch('tab-select:' + id);
}

function close(id: number): void {
  dispatch('tab-close:' + id);
}

function newTab(): void {
  dispatch('new-tab');
}
</script>

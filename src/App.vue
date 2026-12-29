<template>
  <!-- 外壳全部由 Vue 接管；大纲与正文仍是覆盖层上的洞。 -->
  <TitleBar />
  <TabBar />
  <MenuPopup />
  <StatusBar />
  <Toast />
  <UpdateDialog v-if="updateOpen" />
  <AboutDialog v-if="aboutOpen" />
  <SettingsDialog v-if="settingsOpen" />
  <ShortcutsDialog v-if="shortcutsOpen" />
</template>

<script setup lang="ts">
import { computed } from 'vue';
import TitleBar from './components/TitleBar.vue';
import TabBar from './components/TabBar.vue';
import MenuPopup from './components/MenuPopup.vue';
import StatusBar from './components/StatusBar.vue';
import Toast from './components/Toast.vue';
import UpdateDialog from './components/UpdateDialog.vue';
import AboutDialog from './components/AboutDialog.vue';
import SettingsDialog from './components/SettingsDialog.vue';
import ShortcutsDialog from './components/ShortcutsDialog.vue';
import { about } from './about';
import { settings } from './settings';
import { help } from './help';
import { update } from './update';

const updateOpen = computed(() => update.open);
const aboutOpen = computed(() => about.open);
const settingsOpen = computed(() => settings.open);
const shortcutsOpen = computed(() => help.shortcuts);
</script>

<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from 'vue';
import { listen } from '@tauri-apps/api/event';
import { api } from './api';
import type { Dashboard } from './types';
import { fmtClock, fmtShortDateTime } from './format';
import OverviewView from './views/OverviewView.vue';
import PlannerView from './views/PlannerView.vue';
import IntelView from './views/IntelView.vue';
import SettingsView from './views/SettingsView.vue';

type Tab = 'overview' | 'planner' | 'intel' | 'settings';

const tab = ref<Tab>('overview');
const dashboard = ref<Dashboard | null>(null);
const now = ref(Math.floor(Date.now() / 1000));
const refreshing = ref(false);
const loadError = ref<string | null>(null);
let unlisten: (() => void) | null = null;
let tickTimer: number | undefined;

const titles: Record<Tab, string> = { overview: '总览', planner: '额度规划', intel: '重置情报', settings: '设置' };
const subtitles: Record<Tab, string> = {
  overview: 'Codex 与 Antigravity 额度监控 · 计划偏差 · 最新情报',
  planner: '实际消耗曲线 vs 计划消耗曲线 · 每日预算 · 历史变化',
  intel: '官方重置公告（第三方监测转述）与历史重置记录',
  settings: '数据采集 · 消耗策略 · 情报源 · 通知与外观',
};

async function load() {
  try {
    dashboard.value = await api.dashboard();
    loadError.value = null;
  } catch (e) {
    loadError.value = String(e);
  }
}

async function refresh() {
  if (refreshing.value) return;
  refreshing.value = true;
  try {
    await api.refreshNow();
    await load();
  } catch (e) {
    loadError.value = String(e);
  } finally {
    refreshing.value = false;
  }
}

function go(t: string) {
  tab.value = t as Tab;
}

const mq = window.matchMedia('(prefers-color-scheme: dark)');
const themePref = ref<'system' | 'light' | 'dark'>('system');
const isDark = ref(false);
function applyTheme() {
  const resolved = themePref.value === 'dark' || (themePref.value === 'system' && mq.matches) ? 'dark' : 'light';
  isDark.value = resolved === 'dark';
  document.documentElement.dataset.theme = resolved;
}
watch(
  () => dashboard.value?.settings.theme,
  (t) => {
    if (t === 'system' || t === 'light' || t === 'dark') {
      themePref.value = t;
      applyTheme();
    }
  }
);
function toggleTheme() {
  const next = isDark.value ? 'light' : 'dark';
  themePref.value = next;
  applyTheme();
  api.setTheme(next).catch((e) => (loadError.value = String(e)));
}

onMounted(async () => {
  await load();
  applyTheme();
  mq.addEventListener('change', applyTheme);
  unlisten = await listen('qr://updated', () => load());
  tickTimer = window.setInterval(() => {
    now.value = Math.floor(Date.now() / 1000);
  }, 1000);
});

onUnmounted(() => {
  if (unlisten) unlisten();
  if (tickTimer) window.clearInterval(tickTimer);
  mq.removeEventListener('change', applyTheme);
});

const title = computed(() => titles[tab.value]);
const subtitle = computed(() => subtitles[tab.value]);
const unread = computed(() => dashboard.value?.unread_count ?? 0);
const providers = computed(() => dashboard.value?.runtime.providers ?? []);
const lastCycle = computed(() => dashboard.value?.runtime.last_provider_cycle_at ?? null);
function provLabel(p: string) {
  return p === 'codex' ? 'Codex' : p === 'agy' ? 'Antigravity' : p;
}
function stateText(s: string) {
  return s === 'ok' ? '正常' : s === 'error' ? '采集失败' : s === 'disabled' ? '已关闭' : s === 'unconfigured' ? '未配置' : '等待采集';
}
function stateDot(s: string) {
  return s === 'ok' ? 'ok' : s === 'error' ? 'bad' : s === 'disabled' ? '' : 'warn';
}
</script>

<template>
  <div class="app">
    <aside class="sidebar">
      <div class="brand">
        <svg class="brand-mark" viewBox="0 0 32 32" xmlns="http://www.w3.org/2000/svg">
          <rect width="32" height="32" rx="8" fill="#c2603f" />
          <circle cx="16" cy="16" r="10.5" fill="none" stroke="#fbf7f1" stroke-opacity="0.55" stroke-width="1.3" />
          <circle cx="16" cy="16" r="6.2" fill="none" stroke="#fbf7f1" stroke-opacity="0.75" stroke-width="1.3" />
          <path d="M16 16 L23.5 9.5 A10.5 10.5 0 0 0 16 5.5 Z" fill="#fbf7f1" fill-opacity="0.85" />
          <circle cx="16" cy="16" r="1.8" fill="#fbf7f1" />
        </svg>
        <span>QuotaRadar</span>
      </div>

      <nav class="nav">
        <button class="nav-item" :class="{ active: tab === 'overview' }" @click="tab = 'overview'">
          <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4"><rect x="2" y="2" width="5" height="5" rx="1.2" /><rect x="9" y="2" width="5" height="5" rx="1.2" /><rect x="2" y="9" width="5" height="5" rx="1.2" /><rect x="9" y="9" width="5" height="5" rx="1.2" /></svg>
          总览
        </button>
        <button class="nav-item" :class="{ active: tab === 'planner' }" @click="tab = 'planner'">
          <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><path d="M2 13 L2 3" /><path d="M2 13 L14 13" /><path d="M3.5 5.5 L6.5 8 L9 6 L13 10.5" /></svg>
          额度规划
        </button>
        <button class="nav-item" :class="{ active: tab === 'intel' }" @click="tab = 'intel'">
          <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"><circle cx="8" cy="8" r="5.8" /><circle cx="8" cy="8" r="2.6" /><path d="M8 8 L11.6 4.4" /></svg>
          重置情报
          <span v-if="unread > 0" class="nav-badge">{{ unread > 99 ? '99+' : unread }}</span>
        </button>
        <button class="nav-item" :class="{ active: tab === 'settings' }" @click="tab = 'settings'">
          <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"><path d="M2.5 4.5 H13.5" /><path d="M2.5 8 H13.5" /><path d="M2.5 11.5 H13.5" /><circle cx="5.5" cy="4.5" r="1.4" fill="var(--bg-side)" /><circle cx="10.5" cy="8" r="1.4" fill="var(--bg-side)" /><circle cx="6.5" cy="11.5" r="1.4" fill="var(--bg-side)" /></svg>
          设置
        </button>
      </nav>

      <div class="sidebar-foot">
        <div v-for="p in providers" :key="p.platform" class="row">
          <span class="dot" :class="stateDot(p.state)"></span>
          <span>{{ provLabel(p.platform) }} 采集</span>
          <span class="foot-state">{{ stateText(p.state) }}</span>
        </div>
        <div v-if="providers.length === 0" class="row"><span class="dot"></span>等待采集</div>
        <div class="foot-sep"></div>
        <div>上次采集 {{ lastCycle ? fmtShortDateTime(lastCycle) : '—' }}</div>
        <div>当前时间 {{ fmtClock(now) }}</div>
        <div class="faint">v0.1.0 Demo · 本地运行</div>
      </div>
    </aside>

    <main class="main">
      <header class="topbar">
        <div>
          <h1>{{ title }}</h1>
          <div class="sub">{{ subtitle }}</div>
        </div>
        <div class="topbar-actions">
          <span v-if="dashboard" class="small muted">上次采集 {{ fmtClock(lastCycle) }}</span>
          <button class="btn btn-icon" :title="isDark ? '切换到浅色主题' : '切换到深色主题'" :aria-label="isDark ? '切换到浅色主题' : '切换到深色主题'" @click="toggleTheme">
            <svg v-if="isDark" width="15" height="15" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"><circle cx="8" cy="8" r="3.1" /><path d="M8 1.5v1.6M8 12.9v1.6M1.5 8h1.6M12.9 8h1.6M3.4 3.4l1.1 1.1M11.5 11.5l1.1 1.1M12.6 3.4l-1.1 1.1M4.5 11.5l-1.1 1.1" /></svg>
            <svg v-else width="15" height="15" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M13.4 9.9A5.8 5.8 0 0 1 6.1 2.6a5.8 5.8 0 1 0 7.3 7.3Z" /></svg>
          </button>
          <button class="btn btn-refresh" :disabled="refreshing" @click="refresh" title="立即采集额度并检查重置情报">
            <svg :class="{ spin: refreshing }" width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"><path d="M13.5 8 A5.5 5.5 0 1 1 11.9 4.1" /><path d="M12.2 1.8 L12.2 4.4 L9.6 4.4" /></svg>
            {{ refreshing ? '采集中…' : '立即刷新' }}
          </button>
        </div>
      </header>

      <div class="content">
        <div v-if="loadError" class="alert-banner" style="margin-bottom: 12px">
          <div class="body"><div class="alert-title">界面加载失败</div><div class="alert-text">{{ loadError }}</div></div>
        </div>
        <div v-if="!dashboard" class="empty">正在加载…</div>
        <template v-else>
          <OverviewView v-if="tab === 'overview'" :dashboard="dashboard" :now="now" @refresh="refresh" @go="go" />
          <PlannerView v-else-if="tab === 'planner'" :dashboard="dashboard" :now="now" />
          <IntelView v-else-if="tab === 'intel'" :dashboard="dashboard" :now="now" @refresh="refresh" />
          <SettingsView v-else-if="tab === 'settings'" :dashboard="dashboard" :now="now" @refresh="refresh" />
        </template>
      </div>
    </main>
  </div>
</template>

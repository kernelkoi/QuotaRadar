<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from 'vue';
import { listen } from '@tauri-apps/api/event';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { api } from './api';
import type { Dashboard, PoolView, WindowView } from './types';
import { fmtClock, fmtDateTime, fmtRelative, platformLabel } from './format';
import Icon from './components/Icon.vue';
import OverviewView from './views/OverviewView.vue';
import PoolDetailView from './views/PoolDetailView.vue';
import PlannerView from './views/PlannerView.vue';
import IntelView from './views/IntelView.vue';
import SettingsView from './views/SettingsView.vue';

type Tab = 'overview' | 'planner' | 'intel' | 'settings';
interface DetailTarget {
  poolId: string;
  windowKind: string;
}

const tab = ref<Tab>('overview');
const detail = ref<DetailTarget | null>(null);
const plannerFocus = ref<{ poolId: string; windowKind: string } | null>(null);
const sideCollapsed = ref(false);
const dashboard = ref<Dashboard | null>(null);
const now = ref(Math.floor(Date.now() / 1000));
const refreshing = ref(false);
const loadError = ref<string | null>(null);
const contentEl = ref<HTMLElement | null>(null);
let unlisten: (() => void) | null = null;
let tickTimer: number | undefined;

const titles: Record<Tab, string> = { overview: '总览', planner: '额度规划', intel: '重置情报', settings: '设置' };

let loadInFlight = false;
let loadPending = false;
async function load() {
  if (loadInFlight) {
    loadPending = true;
    return;
  }
  loadInFlight = true;
  try {
    dashboard.value = await api.dashboard();
    loadError.value = null;
  } catch (e) {
    loadError.value = String(e);
  } finally {
    loadInFlight = false;
    if (loadPending) {
      loadPending = false;
      load();
    }
  }
}

async function refresh() {
  if (refreshing.value) return;
  refreshing.value = true;
  try {
    // refresh_now 完成后端会发出 qr://updated，由监听统一重新加载，避免重复请求
    await api.refreshNow();
  } catch (e) {
    loadError.value = String(e);
  } finally {
    refreshing.value = false;
  }
}

function go(t: string) {
  tab.value = t as Tab;
  detail.value = null;
  if (t !== 'planner') plannerFocus.value = null;
}

function openDetail(target: DetailTarget) {
  detail.value = target;
  tab.value = 'overview';
}

function backOverview() {
  detail.value = null;
}

function openPlanner(target: { poolId: string; windowKind: string }) {
  plannerFocus.value = target;
  detail.value = null;
  tab.value = 'planner';
}

const mq = window.matchMedia('(prefers-color-scheme: dark)');
type ThemePref = 'system' | 'light' | 'dark';
const THEME_KEY = 'qr_theme';
const THEME_ORDER: ThemePref[] = ['system', 'light', 'dark'];
function readThemePref(): ThemePref {
  try {
    const v = localStorage.getItem(THEME_KEY);
    if (v === 'system' || v === 'light' || v === 'dark') return v;
  } catch {
    // 忽略本地存储不可用
  }
  return 'system';
}
const themePref = ref<ThemePref>(readThemePref());
const isDark = ref(false);
const themeName = computed(() => (themePref.value === 'system' ? '跟随系统' : themePref.value === 'light' ? '浅色' : '深色'));
const themeIcon = computed(() => (themePref.value === 'system' ? 'system' : isDark.value ? 'moon' : 'sun'));
function applyTheme() {
  const resolved = themePref.value === 'dark' || (themePref.value === 'system' && mq.matches) ? 'dark' : 'light';
  isDark.value = resolved === 'dark';
  document.documentElement.dataset.theme = resolved;
}
// 首屏渲染前先应用本地缓存主题，避免启动时闪烁
applyTheme();
function setThemePref(t: ThemePref) {
  themePref.value = t;
  try {
    localStorage.setItem(THEME_KEY, t);
  } catch {
    // 忽略本地存储不可用
  }
  applyTheme();
}
watch(
  () => dashboard.value?.settings.theme,
  (t) => {
    if ((t === 'system' || t === 'light' || t === 'dark') && t !== themePref.value) {
      setThemePref(t);
    }
  }
);
function toggleTheme() {
  const idx = THEME_ORDER.indexOf(themePref.value);
  const next = THEME_ORDER[(idx + 1) % THEME_ORDER.length];
  setThemePref(next);
  api.setTheme(next).catch((e) => (loadError.value = String(e)));
}

// 仅总览页（含额度详情）需要秒级倒计时；其他页面降频到 30 秒，避免整棵组件树每秒重渲染
function startTick() {
  if (tickTimer) window.clearInterval(tickTimer);
  const ms = tab.value === 'overview' ? 1000 : 30000;
  now.value = Math.floor(Date.now() / 1000);
  tickTimer = window.setInterval(() => {
    now.value = Math.floor(Date.now() / 1000);
  }, ms);
}
watch([tab, detail], () => {
  startTick();
  // 切换页面或进入/退出详情时回到顶部，避免沿用上一页的滚动位置
  if (contentEl.value) contentEl.value.scrollTop = 0;
});

function windowHandle() {
  try {
    return getCurrentWindow();
  } catch {
    return null;
  }
}
function minimizeWindow() {
  windowHandle()?.minimize().catch(() => undefined);
}
function toggleMaximize() {
  windowHandle()?.toggleMaximize().catch(() => undefined);
}
function closeWindow() {
  windowHandle()?.close().catch(() => undefined);
}

onMounted(async () => {
  applyTheme();
  mq.addEventListener('change', applyTheme);
  // 先注册监听再加载，避免错过启动时自动刷新发出的 qr://updated 事件
  unlisten = await listen('qr://updated', () => load());
  await load();
  startTick();
});

onUnmounted(() => {
  if (unlisten) unlisten();
  if (tickTimer) window.clearInterval(tickTimer);
  mq.removeEventListener('change', applyTheme);
});

const unread = computed(() => dashboard.value?.unread_count ?? 0);
const providers = computed(() => dashboard.value?.runtime.providers ?? []);
const lastCycle = computed(() => dashboard.value?.runtime.last_provider_cycle_at ?? null);
function provLabel(p: string) {
  return p === 'codex' ? 'Codex' : p === 'agy' ? 'Antigravity' : p;
}
function stateText(s: string) {
  return s === 'ok' ? '正常' : s === 'error' ? '采集失败' : s === 'disabled' ? '已关闭' : s === 'unconfigured' ? '未配置' : '等待采集';
}

const overallTone = computed(() => {
  const d = dashboard.value;
  if (!d) return '';
  const rt = d.runtime;
  if (rt.providers.some((p) => p.state === 'error') || rt.intel_error) return 'err';
  if (rt.providers.some((p) => p.state !== 'ok' && p.state !== 'disabled')) return 'warn';
  const intelOk = !d.settings.tokenusage_enabled || !!rt.intel_last_success_at;
  if (rt.providers.some((p) => p.state === 'ok') && intelOk) return 'ok';
  return 'warn';
});
const overallText = computed(() => {
  if (!dashboard.value) return '正在加载…';
  if (overallTone.value === 'err') return `部分采集异常 · ${fmtClock(lastCycle.value)}`;
  if (overallTone.value === 'warn') return `等待采集 · ${fmtClock(lastCycle.value)}`;
  return `数据正常 · ${fmtClock(lastCycle.value)}`;
});
const overallTitle = computed(() => {
  const d = dashboard.value;
  if (!d) return '';
  const parts = d.runtime.providers.map((p) => `${provLabel(p.platform)} ${stateText(p.state)}`);
  if (d.runtime.intel_error) parts.push('情报源异常');
  else if (d.runtime.intel_last_success_at) parts.push('情报源正常');
  else parts.push('情报源尚未检查');
  return parts.join(' · ');
});

const detailPool = computed<PoolView | undefined>(() => {
  const target = detail.value;
  if (!target || !dashboard.value) return undefined;
  return dashboard.value.pools.find((p) => p.snapshot.pool_id === target.poolId);
});
const detailWindow = computed<WindowView | undefined>(() => {
  const target = detail.value;
  if (!target || !detailPool.value) return undefined;
  return detailPool.value.windows.find((w) => w.window.kind === target.windowKind);
});
const detailTitle = computed(() => {
  if (detailPool.value && detailWindow.value) return `${detailPool.value.snapshot.pool_label} · ${detailWindow.value.window.label}`;
  return '额度详情';
});
const pageTitle = computed(() => {
  if (detail.value) return detailTitle.value;
  return titles[tab.value];
});
function sourceShort(pool: PoolView): string {
  return pool.snapshot.source === 'codex-app-server' || pool.snapshot.source === 'agy-cli' ? '真实采集' : pool.snapshot.source === 'manual' ? '手动输入' : '模拟数据';
}
function sourceTone(pool: PoolView): string {
  if (pool.data_status === 'error_stale') return 'err';
  if (pool.data_status === 'stale' || pool.data_status === 'stale_manual' || pool.data_status === 'mock') return 'warn';
  if (pool.data_status === 'manual') return 'info';
  return 'ok';
}
</script>

<template>
  <div class="app" :class="{ 'side-collapsed': sideCollapsed }">
    <aside class="sidebar">
      <div class="brand-row">
        <svg class="brand-mark" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <circle cx="12" cy="12" r="8.5" /><circle cx="12" cy="12" r="4.5" /><path d="M12 12 18.2 5.8" /><circle cx="12" cy="12" r="1.2" fill="currentColor" stroke="none" />
        </svg>
        <span class="brand-name">QuotaRadar</span>
        <button class="icon-btn brand-toggle" :title="sideCollapsed ? '展开侧边栏' : '收起侧边栏'" :aria-label="sideCollapsed ? '展开侧边栏' : '收起侧边栏'" :aria-expanded="!sideCollapsed" @click="sideCollapsed = !sideCollapsed">
          <Icon name="sidebar" :size="18" />
        </button>
      </div>

      <nav class="nav" aria-label="主导航">
        <button class="nav-item" :class="{ active: tab === 'overview' }" title="总览" aria-label="总览" @click="go('overview')">
          <Icon name="overview" :size="18" />
          <span class="nav-label">总览</span>
        </button>
        <button class="nav-item" :class="{ active: tab === 'planner' }" title="额度规划" aria-label="额度规划" @click="go('planner')">
          <Icon name="planner" :size="18" />
          <span class="nav-label">额度规划</span>
        </button>
        <button class="nav-item" :class="{ active: tab === 'intel' }" title="重置情报" aria-label="重置情报" @click="go('intel')">
          <Icon name="intel" :size="18" />
          <span class="nav-label">重置情报</span>
          <span v-if="unread > 0" class="nav-count">{{ unread > 99 ? '99+' : unread }}</span>
        </button>
        <button class="nav-item" :class="{ active: tab === 'settings' }" title="设置" aria-label="设置" @click="go('settings')">
          <Icon name="settings" :size="18" />
          <span class="nav-label">设置</span>
        </button>
      </nav>

      <div class="side-foot">
        <div class="foot-line" :title="overallTitle">
          <span class="dot" :class="overallTone"></span>
          <span class="side-foot-text">{{ overallText }}</span>
        </div>
      </div>
    </aside>

    <main class="main">
      <div class="titlebar" data-tauri-drag-region @dblclick="toggleMaximize">
        <button class="caption-btn" aria-label="最小化" title="最小化" @click.stop="minimizeWindow">
          <svg width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1"><path d="M1 6h10" /></svg>
        </button>
        <button class="caption-btn" aria-label="最大化" title="最大化 / 还原" @click.stop="toggleMaximize">
          <svg width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1"><rect x="1.5" y="1.5" width="9" height="9" rx="1" /></svg>
        </button>
        <button class="caption-btn close" aria-label="关闭" title="关闭" @click.stop="closeWindow">
          <svg width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1"><path d="M1.5 1.5l9 9M10.5 1.5l-9 9" /></svg>
        </button>
      </div>

      <header class="page-head" :class="{ 'wide-head': !detail && tab === 'settings' }">
        <div class="page-head-main">
          <template v-if="detail">
            <button class="back-link" @click="backOverview">
              <Icon name="arrow-left" :size="13" :stroke="1.9" />
              总览
            </button>
            <h1>{{ pageTitle }}</h1>
            <div v-if="detailPool" class="page-sub">
              <span v-if="detailPool.snapshot.plan_type">{{ detailPool.snapshot.plan_type }}</span>
              <span class="tag" :class="sourceTone(detailPool)">{{ sourceShort(detailPool) }}</span>
              <span v-if="detailPool.data_status !== 'live'" class="sub-state" :class="sourceTone(detailPool)">{{ detailPool.data_status_text }}</span>
              <span>更新于 {{ fmtDateTime(detailPool.snapshot.captured_at) }}（{{ fmtRelative(detailPool.snapshot.captured_at, now) }}）</span>
            </div>
          </template>
          <template v-else>
            <h1>{{ pageTitle }}</h1>
          </template>
        </div>
        <div class="head-actions">
          <button class="icon-btn" :title="`当前主题：${themeName}（点击切换）`" :aria-label="`当前主题：${themeName}，点击切换`" @click="toggleTheme">
            <Icon :name="themeIcon" :size="18" />
          </button>
          <button class="icon-btn" :class="{ spinning: refreshing }" :disabled="refreshing" title="立即刷新" aria-label="立即刷新" @click="refresh">
            <Icon name="refresh" :size="18" />
          </button>
        </div>
      </header>

      <div ref="contentEl" class="content">
        <div v-if="loadError" class="notice error" style="margin-bottom: 12px">
          <div class="body">
            <div class="notice-title">界面加载失败</div>
            <div class="notice-text">{{ loadError }}</div>
          </div>
        </div>
        <div v-if="!dashboard" class="empty-state">正在加载…</div>
        <template v-else>
          <template v-if="detail">
            <PoolDetailView
              v-if="detailPool && detailWindow"
              :pool="detailPool"
              :wv="detailWindow"
              :dashboard="dashboard"
              :now="now"
              @back="backOverview"
              @refresh="refresh"
              @go="go"
              @planner="openPlanner"
            />
            <div v-else class="empty-state">
              <h3>未找到该额度窗口</h3>
              <p>数据可能已更新，请返回总览重新选择。</p>
              <button class="btn primary" @click="backOverview">返回总览</button>
            </div>
          </template>
          <OverviewView v-else-if="tab === 'overview'" :dashboard="dashboard" :now="now" @refresh="refresh" @go="go" @detail="openDetail" />
          <PlannerView v-else-if="tab === 'planner'" :dashboard="dashboard" :now="now" :focus="plannerFocus" />
          <IntelView v-else-if="tab === 'intel'" :dashboard="dashboard" :now="now" @refresh="refresh" />
          <SettingsView v-else-if="tab === 'settings'" :dashboard="dashboard" :now="now" @refresh="refresh" />
        </template>
      </div>
    </main>
  </div>
</template>

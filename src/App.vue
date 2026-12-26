<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from 'vue';
import { listen } from '@tauri-apps/api/event';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { api } from './api';
import type { Dashboard, IntelReadPayload, PoolView, WindowView } from './types';
import { fmtClock, fmtDateTime, fmtRelative } from './format';
import { sourceShort, sourceTone } from './present';
import { beijingDayKey } from './clashBudget';
import Icon from './components/Icon.vue';
import OverviewView from './views/OverviewView.vue';
import PoolDetailView from './views/PoolDetailView.vue';
import PlannerView from './views/PlannerView.vue';
import IntelView from './views/IntelView.vue';
import TrafficView from './views/TrafficView.vue';
import SettingsView from './views/SettingsView.vue';

type Tab = 'overview' | 'planner' | 'intel' | 'traffic' | 'settings';
type SettingsSection = 'collect' | 'plans' | 'notify';
interface DetailTarget {
  poolId: string;
  windowKind: string;
}

const tab = ref<Tab>('overview');
const detail = ref<DetailTarget | null>(null);
const plannerFocus = ref<{ poolId: string; windowKind: string } | null>(null);
const sideCollapsed = ref(false);
const settingsSection = ref<SettingsSection>('collect');
const settingsOpen = ref(false);
const dashboard = ref<Dashboard | null>(null);
const now = ref(Math.floor(Date.now() / 1000));
const refreshing = ref(false);
const loadError = ref<string | null>(null);
const contentEl = ref<HTMLElement | null>(null);
let unlisten: (() => void) | null = null;
let tickTimer: number | undefined;

const titles: Record<Tab, string> = { overview: '总览', planner: '额度规划', intel: '重置情报', traffic: '流量', settings: '设置' };

let loadInFlight = false;
let loadPending = false;
let intelRev = 0;
async function load() {
  if (loadInFlight) {
    loadPending = true;
    return;
  }
  loadInFlight = true;
  try {
    const rev = intelRev;
    const d = await api.dashboard();
    if (rev !== intelRev) {
      // 请求期间本地已更新已读状态，丢弃这份可能较旧的结果并立即重拉
      loadPending = true;
    } else {
      dashboard.value = d;
      loadError.value = null;
    }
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
    await api.refreshNow();
    // 后端也会发 qr://updated，但事件可能丢失或晚到：这里主动兜底重拉一次（load 自带去重）
    await load();
  } catch (e) {
    loadError.value = String(e);
  } finally {
    refreshing.value = false;
  }
}

/** 额度详情页切换「按重置卡规划」：只重算计划曲线，不兑换重置卡。 */
async function onCardPlan(payload: { windowKind: string; active: boolean }) {
  const p = detailPool.value;
  if (!p) return;
  try {
    if (payload.active) {
      await api.startResetCardPlan(p.snapshot.platform, p.snapshot.pool_id, payload.windowKind);
    } else {
      await api.stopResetCardPlan(p.snapshot.platform, p.snapshot.pool_id, payload.windowKind);
    }
    await load();
  } catch (e) {
    loadError.value = String(e);
  }
}

function go(t: string) {
  tab.value = t as Tab;
  detail.value = null;
  if (t !== 'planner') plannerFocus.value = null;
  settingsOpen.value = t === 'settings';
}

// 点击侧边栏「设置」：在设置页内切换折叠；从其他页面进入时展开分组；侧边栏收起时先展开侧边栏
function onSettingsClick() {
  if (sideCollapsed.value) {
    sideCollapsed.value = false;
    go('settings');
  } else if (tab.value === 'settings' && !detail.value) {
    settingsOpen.value = !settingsOpen.value;
  } else {
    go('settings');
  }
}

function selectSettingsSection(s: SettingsSection) {
  settingsSection.value = s;
  if (tab.value !== 'settings' || detail.value) go('settings');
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

type ThemePref = 'light' | 'dark';
const THEME_KEY = 'qr_theme';
const THEME_ORDER: ThemePref[] = ['light', 'dark'];
function readThemePref(): ThemePref {
  try {
    const v = localStorage.getItem(THEME_KEY);
    if (v === 'light' || v === 'dark') return v;
  } catch {
    // 忽略本地存储不可用
  }
  return 'light';
}
const themePref = ref<ThemePref>(readThemePref());
const isDark = computed(() => themePref.value === 'dark');
const themeName = computed(() => (themePref.value === 'light' ? '浅色' : '深色'));
const themeIcon = computed(() => (isDark.value ? 'moon' : 'sun'));
function applyTheme() {
  document.documentElement.dataset.theme = themePref.value;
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
    if ((t === 'light' || t === 'dark') && t !== themePref.value) {
      setThemePref(t);
    }
  }
);
function toggleTheme() {
  const idx = THEME_ORDER.indexOf(themePref.value);
  const next = THEME_ORDER[(idx + 1) % THEME_ORDER.length];
  setThemePref(next);
  if (dashboard.value) dashboard.value.settings.theme = next;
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

// 跨北京时间零点：机场「今日用量」这类按自然日统计的数据随 dashboard 下发，必须在零点立即重拉，
// 不能只更新倒计时而继续展示昨天的数据（后端同时返回数据所属日期，日期不符时前端按无数据处理）
const beijingDay = computed(() => beijingDayKey(now.value));
watch(beijingDay, () => {
  void load();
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

let disposed = false;
onMounted(async () => {
  applyTheme();
  // 先注册监听再加载，避免错过启动时自动刷新发出的 qr://updated 事件
  try {
    const un = await listen('qr://updated', () => load());
    // 等待注册期间组件可能已卸载：立即注销，避免监听泄漏
    if (disposed) un();
    else unlisten = un;
  } catch {
    // 监听注册失败不阻止首屏加载与倒计时
  }
  await load();
  if (!disposed) startTick();
});

onUnmounted(() => {
  disposed = true;
  if (unlisten) {
    unlisten();
    unlisten = null;
  }
  if (tickTimer) window.clearInterval(tickTimer);
});

const unread = computed(() => dashboard.value?.unread_count ?? 0);
const lastCycle = computed(() => dashboard.value?.runtime.last_provider_cycle_at ?? null);
function provLabel(p: string) {
  return p === 'codex' ? 'Codex' : p === 'agy' ? 'Antigravity' : p === 'clash' ? '机场额度' : p;
}
function stateText(s: string) {
  return s === 'ok' ? '正常' : s === 'error' ? '采集失败' : s === 'disabled' ? '已关闭' : s === 'unconfigured' ? '未配置' : '等待采集';
}

const overallTone = computed(() => {
  const d = dashboard.value;
  if (!d) return '';
  const rt = d.runtime;
  // 数据库损坏优先于采集状态：采集成功写入一个坏掉的库并不代表数据正常
  if (rt.db_integrity_error) return 'err';
  if (rt.providers.some((p) => p.state === 'error') || rt.intel_error) return 'err';
  if (rt.providers.some((p) => p.state !== 'ok' && p.state !== 'disabled')) return 'warn';
  const intelOk = !d.settings.tokenusage_enabled || !!rt.intel_last_success_at;
  if (rt.providers.some((p) => p.state === 'ok') && intelOk) return 'ok';
  return 'warn';
});
const overallText = computed(() => {
  if (!dashboard.value) return '正在加载…';
  if (dashboard.value.runtime.db_integrity_error) return `数据库异常 · ${fmtClock(lastCycle.value)}`;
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
  if (d.runtime.db_integrity_error) parts.unshift(`数据库完整性检查未通过：${d.runtime.db_integrity_error}`);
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
// 标记已读后，后端直接返回最新未读数：就地更新角标并清除匹配的总览公告提醒，
// 不再为一次已读状态重建整份 dashboard
function onIntelRead(payload: IntelReadPayload) {
  intelRev++;
  const d = dashboard.value;
  if (!d) return;
  // 以后端返回的最新未读数为准（而不是与旧值取较小值），期间新到情报也不会把角标压在旧低值
  d.unread_count = Math.max(0, payload.unread);
  for (const p of d.pools) {
    const a = p.intel_alert;
    if (!a) continue;
    const matches = payload.uid ? a.uid === payload.uid : payload.platform ? a.platform === payload.platform : true;
    if (matches) p.intel_alert = null;
  }
}
</script>

<template>
  <div class="app" :class="{ 'side-collapsed': sideCollapsed }">
    <aside class="sidebar">
      <div class="brand-row">
        <svg class="brand-mark" width="24" height="24" viewBox="0 0 1024 1024" aria-hidden="true">
          <rect width="1024" height="1024" rx="201" fill="#D97757" />
          <path d="M788.98 319.16 A337.50 337.50 0 1 1 704.84 235.02 L633.24 306.61 A238.50 238.50 0 1 0 717.39 390.76 Z" fill="#FCFCFB" />
          <path d="M512 512 781.94 242.06" fill="none" stroke="#FCFCFB" stroke-width="38.5" stroke-linecap="round" />
          <circle cx="512" cy="512" r="60" fill="#FCFCFB" />
          <path d="M629.38 629.38 773.63 773.63" fill="none" stroke="#FCFCFB" stroke-width="84" stroke-linecap="round" />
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
        <button class="nav-item" :class="{ active: tab === 'traffic' }" title="流量" aria-label="流量" @click="go('traffic')">
          <Icon name="traffic" :size="18" />
          <span class="nav-label">流量</span>
        </button>
        <div class="nav-group">
          <button
            class="nav-item"
            :class="{ active: tab === 'settings' && !detail, open: settingsOpen }"
            title="设置"
            aria-label="设置"
            :aria-expanded="settingsOpen && !sideCollapsed"
            @click="onSettingsClick"
          >
            <Icon name="settings" :size="18" />
            <span class="nav-label">设置</span>
            <Icon class="nav-chevron" name="chevron-down" :size="14" :stroke="2" />
          </button>
          <div v-if="settingsOpen && !sideCollapsed" class="nav-sub" role="group" aria-label="设置分组">
            <button
              class="nav-sub-item"
              :class="{ active: tab === 'settings' && !detail && settingsSection === 'collect' }"
              :aria-current="tab === 'settings' && !detail && settingsSection === 'collect' ? 'page' : undefined"
              @click="selectSettingsSection('collect')"
            >
              数据采集
            </button>
            <button
              class="nav-sub-item"
              :class="{ active: tab === 'settings' && !detail && settingsSection === 'plans' }"
              :aria-current="tab === 'settings' && !detail && settingsSection === 'plans' ? 'page' : undefined"
              @click="selectSettingsSection('plans')"
            >
              额度策略
            </button>
            <button
              class="nav-sub-item"
              :class="{ active: tab === 'settings' && !detail && settingsSection === 'notify' }"
              :aria-current="tab === 'settings' && !detail && settingsSection === 'notify' ? 'page' : undefined"
              @click="selectSettingsSection('notify')"
            >
              通知
            </button>
          </div>
        </div>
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
        <div v-if="loadError" class="notice error load-error-notice">
          <div class="body">
            <div class="notice-title">界面加载失败</div>
            <div class="notice-text">{{ loadError }}</div>
          </div>
        </div>
        <div v-if="!dashboard" class="empty-state">正在加载…</div>
        <template v-else>
          <!-- 数据库完整性检查未通过：这类损坏下总览看起来仍正常，只是历史变空，需要在界面上明确提示 -->
          <div v-if="dashboard.runtime.db_integrity_error" class="notice error db-integrity-notice" role="alert">
            <div class="body">
              <div class="notice-title">数据库完整性检查未通过</div>
              <div class="notice-text">
                本地数据库可能已受损：额度历史与情报不一定完整，采集与规划仍会继续。请查看运行日志（<code>%APPDATA%\dev.quotaradar.app\quotaradar.log</code>），并备份数据库目录（<code>%LOCALAPPDATA%\dev.quotaradar.app\</code>）下的
                <code>quotaradar.db</code> 及同目录的 <code>-wal</code> / <code>-shm</code> 文件。详情：{{ dashboard.runtime.db_integrity_error }}
              </div>
            </div>
          </div>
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
              @read="onIntelRead"
              @cardplan="onCardPlan"
            />
            <div v-else class="empty-state">
              <h3>未找到该额度窗口</h3>
              <p>数据可能已更新，请返回总览重新选择。</p>
              <button class="btn primary" @click="backOverview">返回总览</button>
            </div>
          </template>
          <OverviewView v-else-if="tab === 'overview'" :dashboard="dashboard" :now="now" @refresh="refresh" @go="go" @detail="openDetail" @read="onIntelRead" />
          <PlannerView v-else-if="tab === 'planner'" :dashboard="dashboard" :now="now" :focus="plannerFocus" />
          <IntelView v-else-if="tab === 'intel'" :dashboard="dashboard" :now="now" @refresh="refresh" @read="onIntelRead" />
          <TrafficView v-else-if="tab === 'traffic'" :now="now" />
          <SettingsView v-else-if="tab === 'settings'" v-model:section="settingsSection" :dashboard="dashboard" :now="now" @refresh="refresh" />
        </template>
      </div>
    </main>
  </div>
</template>

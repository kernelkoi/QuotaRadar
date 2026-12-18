<script setup lang="ts">
import { computed, ref } from 'vue';
import type { Dashboard, PoolView, WindowView } from '../types';
import ProgressBar from '../components/ProgressBar.vue';
import { api } from '../api';
import {
  fmtDateTime,
  fmtShortDateTime,
  fmtDuration,
  fmtRelative,
  fmtPct,
  fmtSigned,
  statusLabel,
  statusHint,
  eventKindLabel,
  intelEventLabel,
  platformLabel,
} from '../format';

const props = defineProps<{ dashboard: Dashboard; now: number }>();
const emit = defineEmits<{ (e: 'refresh'): void; (e: 'go', tab: string): void }>();

function statusTone(s: string): 'ok' | 'info' | 'warn' | 'bad' {
  return s === 'on_track' ? 'ok' : s === 'under' ? 'info' : s === 'fast' ? 'warn' : 'bad';
}
function sourceShort(pool: PoolView): string {
  return pool.snapshot.source === 'codex-app-server' || pool.snapshot.source === 'agy-cli' ? '真实采集' : pool.snapshot.source === 'manual' ? '手动输入' : '模拟数据';
}
function sourcePill(pool: PoolView): string {
  if (pool.data_status === 'error_stale') return 'bad';
  if (pool.data_status === 'stale' || pool.data_status === 'stale_manual' || pool.data_status === 'mock') return 'warn';
  if (pool.data_status === 'manual') return 'info';
  return 'ok';
}
function poolIcon(platform: string): string {
  return platform === 'codex' ? 'C' : 'A';
}

function isShortWindow(wv: WindowView): boolean {
  return wv.window.window_minutes !== null && wv.window.window_minutes < 1440;
}

// 短窗口（如 5 小时）默认折叠成一行摘要，点击展开；池内只有短窗口时保持展开
const expandedWindows = ref<Record<string, boolean>>({});
function windowKey(pool: PoolView, wv: WindowView): string {
  return `${pool.snapshot.pool_id}:${wv.window.kind}`;
}
function canCollapse(pool: PoolView, wv: WindowView): boolean {
  return isShortWindow(wv) && pool.windows.some((o) => !isShortWindow(o));
}
function isCollapsed(pool: PoolView, wv: WindowView): boolean {
  return canCollapse(pool, wv) && !expandedWindows.value[windowKey(pool, wv)];
}
function toggleWindow(pool: PoolView, wv: WindowView) {
  const k = windowKey(pool, wv);
  expandedWindows.value = { ...expandedWindows.value, [k]: !expandedWindows.value[k] };
}

function paceText(w: WindowView): string {
  const p = w.pace;
  if (!p.sufficient_history) {
    return `历史数据不足（需 ≥1 小时、至少 2 个采样点，当前 ${p.sample_count} 点），暂不估算消耗速度与耗尽时间`;
  }
  const parts: string[] = [];
  if (p.burn_per_day !== null) parts.push(`近期速度 ${p.burn_per_day.toFixed(1)}%/天`);
  if (p.burn_per_hour !== null && p.burn_per_hour <= 0.01) {
    parts.push('近期消耗速度为 0，按当前节奏重置前不会耗尽');
    return parts.join(' · ');
  }
  if (p.speed_ratio !== null) parts.push(`为维持到重置所需速度的 ${p.speed_ratio.toFixed(2)}×`);
  if (p.eta_exhaust_at !== null) {
    const beforeReset = w.window.resets_at !== null && p.eta_exhaust_at < w.window.resets_at;
    parts.push(
      `预计耗尽 ${fmtShortDateTime(p.eta_exhaust_at)}` +
        (beforeReset ? '（早于重置）' : p.exhausted_before_reset ? '（重置前会先触及应急储备）' : '（晚于重置）')
    );
  } else if (p.exhausted_before_reset) {
    parts.push('按当前节奏预计重置前会跌破应急储备');
  }
  return parts.join(' · ');
}

// 预计重置时剩余：后端按近期消耗速度统一外推，避免前端重复计算口径不一致
function projectedReset(wv: WindowView): number | null {
  return wv.pace.sufficient_history ? wv.pace.projected_reset_remaining : null;
}

const pools = computed(() => props.dashboard.pools);
const hasErrors = computed(() => pools.value.some((p) => p.data_status === 'error_stale' || p.data_status === 'stale'));

// 采集状态：一切正常时折叠成一行摘要，只有异常或等待二次确认时才展开详情
const hasStatusIssue = computed(() => {
  const rt = props.dashboard.runtime;
  return rt.providers.some((p) => p.state === 'error') || !!rt.intel_error || rt.recheck_pending;
});
const statusSummary = computed(() => {
  const rt = props.dashboard.runtime;
  const parts = rt.providers.map((p) => `${platformLabel(p.platform)} ${providerText(p.state)}`);
  parts.push(rt.intel_last_success_at ? '情报源正常' : '情报源尚未检查');
  return parts.join(' · ');
});

// 公告提醒优先展示周额度（较长周期）的重置时间，缺失时退回第一个窗口
function alertWindow(pool: PoolView): WindowView | undefined {
  return pool.windows.find((w) => w.window.kind === 'weekly') ?? pool.windows[0];
}

function openLink(url: string) {
  api.openExternal(url);
}
function providerDot(state: string): string {
  return state === 'ok' ? 'ok' : state === 'error' ? 'bad' : state === 'disabled' ? '' : 'warn';
}
function providerText(state: string): string {
  switch (state) {
    case 'ok':
      return '正常';
    case 'error':
      return '采集失败';
    case 'unconfigured':
      return '未配置';
    case 'disabled':
      return '已关闭';
    default:
      return '等待采集';
  }
}
</script>

<template>
  <div>
    <!-- 采集异常提示 -->
    <div v-if="hasErrors" class="alert-banner" style="margin-bottom: 12px">
      <div class="body">
        <div class="alert-title">部分额度数据不是最新的</div>
        <div class="alert-text">下方标有“过期/采集失败”的卡片显示的是上一次成功采集的数据，不代表额度耗尽；详情见页面底部「数据采集状态」。</div>
      </div>
    </div>

    <!-- 空状态 -->
    <div v-if="pools.length === 0" class="card">
      <div class="empty">
        <h3>尚未采集到额度数据</h3>
        <p class="muted" style="margin: 0 0 14px">
          Codex 通过官方 App Server 只读接口自动采集；Antigravity 可在设置中选择官方 CLI（<code>agy usage --json</code>）、手动填写或模拟数据。
        </p>
        <div class="row" style="justify-content: center">
          <button class="btn btn-primary" @click="emit('refresh')">立即刷新</button>
          <button class="btn" @click="emit('go', 'settings')">前往设置</button>
        </div>
      </div>
    </div>

    <!-- 平台额度卡片 -->
    <div v-for="pool in pools" :key="pool.snapshot.pool_id" class="card pool-card">
      <div class="pool-head">
        <div>
          <div class="pool-name">
            <span class="plat-icon" :class="pool.snapshot.platform">{{ poolIcon(pool.snapshot.platform) }}</span>
            {{ pool.snapshot.pool_label }}
            <span v-if="pool.snapshot.plan_type" class="pill">{{ pool.snapshot.plan_type }}</span>
            <span class="pill" :class="sourcePill(pool)">{{ sourceShort(pool) }}</span>
            <span v-if="pool.data_status === 'stale' || pool.data_status === 'error_stale' || pool.data_status === 'stale_manual'" class="pill bad">数据已过期</span>
          </div>
          <div class="pool-sub">
            <span>{{ pool.source_label }}</span>
            <span v-if="pool.snapshot.account_hint">· 账户 {{ pool.snapshot.account_hint }}</span>
            <span>· 最近成功采集 {{ fmtDateTime(pool.snapshot.captured_at) }}（{{ fmtRelative(pool.snapshot.captured_at, now) }}）</span>
          </div>
          <div v-if="pool.data_status !== 'live'" class="pool-sub" style="margin-top: 2px">
            <span :class="pool.data_status === 'error_stale' || pool.data_status === 'stale' || pool.data_status === 'stale_manual' ? 'pill bad' : 'pill info'" style="height: 18px">{{ pool.data_status_text }}</span>
          </div>
        </div>
      </div>

      <!-- 官方重置公告提醒 -->
      <div v-if="pool.intel_alert" class="alert-banner">
        <div class="body">
          <div class="alert-title">检测到 {{ platformLabel(pool.snapshot.platform) }} 重置相关公告（{{ fmtShortDateTime(pool.intel_alert.posted_at) }} 发布）</div>
          <div class="alert-text">
            {{ pool.intel_alert.title }}。{{ pool.intel_alert.summary }}
          </div>
          <div class="alert-text">
            正常重置时间：<b>{{ alertWindow(pool)?.window.resets_at ? fmtDateTime(alertWindow(pool)!.window.resets_at) : '未知' }}</b>
            <template v-if="alertWindow(pool)?.eval?.temp_boost"> · <b>已启用临时加速消耗策略</b>（应急储备 {{ alertWindow(pool)!.eval!.reserve_percent }}% 仍保留）</template>
            · 请核实公告是否覆盖当前账户，不要因此把额度耗尽。
          </div>
          <div class="row" style="margin-top: 6px">
            <button class="btn btn-sm" @click="emit('go', 'intel')">查看情报</button>
            <button class="btn btn-sm" @click="emit('go', 'settings')">调整策略</button>
          </div>
        </div>
      </div>

      <!-- 窗口 -->
      <div v-for="wv in pool.windows" :key="wv.window.kind" class="window-row">
        <div class="window-head">
          <span class="window-label">{{ wv.window.label }}</span>
          <span v-if="wv.eval && !wv.eval.window_ended" class="pill" :class="statusTone(wv.eval.status)" :title="statusHint(wv.eval.status)">{{ statusLabel(wv.eval.status) }}</span>
          <span v-else-if="wv.eval && wv.eval.window_ended" class="pill warn">周期已结束 · 等待新数据</span>
          <span v-else class="pill">缺少重置时间</span>
          <span v-if="wv.eval?.temp_boost" class="pill accent">临时加速中</span>
          <span v-if="wv.eval && !wv.eval.window_ended" class="small muted">{{ statusHint(wv.eval.status) }}</span>
          <button
            v-if="canCollapse(pool, wv)"
            class="btn btn-ghost btn-sm window-toggle"
            :aria-expanded="!isCollapsed(pool, wv)"
            :aria-label="`${isCollapsed(pool, wv) ? '展开' : '收起'} ${wv.window.label} 详情`"
            @click="toggleWindow(pool, wv)"
          >
            {{ isCollapsed(pool, wv) ? '展开' : '收起' }}
            <svg :class="{ flip: !isCollapsed(pool, wv) }" width="11" height="11" viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="M2.5 4.5 L6 8 L9.5 4.5" /></svg>
          </button>
        </div>

        <div v-if="isCollapsed(pool, wv)" class="window-compact">
          <span class="compact-num">{{ fmtPct(wv.window.remaining_percent, 0) }}<small> 剩余</small></span>
          <div class="compact-bar">
            <ProgressBar
              :remaining="wv.window.remaining_percent"
              :plan="wv.eval && !wv.eval.window_ended ? wv.eval.plan_remaining : null"
              :reserve="wv.eval ? wv.eval.reserve_percent : wv.plan.reserve_percent"
              :tone="wv.eval && !wv.eval.window_ended ? statusTone(wv.eval.status) : 'muted'"
            />
          </div>
          <span class="figure">计划剩余 <b>{{ wv.eval ? fmtPct(wv.eval.plan_remaining, 1) : '—' }}</b></span>
          <span class="figure">距重置 <b>{{ wv.window.resets_at ? fmtDuration(wv.window.resets_at - now) : '—' }}</b></span>
          <span class="figure">建议可用 <b>{{ wv.eval ? fmtPct(wv.eval.today_budget, 1) : '—' }}</b></span>
        </div>

        <template v-else>
          <div class="window-figures">
            <template v-if="wv.eval">
              <div class="big-num" :class="wv.eval.status">{{ fmtPct(wv.eval.actual_remaining, 0) }}<small> 实际剩余</small></div>
              <div class="figure">计划剩余 <b>{{ fmtPct(wv.eval.plan_remaining, 1) }}</b></div>
              <div class="figure">偏差 <b>{{ fmtSigned(wv.eval.deviation) }} pp</b></div>
              <div class="figure">应急储备 <b>{{ fmtPct(wv.eval.reserve_percent, 0) }}</b></div>
            </template>
            <template v-else>
              <div class="big-num">{{ fmtPct(wv.window.remaining_percent, 0) }}<small> 实际剩余</small></div>
              <div class="figure muted">缺少窗口时长或重置时间，无法计算计划</div>
            </template>
          </div>

          <ProgressBar
            :remaining="wv.window.remaining_percent"
            :plan="wv.eval && !wv.eval.window_ended ? wv.eval.plan_remaining : null"
            :reserve="wv.eval ? wv.eval.reserve_percent : wv.plan.reserve_percent"
            :tone="wv.eval && !wv.eval.window_ended ? statusTone(wv.eval.status) : 'muted'"
          />

          <div class="metrics">
            <div class="metric">
              <div class="k">周期进度</div>
              <div class="v">{{ wv.eval ? fmtPct(wv.eval.progress * 100, 0) : '—' }}</div>
              <div class="s" v-if="wv.eval && isShortWindow(wv)">共 {{ Math.round((wv.window.window_minutes ?? 0) / 60) }} 小时窗口</div>
              <div class="s" v-else-if="wv.eval">第 {{ wv.eval.day_index }} 天 / 共 {{ Math.ceil(wv.eval.total_days) }} 天</div>
              <div class="s" v-else>—</div>
            </div>
            <div class="metric">
              <div class="k">距重置</div>
              <div class="v">{{ wv.window.resets_at ? fmtDuration(wv.window.resets_at - now) : '—' }}</div>
              <div class="s">{{ fmtDateTime(wv.window.resets_at) }}</div>
            </div>
            <div class="metric">
              <div class="k">{{ isShortWindow(wv) ? '本窗口剩余建议可用' : '今日剩余建议可用' }}</div>
              <div class="v">{{ wv.eval ? fmtPct(wv.eval.today_budget, 1) : '—' }}</div>
              <div class="s">占{{ isShortWindow(wv) ? '本窗口' : '本周期' }}额度 · 计划口径</div>
            </div>
            <div class="metric">
              <div class="k">预计重置时还剩</div>
              <div class="v">{{ projectedReset(wv) !== null ? fmtPct(projectedReset(wv)!, 1) : '—' }}</div>
              <div class="s">{{ projectedReset(wv) !== null ? '按近期消耗速度外推' : '历史数据不足，暂不估算' }}</div>
            </div>
          </div>

          <div class="pace-line">
            <span class="dot" :class="wv.pace.sufficient_history ? (wv.pace.exhausted_before_reset ? 'warn' : 'ok') : ''"></span>
            <span>{{ paceText(wv) }}</span>
          </div>
        </template>
      </div>

      <!-- 重置卡 -->
      <div v-if="pool.snapshot.reset_credits" class="credits-line">
        <span class="pill info">重置卡 ×{{ pool.snapshot.reset_credits.available_count }}</span>
        <template v-if="pool.snapshot.reset_credits.credits.length">
          <span v-for="c in pool.snapshot.reset_credits.credits" :key="c.id">
            {{ c.title || '重置卡' }}
            <template v-if="c.expires_at"> · 到期 {{ fmtDateTime(c.expires_at) }}</template>
          </span>
        </template>
        <span class="faint small">仅展示，不自动兑换</span>
      </div>
    </div>

    <!-- 底部：最新情报 + 采集状态 -->
    <div class="grid-2" style="margin-top: 14px">
      <div class="card" style="margin-top: 0">
        <div class="card-head">
          <div class="card-title">最新重置情报</div>
          <button class="btn btn-ghost btn-sm" @click="emit('go', 'intel')">查看全部 →</button>
        </div>
        <div v-if="dashboard.intel_latest.length === 0" class="muted small">暂无情报。点击右上角“立即刷新”拉取 tokenusage.dev 的公开重置公告。</div>
        <div v-else class="intel-mini">
          <div v-for="it in dashboard.intel_latest.slice(0, 3)" :key="it.uid" class="intel-mini-item" @click="emit('go', 'intel')">
            <span v-if="!it.is_read" class="unread-dot"></span>
            <div>
              <div class="im-title">{{ it.title }}</div>
              <div class="im-meta">{{ platformLabel(it.platform) }} · {{ intelEventLabel(it.event_type) }} · 发布于 {{ fmtShortDateTime(it.posted_at) }} · {{ it.source }}</div>
            </div>
          </div>
        </div>
        <div class="progress-legend" style="margin-top: 10px">
          <a v-for="c in dashboard.credits" :key="c.url" href="#" @click.prevent="openLink(c.url)">{{ c.label }}</a>
        </div>
      </div>

      <div class="card" style="margin-top: 0">
        <div class="card-head">
          <div class="card-title">数据采集状态</div>
          <span class="small muted">后台每 {{ dashboard.settings.refresh_provider_minutes }} 分钟采集额度 / {{ dashboard.settings.refresh_intel_minutes }} 分钟检查情报</span>
        </div>
        <div v-if="!hasStatusIssue" class="row wrap">
          <span class="dot ok"></span>
          <span class="small">{{ statusSummary }}</span>
          <span v-if="dashboard.runtime.intel_last_success_at" class="small muted">· 最近检查 {{ fmtShortDateTime(dashboard.runtime.intel_last_success_at) }}</span>
        </div>
        <div v-else class="status-list">
          <div v-for="rt in dashboard.runtime.providers" :key="rt.platform" class="status-item">
            <span class="dot" :class="providerDot(rt.state)"></span>
            <div>
              <div class="status-name">{{ platformLabel(rt.platform) }} 额度 · {{ providerText(rt.state) }}</div>
              <div class="status-detail">
                <template v-if="rt.message">{{ rt.message }}</template>
                <template v-else-if="rt.state === 'ok'">采集正常</template>
                <template v-if="rt.last_success_at"> · 最近成功 {{ fmtShortDateTime(rt.last_success_at) }}</template>
                <template v-if="rt.state === 'error' && rt.last_attempt_at"> · 最近尝试 {{ fmtShortDateTime(rt.last_attempt_at) }}</template>
              </div>
            </div>
          </div>
          <div class="status-item">
            <span class="dot" :class="dashboard.runtime.intel_error ? 'bad' : dashboard.runtime.intel_last_success_at ? 'ok' : ''"></span>
            <div>
              <div class="status-name">重置情报源 · tokenusage.dev</div>
              <div class="status-detail">
                <template v-if="dashboard.runtime.intel_error">{{ dashboard.runtime.intel_error }}</template>
                <template v-else-if="dashboard.runtime.intel_last_success_at">检查正常 · 最近成功 {{ fmtShortDateTime(dashboard.runtime.intel_last_success_at) }}</template>
                <template v-else>尚未检查</template>
                <template v-if="dashboard.runtime.recheck_pending"> · 正在等待二次采样确认异常恢复…</template>
              </div>
            </div>
          </div>
        </div>
      </div>
    </div>
  </div>
</template>

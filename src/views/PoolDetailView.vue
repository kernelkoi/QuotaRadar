<script setup lang="ts">
import { computed } from 'vue';
import type { Dashboard, PoolView, WindowView } from '../types';
import ProgressBar from '../components/ProgressBar.vue';
import Icon from '../components/Icon.vue';
import {
  fmtDateTime,
  fmtShortDateTime,
  fmtDuration,
  fmtRelative,
  fmtPct,
  statusLabel,
  statusHint,
  platformLabel,
} from '../format';

const props = defineProps<{
  pool: PoolView;
  wv: WindowView;
  dashboard: Dashboard;
  now: number;
}>();
const emit = defineEmits<{
  (e: 'back'): void;
  (e: 'refresh'): void;
  (e: 'go', tab: string): void;
  (e: 'planner', target: { poolId: string; windowKind: string }): void;
}>();

function statusTone(s: string): 'ok' | 'info' | 'warn' | 'bad' {
  return s === 'on_track' ? 'ok' : s === 'under' ? 'info' : s === 'fast' ? 'warn' : 'bad';
}
function isShortWindow(wv: WindowView): boolean {
  return wv.window.window_minutes !== null && wv.window.window_minutes < 1440;
}
function pctNumber(wv: WindowView): string {
  const v = wv.eval ? wv.eval.actual_remaining : wv.window.remaining_percent;
  return String(Math.round(v));
}
function deviationText(wv: WindowView): string {
  if (!wv.eval) return '';
  const d = wv.eval.deviation;
  return `${d >= 0 ? '比计划多' : '比计划少'} ${Math.abs(d).toFixed(1)} pp`;
}
function barPlan(wv: WindowView): number | null {
  return wv.eval && !wv.eval.window_ended ? wv.eval.plan_remaining : null;
}
function barTone(wv: WindowView): 'ok' | 'warn' | 'bad' | 'muted' | 'info' {
  return wv.eval && !wv.eval.window_ended ? statusTone(wv.eval.status) : 'muted';
}
function barReserve(wv: WindowView): number {
  return wv.eval ? wv.eval.reserve_percent : wv.plan.reserve_percent;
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

const windowStart = computed(() => {
  const w = props.wv;
  if (!w.window.resets_at || !w.window.window_minutes) return null;
  return w.window.resets_at - w.window.window_minutes * 60;
});
const modeLabel = computed(() => (props.wv.plan.mode === 'uniform' ? '均匀消耗' : '前置消耗'));
const phaseSummary = computed(() => {
  const plan = props.wv.plan;
  if (plan.mode !== 'front_loaded' || !plan.phases.length) return '';
  return plan.phases.map((p) => `${p.label} ${p.days} 天 ${p.share_percent.toFixed(0)}%`).join(' · ');
});

// 公告提醒优先展示周额度（较长周期）的重置时间，缺失时退回第一个窗口
function alertWindow(pool: PoolView): WindowView | undefined {
  return pool.windows.find((w) => w.window.kind === 'weekly') ?? pool.windows[0];
}
</script>

<template>
  <div class="column detail-column">
    <!-- 官方重置公告提醒 -->
    <div v-if="pool.intel_alert" class="notice slim intel-alert">
      <div class="body">
        <div class="notice-title">检测到 {{ platformLabel(pool.snapshot.platform) }} 重置相关公告（{{ fmtShortDateTime(pool.intel_alert.posted_at) }} 发布）</div>
        <div class="notice-text">{{ pool.intel_alert.title }}。{{ pool.intel_alert.summary }}</div>
        <div class="notice-text">
          正常重置时间：<b>{{ alertWindow(pool)?.window.resets_at ? fmtDateTime(alertWindow(pool)!.window.resets_at) : '未知' }}</b>
          <template v-if="alertWindow(pool)?.eval?.temp_boost"> · <b>已启用临时加速消耗策略</b>（应急储备 {{ alertWindow(pool)!.eval!.reserve_percent }}% 仍保留）</template>
          · 请核实公告是否覆盖当前账户，不要因此把额度耗尽。
        </div>
        <div class="notice-actions">
          <button class="btn sm" @click="emit('go', 'intel')">查看情报</button>
          <button class="btn sm" @click="emit('go', 'settings')">调整策略</button>
        </div>
      </div>
    </div>

    <!-- 摘要 -->
    <div class="summary">
      <div class="summary-num">{{ pctNumber(wv) }}<span>%</span><small>剩余</small></div>
      <div class="summary-facts">
        <template v-if="wv.eval && wv.eval.window_ended">
          <span class="status muted">周期已结束 · 等待新数据</span>
        </template>
        <template v-else-if="wv.eval">
          <span class="status" :class="statusTone(wv.eval.status)" :title="statusHint(wv.eval.status)">
            <i class="dot" :class="statusTone(wv.eval.status)"></i>{{ statusLabel(wv.eval.status) }} · {{ deviationText(wv) }}
          </span>
          <span v-if="wv.window.resets_at"><b>{{ fmtDuration(wv.window.resets_at - now) }}</b> 后重置</span>
          <span v-if="wv.window.resets_at" class="sub">{{ fmtDateTime(wv.window.resets_at) }}</span>
          <span v-if="wv.eval.temp_boost" class="sub boost">临时加速消耗已启用</span>
        </template>
        <template v-else>
          <span class="status muted">缺少重置时间</span>
          <span v-if="!wv.window.resets_at" class="sub">满额窗口可能不提供重置时间，暂不计算计划偏差</span>
          <span v-if="wv.window.resets_at" class="sub">{{ fmtDateTime(wv.window.resets_at) }}</span>
        </template>
      </div>
    </div>

    <ProgressBar
      :remaining="wv.window.remaining_percent"
      :plan="barPlan(wv)"
      :reserve="barReserve(wv)"
      :tone="barTone(wv)"
    />
    <div class="legend">
      <span class="legend-item"><span class="swatch"></span>实际剩余 {{ fmtPct(wv.window.remaining_percent, 0) }}</span>
      <span v-if="wv.eval && !wv.eval.window_ended" class="legend-item"><span class="swatch plan"></span>计划剩余 {{ fmtPct(wv.eval.plan_remaining, 1) }}</span>
      <span v-if="barReserve(wv) > 0" class="legend-item"><span class="swatch reserve"></span>应急储备 {{ fmtPct(barReserve(wv), 0) }}</span>
    </div>

    <!-- 额度指标 -->
    <section class="section">
      <div class="section-head">
        <span class="section-title">额度指标</span>
        <span class="section-meta">策略：{{ modeLabel }}</span>
      </div>
      <div class="def-grid">
        <div class="def-row">
          <span class="k">周期进度</span>
          <span class="v">
            {{ wv.eval ? fmtPct(wv.eval.progress * 100, 0) : '—' }}
            <span v-if="wv.eval && isShortWindow(wv)">· 共 {{ Math.round((wv.window.window_minutes ?? 0) / 60) }} 小时窗口</span>
            <span v-else-if="wv.eval">· 第 {{ wv.eval.day_index }} 天 / 共 {{ Math.ceil(wv.eval.total_days) }} 天</span>
          </span>
        </div>
        <div class="def-row">
          <span class="k">计划剩余</span>
          <span class="v">
            {{ wv.eval ? fmtPct(wv.eval.plan_remaining, 1) : '—' }}
            <span v-if="wv.eval">· 含应急储备 {{ fmtPct(wv.eval.reserve_percent, 0) }}</span>
            <span v-else>· 缺少重置时间</span>
          </span>
        </div>
        <div class="def-row">
          <span class="k">{{ isShortWindow(wv) ? '本窗口剩余建议可用' : '今日剩余建议可用' }}</span>
          <span class="v">
            {{ wv.eval ? fmtPct(wv.eval.today_budget, 1) : '—' }}
            <span>· 占{{ isShortWindow(wv) ? '本窗口' : '本周期' }}额度 · 计划口径</span>
          </span>
        </div>
        <div class="def-row">
          <span class="k">预计重置时还剩</span>
          <span class="v">
            {{ projectedReset(wv) !== null ? fmtPct(projectedReset(wv)!, 1) : '—' }}
            <span>· {{ projectedReset(wv) !== null ? '按近期消耗速度外推' : '历史数据不足，暂不估算' }}</span>
          </span>
        </div>
        <div class="def-row">
          <span class="k">近期消耗速度</span>
          <span class="v">
            <template v-if="wv.pace.sufficient_history">
              {{ wv.pace.burn_per_day !== null ? `${wv.pace.burn_per_day.toFixed(1)}%/天` : '—' }}
              <span v-if="wv.pace.speed_ratio !== null">· 为所需速度的 {{ wv.pace.speed_ratio.toFixed(2) }}×</span>
              <span v-else>· 采样 {{ wv.pace.sample_count }} 点</span>
            </template>
            <template v-else>
              — <span>· 历史数据不足（当前 {{ wv.pace.sample_count }} 点）</span>
            </template>
          </span>
        </div>
        <div class="def-row">
          <span class="k">当前策略</span>
          <span class="v">
            {{ modeLabel }}
            <span>· 应急储备 {{ fmtPct(wv.plan.reserve_percent, 0) }} · 偏差阈值 ±{{ wv.plan.deviation_threshold_percent }} pp</span>
            <span v-if="phaseSummary">· {{ phaseSummary }}</span>
            <span v-if="wv.plan.temp_boost">· 临时加速消耗已启用</span>
          </span>
        </div>
        <div class="def-row">
          <span class="k">距重置</span>
          <span class="v">
            {{ wv.window.resets_at ? fmtDuration(wv.window.resets_at - now) : '—' }}
            <span>· {{ fmtDateTime(wv.window.resets_at) }}</span>
          </span>
        </div>
        <div class="def-row">
          <span class="k">当前周期</span>
          <span class="v">
            {{ windowStart ? fmtDateTime(windowStart) : '—' }}
            <span>→ {{ fmtDateTime(wv.window.resets_at) }}</span>
          </span>
        </div>
      </div>
      <div class="pace-line">
        <span class="dot" :class="wv.pace.sufficient_history ? (wv.pace.exhausted_before_reset ? 'warn' : 'ok') : ''"></span>
        <span>{{ paceText(wv) }}</span>
      </div>
    </section>

    <!-- 重置卡 -->
    <section v-if="pool.snapshot.reset_credits" class="section">
      <div class="section-head">
        <span class="section-title">重置卡</span>
        <span class="section-meta">仅展示，不自动兑换</span>
      </div>
      <div class="credit-row">
        <span class="tag accent">重置卡 ×{{ pool.snapshot.reset_credits.available_count }}</span>
        <div v-if="pool.snapshot.reset_credits.credits.length" class="credit-list">
          <div v-for="c in pool.snapshot.reset_credits.credits" :key="c.id" class="credit-item">
            <div class="credit-main">{{ c.title || '重置卡' }}</div>
            <div v-if="c.expires_at" class="credit-sub">到期 {{ fmtDateTime(c.expires_at) }}</div>
          </div>
        </div>
        <div v-else class="credit-sub">暂无可用重置卡</div>
      </div>
    </section>

    <!-- 数据来源 -->
    <section class="section">
      <div class="section-head">
        <span class="section-title">数据来源</span>
        <span class="section-meta">每 {{ dashboard.settings.refresh_provider_minutes }} 分钟自动采集</span>
      </div>
      <div class="source-list">
        <div class="def-row">
          <span class="k">采集方式</span>
          <span class="v">{{ pool.source_label }}</span>
        </div>
        <div class="def-row">
          <span class="k">账户</span>
          <span class="v">{{ pool.snapshot.account_hint || '—' }}</span>
        </div>
        <div class="def-row">
          <span class="k">数据状态</span>
          <span class="v" :class="pool.data_status === 'error_stale' || pool.data_status === 'stale' || pool.data_status === 'stale_manual' ? 'bad-text' : pool.data_status === 'mock' ? 'warn-text' : ''">{{ pool.data_status_text }}</span>
        </div>
        <div class="def-row">
          <span class="k">最近成功采集</span>
          <span class="v">{{ fmtDateTime(pool.snapshot.captured_at) }} <span>· {{ fmtRelative(pool.snapshot.captured_at, now) }}</span></span>
        </div>
      </div>
    </section>

    <div class="foot-link">
      <button class="link-btn plain" @click="emit('planner', { poolId: pool.snapshot.pool_id, windowKind: wv.window.kind })">
        查看规划曲线
        <Icon name="arrow-right" :size="14" :stroke="1.9" />
      </button>
      <button class="link-btn" @click="emit('refresh')">
        <Icon name="refresh" :size="14" :stroke="1.9" />
        立即刷新
      </button>
    </div>
  </div>
</template>

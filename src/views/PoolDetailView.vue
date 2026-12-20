<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue';
import type { Dashboard, IntelReadPayload, PlannerSample, PoolView, QuotaDailyView, WindowView } from '../types';
import ProgressBar from '../components/ProgressBar.vue';
import Icon from '../components/Icon.vue';
import IntelAlert from '../components/IntelAlert.vue';
import QuotaTrendChart from '../components/QuotaTrendChart.vue';
import QuotaDailyChart from '../components/QuotaDailyChart.vue';
import { api } from '../api';
import { gapThresholdSec } from '../components/chartMath';
import { fmtDateTime, fmtShortDateTime, fmtDuration, fmtRelative, fmtPct, statusLabel, statusHint } from '../format';
import { barPlan, barReserve, barTone, deviationText, isShortWindow, pctNumber, ratioBasisText, ratioMainText, statusTone } from '../present';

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
  (e: 'read', payload: IntelReadPayload): void;
  (e: 'cardplan', payload: { windowKind: string; active: boolean }): void;
}>();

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
const cardPlanActive = computed(() => props.wv.anchor?.reason === 'reset_card');
const anchorReasonLabel = computed(() => {
  const r = props.wv.eval?.anchor_reason;
  if (r === 'reset_card') return '重置卡临期规划';
  if (r === 'early_reset') return '提前重置后重算';
  if (r === 'partial_recovery') return '额度恢复后重算';
  if (r === 'reset_time_changed') return '重置时间变化后重算';
  if (r === 'quota_rule_change') return '额度规则变化后重算';
  if (r === 'quota_drop') return '额度回落后重算';
  return '外部额度调整后重算';
});
function toggleCardPlan() {
  emit('cardplan', { windowKind: props.wv.window.kind, active: !cardPlanActive.value });
}
// 按卡到期规划所需的日均消耗：只提示可行性，不自动封顶或替用户改目标
const cardPaceWarning = computed(() => {
  const e = props.wv.eval;
  if (!e?.anchored || e.anchor_reason !== 'reset_card' || e.plan_deadline === null) return '';
  const days = (e.plan_deadline - props.now) / 86400;
  if (days <= 0) return '';
  const base = e.anchor_remaining ?? e.actual_remaining;
  const required = Math.max(0, base - e.reserve_percent) / days;
  const recent = props.wv.pace.burn_per_day;
  if (recent !== null && required > Math.max(recent * 2, 0.1)) {
    return `按卡规划需约 ${required.toFixed(1)}%/天，明显高于近期速度 ${recent.toFixed(1)}%/天，可能难以用完。`;
  }
  return '';
});
const phaseSummary = computed(() => {
  const plan = props.wv.plan;
  if (plan.mode !== 'front_loaded' || !plan.phases.length) return '';
  return plan.phases.map((p) => `${p.label} ${p.days} 天 ${p.share_percent.toFixed(0)}%`).join(' · ');
});
// 只有同时存在 5 小时与周窗口的额度池才有「5 小时 ↔ 周额度」换算可展示
const hasBothWindows = computed(
  () => props.pool.snapshot.windows.some((w) => w.kind === 'short') && props.pool.snapshot.windows.some((w) => w.kind === 'weekly')
);

// ---- 额度趋势：本地采样（get_history 已按池/窗口返回，详情页按需拉取） ----
const trendSamples = ref<PlannerSample[]>([]);
const trendLoading = ref(false);
const trendError = ref('');
let trendSeq = 0;

async function loadTrend() {
  // 机场套餐用「开通至今」的每日明细，不再展示只有本机零散采样的百分比趋势
  if (props.pool.snapshot.platform === 'clash') return;
  const seq = ++trendSeq;
  trendLoading.value = true;
  trendError.value = '';
  try {
    const h = await api.history(props.pool.snapshot.platform, props.pool.snapshot.pool_id, props.wv.window.kind);
    if (seq === trendSeq) trendSamples.value = h.samples;
  } catch (e) {
    if (seq === trendSeq) {
      trendSamples.value = [];
      trendError.value = e instanceof Error ? e.message : String(e);
    }
  } finally {
    if (seq === trendSeq) trendLoading.value = false;
  }
}

// ---- 机场套餐每日额度：从 QuotaPilot 已同步的机场面板每日明细只读导入 ----
const quotaDaily = ref<QuotaDailyView | null>(null);
const quotaDailyLoading = ref(false);
const quotaDailyError = ref('');

async function loadQuotaDaily() {
  if (props.pool.snapshot.platform !== 'clash') return;
  quotaDailyLoading.value = true;
  quotaDailyError.value = '';
  try {
    quotaDaily.value = await api.quotaDaily();
  } catch (e) {
    quotaDaily.value = null;
    quotaDailyError.value = e instanceof Error ? e.message : String(e);
  } finally {
    quotaDailyLoading.value = false;
  }
}

onMounted(() => {
  void loadTrend();
  void loadQuotaDaily();
});
// 采集到新快照（captured_at 变化）或切换了池/窗口时重拉趋势
watch(
  () => [props.pool.snapshot.platform, props.pool.snapshot.pool_id, props.wv.window.kind, props.pool.snapshot.captured_at],
  () => {
    void loadTrend();
    void loadQuotaDaily();
  }
);

const trendGapSec = computed(() => gapThresholdSec(props.dashboard.settings.refresh_provider_minutes));
// 机场额度：从「已用 / 总量 GB」文案里取出套餐总量，供趋势提示换算 GB
const trendTotalGb = computed(() => {
  if (props.pool.snapshot.platform !== 'clash') return null;
  const m = /\/\s*([\d.]+)\s*GB/i.exec(props.pool.snapshot.account_hint ?? '');
  const n = m ? Number(m[1]) : NaN;
  return Number.isFinite(n) && n > 0 ? n : null;
});
</script>

<template>
  <div class="column detail-column">
    <!-- 官方重置公告提醒 -->
    <IntelAlert :pool="pool" @go="(t) => emit('go', t)" @read="(p) => emit('read', p)" />

    <!-- 摘要 -->
    <div class="summary">
      <div class="summary-num">{{ pctNumber(wv) }}<span>%</span><small>剩余</small></div>
      <div class="summary-facts">
        <template v-if="wv.eval && wv.eval.window_ended">
          <span class="status muted">周期已结束 · 等待新数据</span>
        </template>
        <template v-else-if="wv.eval">
          <span class="status" :class="statusTone(wv.eval.status)" :title="statusHint(wv.eval.status, wv.eval)">
            <i class="dot" :class="statusTone(wv.eval.status)"></i>{{ statusLabel(wv.eval.status) }} · {{ deviationText(wv) }}
          </span>
          <span v-if="wv.window.resets_at"><b>{{ fmtDuration(wv.window.resets_at - now) }}</b> 后重置</span>
          <span v-if="wv.window.resets_at" class="sub">{{ fmtDateTime(wv.window.resets_at) }}</span>
          <span v-if="wv.eval.temp_boost" class="sub boost">临时加速消耗已启用</span>
        </template>
        <template v-else>
          <span class="status muted">{{ wv.window.resets_at ? '按到期时间展示 · 不参与额度规划' : '缺少重置时间' }}</span>
          <span v-if="!wv.window.resets_at" class="sub">满额窗口可能不提供重置时间，暂不计算计划偏差</span>
          <span v-if="wv.window.resets_at" class="sub">到期 {{ fmtDateTime(wv.window.resets_at) }} · 订阅套餐不计算每日预算</span>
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

    <!-- 额度趋势：机场套餐看开通至今的每日明细；AI 额度看本机采样 -->
    <section class="section">
      <template v-if="pool.snapshot.platform === 'clash'">
        <div class="section-head">
          <span class="section-title">每日额度变化（开通至今）</span>
          <span class="section-meta">机场面板每日明细 · 悬停查看当天用量</span>
        </div>
        <QuotaDailyChart
          :view="quotaDaily"
          :loading="quotaDailyLoading"
          :error="quotaDailyError || quotaDaily?.error || ''"
        />
      </template>
      <template v-else>
        <div class="section-head">
          <span class="section-title">额度变化趋势</span>
          <span class="section-meta">本地采样 · 悬停查看具体额度</span>
        </div>
        <QuotaTrendChart
          :samples="trendSamples"
          :now="now"
          :gap-sec="trendGapSec"
          :total-gb="trendTotalGb"
          :loading="trendLoading"
          :error="trendError"
        />
      </template>
    </section>

    <!-- 额度指标 -->
    <section v-if="wv.eval || wv.window.window_minutes" class="section">
      <div class="section-head">
        <span class="section-title">额度指标</span>
        <span class="section-meta">策略：{{ modeLabel }}</span>
      </div>
      <div class="def-grid">
        <div class="def-row">
          <span class="k">周期进度</span>
          <span class="v">
            {{ wv.eval ? fmtPct(wv.eval.progress * 100, 0) : '—' }}
            <span v-if="wv.eval && isShortWindow(wv.window.window_minutes)">· 共 {{ Math.round((wv.window.window_minutes ?? 0) / 60) }} 小时窗口</span>
            <span v-else-if="wv.eval">· 第 {{ wv.eval.day_index }} 天 / 共 {{ Math.ceil(wv.eval.total_days) }} 天</span>
          </span>
        </div>
        <div v-if="wv.eval?.anchored" class="def-row">
          <span class="k">计划状态</span>
          <span class="v">
            {{ anchorReasonLabel }}
            <span v-if="wv.eval.plan_deadline">· 截止 {{ fmtDateTime(wv.eval.plan_deadline) }}</span>
            <span v-if="wv.eval.anchor_remaining !== null">· 基线 {{ fmtPct(wv.eval.anchor_remaining!, 1) }}</span>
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
          <span class="k">{{ isShortWindow(wv.window.window_minutes) ? '本窗口剩余建议可用' : '今日剩余建议可用' }}</span>
          <span class="v">
            {{ wv.eval ? fmtPct(wv.eval.today_budget, 1) : '—' }}
            <span>· 占{{ isShortWindow(wv.window.window_minutes) ? '本窗口' : '本周期' }}额度 · 计划口径</span>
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
        <div v-if="hasBothWindows" class="def-row">
          <span class="k">5 小时 ↔ 周额度</span>
          <span class="v">
            <template v-if="pool.ratio_estimate">
              {{ ratioMainText(pool.ratio_estimate) }}
              <span>· {{ ratioBasisText(pool.ratio_estimate) }}</span>
            </template>
            <template v-else-if="pool.snapshot.is_real">
              — <span>· 历史采样不足，继续采集后估算</span>
            </template>
            <template v-else>
              — <span>· 仅真实采集数据参与估算</span>
            </template>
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
      <div v-if="cardPlanActive || wv.card_deadline" class="credit-action">
        <button class="link-btn plain" @click="toggleCardPlan">
          {{ cardPlanActive ? '恢复普通计划' : `按卡到期规划（${fmtDateTime(wv.card_deadline!)}）` }}
        </button>
        <span class="credit-sub">只重算计划截止时间，不兑换重置卡</span>
      </div>
      <div v-if="cardPaceWarning" class="credit-sub warn-text">{{ cardPaceWarning }}</div>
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
      <button v-if="wv.eval || wv.window.window_minutes" class="link-btn plain" @click="emit('planner', { poolId: pool.snapshot.pool_id, windowKind: wv.window.kind })">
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

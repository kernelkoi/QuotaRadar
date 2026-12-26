<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from 'vue';
import { listen } from '@tauri-apps/api/event';
import type { Dashboard, IntelReadPayload, PlannerSample, PoolView, QuotaDailyView, WindowView } from '../types';
import ProgressBar from '../components/ProgressBar.vue';
import Icon from '../components/Icon.vue';
import IntelAlert from '../components/IntelAlert.vue';
import QuotaTrendChart from '../components/QuotaTrendChart.vue';
import QuotaDailyChart from '../components/QuotaDailyChart.vue';
import { api } from '../api';
import { gapThresholdSec } from '../components/chartMath';
import { fmtDateTime, fmtShortDateTime, fmtDuration, fmtRelative, fmtPct, statusLabel, statusHint } from '../format';
import { barPlan, barTone, deviationText, isShortWindow, pctNumber, ratioBasisText, ratioMainText, statusTone, fmtQuotaTotal } from '../present';
import {
  beijingDayKey,
  budgetExceedsRemaining,
  calculateClashBudget,
  chartDailyBudget,
  clashCardModel,
  cycleDaysLabel,
  cycleStartLabel,
  fmtBeijingDateTime,
  fmtBudgetBytes,
  fmtQuotaAmount,
  fmtQuotaPct,
  isBeijingMidnight,
  nextMidnightText,
  todayRangeLabel,
} from '../clashBudget';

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
        (beforeReset ? '（早于重置）' : '（晚于重置）')
    );
  } else if (p.exhausted_before_reset) {
    parts.push('按当前节奏预计重置前会耗尽');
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
  const required = Math.max(0, base) / days;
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

// ---- 机场套餐每日额度：只读本机数据库缓存；后台调度拉取面板后发 qr://quota-daily 通知重读 ----
const quotaDaily = ref<QuotaDailyView | null>(null);
const quotaDailyLoading = ref(false);
const quotaDailyError = ref('');
let unlistenQuota: (() => void) | null = null;
let disposed = false;
let quotaSeq = 0;

async function loadQuotaDaily() {
  if (props.pool.snapshot.platform !== 'clash') return;
  const seq = ++quotaSeq;
  quotaDailyLoading.value = true;
  quotaDailyError.value = '';
  try {
    const v = await api.quotaDaily();
    if (seq !== quotaSeq || disposed) return;
    quotaDaily.value = v;
  } catch (e) {
    if (seq !== quotaSeq || disposed) return;
    quotaDaily.value = null;
    quotaDailyError.value = e instanceof Error ? e.message : String(e);
  } finally {
    if (seq === quotaSeq) quotaDailyLoading.value = false;
  }
}

onMounted(async () => {
  void loadTrend();
  void loadQuotaDaily();
  try {
    const un = await listen('qr://quota-daily', () => {
      void loadQuotaDaily();
    });
    // 监听注册是异步的：若等待期间组件已卸载，立即注销，避免事件监听泄漏
    if (disposed) un();
    else unlistenQuota = un;
  } catch {
    // 监听注册失败不阻止首屏加载
  }
});

onUnmounted(() => {
  disposed = true;
  if (unlistenQuota) {
    unlistenQuota();
    unlistenQuota = null;
  }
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

// ---- 机场套餐：本期 / 今日预算（固定每日预算，与总览卡片共用 clashBudget 的同一份计算） ----
const isClash = computed(() => props.pool.snapshot.platform === 'clash');
const clashBudget = computed(() => (isClash.value ? calculateClashBudget(props.pool, props.now) : null));
/** 摘要与总览左栏共用同一展示模型，保证两处口径一致 */
const clashModel = computed(() => (clashBudget.value ? clashCardModel(clashBudget.value, props.now) : null));
const clashCycle = computed(() => clashBudget.value?.cycle ?? null);
const clashToday = computed(() => clashBudget.value?.today ?? null);
/** 周期起点只精确到日期（落在零点）时不展示成精确到分的时间 */
const clashStartText = computed(() => {
  const start = clashCycle.value?.start ?? null;
  return start === null ? '暂无法确定周期起点' : cycleStartLabel(start);
});
const clashStartIsDateOnly = computed(() => {
  const start = clashCycle.value?.start ?? null;
  return start !== null && isBeijingMidnight(start);
});
/** 本期已过天数（按周期进度折算） */
const clashElapsedDays = computed(() => {
  const c = clashCycle.value;
  return c && c.start !== null ? Math.max(0, (c.asOf - c.start) / 86400) : null;
});
/** 周期在非零点重置：重置当天的每日明细包含重置前后两部分，数据源无法拆分 */
const clashResetClock = computed(() => {
  const end = clashCycle.value?.end ?? null;
  return end !== null && !isBeijingMidnight(end) ? fmtBeijingDateTime(end).slice(11) : '';
});
/** 剩余时间日均可用（动态参考值）及其口径说明；不足一天或已耗尽时不折算 */
const clashSustainable = computed(() => {
  const b = clashBudget.value;
  if (!b) return { text: '—', note: '' };
  const remaining = fmtQuotaAmount(b.cycle.remainingBytes);
  if (b.sustainableDailyBytes !== null) {
    const days = b.daysLeft !== null ? b.daysLeft.toFixed(1) : '—';
    return { text: fmtQuotaAmount(b.sustainableDailyBytes), note: `剩余 ${remaining} ÷ ${days} 天` };
  }
  if (b.daysLeft !== null && b.daysLeft < 1) return { text: '—', note: `距重置不足 1 天，以实际剩余 ${remaining} 为准` };
  return { text: '—', note: b.resetInSec === null ? '等待新周期数据' : '暂无可折算的剩余' };
});
/** 每日图表的固定预算参考线：仅当每日明细与额度快照属于同一周期时给出 */
const chartBudget = computed(() => chartDailyBudget(clashBudget.value, quotaDaily.value));
const chartBudgetMismatch = computed(
  () => clashToday.value?.idealBytes != null && quotaDaily.value?.available === true && chartBudget.value === null
);
// 跨北京时间零点：每日明细视图里的「今天」是后端生成时的日期，需要重取（总览数据由 App 统一重拉）
watch(
  () => beijingDayKey(props.now),
  () => {
    if (isClash.value) void loadQuotaDaily();
  }
);
</script>

<template>
  <div class="column detail-column">
    <!-- 官方重置公告提醒 -->
    <IntelAlert :pool="pool" @go="(t) => emit('go', t)" @read="(p) => emit('read', p)" />

    <!-- 机场套餐摘要：与总览左栏同一展示模型（本期已用、理想、差额、重置） -->
    <template v-if="clashModel && clashBudget">
      <div class="summary">
        <div class="summary-num" :class="clashModel.cycle.sizeClass">
          {{ clashModel.cycle.value }}<span>{{ clashModel.cycle.unit }}</span><small>本期已用 · {{ clashModel.cycle.sub }}</small>
        </div>
        <div class="summary-facts">
          <span v-if="clashModel.cycle.exhausted" class="status bad"><i class="dot"></i>套餐流量已用尽</span>
          <span v-if="clashModel.cycle.windowEnded" class="status muted">周期已结束 · 等待新数据</span>
          <span v-else-if="!clashModel.cycle.exhausted" class="status" :class="clashModel.cycle.deltaTone" :title="clashModel.cycle.deltaTitle">
            <i class="dot"></i>{{ clashModel.cycle.deltaText }}（较理想）
          </span>
          <span v-if="clashBudget.resetInSec !== null"><b>{{ fmtDuration(clashBudget.resetInSec) }}</b> 后重置</span>
          <span v-if="clashBudget.cycle.end !== null && !clashBudget.cycle.windowEnded" class="sub">北京时间 {{ fmtBeijingDateTime(clashBudget.cycle.end) }}</span>
          <span v-if="clashBudget.cycle.staleData" class="sub">额度快照已过期，理想进度按 {{ fmtBeijingDateTime(clashBudget.cycle.asOf) }} 的采集数据计算</span>
        </div>
      </div>

      <!-- 进度条按已用占套餐总量填充，竖线标记为当前周期进度对应的理想位置 -->
      <ProgressBar
        :remaining="clashModel.cycle.fill"
        :plan="clashModel.cycle.plan"
        tone="muted"
        :class="clashModel.cycle.barClass"
        :label="clashModel.cycle.barLabel"
      />
      <div class="legend">
        <span class="legend-item"><span class="swatch"></span>实际已用 {{ fmtQuotaPct(clashBudget.cycle.usedPct) }}</span>
        <span v-if="clashModel.cycle.plan !== null" class="legend-item">
          <span class="swatch mark"></span>理想已用 {{ fmtQuotaPct(clashBudget.cycle.progressPct) }}（周期进度）
        </span>
      </div>
    </template>

    <template v-else>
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
        :tone="barTone(wv)"
      />
      <div class="legend">
        <span class="legend-item"><span class="swatch"></span>实际剩余 {{ fmtPct(wv.window.remaining_percent, 0) }}</span>
        <span v-if="wv.eval && !wv.eval.window_ended" class="legend-item"><span class="swatch plan"></span>计划剩余 {{ fmtPct(wv.eval.plan_remaining, 1) }}</span>
      </div>
    </template>

    <!-- 额度趋势：机场套餐看每日明细；AI 额度看本机采样 -->
    <section class="section">
      <template v-if="isClash">
        <div class="section-head">
          <span class="section-title">每日用量与累计（本周期）</span>
          <span class="section-meta">机场面板每日明细 · 悬停查看当天用量与理想预算</span>
        </div>
        <QuotaDailyChart
          :view="quotaDaily"
          :loading="quotaDailyLoading"
          :error="quotaDailyError || quotaDaily?.error || ''"
          :daily-budget="chartBudget"
        />
        <div v-if="chartBudgetMismatch" class="pace-line">
          <span class="dot warn"></span>
          <span>每日明细仍是上一个周期的数据，固定预算参考线要等明细同步到当前周期后才会出现。</span>
        </div>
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
          :loading="trendLoading"
          :error="trendError"
        />
      </template>
    </section>

    <!-- 机场套餐：概况 / 本期 / 今日（固定每日预算，与总览共用 clashBudget 的同一份计算） -->
    <template v-if="clashModel && clashBudget && clashCycle && clashToday">
      <section class="section">
        <div class="section-head">
          <span class="section-title">套餐概况</span>
          <span class="section-meta">{{ pool.source_label }}</span>
        </div>
        <div class="def-grid">
          <div class="def-row">
            <span class="k">套餐总量</span>
            <span class="v">{{ fmtQuotaTotal(clashCycle.totalBytes) }}</span>
          </div>
          <div class="def-row">
            <span class="k">累计已用</span>
            <span class="v">
              {{ fmtBudgetBytes(clashCycle.usedBytes) }}
              <span v-if="clashCycle.usedPct !== null"> · {{ fmtQuotaPct(clashCycle.usedPct) }}</span>
            </span>
          </div>
          <div class="def-row">
            <span class="k">实际剩余</span>
            <span class="v" :class="{ 'bad-text': clashCycle.exhausted }">{{ fmtQuotaAmount(clashCycle.remainingBytes) }}</span>
          </div>
          <div class="def-row">
            <span class="k">周期时长</span>
            <span class="v">
              {{ cycleDaysLabel(clashCycle.days) }}
              <span v-if="clashCycle.days === null"> · 无法确定周期起止</span>
            </span>
          </div>
          <div class="def-row">
            <span class="k">周期开始时间</span>
            <span class="v">
              {{ clashStartText }}
              <span v-if="clashStartIsDateOnly"> · 仅精确到日期</span>
            </span>
          </div>
          <div class="def-row">
            <span class="k">下次流量重置</span>
            <span class="v">
              <template v-if="clashCycle.end === null">暂无法确定</template>
              <template v-else>
                {{ fmtBeijingDateTime(clashCycle.end) }}
                <span v-if="clashBudget.resetInSec !== null"> · {{ fmtDuration(clashBudget.resetInSec) }}后</span>
                <span v-else> · 已到重置时间，等待新周期数据</span>
              </template>
            </span>
          </div>
          <div class="def-row">
            <span class="k">最新数据更新</span>
            <span class="v">{{ fmtDateTime(pool.snapshot.captured_at) }} <span>· {{ fmtRelative(pool.snapshot.captured_at, now) }}</span></span>
          </div>
          <div class="def-row">
            <span class="k">数据状态</span>
            <span class="v" :class="pool.data_status === 'error_stale' || pool.data_status === 'stale' ? 'bad-text' : ''">{{ pool.data_status_text }}</span>
          </div>
        </div>
      </section>

      <section class="section">
        <div class="section-head">
          <span class="section-title">本期消费分析</span>
          <span class="section-meta">按截至当前时间的周期进度比较</span>
        </div>
        <div class="def-grid">
          <div class="def-row">
            <span class="k">当前周期进度</span>
            <span class="v">
              {{ fmtQuotaPct(clashCycle.progressPct) }}
              <span v-if="clashElapsedDays !== null && clashCycle.days !== null"> · 已过 {{ clashElapsedDays.toFixed(2) }} 天 / 共 {{ cycleDaysLabel(clashCycle.days) }}</span>
              <span v-else-if="clashCycle.windowEnded"> · 周期已结束</span>
              <span v-else> · 无法确定周期起止</span>
            </span>
          </div>
          <div class="def-row">
            <span class="k">理想累计已用</span>
            <span class="v">
              {{ clashCycle.idealUsedBytes === null ? '暂无法计算' : fmtBudgetBytes(clashCycle.idealUsedBytes) }}
              <span v-if="clashCycle.idealUsedBytes !== null"> · 套餐总量 × 周期进度</span>
            </span>
          </div>
          <div class="def-row">
            <span class="k">实际累计已用</span>
            <span class="v">{{ fmtBudgetBytes(clashCycle.usedBytes) }}</span>
          </div>
          <div class="def-row">
            <span class="k">累计冗余 / 欠额</span>
            <span class="v">
              <span class="status" :class="clashModel.cycle.deltaTone" :title="clashModel.cycle.deltaTitle">
                <i class="dot"></i>{{ clashModel.cycle.deltaText }}
              </span>
            </span>
          </div>
          <div class="def-row">
            <span class="k">固定每日理想预算</span>
            <span class="v">
              {{ clashToday.idealBytes === null ? '暂无法计算' : fmtBudgetBytes(clashToday.idealBytes) }}
              <span v-if="clashToday.idealBytes !== null"> · 周期内固定</span>
            </span>
          </div>
          <div class="def-row">
            <span class="k">剩余时间日均可用</span>
            <span class="v">
              {{ clashSustainable.text }}
              <span v-if="clashSustainable.note"> · {{ clashSustainable.note }}</span>
            </span>
          </div>
        </div>
        <div class="pace-line">
          <span class="dot"></span>
          <span>
            本期差额 = 理想累计已用 − 实际累计已用，按截至当前时间的周期进度比较；剩余时间日均可用是随时间与用量变化的动态参考值，不是今日预算。
            预算按实际流量周期（{{ cycleDaysLabel(clashCycle.days) }}）计算，不按自然月或订阅期限平摊。
          </span>
        </div>
      </section>

      <section class="section">
        <div class="section-head">
          <span class="section-title">今日消费分析</span>
          <span class="section-meta">按完整自然日的固定预算比较</span>
        </div>
        <div class="def-grid">
          <div class="def-row">
            <span class="k">今日理想预算（固定）</span>
            <span class="v">
              {{ clashToday.idealBytes === null ? '暂无法计算' : fmtBudgetBytes(clashToday.idealBytes) }}
              <span v-if="clashToday.idealBytes !== null"> · 全天固定</span>
            </span>
          </div>
          <div class="def-row">
            <span class="k">今日实际已用</span>
            <span class="v">
              <template v-if="clashToday.usedBytes === null">
                暂无数据
                <span v-if="clashToday.staleDate"> · 明细仍属于上一个自然日，等待刷新</span>
                <span v-else> · 机场每日明细里还没有今天的记录，不按 0 处理</span>
              </template>
              <template v-else>{{ fmtBudgetBytes(clashToday.usedBytes) }} <span>· 机场计费口径</span></template>
            </span>
          </div>
          <div class="def-row">
            <span class="k">今日预算使用比例</span>
            <span class="v">{{ fmtQuotaPct(clashToday.usedPct) }}</span>
          </div>
          <div class="def-row">
            <span class="k">今日预算余额 / 超支</span>
            <span class="v">
              <span class="status" :class="clashModel.today.deltaTone" :title="clashModel.today.deltaTitle">
                <i class="dot"></i>{{ clashModel.today.deltaText }}
              </span>
            </span>
          </div>
          <div class="def-row">
            <span class="k">今日统计时间范围</span>
            <span class="v">{{ todayRangeLabel(now) }}</span>
          </div>
          <div class="def-row">
            <span class="k">距重新统计</span>
            <span class="v">{{ nextMidnightText(now) }} <span>· 北京时间 00:00 起重新计数</span></span>
          </div>
        </div>
        <div class="pace-line">
          <span class="dot"></span>
          <span>
            今日差额 = 今日理想预算 − 今日已用，按完整自然日的固定预算比较。今日预算只是规划参考，机场没有按天的硬性额度；
            两组差额统计的是相互重叠的用量，不能相加。
          </span>
        </div>
        <div v-if="clashResetClock" class="pace-line">
          <span class="dot"></span>
          <span>周期在 {{ clashResetClock }} 重置：重置当天的每日明细包含重置前后的用量，数据源无法拆分，不按周期切开。</span>
        </div>
        <div v-if="clashModel.cycle.exhausted" class="pace-line">
          <span class="dot bad"></span>
          <span class="bad-text">套餐流量已用尽：今日预算余额只是参考值，实际可用以套餐剩余为准，重置后才会恢复。</span>
        </div>
        <div v-else-if="budgetExceedsRemaining(clashBudget)" class="pace-line">
          <span class="dot warn"></span>
          <span class="warn-text">今日预算余额超过套餐真实剩余（{{ fmtQuotaAmount(clashCycle.remainingBytes) }}）：预算只是规划参考，实际可用以套餐剩余为准。</span>
        </div>
      </section>
    </template>

    <!-- 额度指标：AI 额度的规划口径；机场套餐改用上方三节，避免与固定预算 / 动态日均混用 -->
    <section v-if="!(isClash && clashBudget) && (wv.eval || wv.window.window_minutes)" class="section">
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
            <span v-if="!wv.eval">· 缺少重置时间</span>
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
            <span>· 偏差阈值 ±{{ wv.plan.deviation_threshold_percent }} pp</span>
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
          <span class="k">{{ isClash ? '用量摘要' : '账户' }}</span>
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

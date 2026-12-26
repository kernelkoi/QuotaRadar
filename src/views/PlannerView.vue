<script setup lang="ts">
import { computed, ref, watch } from 'vue';
import type { Dashboard, HistoryView, MultiSeries, PlannerView, PoolView } from '../types';
import { api } from '../api';
import LineChart from '../components/LineChart.vue';
import MultiLineChart from '../components/MultiLineChart.vue';
import ProgressBar from '../components/ProgressBar.vue';
import {
  fmtShortDateTime,
  fmtDateTime,
  fmtPct,
  fmtSigned,
  statusLabel,
  statusHint,
  eventKindLabel,
  platformLabel,
  dayKey,
  fmtDateWithWeekday,
} from '../format';
import { isShortWindow, sourceShort, sourceShortOf, sourceToneOf, statusTone } from '../present';
import { fmtQuotaTotal } from '../present';
import { calculateClashBudget, cycleDeltaText, cycleDaysLabel, cycleResetText, deltaAmountText, fmtBudgetBytes, fmtQuotaAmount, fmtQuotaPct, todayDeltaText, type ClashBudget } from '../clashBudget';
import { daysModeLabel, gapThresholdSec, normalizeChartMode, plannerWindowStart, sortByCaptured, summarizeByDay } from '../components/chartMath';
import type { ChartMode } from '../components/chartMath';

const props = defineProps<{
  dashboard: Dashboard;
  now: number;
  focus?: { poolId: string; windowKind: string } | null;
}>();

const ALL = '__all__';

const poolId = ref<string>(ALL);
const windowKind = ref<string>('');
const view = ref<PlannerView | null>(null);
const error = ref<string | null>(null);
const loading = ref(false);
const allViews = ref<{ pool: PoolView; view: PlannerView | null; error: string | null }[]>([]);
let loadSeq = 0;
let viewKey = '';
let allKey = '';

function sourceDetail(v: PlannerView): string {
  const head = v.source === 'mock' ? '模拟数据' : v.source === 'manual' ? '手动输入' : '真实采集';
  const label = v.source_label || '';
  if (!label.startsWith(head)) return label;
  return label.slice(head.length).replace(/^\s*·\s*/, '');
}

const poolOptions = computed(() =>
  props.dashboard.pools.map((p) => ({
    id: p.snapshot.pool_id,
    label: `${p.snapshot.pool_label} · ${sourceShort(p)}`,
    platform: p.snapshot.platform,
  }))
);

interface WindowOpt {
  kind: string;
  label: string;
  minutes: number;
}

const windowOptions = computed<WindowOpt[]>(() => {
  const pools =
    poolId.value === ALL
      ? props.dashboard.pools
      : props.dashboard.pools.filter((p) => p.snapshot.pool_id === poolId.value);
  const map = new Map<string, WindowOpt>();
  for (const p of pools) {
    for (const w of p.windows) {
      if (!map.has(w.window.kind)) {
        map.set(w.window.kind, {
          kind: w.window.kind,
          label: w.window.label,
          minutes: w.window.window_minutes ?? 0,
        });
      }
    }
  }
  return [...map.values()].sort((a, b) => a.minutes - b.minutes);
});

// 默认窗口：优先周额度，其次周期最长的窗口
function defaultKind(ws: { kind: string; minutes: number }[]): string {
  const weekly = ws.find((w) => w.kind === 'weekly') ?? ws.slice().sort((a, b) => b.minutes - a.minutes)[0];
  return weekly?.kind ?? '';
}

function kindForPool(pool: PoolView | undefined): string {
  if (!pool) return '';
  const ws = pool.windows.map((w) => ({ kind: w.window.kind, minutes: w.window.window_minutes ?? 0 }));
  if (windowKind.value) {
    // 只使用用户选中的窗口类型；没有该窗口的池在「全部额度池」中单独提示，避免混画不同周期的曲线
    return ws.some((w) => w.kind === windowKind.value) ? windowKind.value : '';
  }
  return defaultKind(ws);
}

function ensureWindow() {
  const opts = windowOptions.value;
  if (!opts.length) {
    windowKind.value = '';
    return;
  }
  if (!windowKind.value || !opts.some((o) => o.kind === windowKind.value)) {
    windowKind.value = defaultKind(opts);
  }
}

watch(
  () => props.dashboard.pools,
  (pools) => {
    if (!pools.length) {
      poolId.value = ALL;
      windowKind.value = '';
      view.value = null;
      allViews.value = [];
      return;
    }
    if (poolId.value !== ALL && !pools.some((p) => p.snapshot.pool_id === poolId.value)) {
      poolId.value = ALL;
    }
    ensureWindow();
  },
  { immediate: true }
);

// 图表时间范围按窗口类型分别记忆：长窗口默认「全周期」（数据从左往右逐步填满），短窗口默认「最近」
const MODE_KEY = 'qr_chart_mode';
const chartMode = ref<ChartMode>('recent');
const currentMinutes = computed(() => windowOptions.value.find((o) => o.kind === windowKind.value)?.minutes ?? null);

function readModes(): Record<string, unknown> {
  try {
    const v: unknown = JSON.parse(localStorage.getItem(MODE_KEY) ?? '{}');
    return v && typeof v === 'object' ? (v as Record<string, unknown>) : {};
  } catch {
    return {};
  }
}

watch(
  [windowKind, currentMinutes],
  ([kind, minutes]) => {
    chartMode.value = kind ? normalizeChartMode(readModes()[kind], minutes) : 'recent';
  },
  { immediate: true }
);

function setChartMode(mode: ChartMode) {
  chartMode.value = mode;
  if (!windowKind.value) return;
  try {
    localStorage.setItem(MODE_KEY, JSON.stringify({ ...readModes(), [windowKind.value]: mode }));
  } catch {
    // 忽略本地存储不可用
  }
}

// 采样缺口判定阈值：相邻采样间隔超过它就视为那段时间没有采集
const gapSec = computed(() => gapThresholdSec(props.dashboard.settings.refresh_provider_minutes));

// 从额度详情页进入时定位到指定额度池与窗口
watch(
  () => props.focus,
  (f) => {
    if (!f) return;
    if (!props.dashboard.pools.some((p) => p.snapshot.pool_id === f.poolId)) return;
    poolId.value = f.poolId;
    windowKind.value = f.windowKind;
    ensureWindow();
  },
  { immediate: true }
);

function findPool(id: string) {
  return props.dashboard.pools.find((p) => p.snapshot.pool_id === id);
}

// 机场套餐：规划页展示套餐已用、本期差额、固定每日预算下的今日已用 / 预算余额，
// 以及单独命名的动态指标「剩余时间日均可用」（真实剩余 ÷ 剩余天数，不是今日预算）
function clashBudgetOf(pool: PoolView | undefined): ClashBudget | null {
  return pool && pool.snapshot.platform === 'clash' ? calculateClashBudget(pool, props.now) : null;
}
const selectedPool = computed(() => (poolId.value === ALL ? undefined : findPool(poolId.value)));
const clashBudget = computed(() => clashBudgetOf(selectedPool.value));
/** 摘要表的行：附带机场预算，模板里直接取 e.budget */
const tableRows = computed(() => allViews.value.map((e) => ({ ...e, budget: clashBudgetOf(e.pool) })));
const isBilling = computed(() => windowKind.value === 'billing');

function windowStartOf(v: PlannerView | null | undefined): number | null {
  if (!v) return null;
  return plannerWindowStart(v.window.resets_at, v.window.window_minutes, v.samples);
}

function pctOf(v: PlannerView | null | undefined): string {
  return v ? fmtPct(v.window.remaining_percent, 1) : '—';
}
function planOf(v: PlannerView | null | undefined): string {
  return v?.eval ? fmtPct(v.eval.plan_remaining, 1) : '—';
}
function devOf(v: PlannerView | null | undefined): string {
  return v?.eval ? `${fmtSigned(v.eval.deviation)} pp` : '—';
}
function progressOf(v: PlannerView | null | undefined): string {
  return v?.eval ? fmtPct(v.eval.progress * 100, 0) : '—';
}
function budgetOf(v: PlannerView | null | undefined): string {
  return v?.eval ? fmtPct(v.eval.today_budget, 1) : '—';
}
function resetsOf(v: PlannerView | null | undefined): string {
  return v?.window.resets_at ? fmtShortDateTime(v.window.resets_at) : '未知';
}
function statusLabelOf(v: PlannerView | null | undefined): string {
  return v?.eval ? statusLabel(v.eval.status) : '缺少重置时间';
}
function statusHintOf(v: PlannerView | null | undefined): string {
  return v?.eval ? statusHint(v.eval.status, v.eval) : '缺少窗口时长或重置时间';
}
function statusToneOf(v: PlannerView | null | undefined): string {
  return v?.eval ? statusTone(v.eval.status) : '';
}

async function load() {
  if (!windowKind.value) return;
  const seq = ++loadSeq;
  error.value = null;
  loading.value = true;
  try {
    if (poolId.value === ALL) {
      if (allKey !== windowKind.value) {
        allViews.value = [];
        allKey = windowKind.value;
      }
      const kindLabel = windowOptions.value.find((o) => o.kind === windowKind.value)?.label ?? windowKind.value;
      const res = await Promise.all(
        props.dashboard.pools.map(async (pool) => {
          const kind = kindForPool(pool);
          if (!kind) return { pool, view: null, error: `该额度池没有「${kindLabel}」窗口` };
          try {
            const v = await api.planner(pool.snapshot.platform, pool.snapshot.pool_id, kind);
            return { pool, view: v, error: null };
          } catch (e) {
            return { pool, view: null, error: String(e) };
          }
        })
      );
      if (seq !== loadSeq) return;
      allViews.value = res;
      view.value = null;
    } else {
      const pool = findPool(poolId.value);
      if (!pool) {
        view.value = null;
        viewKey = '';
        return;
      }
      const kind = kindForPool(pool);
      if (!kind) {
        view.value = null;
        viewKey = '';
        return;
      }
      const key = `${pool.snapshot.platform}|${pool.snapshot.pool_id}|${kind}`;
      if (viewKey !== key) {
        view.value = null;
        viewKey = key;
      }
      const v = await api.planner(pool.snapshot.platform, pool.snapshot.pool_id, kind);
      if (seq !== loadSeq) return;
      view.value = v;
    }
  } catch (e) {
    if (seq !== loadSeq) return;
    error.value = String(e);
    if (poolId.value === ALL) allViews.value = [];
    else view.value = null;
  } finally {
    if (seq === loadSeq) loading.value = false;
  }
}

// 仅在额度池数据或策略配置变化时重拉规划数据；标记已读等无关更新不触发
const plannerKey = computed(
  () =>
    props.dashboard.pools
      .map((p) => `${p.snapshot.pool_id}@${p.snapshot.captured_at}@${p.snapshot.source}@${p.snapshot.pool_label}`)
      .join('|') +
    '#' +
    JSON.stringify(props.dashboard.settings.plans)
);
watch([poolId, windowKind, plannerKey], load, { immediate: true });

// 「近 N 天」的跨周期历史只在切到该视图时按需拉取；其余视图不请求，也不占内存。
// 随 plannerKey 一起刷新，保证与新采样同步。
const histories = ref<Record<string, HistoryView | null>>({});
const historyError = ref(false);
let historySeq = 0;

function histKey(pool: PoolView, kind: string): string {
  return `${pool.snapshot.platform}|${pool.snapshot.pool_id}|${kind}`;
}

async function loadHistory() {
  const kind = windowKind.value;
  if (chartMode.value !== 'days' || !kind) {
    ++historySeq;
    histories.value = {};
    historyError.value = false;
    return;
  }
  const seq = ++historySeq;
  historyError.value = false;
  const targets = poolId.value === ALL ? props.dashboard.pools : props.dashboard.pools.filter((p) => p.snapshot.pool_id === poolId.value);
  const entries = await Promise.all(
    targets.map(async (pool) => {
      const k = kindForPool(pool);
      const key = histKey(pool, kind);
      if (!k) return { key, view: null, error: false };
      try {
        return { key, view: await api.history(pool.snapshot.platform, pool.snapshot.pool_id, kind), error: false };
      } catch {
        return { key, view: null, error: true };
      }
    })
  );
  if (seq !== historySeq) return;
  histories.value = Object.fromEntries(entries.map((e) => [e.key, e.view]));
  historyError.value = entries.some((e) => e.error);
}
watch([chartMode, poolId, windowKind, plannerKey], loadHistory, { immediate: true });

function selectPool(e: Event) {
  poolId.value = (e.target as HTMLSelectElement).value;
  ensureWindow();
}

function openPool(id: string) {
  poolId.value = id;
  ensureWindow();
}

const SERIES_COLORS = ['var(--chart-1)', 'var(--chart-2)', 'var(--chart-3)', 'var(--chart-4)', 'var(--chart-5)', 'var(--chart-6)'];

function seriesColor(i: number): string {
  return SERIES_COLORS[i % SERIES_COLORS.length];
}

// 颜色与标记按额度池在总览列表中的稳定位置分配，保证图表与摘要表一致（即使某个池加载失败）
const poolColorIndex = computed(() => {
  const m = new Map<string, number>();
  props.dashboard.pools.forEach((p, i) => m.set(p.snapshot.pool_id, i));
  return m;
});
function colorForPool(poolId: string): string {
  return seriesColor(poolColorIndex.value.get(poolId) ?? 0);
}

const allSeries = computed<MultiSeries[]>(() => {
  const out: MultiSeries[] = [];
  allViews.value.forEach((e) => {
    const v = e.view;
    if (!v) return;
    const idx = poolColorIndex.value.get(e.pool.snapshot.pool_id) ?? 0;
    const h = chartMode.value === 'days' ? (histories.value[histKey(e.pool, kindForPool(e.pool))] ?? null) : null;
    out.push({
      id: e.pool.snapshot.pool_id,
      label: `${e.pool.snapshot.pool_label}（${sourceShortOf(e.pool.snapshot.source)}） · ${v.window.label}`,
      color: seriesColor(idx),
      curve: v.curve,
      samples: v.samples,
      windowStart: windowStartOf(v),
      resetsAt: v.window.resets_at,
      windowMinutes: v.window.window_minutes,
      history: h?.samples ?? null,
      historyCurves: h?.curves ?? null,
      historySince: h?.since ?? null,
    });
  });
  return out;
});

const windowKindLabel = computed(() => windowOptions.value.find((o) => o.kind === windowKind.value)?.label ?? '');
// 图上与表里的采样：「近 N 天」用跨周期历史，其余视图是当前周期内的采样
const chartSamplesOf = (v: PlannerView | null | undefined, h: HistoryView | null | undefined) =>
  chartMode.value === 'days' ? (h?.samples ?? []) : (v?.samples ?? []);
const totalSamples = computed(() =>
  allViews.value.reduce((n, e) => n + chartSamplesOf(e.view, chartMode.value === 'days' ? (histories.value[histKey(e.pool, kindForPool(e.pool))] ?? null) : null).length, 0)
);
const historyView = computed(() => {
  const pool = findPool(poolId.value);
  return pool ? (histories.value[histKey(pool, kindForPool(pool))] ?? null) : null;
});
const chartSamples = computed(() => chartSamplesOf(view.value, historyView.value));
// 图表标题里的时间范围说明
const chartScope = computed(() => {
  const minutes = view.value?.window.window_minutes ?? currentMinutes.value;
  return chartMode.value === 'days' ? daysModeLabel(minutes) : `当前周期：${view.value?.window.label ?? windowKindLabel.value}`;
});

const windowStart = computed(() => windowStartOf(view.value));

const modeLabel = computed(() => (view.value?.plan.mode === 'uniform' ? '均匀消耗' : '前置消耗'));
const shareSum = computed(() => (view.value ? view.value.plan.phases.reduce((a, b) => a + b.share_percent, 0) : 0));
const maxWeight = computed(() => Math.max(1, ...(view.value?.daily_budgets.map((d) => d.weight_percent) ?? [1])));

function dayRange(v: PlannerView, startOffset: number, endOffset: number): string {
  if (!v.eval) return '—';
  const resets = v.window.resets_at!;
  const dur = (v.window.window_minutes ?? 0) * 60;
  const start = resets - dur;
  const total = dur;
  const a = start + (startOffset / (dur / 86400)) * total;
  const b = start + (endOffset / (dur / 86400)) * total;
  return `${fmtShortDateTime(a)} – ${fmtShortDateTime(Math.min(b, resets))}`;
}

// 历史记录：长窗口按自然日汇总（采样间隔只有几分钟时逐条列出只能覆盖几十分钟），短窗口保留最近的原始采样
const isLongWindow = computed(() => !isShortWindow(view.value?.window.window_minutes));
const tableSamples = computed(() => sortByCaptured(chartSamples.value));
const dayRows = computed(() => summarizeByDay(tableSamples.value, gapSec.value).reverse());
const todayKey = computed(() => dayKey(props.now));
const historySamples = computed(() => tableSamples.value.slice().reverse().slice(0, 16));
const showAllHistory = ref(false);
const visibleHistory = computed(() => (showAllHistory.value ? historySamples.value : historySamples.value.slice(0, 8)));
</script>

<template>
  <div>
    <div v-if="!poolOptions.length" class="empty-state">
      <h3>暂无可规划的数据</h3>
      <p>请先在总览页完成一次采集，或在设置中填写 Antigravity 手动数据 / 启用模拟数据。</p>
    </div>

    <template v-else>
      <div class="filter-bar">
        <span class="filter-label">额度池</span>
        <select class="select" :value="poolId" aria-label="选择额度池" @change="selectPool">
          <option :value="ALL">全部额度池（{{ poolOptions.length }}）</option>
          <option v-for="o in poolOptions" :key="o.id" :value="o.id">{{ o.label }}</option>
        </select>
        <div class="seg" v-if="windowOptions.length">
          <button v-for="w in windowOptions" :key="w.kind" :class="{ on: windowKind === w.kind }" :aria-pressed="windowKind === w.kind" @click="windowKind = w.kind">{{ w.label }}</button>
        </div>
        <div class="spacer"></div>
        <template v-if="poolId !== ALL && view">
          <span class="source-text" :class="sourceToneOf(view.source)">{{ sourceShortOf(view.source) }}</span>
          <span v-if="sourceDetail(view)" class="meta-text">{{ sourceDetail(view) }}</span>
        </template>
        <span v-else-if="poolId === ALL && allViews.length" class="meta-text">共 {{ allViews.length }} 个额度池 · 点击摘要行查看该池详情</span>
      </div>

      <div v-if="error" class="notice error">
        <div class="body">
          <div class="notice-title">加载失败</div>
          <div class="notice-text">{{ error }}</div>
        </div>
      </div>

      <!-- 全部额度池（默认）：大图叠加所有池曲线 + 摘要表 -->
      <template v-if="poolId === ALL">
        <div v-if="loading && allViews.length === 0" class="empty-state">正在加载…</div>
        <div v-else-if="allViews.length === 0" class="empty-state"><h3>暂无可规划的数据</h3></div>
        <template v-else>
          <section class="section first">
            <div class="section-head">
              <span class="section-title">实际剩余 vs 计划剩余 · 全部额度池</span>
              <span class="section-meta">{{ chartMode === 'days' ? chartScope : windowKindLabel }} · 采样 {{ totalSamples }} 点</span>
            </div>
            <MultiLineChart :series="allSeries" :now="now" :mode="chartMode" :gap-sec="gapSec" :history-error="historyError" @update:mode="setChartMode" />
          </section>

          <section class="section">
            <div class="section-head">
              <span class="section-title">各额度池摘要</span>
              <span class="section-meta">点击任一行查看该池策略、每日预算与历史</span>
            </div>
            <div class="table-scroll">
              <table class="data-table pool-summary-table">
                <thead>
                  <tr v-if="isBilling">
                    <th>额度池</th>
                    <th>套餐已用</th>
                    <th>本期差额</th>
                    <th>今日已用</th>
                    <th>今日预算余额</th>
                    <th>重置时间</th>
                  </tr>
                  <tr v-else>
                    <th>额度池</th>
                    <th>实际剩余</th>
                    <th class="hide-md">计划剩余</th>
                    <th>偏差</th>
                    <th>周期进度</th>
                    <th>建议可用</th>
                    <th>状态</th>
                    <th class="hide-md">重置时间</th>
                  </tr>
                </thead>
                <tbody>
                  <tr
                    v-for="e in tableRows"
                    :key="e.pool.snapshot.pool_id"
                    class="clickable-row"
                    @click="openPool(e.pool.snapshot.pool_id)"
                  >
                    <td>
                      <span class="series-dot" :style="{ background: colorForPool(e.pool.snapshot.pool_id) }"></span>
                      <span class="series-name">{{ e.pool.snapshot.pool_label }}</span>
                      <span v-if="e.view" class="muted"> · {{ e.view.window.label }}</span>
                      <span class="source-text" :class="sourceToneOf(e.pool.snapshot.source)">{{ sourceShortOf(e.pool.snapshot.source) }}</span>
                    </td>
                    <template v-if="isBilling">
                      <template v-if="e.view && e.budget">
                        <td>
                          <b>{{ fmtQuotaPct(e.budget.cycle.usedPct) }}</b>
                          <div class="cell-sub muted">已用 {{ fmtBudgetBytes(e.budget.cycle.usedBytes) }} / {{ fmtQuotaTotal(e.budget.cycle.totalBytes) }}</div>
                        </td>
                        <td>
                          <span class="status" :class="e.budget.cycle.delta?.tone ?? 'muted'">
                            <i class="dot"></i>{{ cycleDeltaText(e.budget.cycle.delta) }}
                          </span>
                          <div class="cell-sub muted">理想 {{ e.budget.cycle.idealUsedBytes === null ? '—' : fmtBudgetBytes(e.budget.cycle.idealUsedBytes) }} − 已用</div>
                        </td>
                        <td>
                          <template v-if="e.budget.today.usedBytes !== null">
                            <b>{{ fmtBudgetBytes(e.budget.today.usedBytes) }}</b>
                            <div v-if="e.budget.today.usedPct !== null" class="cell-sub muted">占固定预算 {{ fmtQuotaPct(e.budget.today.usedPct) }}</div>
                          </template>
                          <span v-else class="muted">— 暂无今日明细</span>
                        </td>
                        <td>
                          <template v-if="e.budget.today.delta">
                            <span class="status" :class="e.budget.today.delta.tone"><i class="dot"></i>{{ todayDeltaText(e.budget.today.delta) }}</span>
                            <div class="cell-sub muted">固定预算 {{ fmtBudgetBytes(e.budget.today.idealBytes) }} − 今日已用</div>
                          </template>
                          <span v-else class="muted">—</span>
                        </td>
                        <td class="muted">{{ resetsOf(e.view) }}</td>
                      </template>
                      <td v-else colspan="6" class="muted">{{ e.view ? '暂无法计算套餐预算' : (e.error ?? '暂无法规划该额度池') }}</td>
                    </template>
                    <template v-else-if="e.view">
                      <td><b>{{ pctOf(e.view) }}</b></td>
                      <td class="hide-md">{{ planOf(e.view) }}</td>
                      <td>{{ devOf(e.view) }}</td>
                      <td>{{ progressOf(e.view) }}</td>
                      <td>{{ budgetOf(e.view) }}</td>
                      <td>
                        <span class="status" :class="statusToneOf(e.view)" :title="statusHintOf(e.view)">
                          <i class="dot"></i>{{ statusLabelOf(e.view) }}
                        </span>
                      </td>
                      <td class="hide-md muted">{{ resetsOf(e.view) }}</td>
                    </template>
                    <td v-else colspan="7" class="muted">{{ e.error ?? '暂无法规划该额度池' }}</td>
                  </tr>
                </tbody>
              </table>
            </div>
          </section>
        </template>
      </template>

      <template v-else-if="view">
        <!-- 摘要：机场套餐按固定每日预算展示（另列动态的剩余时间日均可用），其余平台按周期规划口径 -->
        <template v-if="clashBudget">
          <div class="metrics metrics-5">
            <div class="metric">
              <div class="k">套餐已用</div>
              <div class="v">{{ fmtQuotaPct(clashBudget.cycle.usedPct) }}</div>
              <div class="s">已用 {{ fmtBudgetBytes(clashBudget.cycle.usedBytes) }} / {{ fmtQuotaTotal(clashBudget.cycle.totalBytes) }} · 剩余 {{ fmtQuotaAmount(clashBudget.cycle.remainingBytes) }}</div>
              <ProgressBar
                :remaining="Math.min(100, clashBudget.cycle.usedPct ?? 0)"
                :plan="clashBudget.cycle.progressPct"
                tone="muted"
                :class="{ 'is-over': clashBudget.cycle.delta?.state === 'over', 'is-exhausted': clashBudget.cycle.exhausted }"
                :label="`套餐已用 ${fmtQuotaPct(clashBudget.cycle.usedPct)}`"
              />
            </div>
            <div class="metric">
              <div class="k">本期差额</div>
              <div class="v" :class="clashBudget.cycle.delta?.tone === 'ok' ? 'ok-text' : clashBudget.cycle.delta?.tone === 'warn' ? 'warn-text' : ''">{{ deltaAmountText(clashBudget.cycle.delta) }}</div>
              <div class="s">
                {{ cycleDeltaText(clashBudget.cycle.delta) }} · 理想 {{ clashBudget.cycle.idealUsedBytes === null ? '—' : fmtBudgetBytes(clashBudget.cycle.idealUsedBytes) }} − 已用
              </div>
            </div>
            <div class="metric">
              <div class="k">今日已用</div>
              <div class="v">{{ clashBudget.today.usedBytes !== null ? fmtBudgetBytes(clashBudget.today.usedBytes) : '—' }}</div>
              <div class="s">{{ clashBudget.today.usedPct !== null ? `占固定预算 ${fmtQuotaPct(clashBudget.today.usedPct)}` : '暂无今日明细' }}</div>
              <ProgressBar
                v-if="clashBudget.today.usedPct !== null"
                :remaining="Math.min(100, clashBudget.today.usedPct)"
                :plan="null"
                tone="muted"
                :class="{ 'is-over': clashBudget.today.usedPct > 100 }"
                :label="`今日已用 ${fmtQuotaPct(clashBudget.today.usedPct)}`"
              />
            </div>
            <div class="metric">
              <div class="k">今日预算余额</div>
              <div class="v" :class="clashBudget.today.delta?.tone === 'ok' ? 'ok-text' : clashBudget.today.delta?.tone === 'warn' ? 'warn-text' : ''">{{ deltaAmountText(clashBudget.today.delta) }}</div>
              <div class="s">{{ todayDeltaText(clashBudget.today.delta) }} · 固定预算 {{ clashBudget.today.idealBytes === null ? '—' : fmtBudgetBytes(clashBudget.today.idealBytes) }} − 今日已用</div>
            </div>
            <div class="metric">
              <div class="k">剩余时间日均可用</div>
              <div class="v">{{ clashBudget.sustainableDailyBytes !== null ? `${fmtQuotaAmount(clashBudget.sustainableDailyBytes)}/天` : '—' }}</div>
              <div class="s">
                <template v-if="clashBudget.sustainableDailyBytes !== null">剩余 {{ fmtQuotaAmount(clashBudget.cycle.remainingBytes) }} ÷ 剩余 {{ clashBudget.daysLeft?.toFixed(1) }} 天 · 动态参考值</template>
                <template v-else-if="clashBudget.daysLeft !== null && clashBudget.daysLeft < 1">距重置不足 1 天，以实际剩余为准</template>
                <template v-else>暂无可折算的剩余</template>
              </div>
            </div>
          </div>
          <div class="hint-line">
            <span class="status" :class="clashBudget.cycle.exhausted ? 'bad' : clashBudget.cycle.delta?.tone ?? 'muted'">
              <i class="dot"></i>{{ clashBudget.cycle.exhausted ? '套餐流量已用尽' : cycleDeltaText(clashBudget.cycle.delta) }}
            </span>
            <span>重置 {{ view.window.resets_at ? fmtShortDateTime(view.window.resets_at) : '未知' }}（{{ cycleResetText(clashBudget) || '等待新周期数据' }}）。</span>
            <span>今日预算 = 套餐总量 ÷ 周期天数（{{ cycleDaysLabel(clashBudget.cycle.days) }}），周期内固定；剩余时间日均可用 = 真实剩余 ÷ 剩余天数，随时间与用量变化。</span>
          </div>
        </template>
        <template v-else>
          <div class="metrics metrics-5">
            <div class="metric">
              <div class="k">实际剩余</div>
              <div class="v">{{ fmtPct(view.window.remaining_percent, 1) }}</div>
              <div class="s">{{ view.window.label }}</div>
            </div>
            <div class="metric">
              <div class="k">计划剩余</div>
              <div class="v">{{ view.eval ? fmtPct(view.eval.plan_remaining, 1) : '—' }}</div>
              <div class="s">{{ view.eval ? (view.plan.temp_boost ? '临时加速消耗' : '按计划曲线') : '缺少重置时间' }}</div>
            </div>
            <div class="metric">
              <div class="k">偏差（实际 − 计划）</div>
              <div class="v">{{ view.eval ? `${fmtSigned(view.eval.deviation)} pp` : '—' }}</div>
              <div class="s">{{ view.eval ? statusLabel(view.eval.status) : '—' }}</div>
            </div>
            <div class="metric">
              <div class="k">周期进度</div>
              <div class="v">{{ view.eval ? fmtPct(view.eval.progress * 100, 1) : '—' }}</div>
              <div class="s" v-if="view.eval && isShortWindow(view.window.window_minutes)">已过 {{ (view.eval.elapsed_days * 24).toFixed(1) }} 小时 / {{ Math.round((view.window.window_minutes ?? 0) / 60) }} 小时</div>
              <div class="s" v-else-if="view.eval">第 {{ view.eval.day_index }} 天 / 共 {{ Math.ceil(view.eval.total_days) }} 天 · 已过 {{ view.eval.elapsed_days.toFixed(2) }} 天</div>
              <div class="s" v-if="view.eval?.anchored">计划已重算 · 截止 {{ fmtShortDateTime(view.eval.plan_deadline) }}<template v-if="view.eval.anchor_remaining !== null"> · 基线 {{ fmtPct(view.eval.anchor_remaining!, 1) }}</template></div>
              <div class="s" v-else>—</div>
            </div>
            <div class="metric">
              <div class="k">{{ isShortWindow(view.window.window_minutes) ? '本窗口剩余建议可用' : '今日剩余建议可用' }}</div>
              <div class="v">{{ view.eval ? fmtPct(view.eval.today_budget, 1) : '—' }}</div>
              <div class="s">重置 {{ fmtShortDateTime(view.window.resets_at) }}</div>
            </div>
          </div>
          <div v-if="view.eval" class="hint-line">
            <span class="status" :class="statusTone(view.eval.status)">
              <i class="dot"></i>{{ statusLabel(view.eval.status) }}
            </span>
            <span>{{ statusHint(view.eval.status, view.eval) }}；周期进度按实际重置时间换算，而非星期或自然日。</span>
          </div>
        </template>

        <!-- 曲线 -->
        <section class="section">
          <div class="section-head">
            <span class="section-title">实际额度消耗曲线 vs 计划额度消耗曲线</span>
            <span class="section-meta">{{ chartScope }} · 采样 {{ chartSamples.length }} 点</span>
          </div>
          <LineChart
            :curve="view.curve"
            :samples="view.samples"
            :now="now"
            :window-start="windowStart"
            :resets-at="view.window.resets_at"
            :window-minutes="view.window.window_minutes"
            :threshold="view.plan.deviation_threshold_percent"
            :mode="chartMode"
            :gap-sec="gapSec"
            :history="historyView?.samples ?? null"
            :history-curves="historyView?.curves ?? null"
            :history-since="historyView?.since ?? null"
            :history-error="historyError"
            @update:mode="setChartMode"
          />
        </section>

        <div class="grid-2">
          <!-- 策略 -->
          <section class="section">
            <div class="section-head">
              <span class="section-title">前中后期分配策略</span>
              <span class="section-meta">{{ modeLabel }}</span>
            </div>
            <template v-if="view.plan.mode === 'front_loaded'">
              <div class="phase-list">
                <div v-for="p in view.plan.phases" :key="p.key" class="phase-row">
                  <span class="phase-label">{{ p.label }}</span>
                  <div class="phase-bar"><div :style="{ width: Math.min(100, p.share_percent) + '%' }"></div></div>
                  <span class="phase-meta">占 {{ p.share_percent.toFixed(0) }}% · {{ p.days }} 天</span>
                </div>
              </div>
            </template>
            <div v-else class="note-text">均匀消耗模式：整个周期按时间线性消耗，忽略前中后期比例。</div>
            <div class="note-text plan-note">
              总周期 {{ view.eval ? view.eval.total_days.toFixed(2) : '—' }} 天 · 偏差预警阈值 <b>±{{ view.plan.deviation_threshold_percent }} pp</b>
              <template v-if="view.plan.temp_boost"> · <span class="boost">临时加速消耗已启用</span></template>
              <br />
              计划剩余 = 原始理想剩余比例 × 基线；偏差超过阈值记为偏快/偏慢。
              <template v-if="Math.abs(shareSum - 100) > 0.01">当前占比合计 {{ shareSum.toFixed(1) }}%，保存时会自动归一化。</template>
            </div>
            <div class="note-text plan-note-more">
              在「设置 → 额度分配策略」中可修改该额度池的阶段天数、比例、阈值与模式。
            </div>
          </section>

          <!-- 每日预算 -->
          <section class="section">
            <div class="section-head">
              <span class="section-title">每日额度预算</span>
              <span class="section-meta">按周期内第 N 天（非自然日）</span>
            </div>
            <div class="table-scroll">
              <table class="data-table day-table">
                <thead>
                  <tr><th>周期日</th><th>时间范围</th><th class="col-wide">预算占比</th></tr>
                </thead>
                <tbody>
                  <tr v-for="d in view.daily_budgets" :key="d.day_index" :class="{ current: view.eval && !view.eval.window_ended && view.eval.day_index === d.day_index }">
                    <td>第 {{ d.day_index }} 天</td>
                    <td class="muted">{{ dayRange(view, d.start_offset_days, d.end_offset_days) }}</td>
                    <td>
                      <div class="bar-cell">
                        <div class="bar-track"><div :style="{ width: (d.weight_percent / maxWeight) * 100 + '%' }"></div></div>
                        <span class="bar-value">{{ d.weight_percent.toFixed(1) }}%</span>
                      </div>
                    </td>
                  </tr>
                </tbody>
              </table>
            </div>
          </section>
        </div>

        <!-- 历史记录 -->
        <section class="section">
          <div class="section-head">
            <span class="section-title">历史额度变化记录</span>
            <span class="section-meta">
              {{ isLongWindow ? `${chartMode === 'days' ? chartScope : '当前周期'} · 按自然日汇总 · ` : '' }}保留最近 60 天采样{{ isLongWindow ? '' : ' · 最多显示最近 16 条' }}
            </span>
          </div>

          <!-- 长窗口：按天汇总 -->
          <template v-if="isLongWindow">
            <div v-if="!dayRows.length" class="note-text">当前范围内暂无采样记录。</div>
            <div v-else class="table-scroll">
              <table class="data-table day-summary-table">
                <thead>
                  <tr><th>日期</th><th>采样</th><th>期初剩余</th><th>期末剩余</th><th>当日消耗</th><th>备注</th></tr>
                </thead>
                <tbody>
                  <tr v-for="d in dayRows" :key="d.day" :class="{ current: d.day === todayKey }">
                    <td>{{ fmtDateWithWeekday(d.day) }}</td>
                    <td class="muted">{{ d.count }}</td>
                    <td>{{ fmtPct(d.startRemaining, 1) }}</td>
                    <td>{{ fmtPct(d.endRemaining, 1) }}</td>
                    <td><b>{{ fmtPct(d.consumed, 1) }}</b></td>
                    <td class="muted">
                      <span v-if="d.recovered" class="tag warn">含重置</span>
                      <span v-if="d.gaps">{{ d.recovered ? ' ' : '' }}{{ d.gaps }} 处未采集</span>
                    </td>
                  </tr>
                </tbody>
              </table>
            </div>
            <div v-if="dayRows.length" class="note-text note-gap">
              当日消耗为相邻采样间剩余下降量之和，重置 / 额度恢复带来的回升不计入；「未采集」指相邻两次采样间隔超过 {{ Math.round(gapSec / 60) }} 分钟（应用未运行或采集失败）。
            </div>
          </template>

          <!-- 短窗口：最近的原始采样 -->
          <template v-else>
            <div v-if="historySamples.length === 0" class="note-text">当前窗口内暂无采样记录。</div>
            <div v-else class="table-scroll">
              <table class="data-table">
                <thead>
                  <tr><th>采集时间</th><th>剩余</th><th>已用</th><th>窗口重置时间</th><th>来源</th></tr>
                </thead>
                <tbody>
                  <tr v-for="s in visibleHistory" :key="s.captured_at">
                    <td>{{ fmtDateTime(s.captured_at) }}</td>
                    <td>{{ fmtPct(s.remaining_percent, 1) }}</td>
                    <td>{{ fmtPct(s.used_percent, 1) }}</td>
                    <td class="muted">{{ fmtDateTime(s.resets_at) }}</td>
                    <td class="muted">{{ sourceShortOf(s.source) }}</td>
                  </tr>
                </tbody>
              </table>
            </div>
            <div v-if="historySamples.length > 8" class="table-more">
              <button class="btn ghost sm" :aria-expanded="showAllHistory" @click="showAllHistory = !showAllHistory">
                {{ showAllHistory ? '收起' : `展开全部 ${historySamples.length} 条` }}
              </button>
            </div>
          </template>

          <div class="subsection">
            <div class="sub-title">重置 / 异常事件</div>
            <div v-if="view.events.length === 0" class="note-text">尚未检测到重置或异常恢复事件（异常恢复需要二次采样确认）。</div>
            <div v-for="e in view.events" :key="e.id" class="event-item">
              <span class="dot" :class="e.kind === 'normal_reset' ? 'ok' : e.kind === 'early_reset' ? 'warn' : 'bad'"></span>
              <div>
                <div class="event-title">{{ e.title }} <span class="tag">{{ eventKindLabel(e.kind) }}</span></div>
                <div class="event-detail">{{ fmtDateTime(e.detected_at) }} · {{ platformLabel(e.platform) }} · {{ e.detail }}</div>
              </div>
            </div>
          </div>
        </section>
      </template>
      <div v-else-if="loading" class="empty-state">正在加载…</div>
    </template>
  </div>
</template>

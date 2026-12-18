<script setup lang="ts">
import { computed, ref, watch } from 'vue';
import type { Dashboard, MultiSeries, PlannerView, PoolView } from '../types';
import { api } from '../api';
import LineChart from '../components/LineChart.vue';
import MultiLineChart from '../components/MultiLineChart.vue';
import {
  fmtShortDateTime,
  fmtDateTime,
  fmtPct,
  fmtSigned,
  statusLabel,
  statusHint,
  eventKindLabel,
  platformLabel,
} from '../format';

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

function sourceShort(pool: PoolView): string {
  const s = pool.snapshot.source;
  return s === 'codex-app-server' || s === 'agy-cli' ? '真实采集' : s === 'manual' ? '手动输入' : '模拟数据';
}
function sourceTone(source: string): string {
  return source === 'mock' ? 'warn' : source === 'manual' ? 'info' : 'ok';
}
function sourceDetail(v: PlannerView): string {
  const head = v.source === 'mock' ? '模拟数据' : v.source === 'manual' ? '手动输入' : '真实采集';
  const label = v.source_label || '';
  if (!label.startsWith(head)) return label;
  return label.slice(head.length).replace(/^\s*·\s*/, '');
}
function statusTone(s: string): string {
  return s === 'on_track' ? 'ok' : s === 'under' ? 'info' : s === 'fast' ? 'warn' : 'bad';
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

function isShortWindow(mins: number | null): boolean {
  return mins !== null && mins < 1440;
}

function findPool(id: string) {
  return props.dashboard.pools.find((p) => p.snapshot.pool_id === id);
}

function windowStartOf(v: PlannerView | null | undefined): number | null {
  if (!v || !v.window.resets_at || !v.window.window_minutes) return null;
  return v.window.resets_at - v.window.window_minutes * 60;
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
  return v?.eval ? statusHint(v.eval.status) : '缺少窗口时长或重置时间';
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

function selectPool(e: Event) {
  poolId.value = (e.target as HTMLSelectElement).value;
  ensureWindow();
}

function openPool(id: string) {
  poolId.value = id;
  ensureWindow();
}

const SERIES_COLORS = ['var(--chart-1)', 'var(--chart-2)', 'var(--chart-3)', 'var(--chart-4)', 'var(--chart-5)', 'var(--chart-6)'];
const SERIES_MARKERS: MultiSeries['marker'][] = ['circle', 'square', 'triangle'];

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
    out.push({
      id: e.pool.snapshot.pool_id,
      label: `${e.pool.snapshot.pool_label} · ${v.window.label}`,
      color: seriesColor(idx),
      marker: SERIES_MARKERS[idx % SERIES_MARKERS.length],
      curve: v.curve,
      samples: v.samples,
      windowStart: windowStartOf(v),
      resetsAt: v.window.resets_at,
      reserve: v.plan.reserve_percent,
    });
  });
  return out;
});

const windowKindLabel = computed(() => windowOptions.value.find((o) => o.kind === windowKind.value)?.label ?? '');
const totalSamples = computed(() => allViews.value.reduce((n, e) => n + (e.view?.samples.length ?? 0), 0));

const windowStart = computed(() => {
  const v = view.value;
  if (!v || !v.window.resets_at || !v.window.window_minutes) return null;
  return v.window.resets_at - v.window.window_minutes * 60;
});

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

const historySamples = computed(() => {
  const list = view.value ? view.value.samples.slice() : [];
  return list.reverse().slice(0, 16);
});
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
          <span class="source-text" :class="sourceTone(view.source)">{{ view.source === 'mock' ? '模拟数据' : view.source === 'manual' ? '手动输入' : '真实采集' }}</span>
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
              <span class="section-meta">{{ windowKindLabel }} · 采样 {{ totalSamples }} 点</span>
            </div>
            <MultiLineChart :series="allSeries" :now="now" />
          </section>

          <section class="section">
            <div class="section-head">
              <span class="section-title">各额度池摘要</span>
              <span class="section-meta">点击任一行查看该池策略、每日预算与历史</span>
            </div>
            <div class="table-scroll">
              <table class="data-table pool-summary-table">
                <thead>
                  <tr>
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
                    v-for="e in allViews"
                    :key="e.pool.snapshot.pool_id"
                    class="clickable-row"
                    @click="openPool(e.pool.snapshot.pool_id)"
                  >
                    <td>
                      <span class="series-dot" :style="{ background: colorForPool(e.pool.snapshot.pool_id) }"></span>
                      <span class="series-name">{{ e.pool.snapshot.pool_label }}</span>
                      <span v-if="e.view" class="muted"> · {{ e.view.window.label }}</span>
                    </td>
                    <template v-if="e.view">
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
        <!-- 摘要 -->
        <div class="metrics metrics-5">
          <div class="metric">
            <div class="k">实际剩余</div>
            <div class="v">{{ fmtPct(view.window.remaining_percent, 1) }}</div>
            <div class="s">{{ view.window.label }}</div>
          </div>
          <div class="metric">
            <div class="k">计划剩余</div>
            <div class="v">{{ view.eval ? fmtPct(view.eval.plan_remaining, 1) : '—' }}</div>
            <div class="s">{{ view.eval ? `含应急储备 ${view.eval.reserve_percent}%` : '缺少重置时间' }}</div>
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
          <span>{{ statusHint(view.eval.status) }}；周期进度按实际重置时间换算，而非星期或自然日。</span>
        </div>

        <!-- 曲线 -->
        <section class="section">
          <div class="section-head">
            <span class="section-title">实际额度消耗曲线 vs 计划额度消耗曲线</span>
            <span class="section-meta">当前周期：{{ view.window.label }} · 采样 {{ view.samples.length }} 点</span>
          </div>
          <LineChart
            :curve="view.curve"
            :samples="view.samples"
            :now="now"
            :window-start="windowStart"
            :resets-at="view.window.resets_at"
            :reserve="view.plan.reserve_percent"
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
            <div class="note-text" style="margin-top: 10px; line-height: 1.7">
              总周期 {{ view.eval ? view.eval.total_days.toFixed(2) : '—' }} 天 · 应急储备 <b>{{ view.plan.reserve_percent }}%</b> · 偏差预警阈值 <b>±{{ view.plan.deviation_threshold_percent }} pp</b>
              <template v-if="view.plan.temp_boost"> · <span class="boost">临时加速消耗已启用</span></template>
              <br />
              计划剩余 = 应急储备 + (100% − 应急储备) × 原始理想剩余比例；应急储备与预警阈值分开判定。
              <template v-if="shareSum !== 100">当前占比合计 {{ shareSum.toFixed(1) }}%，保存时会自动归一化。</template>
            </div>
            <div class="note-text" style="margin-top: 8px">
              在「设置 → 额度分配策略」中可修改该额度池的阶段天数、比例、储备、阈值与模式。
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
                  <tr><th>周期日</th><th>时间范围</th><th style="width: 44%">预算占比</th></tr>
                </thead>
                <tbody>
                  <tr v-for="d in view.daily_budgets" :key="d.day_index" :class="{ current: view.eval && !view.eval.window_ended && view.eval.day_index === d.day_index }">
                    <td>第 {{ d.day_index }} 天</td>
                    <td class="muted">{{ dayRange(view, d.start_offset_days, d.end_offset_days) }}</td>
                    <td>
                      <div class="bar-cell">
                        <div class="bar-track"><div :style="{ width: (d.weight_percent / maxWeight) * 100 + '%' }"></div></div>
                        <span style="width: 44px; text-align: right">{{ d.weight_percent.toFixed(1) }}%</span>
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
            <span class="section-meta">保留最近 60 天采样 · 最多显示最近 16 条</span>
          </div>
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
                  <td class="muted">{{ s.source === 'codex-app-server' ? '真实采集' : s.source === 'manual' ? '手动输入' : '模拟数据' }}</td>
                </tr>
              </tbody>
            </table>
          </div>
          <div v-if="historySamples.length > 8" class="table-more">
            <button class="btn ghost sm" :aria-expanded="showAllHistory" @click="showAllHistory = !showAllHistory">
              {{ showAllHistory ? '收起' : `展开全部 ${historySamples.length} 条` }}
            </button>
          </div>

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

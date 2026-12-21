<script setup lang="ts">
import { computed, ref } from 'vue';
import type { CurvePoint, MultiSeries, PlannerSample } from '../types';
import { fmtDateTime, fmtPct, fmtSignedPp } from '../format';
import { useChartWidth } from './chartWidth';
import { useChartHover } from './useChartHover';
import {
  actualAt,
  cyclePointAt,
  daysModeLabel,
  fitYRange,
  inSampleGap,
  intersectRanges,
  joinRuns,
  niceTicks,
  pickMarkers,
  planAt,
  pointAt,
  recentDomain,
  resetMarks,
  simplifyPoints,
  sortByCaptured,
  sortByTs,
  splitByGaps,
  supportsDaysMode,
  timeTicks,
  tsAtX,
  uncoveredRanges,
} from './chartMath';
import type { ChartMode, MarkerPoint, Range } from './chartMath';

const props = defineProps<{
  series: MultiSeries[];
  now: number;
  /** 时间范围：最近 / 全周期 / 近 N 天；由父组件持有并记忆 */
  mode: ChartMode;
  /** 采样缺口判定阈值（秒），见 chartMath.gapThresholdSec */
  gapSec: number;
  /** 「近 N 天」历史数据加载失败 */
  historyError?: boolean;
}>();
const emit = defineEmits<{ (e: 'update:mode', mode: ChartMode): void }>();

const H = 300;
const PAD = { l: 44, r: 18, t: 16, b: 28 };
const { wrap, width: W } = useChartWidth(980);
const plotW = computed(() => Math.max(120, W.value - PAD.l - PAD.r));
const plotH = H - PAD.t - PAD.b;

const daysMode = computed(() => props.mode === 'days');

// 每条曲线的数据：「近 N 天」用跨周期历史，其余视图是当前周期内的采样与计划曲线
const sources = computed(() =>
  props.series.map((s) => ({
    ...s,
    minutes: s.windowMinutes !== undefined
      ? s.windowMinutes
      : s.windowStart !== null && s.resetsAt !== null
        ? (s.resetsAt - s.windowStart) / 60
        : null,
    allSamples: sortByCaptured(daysMode.value ? s.history ?? [] : s.samples),
    allCurves: (daysMode.value ? s.historyCurves ?? [] : s.curve.length ? [s.curve] : []).map(sortByTs),
  }))
);

// 点击图例隐藏/显示某条额度趋势；隐藏的池不参与绘图、悬停、未采集交集与重置线
const hiddenIds = ref<Set<string>>(new Set());
function toggleSeries(id: string) {
  const next = new Set(hiddenIds.value);
  if (next.has(id)) next.delete(id);
  else next.add(id);
  hiddenIds.value = next;
}
const visibleSources = computed(() => sources.value.filter((s) => !hiddenIds.value.has(s.id)));

const starts = computed(() => props.series.map((s) => s.windowStart).filter((v): v is number => v !== null));
const ends = computed(() => props.series.map((s) => s.resetsAt).filter((v): v is number => v !== null));
const minStart = computed(() => (starts.value.length ? Math.min(...starts.value) : null));
const maxEnd = computed(() => (ends.value.length ? Math.max(...ends.value) : null));
const hasWindow = computed(
  () => minStart.value !== null && maxEnd.value !== null && (maxEnd.value as number) > (minStart.value as number)
);

const since = computed(() => {
  const v = sources.value.map((s) => s.historySince).filter((x): x is number => typeof x === 'number');
  return v.length ? Math.min(...v) : null;
});
const windowMinutes = computed(() => sources.value.map((s) => s.minutes).find((m): m is number => typeof m === 'number') ?? null);
const canDays = computed(() => supportsDaysMode(windowMinutes.value));
const daysLabel = computed(() => daysModeLabel(windowMinutes.value));

const hasDomain = computed(() => (daysMode.value ? since.value !== null && props.now > since.value : hasWindow.value));

// 时间域
const domain = computed(() => {
  if (daysMode.value) {
    const a = since.value ?? 0;
    return { a, b: Math.max(props.now, a + 1) };
  }
  if (!hasWindow.value) return { a: 0, b: 1 };
  const ms = minStart.value as number;
  const me = maxEnd.value as number;
  if (props.mode === 'full') return { a: ms, b: me };
  let first = Infinity;
  for (const s of sources.value) {
    for (const p of s.allSamples) {
      if (p.captured_at >= ms - 5 && p.captured_at <= me + 5 && p.captured_at < first) first = p.captured_at;
    }
  }
  return recentDomain(Number.isFinite(first) ? first : null, ms, me, props.now);
});

// 时间域内的采样
function visibleOf(samples: PlannerSample[]) {
  const { a, b } = domain.value;
  return samples.filter((p) => p.captured_at >= a - 5 && p.captured_at <= b + 5);
}

// Y 轴：全周期与近 N 天用 0–100，最近视图按数据自适应
const yRange = computed(() => {
  if (props.mode !== 'recent' || !hasDomain.value) return { min: 0, max: 100 };
  const { a, b } = domain.value;
  const vals: number[] = [];
  for (const s of visibleSources.value) {
    for (const p of visibleOf(s.allSamples)) vals.push(p.remaining_percent);
    for (const c of s.allCurves) {
      const pa = planAt(c, a);
      const pb = planAt(c, b);
      if (pa !== null) vals.push(pa);
      if (pb !== null) vals.push(pb);
    }
  }
  return fitYRange(vals, 0.15);
});

function x(ts: number): number {
  const { a, b } = domain.value;
  const span = b - a || 1;
  return PAD.l + Math.max(0, Math.min(1, (ts - a) / span)) * plotW.value;
}
function y(v: number): number {
  const { min, max } = yRange.value;
  const span = max - min || 1;
  const f = (Math.max(min, Math.min(max, v)) - min) / span;
  return PAD.t + (1 - f) * plotH;
}

// 计划曲线：沿可见域与该周期的交集均分采样；「近 N 天」里每个周期一段
const PLAN_SEGMENTS = 60;

function planPathOf(sorted: CurvePoint[], a: number, b: number): string {
  if (sorted.length < 2) return '';
  const ca = Math.max(a, sorted[0].ts);
  const cb = Math.min(b, sorted[sorted.length - 1].ts);
  if (cb < ca) return '';
  const pts: string[] = [];
  for (let i = 0; i <= PLAN_SEGMENTS; i++) {
    const ts = ca + ((cb - ca) * i) / PLAN_SEGMENTS;
    const v = planAt(sorted, ts);
    if (v === null) return '';
    pts.push(`${x(ts).toFixed(1)},${y(v).toFixed(1)}`);
  }
  return `M${pts.join('L')}`;
}

// 折线简化容差（像素）：只保留偏离直线超过它的拐点，平稳段压成直线，变化明显处才密集。
const SIMPLIFY_TOL = 2;

function lineOf(pts: PlannerSample[]): string {
  const kept = simplifyPoints(pts, (p) => x(p.captured_at), (p) => y(p.remaining_percent), SIMPLIFY_TOL);
  return kept.map((p, i) => `${i === 0 ? 'M' : 'L'}${x(p.captured_at).toFixed(1)},${y(p.remaining_percent).toFixed(1)}`).join(' ');
}

// 采样点较多时等距抽取少量标记点，避免标记在「现在」附近堆叠成杂乱形状
const MAX_MARKERS = 8;

const built = computed(() => {
  const { a, b } = domain.value;
  return visibleSources.value.map((s) => {
    const visible = visibleOf(s.allSamples);
    // 按采样缺口切段：两端剩余相同的缺口连成平线，两端不同的画虚线（期间的消耗量未知）
    const split = splitByGaps(visible, props.gapSec);
    const pts: MarkerPoint[] = visible.map((p) => ({
      x: x(p.captured_at),
      y: y(p.remaining_percent),
      at: p.captured_at,
      remaining: p.remaining_percent,
      key: p.captured_at,
    }));
    return {
      id: s.id,
      label: s.label,
      color: s.color,
      planPaths: s.allCurves.map((c) => planPathOf(c, a, b)).filter((d) => d),
      actualPaths: joinRuns(split, (br) => br.flat).map(lineOf),
      dashedPaths: split.bridges.filter((br) => !br.flat).map((br) => lineOf([br.from, br.to])),
      markers: pickMarkers(pts, MAX_MARKERS),
    };
  });
});

// 所有池都没有采样的时段：各池的未采集区间取交集，只有个别池断档时不标
const uncovered = computed(() => {
  if (!hasDomain.value || !visibleSources.value.length) return [];
  let common: Range[] | null = null;
  for (const s of visibleSources.value) {
    const ranges = uncoveredRanges(visibleOf(s.allSamples), domain.value, props.now, props.gapSec)
      .filter((r) => !r.flat)
      .map(({ a, b }) => ({ a, b }));
    common = common ? intersectRanges(common, ranges) : ranges;
  }
  return (common ?? []).map((r) => {
    const x1 = x(r.a);
    const x2 = x(r.b);
    return { key: r.a, x1, width: Math.max(0, x2 - x1), labelX: (x1 + x2) / 2, showLabel: x2 - x1 >= 44 };
  });
});

// 「近 N 天」里的重置位置（各池取并集）
const resets = computed(() => {
  if (!daysMode.value || !hasDomain.value) return [];
  const marks = new Set<number>();
  for (const s of visibleSources.value) {
    for (const t of resetMarks(visibleOf(s.allSamples), s.allCurves, domain.value.a, s.minutes)) marks.add(t);
  }
  return [...marks].sort((p, q) => p - q).map((t) => ({ t, px: x(t) }));
});

// X 轴刻度：落在整点 / 本地 0 点上；贴近两端的标签向外对齐，避免超出图框
const xTicks = computed(() => {
  if (!hasDomain.value) return [];
  const { a, b } = domain.value;
  const right = PAD.l + plotW.value;
  return timeTicks(a, b, Math.max(2, Math.floor(plotW.value / 84))).map((t) => {
    const px = x(t.ts);
    const anchor = px - PAD.l < 40 ? 'start' : right - px < 40 ? 'end' : 'middle';
    return { ts: t.ts, px, label: t.label, anchor };
  });
});

// Y 轴刻度：全周期与近 N 天固定 25 步长，最近视图按区间取整
const yTicks = computed(() => (props.mode === 'recent' && hasDomain.value ? niceTicks(yRange.value.min, yRange.value.max, 4) : [0, 25, 50, 75, 100]));

const reserveMin = computed(() => {
  const vals = props.series.map((s) => s.reserve).filter((v) => v > 0);
  return vals.length ? Math.min(...vals) : 0;
});
const reserveMax = computed(() => {
  const vals = props.series.map((s) => s.reserve).filter((v) => v > 0);
  return vals.length ? Math.max(...vals) : 0;
});
const reserveVisible = computed(() => hasDomain.value && reserveMin.value > 0 && reserveMin.value > yRange.value.min + 0.001);

const nowX = computed(() => (hasDomain.value ? x(props.now) : null));
const nowInRange = computed(() => {
  if (!hasDomain.value) return false;
  const { a, b } = domain.value;
  return props.now >= a && props.now <= b;
});

// 悬停：参考线所在时刻各池的实际 / 计划取值。提示框纵向限制在绘图区内（避开「现在」标签与 x 轴刻度）
const { svgEl, tipEl, hover, tipPos, onPointerMove, onPointerLeave } = useChartHover(() => ({
  left: PAD.l,
  width: plotW.value,
  viewW: W.value,
  top: PAD.t + 10,
  bottom: H - PAD.b,
}));
const hoverTs = computed(() =>
  hasDomain.value && hover.value ? tsAtX(hover.value.x, domain.value, PAD.l, plotW.value) : null
);
const hoverRows = computed(() => {
  const ts = hoverTs.value;
  if (ts === null || !hasDomain.value) return [];
  return visibleSources.value.map((s) => {
    const actual = actualAt(s.allSamples, ts);
    // 跨周期：计划值取自该时刻所在的周期
    const plan = daysMode.value ? cyclePointAt(s.allCurves, ts).plan : pointAt(s.allSamples, s.allCurves[0] ?? [], ts, s.windowStart, s.resetsAt).plan;
    return {
      id: s.id,
      label: s.label,
      color: s.color,
      actual,
      plan,
      deviation: actual !== null && plan !== null ? actual - plan : null,
      // 该时刻落在采样缺口里：数值是按两端插值出来的
      gap: actual !== null && inSampleGap(s.allSamples, ts, props.gapSec),
    };
  });
});
const hoverHasGap = computed(() => hoverRows.value.some((r) => r.gap));

function tickLabel(v: number): string {
  return (v % 1 === 0 ? String(v) : v.toFixed(1)) + '%';
}
</script>

<template>
  <div ref="wrap" class="chart-wrap">
    <svg
      ref="svgEl"
      :viewBox="`0 0 ${W} ${H}`"
      xmlns="http://www.w3.org/2000/svg"
      role="img"
      aria-label="全部额度池实际剩余与计划剩余对比曲线"
      @pointermove="onPointerMove"
      @pointerleave="onPointerLeave"
      @pointercancel="onPointerLeave"
    >
      <!-- 网格 -->
      <g v-for="v in yTicks" :key="v">
        <line :x1="PAD.l" :x2="W - PAD.r" :y1="y(v)" :y2="y(v)" stroke="var(--border)" stroke-width="1" />
        <text :x="PAD.l - 7" :y="y(v) + 3.5" text-anchor="end" font-size="11" fill="var(--text3)">{{ tickLabel(v) }}</text>
      </g>

      <template v-if="hasDomain">
        <!-- 未采集时段 -->
        <g class="chart-uncovered">
          <rect v-for="r in uncovered" :key="r.key" :x="r.x1" :y="PAD.t" :width="r.width" :height="plotH" fill="var(--subtle)" />
          <text v-for="r in uncovered.filter((u) => u.showLabel)" :key="`label-${r.key}`" :x="r.labelX" :y="PAD.t + plotH - 8" text-anchor="middle" font-size="10" fill="var(--text3)">未采集</text>
        </g>

        <!-- 应急储备区（取各池最小值） -->
        <template v-if="reserveVisible">
          <rect :x="PAD.l" :y="y(reserveMin)" :width="plotW" :height="Math.max(0, PAD.t + plotH - y(reserveMin))" fill="var(--border)" />
          <text :x="PAD.l + 6" :y="y(reserveMin) - 5" font-size="10.5" fill="var(--text3)">
            应急储备 {{ reserveMin === reserveMax ? reserveMin : `${reserveMin}–${reserveMax}` }}%
          </text>
        </template>

        <!-- x 轴刻度 -->
        <text v-for="t in xTicks" :key="t.ts" :x="t.px" :y="H - 8" :text-anchor="t.anchor" font-size="11" fill="var(--text3)">{{ t.label }}</text>

        <!-- 各池计划曲线（虚线，弱化） -->
        <template v-for="s in built" :key="`plan-${s.id}`">
          <path
            v-for="(d, i) in s.planPaths"
            :key="`plan-${s.id}-${i}`"
            :d="d"
            fill="none"
            :stroke="s.color"
            stroke-width="1.3"
            stroke-dasharray="5 4"
            opacity="0.5"
          />
        </template>

        <!-- 各池实际曲线（实线 + 缺口虚线 + 标记，强化） -->
        <g v-for="s in built" :key="`actual-${s.id}`">
          <path v-for="(d, i) in s.actualPaths" :key="`line-${i}`" :d="d" fill="none" :stroke="s.color" stroke-width="2.25" stroke-linejoin="round" stroke-linecap="round" />
          <path v-for="(d, i) in s.dashedPaths" :key="`gap-${i}`" :d="d" fill="none" :stroke="s.color" stroke-width="1.6" stroke-dasharray="4 4" opacity="0.75" />
          <circle
            v-for="p in s.markers"
            :key="p.key"
            :cx="p.x"
            :cy="p.y"
            r="2.8"
            :fill="s.color"
            stroke="var(--bg)"
            stroke-width="1.2"
          />
        </g>

        <!-- 重置位置（近 N 天）：标签放在竖线左侧，避开新周期从 100% 起步的计划曲线 -->
        <g v-for="m in resets" :key="`reset-${m.t}`" class="chart-reset">
          <line :x1="m.px" :x2="m.px" :y1="PAD.t" :y2="PAD.t + plotH" stroke="var(--border-strong)" stroke-width="1" stroke-dasharray="2 3" />
          <text :x="m.px - PAD.l < 40 ? m.px + 4 : m.px - 4" :y="PAD.t + 10" :text-anchor="m.px - PAD.l < 40 ? 'start' : 'end'" font-size="10" fill="var(--text3)">重置</text>
        </g>

        <!-- 当前时间标记 -->
        <template v-if="nowX !== null && nowInRange">
          <line :x1="nowX" :x2="nowX" :y1="PAD.t - 4" :y2="PAD.t + plotH" stroke="var(--text2)" stroke-width="1" stroke-dasharray="2 3" />
          <rect :x="Math.min(nowX + 4, W - PAD.r - 40)" :y="PAD.t - 7" width="36" height="16" rx="4" fill="var(--text)" />
          <text :x="Math.min(nowX + 22, W - PAD.r - 22)" :y="PAD.t + 4.5" text-anchor="middle" font-size="10" fill="var(--bg)">现在</text>
        </template>

        <!-- 悬停：竖向参考线 + 该时刻各池的实际 / 计划取值点 -->
        <g v-if="hover && hoverRows.length" class="chart-cursor">
          <line :x1="hover.x" :x2="hover.x" :y1="PAD.t" :y2="PAD.t + plotH" stroke="var(--border-focus)" stroke-width="1" />
          <template v-for="r in hoverRows" :key="r.id">
            <circle v-if="r.plan !== null" :cx="hover.x" :cy="y(r.plan)" r="3.4" fill="var(--bg)" :stroke="r.color" stroke-width="1.6" />
            <circle v-if="r.actual !== null" :cx="hover.x" :cy="y(r.actual)" r="3.6" :fill="r.color" stroke="var(--bg)" stroke-width="1.6" />
          </template>
        </g>
      </template>
      <text v-else-if="daysMode" :x="W / 2" :y="H / 2" text-anchor="middle" font-size="12" fill="var(--text3)">{{ historyError ? '历史数据加载失败，请稍后重试' : `正在加载${daysLabel}的历史数据…` }}</text>
      <text v-else :x="W / 2" :y="H / 2" text-anchor="middle" font-size="12" fill="var(--text3)">
        所选额度池缺少重置时间，无法绘制计划曲线
      </text>
    </svg>

    <!-- 悬停提示：该时刻各池的实际 / 计划剩余等 -->
    <div v-if="hoverTs !== null && hoverRows.length" ref="tipEl" class="chart-tip" :style="{ left: tipPos.left + 'px', top: tipPos.top + 'px' }">
      <div class="chart-tip-head">
        <span class="chart-tip-time">{{ fmtDateTime(hoverTs) }}</span>
        <span v-if="hoverTs > now" class="tag">未来</span>
      </div>
      <table class="chart-tip-table">
        <thead>
          <tr>
            <th class="label">额度池</th>
            <th>实际剩余</th>
            <th>计划剩余</th>
            <th>偏差</th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="r in hoverRows" :key="r.id">
            <th class="label"><span class="series-dot" :style="{ background: r.color }"></span>{{ r.label }}</th>
            <td>{{ r.gap ? '≈' : '' }}{{ fmtPct(r.actual, 1) }}</td>
            <td>{{ fmtPct(r.plan, 1) }}</td>
            <td>{{ fmtSignedPp(r.deviation) }}</td>
          </tr>
        </tbody>
      </table>
      <div v-if="hoverHasGap" class="chart-tip-foot">≈ 该时段未采集，数值按两端插值</div>
    </div>
    <div class="legend chart-legend">
      <button
        v-for="s in series"
        :key="s.id"
        type="button"
        class="legend-item legend-toggle"
        :class="{ off: hiddenIds.has(s.id) }"
        :aria-pressed="!hiddenIds.has(s.id)"
        :title="hiddenIds.has(s.id) ? '点击显示该额度趋势' : '点击隐藏该额度趋势'"
        @click="toggleSeries(s.id)"
      >
        <span class="swatch" :style="{ background: hiddenIds.has(s.id) ? 'var(--border-strong)' : s.color }"></span>{{ s.label }}
      </button>
      <span class="legend-item legend-note">实线+标记=实际剩余，虚线=计划剩余</span>
      <span v-if="hasDomain && uncovered.length" class="legend-item"><span class="swatch uncovered"></span>未采集</span>
      <span v-if="hasWindow && mode === 'recent' && reserveMin > 0 && !reserveVisible" class="legend-item legend-note">
        应急储备 {{ reserveMin }}% 在视野下方，可切「全周期」查看
      </span>
      <span class="spacer"></span>
      <span v-if="hasDomain" class="chart-mode">
        <button :class="{ on: mode === 'recent' }" @click="emit('update:mode', 'recent')">最近</button>
        <button :class="{ on: mode === 'full' }" @click="emit('update:mode', 'full')">全周期</button>
        <button v-if="canDays" :class="{ on: mode === 'days' }" @click="emit('update:mode', 'days')">{{ daysLabel }}</button>
      </span>
    </div>
  </div>
</template>

<style scoped>
.legend-toggle {
  border: 0;
  padding: 0;
  background: none;
  font: inherit;
  color: inherit;
  cursor: pointer;
}
.legend-toggle:hover {
  color: var(--text);
}
.legend-toggle.off {
  opacity: 0.45;
  text-decoration: line-through;
}
.legend-toggle:focus-visible {
  outline: 2px solid var(--border-focus);
  outline-offset: 2px;
  border-radius: 4px;
}
</style>

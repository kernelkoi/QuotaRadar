<script setup lang="ts">
import { computed } from 'vue';
import type { CurvePoint, PlannerSample } from '../types';
import { clamp, fmtDateTime, fmtDuration, fmtPct, fmtProgress, fmtSignedPp } from '../format';
import { deviationDirText } from '../present';
import { useChartWidth } from './chartWidth';
import { useChartHover } from './useChartHover';
import {
  actualAt,
  cyclePointAt,
  cycleSpanAt,
  daysModeLabel,
  fitYRange,
  inSampleGap,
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
import type { ChartMode, MarkerPoint } from './chartMath';

const props = defineProps<{
  curve: CurvePoint[];
  samples: PlannerSample[];
  now: number;
  windowStart: number | null;
  resetsAt: number | null;
  /** 窗口时长（分钟）；缺省时按 windowStart/resetsAt 推算。显式 null 表示没有窗口时长，不开放「近 N 天」 */
  windowMinutes?: number | null;
  reserve: number;
  threshold: number;
  /** 时间范围：最近 / 全周期 / 近 N 天；由父组件持有并记忆 */
  mode: ChartMode;
  /** 采样缺口判定阈值（秒），见 chartMath.gapThresholdSec */
  gapSec: number;
  /** 「近 N 天」视图的数据：跨周期采样、各周期计划曲线与回看起点；尚未加载时 historySince 为 null */
  history?: PlannerSample[] | null;
  historyCurves?: CurvePoint[][] | null;
  historySince?: number | null;
  /** 「近 N 天」历史数据加载失败 */
  historyError?: boolean;
}>();
const emit = defineEmits<{ (e: 'update:mode', mode: ChartMode): void }>();

const H = 250;
const PAD = { l: 44, r: 16, t: 14, b: 26 };
const { wrap, width: W } = useChartWidth(720);
const plotW = computed(() => Math.max(120, W.value - PAD.l - PAD.r));
const plotH = H - PAD.t - PAD.b;

const hasWindow = computed(
  () => props.windowStart !== null && props.resetsAt !== null && props.resetsAt > props.windowStart
);
const daysMode = computed(() => props.mode === 'days');
const spanMinutes = computed(() => (hasWindow.value ? ((props.resetsAt as number) - (props.windowStart as number)) / 60 : null));
const canDays = computed(() =>
  supportsDaysMode(props.windowMinutes === undefined ? spanMinutes.value : props.windowMinutes)
);
const daysLabel = computed(() => daysModeLabel(spanMinutes.value));

// 图上可用的数据：「近 N 天」用跨周期历史，其余视图是当前周期内的采样与计划曲线
const sourceSamples = computed(() => sortByCaptured(daysMode.value ? props.history ?? [] : props.samples));
const sourceCurves = computed(() => (daysMode.value ? props.historyCurves ?? [] : props.curve.length ? [props.curve] : []).map(sortByTs));

const hasDomain = computed(() => (daysMode.value ? props.historySince != null && props.now > props.historySince : hasWindow.value));

// 时间域
const domain = computed(() => {
  if (daysMode.value) {
    const a = props.historySince ?? 0;
    return { a, b: Math.max(props.now, a + 1) };
  }
  if (!hasWindow.value) return { a: 0, b: 1 };
  const ws = props.windowStart as number;
  const re = props.resetsAt as number;
  if (props.mode === 'full') return { a: ws, b: re };
  return recentDomain(sourceSamples.value.length ? sourceSamples.value[0].captured_at : null, ws, re, props.now);
});

// 时间域内的采样，按时间升序
const visibleSamples = computed(() => {
  if (!hasDomain.value) return [];
  const { a, b } = domain.value;
  return sourceSamples.value.filter((s) => s.captured_at >= a - 5 && s.captured_at <= b + 5);
});

// Y 轴：全周期与近 N 天用 0–100，最近视图按数据自适应
const yRange = computed(() => {
  if (props.mode !== 'recent' || !hasDomain.value) return { min: 0, max: 100 };
  const { a, b } = domain.value;
  const vals: number[] = visibleSamples.value.map((s) => s.remaining_percent);
  for (const c of sourceCurves.value) {
    const pa = planAt(c, a);
    const pb = planAt(c, b);
    if (pa !== null) vals.push(pa);
    if (pb !== null) vals.push(pb);
  }
  return fitYRange(vals, 0.18);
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

// 计划曲线（沿可见域均分采样，保证两端对齐）；「近 N 天」里每个周期一段
const PLAN_SEGMENTS = 60;

function curveBounds(sorted: CurvePoint[], a: number, b: number): [number, number] | null {
  if (sorted.length < 2) return null;
  const ca = Math.max(a, sorted[0].ts);
  const cb = Math.min(b, sorted[sorted.length - 1].ts);
  return cb < ca ? null : [ca, cb];
}

const planPaths = computed(() => {
  if (!hasDomain.value) return [];
  const { a, b } = domain.value;
  return sourceCurves.value
    .map((c) => {
      const bounds = curveBounds(c, a, b);
      if (!bounds) return '';
      let d = '';
      for (let i = 0; i <= PLAN_SEGMENTS; i++) {
        const ts = bounds[0] + ((bounds[1] - bounds[0]) * i) / PLAN_SEGMENTS;
        const v = planAt(c, ts);
        if (v === null) return '';
        d += `${i === 0 ? 'M' : 'L'}${x(ts).toFixed(1)},${y(v).toFixed(1)} `;
      }
      return d.trim();
    })
    .filter((d) => d);
});

// 计划 ± 阈值 走廊带
const corridorPaths = computed(() => {
  if (!hasDomain.value || props.threshold <= 0) return [];
  const { a, b } = domain.value;
  return sourceCurves.value
    .map((c) => {
      const bounds = curveBounds(c, a, b);
      if (!bounds) return '';
      const up: string[] = [];
      const lo: string[] = [];
      for (let i = 0; i <= PLAN_SEGMENTS; i++) {
        const ts = bounds[0] + ((bounds[1] - bounds[0]) * i) / PLAN_SEGMENTS;
        const v = planAt(c, ts);
        if (v === null) return '';
        const px = x(ts).toFixed(1);
        up.push(`${px},${y(v + props.threshold).toFixed(1)} `);
        lo.push(`${px},${y(v - props.threshold).toFixed(1)} `);
      }
      return (`M${up.join('L')}L${lo.reverse().join('L')}Z`).trim();
    })
    .filter((d) => d);
});

// 实际剩余：按采样缺口切段。两端剩余相同的缺口连成平线（周期内剩余只降不升，这是准确的），
// 两端不同的画虚线并标成未采集（期间的消耗量未知）
const split = computed(() => splitByGaps(visibleSamples.value, props.gapSec));
const solidRuns = computed(() => joinRuns(split.value, (br) => br.flat));

// 折线简化容差（像素）：只保留偏离直线超过它的拐点，平稳段压成直线，变化明显处才密集。
const SIMPLIFY_TOL = 2;

function lineOf(pts: PlannerSample[]): string {
  const kept = simplifyPoints(pts, (s) => x(s.captured_at), (s) => y(s.remaining_percent), SIMPLIFY_TOL);
  return kept.map((s, i) => `${i === 0 ? 'M' : 'L'}${x(s.captured_at).toFixed(1)},${y(s.remaining_percent).toFixed(1)}`).join(' ');
}

const actualPaths = computed(() => solidRuns.value.map(lineOf));
const dashedPaths = computed(() => split.value.bridges.filter((br) => !br.flat).map((br) => lineOf([br.from, br.to])));

const actualAreas = computed(() =>
  solidRuns.value
    .filter((run) => run.length >= 2)
    .map((run) => {
      const base = (PAD.t + plotH).toFixed(1);
      return `M${x(run[0].captured_at).toFixed(1)},${base} ${lineOf(run).replace(/^M/, 'L')} L${x(run[run.length - 1].captured_at).toFixed(1)},${base} Z`;
    })
);

// 没有采样的时段：周期开始后还没采到的部分、应用未运行时的长时间空档、最近一次采样之后
const uncovered = computed(() => {
  if (!hasDomain.value) return [];
  return uncoveredRanges(visibleSamples.value, domain.value, props.now, props.gapSec)
    .filter((r) => !r.flat)
    .map((r) => {
      const x1 = x(r.a);
      const x2 = x(r.b);
      return { key: r.a, x1, width: Math.max(0, x2 - x1), labelX: (x1 + x2) / 2, showLabel: x2 - x1 >= 44 };
    });
});

// 「近 N 天」里的重置位置
const resets = computed(() => {
  if (!daysMode.value || !hasDomain.value) return [];
  return resetMarks(visibleSamples.value, sourceCurves.value, domain.value.a, spanMinutes.value).map((t) => ({ t, px: x(t) }));
});

// 曲线上的采样标记：只在简化后的折线拐点上画圆点（平稳段不再密密麻麻），
// 再按约 14px 间距限量，避免标记堆叠成杂乱形状。
const markers = computed<MarkerPoint[]>(() => {
  const pts: MarkerPoint[] = [];
  for (const run of solidRuns.value) {
    for (const s of simplifyPoints(run, (p) => x(p.captured_at), (p) => y(p.remaining_percent), SIMPLIFY_TOL)) {
      pts.push({
        x: x(s.captured_at),
        y: y(s.remaining_percent),
        at: s.captured_at,
        remaining: s.remaining_percent,
        key: s.captured_at,
      });
    }
  }
  return pickMarkers(pts, Math.max(8, Math.floor(plotW.value / 14) + 1));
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

const reserveVisible = computed(() => hasDomain.value && props.reserve > 0 && props.reserve > yRange.value.min + 0.001);

const nowX = computed(() => (hasDomain.value ? x(props.now) : null));
const nowInDomain = computed(() => {
  if (!hasDomain.value) return false;
  const { a, b } = domain.value;
  return props.now >= a && props.now <= b;
});

// 悬停：参考线所在时刻的实际 / 计划取值。提示框纵向限制在绘图区内（避开「现在」标签与 x 轴刻度）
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
const hoverPoint = computed(() => {
  const ts = hoverTs.value;
  if (ts === null || !hasDomain.value) return null;
  if (daysMode.value) {
    // 跨周期：计划值与进度取自该时刻所在的周期
    const actual = actualAt(visibleSamples.value, ts);
    const { plan, progress } = cyclePointAt(sourceCurves.value, ts);
    return { actual, plan, progress, deviation: actual !== null && plan !== null ? actual - plan : null };
  }
  return pointAt(visibleSamples.value, sourceCurves.value[0] ?? [], ts, props.windowStart, props.resetsAt);
});
// 提示框补充的上下文：是否未来时点、已过 / 距重置时长、计划 ± 阈值区间、是否落在采样缺口里
const hoverCtx = computed(() => {
  const ts = hoverTs.value;
  const p = hoverPoint.value;
  if (ts === null || !p) return null;
  const cycle = daysMode.value ? cycleSpanAt(sourceCurves.value, ts) : null;
  const start = daysMode.value ? (cycle?.a ?? null) : props.windowStart;
  const end = daysMode.value ? (cycle?.b ?? null) : props.resetsAt;
  const notes: string[] = [];
  if (start !== null && ts > start) notes.push(`已过 ${fmtDuration(ts - start)}`);
  if (end !== null && end > ts) notes.push(`距重置 ${fmtDuration(end - ts)}`);
  if (p.plan !== null && props.threshold > 0) {
    const lo = clamp(p.plan - props.threshold, 0, 100);
    const hi = clamp(p.plan + props.threshold, 0, 100);
    notes.push(`计划区间 ${fmtPct(lo, 1)} – ${fmtPct(hi, 1)}`);
  }
  if (p.actual !== null && inSampleGap(visibleSamples.value, ts, props.gapSec)) notes.push('该时段未采集，数值按两端插值');
  return { future: ts > props.now, notes };
});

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
      aria-label="实际额度消耗曲线与计划消耗曲线"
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

        <!-- 应急储备区 -->
        <template v-if="reserveVisible">
          <rect :x="PAD.l" :y="y(reserve)" :width="plotW" :height="Math.max(0, PAD.t + plotH - y(reserve))" fill="var(--border)" />
          <text :x="PAD.l + 6" :y="y(reserve) - 5" font-size="10.5" fill="var(--text3)">应急储备 {{ reserve }}%</text>
        </template>

        <!-- x 轴刻度 -->
        <text v-for="t in xTicks" :key="t.ts" :x="t.px" :y="H - 8" :text-anchor="t.anchor" font-size="11" fill="var(--text3)">{{ t.label }}</text>

        <!-- 计划 ± 阈值 走廊带 -->
        <path v-for="(d, i) in corridorPaths" :key="`band-${i}`" :d="d" fill="var(--tint-ok)" opacity="0.55" />

        <!-- 计划剩余曲线（弱化） -->
        <path v-for="(d, i) in planPaths" :key="`plan-${i}`" :d="d" fill="none" stroke="var(--brand)" stroke-width="1.3" stroke-dasharray="5 4" opacity="0.6" />

        <!-- 实际剩余曲线（强化）：面积 + 实线 + 缺口虚线 + 采样标记 -->
        <path v-for="(d, i) in actualAreas" :key="`area-${i}`" :d="d" fill="var(--text)" opacity="0.06" />
        <path v-for="(d, i) in actualPaths" :key="`line-${i}`" :d="d" fill="none" stroke="var(--text)" stroke-width="2.25" stroke-linejoin="round" stroke-linecap="round" />
        <path v-for="(d, i) in dashedPaths" :key="`gap-${i}`" :d="d" fill="none" stroke="var(--text)" stroke-width="1.6" stroke-dasharray="4 4" opacity="0.7" />
        <circle v-for="p in markers" :key="p.key" :cx="p.x" :cy="p.y" r="2.6" fill="var(--text)" />

        <!-- 重置位置（近 N 天）：标签放在竖线左侧，避开新周期从 100% 起步的计划曲线 -->
        <g v-for="m in resets" :key="`reset-${m.t}`" class="chart-reset">
          <line :x1="m.px" :x2="m.px" :y1="PAD.t" :y2="PAD.t + plotH" stroke="var(--border-strong)" stroke-width="1" stroke-dasharray="2 3" />
          <text :x="m.px - PAD.l < 40 ? m.px + 4 : m.px - 4" :y="PAD.t + 10" :text-anchor="m.px - PAD.l < 40 ? 'start' : 'end'" font-size="10" fill="var(--text3)">重置</text>
        </g>

        <!-- 当前时间标记 -->
        <template v-if="nowX !== null && nowInDomain">
          <line :x1="nowX" :x2="nowX" :y1="PAD.t - 4" :y2="PAD.t + plotH" stroke="var(--text2)" stroke-width="1" stroke-dasharray="2 3" />
          <rect :x="Math.min(nowX + 4, W - PAD.r - 40)" :y="PAD.t - 7" width="36" height="16" rx="4" fill="var(--text)" />
          <text :x="Math.min(nowX + 22, W - PAD.r - 22)" :y="PAD.t + 4.5" text-anchor="middle" font-size="10" fill="var(--bg)">现在</text>
        </template>

        <!-- 悬停：竖向参考线 + 该时刻的实际 / 计划取值点 -->
        <g v-if="hover && hoverPoint" class="chart-cursor">
          <line :x1="hover.x" :x2="hover.x" :y1="PAD.t" :y2="PAD.t + plotH" stroke="var(--border-focus)" stroke-width="1" />
          <circle v-if="hoverPoint.plan !== null" :cx="hover.x" :cy="y(hoverPoint.plan)" r="3.4" fill="var(--bg)" stroke="var(--brand)" stroke-width="1.6" />
          <circle v-if="hoverPoint.actual !== null" :cx="hover.x" :cy="y(hoverPoint.actual)" r="3.6" fill="var(--text)" stroke="var(--bg)" stroke-width="1.6" />
        </g>

        <text v-if="!visibleSamples.length" :x="PAD.l + plotW / 2" :y="PAD.t + plotH / 2" text-anchor="middle" font-size="12" fill="var(--text3)">
          当前时段暂无实际采样，后台采集几次后会显示实际曲线
        </text>
      </template>
      <text v-else-if="daysMode" :x="W / 2" :y="H / 2" text-anchor="middle" font-size="12" fill="var(--text3)">{{ historyError ? '历史数据加载失败，请稍后重试' : `正在加载${daysLabel}的历史数据…` }}</text>
      <text v-else :x="W / 2" :y="H / 2" text-anchor="middle" font-size="12" fill="var(--text3)">
        该窗口缺少重置时间，无法绘制计划曲线
      </text>
    </svg>

    <!-- 悬停提示：该时刻的实际 / 计划剩余等 -->
    <div v-if="hoverPoint && hoverCtx" ref="tipEl" class="chart-tip" :style="{ left: tipPos.left + 'px', top: tipPos.top + 'px' }">
      <div class="chart-tip-head">
        <span class="chart-tip-time">{{ fmtDateTime(hoverTs) }}</span>
        <span v-if="hoverCtx.future" class="tag">未来</span>
      </div>
      <div class="chart-tip-metrics">
        <div class="chart-tip-metric">
          <div class="k">实际剩余</div>
          <div class="v">{{ fmtPct(hoverPoint.actual, 1) }}</div>
        </div>
        <div class="chart-tip-metric">
          <div class="k">计划剩余</div>
          <div class="v">{{ fmtPct(hoverPoint.plan, 1) }}</div>
        </div>
        <div class="chart-tip-metric">
          <div class="k">偏差</div>
          <div class="v">{{ fmtSignedPp(hoverPoint.deviation) }}</div>
          <div class="s">{{ deviationDirText(hoverPoint.deviation) }}</div>
        </div>
        <div class="chart-tip-metric">
          <div class="k">周期进度</div>
          <div class="v">{{ fmtProgress(hoverPoint.progress) }}</div>
        </div>
      </div>
      <div v-if="hoverCtx.notes.length" class="chart-tip-foot">
        <span v-for="note in hoverCtx.notes" :key="note">{{ note }}</span>
      </div>
    </div>
    <div class="legend chart-legend">
      <span class="legend-item"><span class="swatch"></span>实际剩余额度</span>
      <span class="legend-item"><span class="swatch plan"></span>计划剩余</span>
      <span v-if="threshold > 0" class="legend-item"><span class="swatch band"></span>计划区间 ±{{ threshold }}pp</span>
      <span v-if="reserveVisible" class="legend-item"><span class="swatch reserve"></span>应急储备区</span>
      <span v-if="hasDomain && uncovered.length" class="legend-item"><span class="swatch uncovered"></span>未采集</span>
      <span class="spacer"></span>
      <span v-if="hasDomain" class="chart-mode">
        <button :class="{ on: mode === 'recent' }" @click="emit('update:mode', 'recent')">最近</button>
        <button :class="{ on: mode === 'full' }" @click="emit('update:mode', 'full')">全周期</button>
        <button v-if="canDays" :class="{ on: mode === 'days' }" @click="emit('update:mode', 'days')">{{ daysLabel }}</button>
      </span>
    </div>
  </div>
</template>

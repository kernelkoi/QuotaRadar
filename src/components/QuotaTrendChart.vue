<script setup lang="ts">
import { computed } from 'vue';
import type { PlannerSample } from '../types';
import { fmtDateTime, fmtPct, fmtRelative } from '../format';
import { useChartWidth } from './chartWidth';
import { useChartHover } from './useChartHover';
import {
  fitYRange,
  joinRuns,
  niceTicks,
  pickMarkers,
  simplifyPoints,
  sortByCaptured,
  splitByGaps,
  timeTicks,
  tsAtX,
  uncoveredRanges,
} from './chartMath';
import type { MarkerPoint } from './chartMath';

const props = defineProps<{
  /** 本地采样（时间升序由组件内部保证） */
  samples: PlannerSample[];
  now: number;
  /** 采样缺口判定阈值（秒） */
  gapSec: number;
  /** 100% 对应总量（GB）；机场额度池用它把剩余百分比换算成 GB */
  totalGb?: number | null;
  loading?: boolean;
  error?: string;
}>();

const H = 240;
const PAD = { l: 44, r: 16, t: 14, b: 26 };
const { wrap, width: W } = useChartWidth(720);
const plotW = computed(() => Math.max(120, W.value - PAD.l - PAD.r));
const plotH = H - PAD.t - PAD.b;

const sorted = computed(() => sortByCaptured(props.samples));
const hasData = computed(() => sorted.value.length > 0);

// 时间域：首个采样 → 现在（至少 1 小时跨度，只有一个采样时也能看清位置）
const domain = computed(() => {
  const s = sorted.value;
  if (!s.length) return { a: props.now - 3600, b: props.now };
  const a = s[0].captured_at;
  const b = Math.max(props.now, s[s.length - 1].captured_at);
  return b > a ? { a, b } : { a, b: a + 3600 };
});

// Y 轴随数据自适应（幅度很小时也能看清变化），并夹在 0–100 之间
const yRange = computed(() => fitYRange(sorted.value.map((s) => s.remaining_percent), 0.18));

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

const SIMPLIFY_TOL = 2;

function lineOf(pts: PlannerSample[]): string {
  const kept = simplifyPoints(pts, (s) => x(s.captured_at), (s) => y(s.remaining_percent), SIMPLIFY_TOL);
  return kept.map((s, i) => `${i === 0 ? 'M' : 'L'}${x(s.captured_at).toFixed(1)},${y(s.remaining_percent).toFixed(1)}`).join(' ');
}

// 按采样缺口切段：两端剩余相同的缺口连成平线，不同则画虚线（期间消耗未知）
const split = computed(() => splitByGaps(sorted.value, props.gapSec));
const solidRuns = computed(() => joinRuns(split.value, (br) => br.flat));
const actualPaths = computed(() => solidRuns.value.filter((r) => r.length >= 2).map(lineOf));
const dashedPaths = computed(() =>
  split.value.bridges.filter((br) => !br.flat).map((br) => lineOf([br.from, br.to]))
);

const actualAreas = computed(() =>
  solidRuns.value
    .filter((run) => run.length >= 2)
    .map((run) => {
      const base = (PAD.t + plotH).toFixed(1);
      return `M${x(run[0].captured_at).toFixed(1)},${base} ${lineOf(run).replace(/^M/, 'L')} L${x(run[run.length - 1].captured_at).toFixed(1)},${base} Z`;
    })
);

const uncovered = computed(() => {
  if (!hasData.value) return [];
  return uncoveredRanges(sorted.value, domain.value, props.now, props.gapSec)
    .filter((r) => !r.flat)
    .map((r) => {
      const x1 = x(r.a);
      const x2 = x(r.b);
      return { key: r.a, x1, width: Math.max(0, x2 - x1), labelX: (x1 + x2) / 2, showLabel: x2 - x1 >= 44 };
    });
});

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

const xTicks = computed(() => {
  const { a, b } = domain.value;
  const right = PAD.l + plotW.value;
  return timeTicks(a, b, Math.max(2, Math.floor(plotW.value / 84))).map((t) => {
    const px = x(t.ts);
    const anchor = px - PAD.l < 40 ? 'start' : right - px < 40 ? 'end' : 'middle';
    return { ts: t.ts, px, label: t.label, anchor };
  });
});

const yTicks = computed(() => niceTicks(yRange.value.min, yRange.value.max, 4));

const nowX = computed(() => (hasData.value ? x(props.now) : null));

// 悬停：吸附到最近一次真实采样，显示那一刻的确切额度
const { svgEl, tipEl, hover, tipPos, onPointerMove, onPointerLeave } = useChartHover(() => ({
  left: PAD.l,
  width: plotW.value,
  viewW: W.value,
  top: PAD.t + 10,
  bottom: H - PAD.b,
}));

function nearestSample(ts: number): PlannerSample | null {
  const s = sorted.value;
  if (!s.length) return null;
  let lo = 0;
  let hi = s.length - 1;
  while (hi - lo > 1) {
    const mid = (lo + hi) >> 1;
    if (s[mid].captured_at <= ts) lo = mid;
    else hi = mid;
  }
  return Math.abs(s[lo].captured_at - ts) <= Math.abs(s[hi].captured_at - ts) ? s[lo] : s[hi];
}

const hoverSample = computed(() => {
  if (!hover.value || !hasData.value) return null;
  const ts = tsAtX(hover.value.x, domain.value, PAD.l, plotW.value);
  return nearestSample(ts);
});
const hoverX = computed(() => (hoverSample.value ? x(hoverSample.value.captured_at) : null));

function gbText(percent: number): string {
  if (!props.totalGb || props.totalGb <= 0) return '';
  return `${((percent / 100) * props.totalGb).toFixed(2)} GB`;
}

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
      aria-label="额度剩余百分比的历史变化趋势"
      @pointermove="onPointerMove"
      @pointerleave="onPointerLeave"
      @pointercancel="onPointerLeave"
    >
      <g v-for="v in yTicks" :key="v">
        <line :x1="PAD.l" :x2="W - PAD.r" :y1="y(v)" :y2="y(v)" stroke="var(--border)" stroke-width="1" />
        <text :x="PAD.l - 7" :y="y(v) + 3.5" text-anchor="end" font-size="11" fill="var(--text3)">{{ tickLabel(v) }}</text>
      </g>

      <template v-if="hasData">
        <g class="chart-uncovered">
          <rect v-for="r in uncovered" :key="r.key" :x="r.x1" :y="PAD.t" :width="r.width" :height="plotH" fill="var(--subtle)" />
          <text
            v-for="r in uncovered.filter((u) => u.showLabel)"
            :key="`label-${r.key}`"
            :x="r.labelX"
            :y="PAD.t + plotH - 8"
            text-anchor="middle"
            font-size="10"
            fill="var(--text3)"
          >
            未采集
          </text>
        </g>

        <text v-for="t in xTicks" :key="t.ts" :x="t.px" :y="H - 8" :text-anchor="t.anchor" font-size="11" fill="var(--text3)">{{ t.label }}</text>

        <path v-for="(d, i) in actualAreas" :key="`area-${i}`" :d="d" fill="var(--text)" opacity="0.06" />
        <path
          v-for="(d, i) in actualPaths"
          :key="`line-${i}`"
          :d="d"
          fill="none"
          stroke="var(--text)"
          stroke-width="2.25"
          stroke-linejoin="round"
          stroke-linecap="round"
        />
        <path
          v-for="(d, i) in dashedPaths"
          :key="`gap-${i}`"
          :d="d"
          fill="none"
          stroke="var(--text)"
          stroke-width="1.6"
          stroke-dasharray="4 4"
          opacity="0.7"
        />
        <circle v-for="p in markers" :key="p.key" :cx="p.x" :cy="p.y" r="2.6" fill="var(--text)" />

        <template v-if="nowX !== null">
          <line :x1="nowX" :x2="nowX" :y1="PAD.t - 4" :y2="PAD.t + plotH" stroke="var(--text2)" stroke-width="1" stroke-dasharray="2 3" />
          <rect :x="Math.min(nowX + 4, W - PAD.r - 40)" :y="PAD.t - 7" width="36" height="16" rx="4" fill="var(--text)" />
          <text :x="Math.min(nowX + 22, W - PAD.r - 22)" :y="PAD.t + 4.5" text-anchor="middle" font-size="10" fill="var(--bg)">现在</text>
        </template>

        <g v-if="hoverSample && hoverX !== null" class="chart-cursor">
          <line :x1="hoverX" :x2="hoverX" :y1="PAD.t" :y2="PAD.t + plotH" stroke="var(--border-focus)" stroke-width="1" />
          <circle :cx="hoverX" :cy="y(hoverSample.remaining_percent)" r="3.6" fill="var(--text)" stroke="var(--bg)" stroke-width="1.6" />
        </g>
      </template>
      <text v-else :x="W / 2" :y="H / 2" text-anchor="middle" font-size="12" fill="var(--text3)">
        {{ loading ? '正在加载历史采样…' : error ? `历史采样加载失败：${error}` : '暂无历史采样，后台再采集几次后就会出现趋势' }}
      </text>
    </svg>

    <div
      v-if="hoverSample && hoverX !== null"
      ref="tipEl"
      class="chart-tip"
      :style="{ left: tipPos.left + 'px', top: tipPos.top + 'px' }"
    >
      <div class="chart-tip-head">
        <span class="chart-tip-time">{{ fmtDateTime(hoverSample.captured_at) }}</span>
        <span class="tag">{{ fmtRelative(hoverSample.captured_at, now) }}</span>
      </div>
      <div class="chart-tip-metrics two">
        <div class="chart-tip-metric">
          <div class="k">剩余额度</div>
          <div class="v">{{ fmtPct(hoverSample.remaining_percent, 1) }}</div>
          <div v-if="gbText(hoverSample.remaining_percent)" class="s">{{ gbText(hoverSample.remaining_percent) }}</div>
        </div>
        <div class="chart-tip-metric">
          <div class="k">已用额度</div>
          <div class="v">{{ fmtPct(hoverSample.used_percent, 1) }}</div>
          <div v-if="gbText(hoverSample.used_percent)" class="s">{{ gbText(hoverSample.used_percent) }}</div>
        </div>
      </div>
      <div v-if="totalGb" class="chart-tip-foot">
        <span>套餐总量 {{ totalGb }} GB · 本地采样</span>
      </div>
    </div>

    <div class="legend chart-legend">
      <span class="legend-item"><span class="swatch"></span>剩余额度变化</span>
      <span v-if="hasData && uncovered.length" class="legend-item"><span class="swatch uncovered"></span>未采集</span>
      <span class="spacer"></span>
      <span class="muted">悬停查看具体额度</span>
    </div>
  </div>
</template>

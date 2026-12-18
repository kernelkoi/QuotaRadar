<script setup lang="ts">
import { computed } from 'vue';
import type { MultiSeries } from '../types';
import { fmtShortDateTime, fmtDateTime, fmtPct } from '../format';
import { useChartWidth } from './chartWidth';

const props = defineProps<{
  series: MultiSeries[];
  now: number;
}>();

const H = 300;
const PAD = { l: 40, r: 18, t: 16, b: 28 };
const { wrap, width: W } = useChartWidth(980);
const plotW = computed(() => Math.max(120, W.value - PAD.l - PAD.r));
const plotH = H - PAD.t - PAD.b;

const starts = computed(() => props.series.map((s) => s.windowStart).filter((v): v is number => v !== null));
const ends = computed(() => props.series.map((s) => s.resetsAt).filter((v): v is number => v !== null));
const t0 = computed(() => (starts.value.length ? Math.min(...starts.value) : null));
const t1 = computed(() => (ends.value.length ? Math.max(...ends.value) : null));
const hasWindow = computed(() => t0.value !== null && t1.value !== null && t1.value > t0.value);

function x(ts: number): number {
  const a = t0.value ?? 0;
  const b = t1.value ?? 1;
  const span = b - a || 1;
  return PAD.l + Math.max(0, Math.min(1, (ts - a) / span)) * plotW.value;
}
function y(v: number): number {
  return PAD.t + (1 - Math.max(0, Math.min(100, v)) / 100) * plotH;
}

const xTicks = computed(() => {
  if (!hasWindow.value) return [];
  const n = 5;
  const a = t0.value!;
  const b = t1.value!;
  const out: { px: number; label: string; anchor: string }[] = [];
  for (let i = 0; i <= n; i++) {
    const ts = a + ((b - a) * i) / n;
    out.push({
      px: PAD.l + (plotW.value * i) / n,
      label: fmtShortDateTime(ts),
      anchor: i === 0 ? 'start' : i === n ? 'end' : 'middle',
    });
  }
  return out;
});

const yTicks = [0, 25, 50, 75, 100];

const reserveMin = computed(() => {
  const vals = props.series.map((s) => s.reserve).filter((v) => v > 0);
  return vals.length ? Math.min(...vals) : 0;
});
const reserveMax = computed(() => {
  const vals = props.series.map((s) => s.reserve).filter((v) => v > 0);
  return vals.length ? Math.max(...vals) : 0;
});

const MAX_MARKERS = 8;
type MarkerPoint = { x: number; y: number; at: number; remaining: number; key: number };

// 采样点较多时等距抽取少量标记点，避免标记在“现在”附近堆叠成杂乱形状
function pickMarkers(pts: MarkerPoint[]): MarkerPoint[] {
  if (pts.length <= MAX_MARKERS) return pts;
  const out: MarkerPoint[] = [];
  const last = pts.length - 1;
  for (let i = 0; i < MAX_MARKERS; i++) {
    const idx = Math.round((last * i) / (MAX_MARKERS - 1));
    const p = pts[idx];
    if (!out.length || out[out.length - 1].key !== p.key) out.push(p);
  }
  return out;
}

const built = computed(() => {
  const a = t0.value ?? 0;
  const b = t1.value ?? 1;
  return props.series.map((s) => {
    const planPath = s.curve
      .map((p, i) => `${i === 0 ? 'M' : 'L'}${x(p.ts).toFixed(1)},${y(p.plan_remaining).toFixed(1)}`)
      .join(' ');
    const pts: MarkerPoint[] = s.samples
      .filter((p) => p.captured_at >= a - 5 && p.captured_at <= b + 5)
      .slice()
      .sort((p, q) => p.captured_at - q.captured_at)
      .map((p) => ({ x: x(p.captured_at), y: y(p.remaining_percent), at: p.captured_at, remaining: p.remaining_percent, key: p.captured_at }));
    const actualPath = pts.map((p, i) => `${i === 0 ? 'M' : 'L'}${p.x.toFixed(1)},${p.y.toFixed(1)}`).join(' ');
    return { ...s, planPath, actualPath, markers: pickMarkers(pts) };
  });
});

const nowX = computed(() => (hasWindow.value ? x(props.now) : null));
const nowInRange = computed(
  () => hasWindow.value && props.now >= (t0.value as number) && props.now <= (t1.value as number)
);
</script>

<template>
  <div ref="wrap" class="chart-wrap">
    <svg :viewBox="`0 0 ${W} ${H}`" xmlns="http://www.w3.org/2000/svg" role="img" aria-label="全部额度池实际剩余与计划剩余对比曲线">
      <!-- 网格 -->
      <g v-for="v in yTicks" :key="v">
        <line :x1="PAD.l" :x2="W - PAD.r" :y1="y(v)" :y2="y(v)" stroke="var(--border)" stroke-width="1" />
        <text :x="PAD.l - 7" :y="y(v) + 3.5" text-anchor="end" font-size="11" fill="var(--text3)">{{ v }}%</text>
      </g>

      <template v-if="hasWindow">
        <!-- 应急储备区（取各池最小值） -->
        <template v-if="reserveMin > 0">
          <rect :x="PAD.l" :y="y(reserveMin)" :width="plotW" :height="Math.max(0, y(0) - y(reserveMin))" fill="var(--border)" />
          <text :x="PAD.l + 6" :y="y(0) - 4" font-size="10.5" fill="var(--text3)">
            应急储备 {{ reserveMin === reserveMax ? reserveMin : `${reserveMin}–${reserveMax}` }}%
          </text>
        </template>

        <!-- x 轴刻度 -->
        <text v-for="(t, i) in xTicks" :key="i" :x="t.px" :y="H - 8" :text-anchor="t.anchor" font-size="11" fill="var(--text3)">{{ t.label }}</text>

        <!-- 各池计划曲线（虚线） -->
        <path
          v-for="s in built"
          :key="`plan-${s.id}`"
          :d="s.planPath"
          fill="none"
          :stroke="s.color"
          stroke-width="1.4"
          stroke-dasharray="5 4"
          opacity="0.65"
        />

        <!-- 各池实际曲线（实线 + 标记） -->
        <g v-for="s in built" :key="`actual-${s.id}`">
          <path v-if="s.actualPath" :d="s.actualPath" fill="none" :stroke="s.color" stroke-width="2" stroke-linejoin="round" stroke-linecap="round" />
          <circle
            v-for="p in s.markers"
            :key="p.key"
            :cx="p.x"
            :cy="p.y"
            r="2.8"
            :fill="s.color"
            stroke="var(--bg)"
            stroke-width="1.2"
          >
            <title>{{ s.label }} · {{ fmtDateTime(p.at) }} · 剩余 {{ fmtPct(p.remaining, 1) }}</title>
          </circle>
        </g>

        <!-- 当前时间标记 -->
        <template v-if="nowX !== null && nowInRange">
          <line :x1="nowX" :x2="nowX" :y1="PAD.t - 4" :y2="PAD.t + plotH" stroke="var(--text2)" stroke-width="1" stroke-dasharray="2 3" />
          <rect :x="Math.min(nowX + 4, W - PAD.r - 40)" :y="PAD.t - 7" width="36" height="16" rx="4" fill="var(--text)" />
          <text :x="Math.min(nowX + 22, W - PAD.r - 22)" :y="PAD.t + 4.5" text-anchor="middle" font-size="10" fill="var(--bg)">现在</text>
        </template>
      </template>
      <text v-else :x="W / 2" :y="H / 2" text-anchor="middle" font-size="12" fill="var(--text3)">
        所选额度池缺少重置时间，无法绘制计划曲线
      </text>
    </svg>
    <div class="legend chart-legend">
      <span v-for="s in series" :key="s.id" class="legend-item">
        <span class="swatch" :style="{ background: s.color }"></span>{{ s.label }}
      </span>
      <span class="legend-item legend-note">同一颜色：实线 + 标记 = 实际剩余，虚线 = 计划剩余</span>
      <span v-if="hasWindow" class="legend-item legend-note">时间范围：{{ fmtDateTime(t0) }} → {{ fmtDateTime(t1) }}</span>
    </div>
  </div>
</template>

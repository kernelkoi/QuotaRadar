<script setup lang="ts">
import { computed, ref } from 'vue';
import type { CurvePoint, MultiSeries } from '../types';
import { fmtShortDateTime, fmtDateTime, fmtPct } from '../format';
import { useChartWidth } from './chartWidth';

const props = defineProps<{
  series: MultiSeries[];
  now: number;
}>();

const H = 300;
const PAD = { l: 44, r: 18, t: 16, b: 28 };
const { wrap, width: W } = useChartWidth(980);
const plotW = computed(() => Math.max(120, W.value - PAD.l - PAD.r));
const plotH = H - PAD.t - PAD.b;

// 默认「最近」：聚焦有数据的时段；可切「全周期」
const fullView = ref(false);

const starts = computed(() => props.series.map((s) => s.windowStart).filter((v): v is number => v !== null));
const ends = computed(() => props.series.map((s) => s.resetsAt).filter((v): v is number => v !== null));
const minStart = computed(() => (starts.value.length ? Math.min(...starts.value) : null));
const maxEnd = computed(() => (ends.value.length ? Math.max(...ends.value) : null));
const hasWindow = computed(
  () => minStart.value !== null && maxEnd.value !== null && (maxEnd.value as number) > (minStart.value as number)
);

// 计划剩余在任意时刻的值（线性插值）
function planAtOf(curve: CurvePoint[], ts: number): number | null {
  if (!curve.length) return null;
  const c = curve.slice().sort((a, b) => a.ts - b.ts);
  if (ts <= c[0].ts) return c[0].plan_remaining;
  if (ts >= c[c.length - 1].ts) return c[c.length - 1].plan_remaining;
  let lo = 0;
  let hi = c.length - 1;
  while (hi - lo > 1) {
    const mid = (lo + hi) >> 1;
    if (c[mid].ts <= ts) lo = mid;
    else hi = mid;
  }
  const p0 = c[lo];
  const p1 = c[hi];
  const t = (ts - p0.ts) / (p1.ts - p0.ts || 1);
  return p0.plan_remaining + (p1.plan_remaining - p0.plan_remaining) * t;
}

// 时间域
const domain = computed<{ a: number; b: number }>(() => {
  if (!hasWindow.value) return { a: 0, b: 1 };
  const ms = minStart.value as number;
  const me = maxEnd.value as number;
  if (fullView.value) return { a: ms, b: me };
  let first = Infinity;
  for (const s of props.series) {
    for (const p of s.samples) {
      if (p.captured_at >= ms - 5 && p.captured_at <= me + 5 && p.captured_at < first) first = p.captured_at;
    }
  }
  let a = Number.isFinite(first) ? first : ms;
  let b = Math.min(props.now, me);
  if (b <= a) b = Math.min(me, a + 3600);
  if (b <= a) return { a: ms, b: me };
  const pad = (b - a) * 0.02;
  a = Math.max(ms, a - pad);
  return { a, b };
});

// Y 轴
const yRange = computed<{ min: number; max: number }>(() => {
  if (fullView.value || !hasWindow.value) return { min: 0, max: 100 };
  const { a, b } = domain.value;
  const vals: number[] = [];
  for (const s of props.series) {
    for (const p of s.samples) {
      if (p.captured_at >= a - 5 && p.captured_at <= b + 5) vals.push(p.remaining_percent);
    }
    const pa = planAtOf(s.curve, a);
    const pb = planAtOf(s.curve, b);
    if (pa !== null) vals.push(pa);
    if (pb !== null) vals.push(pb);
  }
  if (!vals.length) return { min: 0, max: 100 };
  let mn = Math.min(...vals);
  let mx = Math.max(...vals);
  const minSpan = 8;
  if (mx - mn < minSpan) {
    const c = (mn + mx) / 2;
    mn = c - minSpan / 2;
    mx = c + minSpan / 2;
  }
  const pad = (mx - mn) * 0.15;
  return { min: Math.max(0, mn - pad), max: Math.min(100, mx + pad) };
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

const xTicks = computed(() => {
  if (!hasWindow.value) return [];
  const { a, b } = domain.value;
  const n = 5;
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

function niceTicks(min: number, max: number, target = 4): number[] {
  const span = max - min;
  if (span <= 0) return [Math.round(min)];
  const raw = span / target;
  const mag = Math.pow(10, Math.floor(Math.log10(raw)));
  const norm = raw / mag;
  let step: number;
  if (norm < 1.5) step = 1 * mag;
  else if (norm < 3) step = 2 * mag;
  else if (norm < 7) step = 5 * mag;
  else step = 10 * mag;
  const out: number[] = [];
  for (let v = Math.ceil(min / step) * step; v <= max + 1e-9; v += step) out.push(Math.round(v * 100) / 100);
  return out;
}
const yTicks = computed(() =>
  fullView.value || !hasWindow.value ? [0, 25, 50, 75, 100] : niceTicks(yRange.value.min, yRange.value.max, 4)
);

const reserveMin = computed(() => {
  const vals = props.series.map((s) => s.reserve).filter((v) => v > 0);
  return vals.length ? Math.min(...vals) : 0;
});
const reserveMax = computed(() => {
  const vals = props.series.map((s) => s.reserve).filter((v) => v > 0);
  return vals.length ? Math.max(...vals) : 0;
});
const reserveVisible = computed(() => hasWindow.value && reserveMin.value > 0 && reserveMin.value > yRange.value.min + 0.001);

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
  const { a, b } = domain.value;
  return props.series.map((s) => {
    const planPath = s.curve
      .filter((p) => p.ts >= a - 5 && p.ts <= b + 5)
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
const nowInRange = computed(() => {
  if (!hasWindow.value) return false;
  const { a, b } = domain.value;
  return props.now >= a && props.now <= b;
});

function tickLabel(v: number): string {
  return (v % 1 === 0 ? String(v) : v.toFixed(1)) + '%';
}
</script>

<template>
  <div ref="wrap" class="chart-wrap">
    <svg :viewBox="`0 0 ${W} ${H}`" xmlns="http://www.w3.org/2000/svg" role="img" aria-label="全部额度池实际剩余与计划剩余对比曲线">
      <!-- 网格 -->
      <g v-for="v in yTicks" :key="v">
        <line :x1="PAD.l" :x2="W - PAD.r" :y1="y(v)" :y2="y(v)" stroke="var(--border)" stroke-width="1" />
        <text :x="PAD.l - 7" :y="y(v) + 3.5" text-anchor="end" font-size="11" fill="var(--text3)">{{ tickLabel(v) }}</text>
      </g>

      <template v-if="hasWindow">
        <!-- 应急储备区（取各池最小值） -->
        <template v-if="reserveVisible">
          <rect :x="PAD.l" :y="y(reserveMin)" :width="plotW" :height="Math.max(0, PAD.t + plotH - y(reserveMin))" fill="var(--border)" />
          <text :x="PAD.l + 6" :y="y(reserveMin) - 5" font-size="10.5" fill="var(--text3)">
            应急储备 {{ reserveMin === reserveMax ? reserveMin : `${reserveMin}–${reserveMax}` }}%
          </text>
        </template>

        <!-- x 轴刻度 -->
        <text v-for="(t, i) in xTicks" :key="i" :x="t.px" :y="H - 8" :text-anchor="t.anchor" font-size="11" fill="var(--text3)">{{ t.label }}</text>

        <!-- 各池计划曲线（虚线，弱化） -->
        <path
          v-for="s in built"
          :key="`plan-${s.id}`"
          :d="s.planPath"
          fill="none"
          :stroke="s.color"
          stroke-width="1.3"
          stroke-dasharray="5 4"
          opacity="0.5"
        />

        <!-- 各池实际曲线（实线 + 标记，强化） -->
        <g v-for="s in built" :key="`actual-${s.id}`">
          <path v-if="s.actualPath" :d="s.actualPath" fill="none" :stroke="s.color" stroke-width="2.25" stroke-linejoin="round" stroke-linecap="round" />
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
      <span class="legend-item legend-note">实线+标记=实际剩余，虚线=计划剩余</span>
      <span v-if="hasWindow && !fullView && reserveMin > 0 && !reserveVisible" class="legend-item legend-note">
        应急储备 {{ reserveMin }}% 在视野下方，可切「全周期」查看
      </span>
      <span class="spacer"></span>
      <span v-if="hasWindow" class="chart-mode">
        <button :class="{ on: !fullView }" @click="fullView = false">最近</button>
        <button :class="{ on: fullView }" @click="fullView = true">全周期</button>
      </span>
    </div>
  </div>
</template>

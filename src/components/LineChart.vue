<script setup lang="ts">
import { computed, ref } from 'vue';
import type { CurvePoint, PlannerSample } from '../types';
import { fmtShortDateTime, fmtDateTime, fmtPct } from '../format';
import { useChartWidth } from './chartWidth';

const props = defineProps<{
  curve: CurvePoint[];
  samples: PlannerSample[];
  now: number;
  windowStart: number | null;
  resetsAt: number | null;
  reserve: number;
  threshold: number;
}>();

const H = 250;
const PAD = { l: 44, r: 16, t: 14, b: 26 };
const { wrap, width: W } = useChartWidth(720);
const plotW = computed(() => Math.max(120, W.value - PAD.l - PAD.r));
const plotH = H - PAD.t - PAD.b;

// 默认「最近」：只画有数据的时段，让曲线铺满宽度；可切「全周期」
const fullView = ref(false);

const hasWindow = computed(
  () => props.windowStart !== null && props.resetsAt !== null && props.resetsAt > props.windowStart
);

// 窗口内的采样，按时间升序
const windowSamples = computed(() => {
  if (!hasWindow.value) return [];
  const ws = props.windowStart as number;
  const re = props.resetsAt as number;
  return props.samples
    .filter((s) => s.captured_at >= ws - 5 && s.captured_at <= re + 5)
    .slice()
    .sort((a, b) => a.captured_at - b.captured_at);
});

const curveSorted = computed(() => props.curve.slice().sort((a, b) => a.ts - b.ts));

// 计划剩余在任意时刻的值（线性插值）
function planAt(ts: number): number | null {
  const c = curveSorted.value;
  if (!c.length) return null;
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
  const ws = props.windowStart as number;
  const re = props.resetsAt as number;
  if (fullView.value) return { a: ws, b: re };
  const ss = windowSamples.value;
  let a = ss.length ? ss[0].captured_at : ws;
  let b = Math.min(props.now, re);
  if (b <= a) b = Math.min(re, a + 3600); // 至少 1 小时跨度
  if (b <= a) return { a: ws, b: re };
  const pad = (b - a) * 0.02;
  a = Math.max(ws, a - pad);
  return { a, b };
});

// Y 轴：全周期用 0–100，最近视图按数据自适应
const yRange = computed<{ min: number; max: number }>(() => {
  if (fullView.value || !hasWindow.value) return { min: 0, max: 100 };
  const { a, b } = domain.value;
  const vals: number[] = [];
  for (const s of windowSamples.value) {
    if (s.captured_at >= a - 5 && s.captured_at <= b + 5) vals.push(s.remaining_percent);
  }
  const pa = planAt(a);
  const pb = planAt(b);
  if (pa !== null) vals.push(pa);
  if (pb !== null) vals.push(pb);
  if (!vals.length) return { min: 0, max: 100 };
  let mn = Math.min(...vals);
  let mx = Math.max(...vals);
  const minSpan = 8;
  if (mx - mn < minSpan) {
    const c = (mn + mx) / 2;
    mn = c - minSpan / 2;
    mx = c + minSpan / 2;
  }
  const pad = (mx - mn) * 0.18;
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

// 计划曲线（沿可见域采样，保证两端对齐）
const planPath = computed(() => {
  if (!props.curve.length || !hasWindow.value) return '';
  const { a, b } = domain.value;
  const N = 60;
  let d = '';
  for (let i = 0; i <= N; i++) {
    const ts = a + ((b - a) * i) / N;
    const v = planAt(ts);
    if (v === null) return '';
    d += `${i === 0 ? 'M' : 'L'}${x(ts).toFixed(1)},${y(v).toFixed(1)} `;
  }
  return d.trim();
});

// 计划 ± 阈值 走廊带
const corridorPath = computed(() => {
  if (!props.curve.length || !hasWindow.value || props.threshold <= 0) return '';
  const { a, b } = domain.value;
  const N = 60;
  const up: number[] = [];
  const lo: number[] = [];
  for (let i = 0; i <= N; i++) {
    const ts = a + ((b - a) * i) / N;
    const v = planAt(ts);
    if (v === null) return '';
    up.push(v + props.threshold);
    lo.push(v - props.threshold);
  }
  let d = '';
  for (let i = 0; i <= N; i++) {
    const ts = a + ((b - a) * i) / N;
    d += `${i === 0 ? 'M' : 'L'}${x(ts).toFixed(1)},${y(up[i]).toFixed(1)} `;
  }
  for (let i = N; i >= 0; i--) {
    const ts = a + ((b - a) * i) / N;
    d += `L${x(ts).toFixed(1)},${y(lo[i]).toFixed(1)} `;
  }
  return (d + 'Z').trim();
});

const visibleSamples = computed(() => {
  if (!hasWindow.value) return [];
  const { a, b } = domain.value;
  return windowSamples.value.filter((s) => s.captured_at >= a - 5 && s.captured_at <= b + 5);
});

const actualPath = computed(() => {
  const pts = visibleSamples.value;
  if (!pts.length) return '';
  return pts
    .map((s, i) => `${i === 0 ? 'M' : 'L'}${x(s.captured_at).toFixed(1)},${y(s.remaining_percent).toFixed(1)}`)
    .join(' ');
});

const actualArea = computed(() => {
  const pts = visibleSamples.value;
  if (pts.length < 2) return '';
  const base = PAD.t + plotH;
  let d = `M${x(pts[0].captured_at).toFixed(1)},${base.toFixed(1)} `;
  for (const s of pts) d += `L${x(s.captured_at).toFixed(1)},${y(s.remaining_percent).toFixed(1)} `;
  d += `L${x(pts[pts.length - 1].captured_at).toFixed(1)},${base.toFixed(1)} Z`;
  return d;
});

// X 轴刻度
const xTicks = computed(() => {
  if (!hasWindow.value) return [];
  const { a, b } = domain.value;
  const n = 4;
  const out: { px: number; label: string; anchor: 'start' | 'middle' | 'end' }[] = [];
  for (let i = 0; i <= n; i++) {
    const ts = a + ((b - a) * i) / n;
    let anchor: 'start' | 'middle' | 'end' = 'middle';
    if (i === 0) anchor = 'start';
    if (i === n) anchor = 'end';
    out.push({ px: PAD.l + (plotW.value * i) / n, label: fmtShortDateTime(ts), anchor });
  }
  return out;
});

// Y 轴刻度：全周期固定 25 步长，其余按区间取整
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

const reserveVisible = computed(
  () => hasWindow.value && props.reserve > 0 && props.reserve > yRange.value.min + 0.001
);

const nowX = computed(() => (hasWindow.value ? x(props.now) : null));
const nowInDomain = computed(() => {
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
    <svg :viewBox="`0 0 ${W} ${H}`" xmlns="http://www.w3.org/2000/svg" role="img" aria-label="实际额度消耗曲线与计划消耗曲线">
      <!-- 网格 -->
      <g v-for="v in yTicks" :key="v">
        <line :x1="PAD.l" :x2="W - PAD.r" :y1="y(v)" :y2="y(v)" stroke="var(--border)" stroke-width="1" />
        <text :x="PAD.l - 7" :y="y(v) + 3.5" text-anchor="end" font-size="11" fill="var(--text3)">{{ tickLabel(v) }}</text>
      </g>

      <template v-if="hasWindow">
        <!-- 应急储备区 -->
        <template v-if="reserveVisible">
          <rect :x="PAD.l" :y="y(reserve)" :width="plotW" :height="Math.max(0, PAD.t + plotH - y(reserve))" fill="var(--border)" />
          <text :x="PAD.l + 6" :y="y(reserve) - 5" font-size="10.5" fill="var(--text3)">应急储备 {{ reserve }}%</text>
        </template>

        <!-- x 轴刻度 -->
        <text v-for="(t, i) in xTicks" :key="i" :x="t.px" :y="H - 8" :text-anchor="t.anchor" font-size="11" fill="var(--text3)">{{ t.label }}</text>

        <!-- 计划 ± 阈值 走廊带 -->
        <path v-if="corridorPath" :d="corridorPath" fill="var(--tint-ok)" opacity="0.55" />

        <!-- 计划剩余曲线（弱化） -->
        <path v-if="planPath" :d="planPath" fill="none" stroke="var(--brand)" stroke-width="1.3" stroke-dasharray="5 4" opacity="0.6" />

        <!-- 实际剩余曲线（强化） -->
        <path v-if="actualArea" :d="actualArea" fill="var(--text)" opacity="0.06" />
        <path v-if="actualPath" :d="actualPath" fill="none" stroke="var(--text)" stroke-width="2.25" stroke-linejoin="round" stroke-linecap="round" />
        <circle v-for="(s, i) in visibleSamples" :key="i" :cx="x(s.captured_at)" :cy="y(s.remaining_percent)" r="2.6" fill="var(--text)">
          <title>{{ fmtDateTime(s.captured_at) }} · 剩余 {{ fmtPct(s.remaining_percent, 1) }}</title>
        </circle>

        <!-- 当前时间标记 -->
        <template v-if="nowX !== null && nowInDomain">
          <line :x1="nowX" :x2="nowX" :y1="PAD.t - 4" :y2="PAD.t + plotH" stroke="var(--text2)" stroke-width="1" stroke-dasharray="2 3" />
          <rect :x="Math.min(nowX + 4, W - PAD.r - 40)" :y="PAD.t - 7" width="36" height="16" rx="4" fill="var(--text)" />
          <text :x="Math.min(nowX + 22, W - PAD.r - 22)" :y="PAD.t + 4.5" text-anchor="middle" font-size="10" fill="var(--bg)">现在</text>
        </template>

        <text v-if="!visibleSamples.length" :x="PAD.l + plotW / 2" :y="PAD.t + plotH / 2" text-anchor="middle" font-size="12" fill="var(--text3)">
          当前时段暂无实际采样，后台采集几次后会显示实际曲线
        </text>
      </template>
      <text v-else :x="W / 2" :y="H / 2" text-anchor="middle" font-size="12" fill="var(--text3)">
        该窗口缺少重置时间，无法绘制计划曲线
      </text>
    </svg>
    <div class="legend chart-legend">
      <span class="legend-item"><span class="swatch"></span>实际剩余额度</span>
      <span class="legend-item"><span class="swatch plan"></span>计划剩余</span>
      <span v-if="threshold > 0" class="legend-item"><span class="swatch band"></span>计划区间 ±{{ threshold }}pp</span>
      <span v-if="reserveVisible" class="legend-item"><span class="swatch reserve"></span>应急储备区</span>
      <span v-if="hasWindow && !fullView && reserve > 0 && !reserveVisible" class="legend-item legend-note">应急储备 {{ reserve }}% 在视野下方，可切「全周期」查看</span>
      <span class="spacer"></span>
      <span v-if="hasWindow" class="chart-mode">
        <button :class="{ on: !fullView }" @click="fullView = false">最近</button>
        <button :class="{ on: fullView }" @click="fullView = true">全周期</button>
      </span>
    </div>
  </div>
</template>

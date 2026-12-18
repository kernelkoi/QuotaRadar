<script setup lang="ts">
import { computed } from 'vue';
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
}>();

const H = 250;
const PAD = { l: 38, r: 16, t: 14, b: 26 };
const { wrap, width: W } = useChartWidth(720);
const plotW = computed(() => Math.max(120, W.value - PAD.l - PAD.r));
const plotH = H - PAD.t - PAD.b;

const hasWindow = computed(() => props.windowStart !== null && props.resetsAt !== null && props.resetsAt > props.windowStart);
const t0 = computed(() => props.windowStart ?? 0);
const t1 = computed(() => props.resetsAt ?? 1);

function x(ts: number): number {
  const span = t1.value - t0.value || 1;
  return PAD.l + Math.max(0, Math.min(1, (ts - t0.value) / span)) * plotW.value;
}
function y(v: number): number {
  return PAD.t + (1 - Math.max(0, Math.min(100, v)) / 100) * plotH;
}

const planPath = computed(() => {
  if (!props.curve.length) return '';
  return props.curve.map((p, i) => `${i === 0 ? 'M' : 'L'}${x(p.ts).toFixed(1)},${y(p.plan_remaining).toFixed(1)}`).join(' ');
});

const visibleSamples = computed(() => {
  if (!hasWindow.value) return [];
  return props.samples.filter((s) => s.captured_at >= t0.value - 5 && s.captured_at <= t1.value + 5);
});

const actualPath = computed(() => {
  const pts = visibleSamples.value;
  if (!pts.length) return '';
  return pts
    .slice()
    .sort((a, b) => a.captured_at - b.captured_at)
    .map((s, i) => `${i === 0 ? 'M' : 'L'}${x(s.captured_at).toFixed(1)},${y(s.remaining_percent).toFixed(1)}`)
    .join(' ');
});

const nowX = computed(() => (hasWindow.value ? x(props.now) : null));
const nowInWindow = computed(() => hasWindow.value && props.now >= t0.value && props.now <= t1.value);

const xTicks = computed(() => {
  if (!hasWindow.value) return [];
  const n = 4;
  const out: { px: number; label: string; anchor: 'start' | 'middle' | 'end' }[] = [];
  for (let i = 0; i <= n; i++) {
    const ts = t0.value + ((t1.value - t0.value) * i) / n;
    let anchor: 'start' | 'middle' | 'end' = 'middle';
    if (i === 0) anchor = 'start';
    if (i === n) anchor = 'end';
    out.push({ px: PAD.l + (plotW.value * i) / n, label: fmtShortDateTime(ts), anchor });
  }
  return out;
});

const yTicks = [0, 25, 50, 75, 100];
</script>

<template>
  <div ref="wrap" class="chart-wrap">
    <svg :viewBox="`0 0 ${W} ${H}`" xmlns="http://www.w3.org/2000/svg" role="img" aria-label="实际额度消耗曲线与计划消耗曲线">
      <!-- 网格 -->
      <g v-for="v in yTicks" :key="v">
        <line :x1="PAD.l" :x2="W - PAD.r" :y1="y(v)" :y2="y(v)" stroke="var(--border)" stroke-width="1" />
        <text :x="PAD.l - 7" :y="y(v) + 3.5" text-anchor="end" font-size="11" fill="var(--text3)">{{ v }}%</text>
      </g>

      <template v-if="hasWindow">
        <!-- 应急储备区 -->
        <rect v-if="reserve > 0" :x="PAD.l" :y="y(reserve)" :width="plotW" :height="Math.max(0, y(0) - y(reserve))" fill="var(--border)" />
        <text v-if="reserve > 0" :x="PAD.l + 6" :y="y(0) - 4" font-size="10.5" fill="var(--text3)">应急储备 {{ reserve }}%</text>

        <!-- x 轴刻度 -->
        <text v-for="(t, i) in xTicks" :key="i" :x="t.px" :y="H - 8" :text-anchor="t.anchor" font-size="11" fill="var(--text3)">{{ t.label }}</text>

        <!-- 计划剩余曲线 -->
        <path v-if="planPath" :d="planPath" fill="none" stroke="var(--brand)" stroke-width="1.5" stroke-dasharray="5 4" opacity="0.85" />

        <!-- 实际剩余曲线 -->
        <path v-if="actualPath" :d="actualPath" fill="none" stroke="var(--text)" stroke-width="2" stroke-linejoin="round" stroke-linecap="round" />
        <circle v-for="(s, i) in visibleSamples" :key="i" :cx="x(s.captured_at)" :cy="y(s.remaining_percent)" r="2.6" fill="var(--text)">
          <title>{{ fmtDateTime(s.captured_at) }} · 剩余 {{ fmtPct(s.remaining_percent, 1) }}</title>
        </circle>

        <!-- 当前时间标记 -->
        <template v-if="nowX !== null && nowInWindow">
          <line :x1="nowX" :x2="nowX" :y1="PAD.t - 4" :y2="PAD.t + plotH" stroke="var(--text2)" stroke-width="1" stroke-dasharray="2 3" />
          <rect :x="Math.min(nowX + 4, W - PAD.r - 40)" :y="PAD.t - 7" width="36" height="16" rx="4" fill="var(--text)" />
          <text :x="Math.min(nowX + 22, W - PAD.r - 22)" :y="PAD.t + 4.5" text-anchor="middle" font-size="10" fill="var(--bg)">现在</text>
        </template>

        <text v-if="!visibleSamples.length" :x="PAD.l + plotW / 2" :y="PAD.t + plotH / 2" text-anchor="middle" font-size="12" fill="var(--text3)">
          当前周期暂无实际采样，后台采集几次后会显示实际曲线
        </text>
      </template>
      <text v-else :x="W / 2" :y="H / 2" text-anchor="middle" font-size="12" fill="var(--text3)">
        该窗口缺少重置时间，无法绘制计划曲线
      </text>
    </svg>
    <div class="legend chart-legend">
      <span class="legend-item"><span class="swatch"></span>实际剩余额度</span>
      <span class="legend-item"><span class="swatch plan"></span>计划剩余（虚线）</span>
      <span class="legend-item"><span class="swatch reserve"></span>应急储备区</span>
      <span v-if="hasWindow" class="legend-item legend-note">当前窗口：{{ fmtDateTime(windowStart) }} → {{ fmtDateTime(resetsAt) }}</span>
    </div>
  </div>
</template>

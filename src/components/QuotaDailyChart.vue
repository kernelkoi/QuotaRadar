<script setup lang="ts">
import { computed } from 'vue';
import type { QuotaDailyView } from '../types';
import { weekdayName } from '../format';
import { useChartWidth } from './chartWidth';
import { useChartHover } from './useChartHover';
import { niceTicks, tsAtX } from './chartMath';
import { GB, buildDailySeries, dateTicks, type DailyTimelineDay } from './quotaDaily';

const props = defineProps<{
  view: QuotaDailyView | null;
  loading?: boolean;
  error?: string;
}>();

const H = 270;
const PAD = { l: 56, r: 24, t: 22, b: 34 };
const { wrap, width: W } = useChartWidth(760);
const plotW = computed(() => Math.max(160, W.value - PAD.l - PAD.r));
const plotH = H - PAD.t - PAD.b;

const series = computed(() => buildDailySeries(props.view));
const hasData = computed(() => !!series.value);

function x(ts: number): number {
  const s = series.value;
  if (!s) return PAD.l;
  const span = s.endTs - s.startTs || 1;
  return PAD.l + Math.max(0, Math.min(1, (ts - s.startTs) / span)) * plotW.value;
}
function y(bytes: number): number {
  const s = series.value;
  const total = s?.totalBytes || 1;
  const f = Math.max(0, Math.min(1, bytes / total));
  return PAD.t + (1 - f) * plotH;
}

function poly(points: { ts: number; value: number }[]): string {
  return points.map((p, i) => `${i === 0 ? 'M' : 'L'}${x(p.ts).toFixed(1)},${y(p.value).toFixed(1)}`).join(' ');
}

const actualPaths = computed(() => (series.value?.actualRuns ?? []).filter((r) => r.length >= 2).map(poly));
// 只有一天明细时折线无法成段，用圆点标出该累计值
const actualDots = computed(() =>
  (series.value?.actualRuns ?? [])
    .filter((r) => r.length === 1)
    .map((r) => ({ x: x(r[0].ts), y: y(r[0].value) }))
);
const actualAreas = computed(() =>
  (series.value?.actualRuns ?? [])
    .filter((r) => r.length >= 2)
    .map((run) => {
      const base = (PAD.t + plotH).toFixed(1);
      return `M${x(run[0].ts).toFixed(1)},${base} ${poly(run).replace(/^M/, 'L')} L${x(run[run.length - 1].ts).toFixed(1)},${base} Z`;
    })
);
const forecastPath = computed(() => {
  const f = series.value?.forecast ?? [];
  return f.length >= 2 ? poly(f) : '';
});
const plannedPath = computed(() => {
  const s = series.value;
  if (!s) return '';
  return poly([
    { ts: s.startTs, value: 0 },
    { ts: s.endTs, value: s.totalBytes },
  ]);
});

const yTicks = computed(() => {
  const s = series.value;
  if (!s) return [];
  const maxGb = Math.max(1, s.totalBytes / GB);
  return niceTicks(0, maxGb, 4).map((gb) => ({ gb, y: y(gb * GB) }));
});

const xTicks = computed(() => {
  const s = series.value;
  if (!s) return [];
  const right = PAD.l + plotW.value;
  return dateTicks(s.startTs, s.endTs, Math.max(3, Math.floor(plotW.value / 90))).map((t) => {
    const px = x(t.ts);
    const anchor = px - PAD.l < 26 ? 'start' : right - px < 26 ? 'end' : 'middle';
    return { ...t, px, anchor };
  });
});

const todayX = computed(() => {
  const s = series.value;
  if (!s || s.todayTs === null || s.todayTs < s.startTs || s.todayTs > s.endTs) return null;
  return x(s.todayTs);
});
const totalY = computed(() => y(series.value?.totalBytes ?? 0));
const lastActual = computed(() => {
  const days = series.value?.days ?? [];
  for (let i = days.length - 1; i >= 0; i--) {
    const d = days[i];
    if (d.cumulative !== null) return { ts: d.ts, value: d.cumulative };
  }
  return null;
});

function fmtGb(bytes: number | null | undefined): string {
  if (bytes === null || bytes === undefined) return '—';
  if (bytes < GB) return `${(bytes / (1024 ** 2)).toFixed(0)} MB`;
  return `${(bytes / GB).toFixed(bytes >= 10 * GB ? 1 : 2)} GB`;
}
function weekdayOf(ts: number): string {
  return weekdayName(new Date(ts * 1000));
}

const { svgEl, tipEl, hover, tipPos, onPointerMove, onPointerLeave } = useChartHover(() => ({
  left: PAD.l,
  width: plotW.value,
  viewW: W.value,
  top: PAD.t + 12,
  bottom: H - PAD.b,
}));

const hoverDay = computed<DailyTimelineDay | null>(() => {
  const s = series.value;
  if (!s || !hover.value) return null;
  const ts = tsAtX(hover.value.x, { a: s.startTs, b: s.endTs }, PAD.l, plotW.value);
  let best = s.days[0];
  for (const d of s.days) if (Math.abs(d.ts - ts) < Math.abs(best.ts - ts)) best = d;
  return best ?? null;
});
const hoverX = computed(() => (hoverDay.value ? x(hoverDay.value.ts) : null));
const hoverValue = computed(() => hoverDay.value?.cumulative ?? hoverDay.value?.forecast ?? null);
const hoverIsForecast = computed(() => hoverDay.value !== null && hoverDay.value.cumulative === null);
</script>

<template>
  <div ref="wrap" class="chart-wrap quota-daily-chart">
    <div v-if="series" class="chart-meta">
      <span>{{ view?.cycle_start }} → {{ view?.cycle_end }}</span>
      <span class="sep">·</span>
      <span>总额度 {{ fmtGb(series.totalBytes) }}</span>
      <span class="sep">·</span>
      <span>已用 {{ fmtGb(series.usedBytes) }}（{{ ((series.usedBytes / (series.totalBytes || 1)) * 100).toFixed(1) }}%）</span>
      <span class="sep">·</span>
      <span>剩余 {{ fmtGb(series.remainingBytes) }}</span>
    </div>

    <svg
      ref="svgEl"
      :viewBox="`0 0 ${W} ${H}`"
      xmlns="http://www.w3.org/2000/svg"
      role="img"
      aria-label="机场套餐自开通以来的每日累计用量与预测"
      @pointermove="onPointerMove"
      @pointerleave="onPointerLeave"
      @pointercancel="onPointerLeave"
    >
      <g v-for="t in yTicks" :key="t.gb">
        <line :x1="PAD.l" :x2="W - PAD.r" :y1="t.y" :y2="t.y" stroke="var(--border)" stroke-width="1" />
        <text :x="PAD.l - 8" :y="t.y + 3.5" text-anchor="end" font-size="11" fill="var(--text3)">{{ t.gb }} GB</text>
      </g>

      <template v-if="series">
        <text v-for="t in xTicks" :key="t.ts" :x="t.px" :y="H - 10" :text-anchor="t.anchor" font-size="11" fill="var(--text3)">{{ t.label }}</text>

        <line :x1="PAD.l" :x2="W - PAD.r" :y1="totalY" :y2="totalY" stroke="var(--text3)" stroke-width="1.2" stroke-dasharray="5 5" />
        <text :x="W - PAD.r" :y="totalY - 6" text-anchor="end" font-size="10.5" fill="var(--text3)">总额度 {{ fmtGb(series.totalBytes) }}</text>

        <path :d="plannedPath" fill="none" stroke="var(--chart-2)" stroke-width="1.8" opacity="0.9" />
        <path v-for="(d, i) in actualAreas" :key="`area-${i}`" :d="d" fill="var(--chart-3)" opacity="0.1" />
        <path
          v-for="(d, i) in actualPaths"
          :key="`actual-${i}`"
          :d="d"
          fill="none"
          stroke="var(--chart-3)"
          stroke-width="2.3"
          stroke-linejoin="round"
          stroke-linecap="round"
        />
        <circle
          v-for="(d, i) in actualDots"
          :key="`dot-${i}`"
          :cx="d.x"
          :cy="d.y"
          r="3.5"
          fill="var(--chart-3)"
          stroke="var(--bg)"
          stroke-width="1.5"
        />
        <path v-if="forecastPath" :d="forecastPath" fill="none" stroke="var(--chart-1)" stroke-width="1.8" stroke-dasharray="5 4" />
        <text
          v-if="lastActual"
          :x="Math.max(PAD.l, x(lastActual.ts) - 8)"
          :y="y(lastActual.value) - 8"
          text-anchor="end"
          font-size="10.5"
          font-weight="600"
          fill="var(--chart-3)"
        >
          {{ fmtGb(lastActual.value) }}
        </text>

        <template v-if="todayX !== null">
          <line :x1="todayX" :x2="todayX" :y1="PAD.t - 3" :y2="PAD.t + plotH" stroke="var(--text2)" stroke-width="1" stroke-dasharray="2 3" />
          <rect :x="Math.min(todayX + 4, W - PAD.r - 36)" :y="PAD.t - 9" width="32" height="16" rx="4" fill="var(--text)" />
          <text :x="Math.min(todayX + 20, W - PAD.r - 20)" :y="PAD.t + 2.5" text-anchor="middle" font-size="10" fill="var(--bg)">今天</text>
        </template>

        <g v-if="hoverDay && hoverX !== null" class="chart-cursor">
          <line :x1="hoverX" :x2="hoverX" :y1="PAD.t" :y2="PAD.t + plotH" stroke="var(--border-focus)" stroke-width="1" />
          <circle
            v-if="hoverValue !== null"
            :cx="hoverX"
            :cy="y(hoverValue)"
            r="3.8"
            :fill="hoverIsForecast ? 'var(--chart-1)' : 'var(--chart-3)'"
            stroke="var(--bg)"
            stroke-width="1.6"
          />
        </g>
      </template>

      <text v-else :x="W / 2" :y="H / 2" text-anchor="middle" font-size="12" fill="var(--text3)">
        {{ loading ? '正在读取每日明细…' : error ? `每日额度历史读取失败：${error}` : '暂时没有可用的每日额度明细' }}
      </text>
    </svg>

    <div
      v-if="hoverDay && hoverX !== null"
      ref="tipEl"
      class="chart-tip"
      :style="{ left: tipPos.left + 'px', top: tipPos.top + 'px' }"
    >
      <div class="chart-tip-head">
        <span class="chart-tip-time">{{ hoverDay.date }} {{ weekdayOf(hoverDay.ts) }}</span>
        <span v-if="hoverDay.date === view?.today" class="tag">今天</span>
      </div>
      <div class="chart-tip-metrics two">
        <div class="chart-tip-metric">
          <div class="k">当日用量</div>
          <div class="v">{{ hoverDay.dayBytes === null ? '无明细' : fmtGb(hoverDay.dayBytes) }}</div>
          <div v-if="hoverDay.dayBytes !== null" class="s">↑ {{ fmtGb(hoverDay.up) }} · ↓ {{ fmtGb(hoverDay.down) }}</div>
        </div>
        <div class="chart-tip-metric">
          <div class="k">{{ hoverIsForecast ? '累计（预测）' : '累计已用' }}</div>
          <div class="v">{{ fmtGb(hoverValue) }}</div>
          <div v-if="hoverValue !== null && series" class="s">剩余 {{ fmtGb(Math.max(0, series.totalBytes - hoverValue)) }}</div>
        </div>
      </div>
      <div v-if="series" class="chart-tip-foot">
        <span>计划 {{ fmtGb(hoverDay.planned) }}</span>
        <span>总额度 {{ fmtGb(series.totalBytes) }}</span>
      </div>
    </div>

    <div class="legend chart-legend">
      <span class="legend-item"><span class="swatch plan"></span>计划预算</span>
      <span class="legend-item"><span class="swatch actual"></span>实际累计</span>
      <span class="legend-item"><span class="swatch forecast"></span>预测</span>
      <span class="legend-item"><span class="swatch limit"></span>总额度</span>
      <span class="spacer"></span>
      <span class="muted">悬停查看每日用量</span>
    </div>
  </div>
</template>

<style scoped>
.quota-daily-chart .chart-meta {
  display: flex;
  flex-wrap: wrap;
  gap: 5px;
  align-items: baseline;
  font-size: 11.5px;
  color: var(--text3);
  margin-bottom: 6px;
  font-variant-numeric: tabular-nums;
}
.quota-daily-chart .chart-meta .sep { color: var(--text4); }
.quota-daily-chart .swatch.plan {
  width: 14px;
  height: 0;
  border-radius: 0;
  border-top: 2px solid var(--chart-2);
  background: none;
}
.quota-daily-chart .swatch.actual { background: var(--chart-3); }
.quota-daily-chart .swatch.forecast { background: var(--chart-1); }
.quota-daily-chart .swatch.limit { background: var(--text3); }
</style>

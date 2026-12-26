<script setup lang="ts">
import { computed } from 'vue';
import type { QuotaDailyView } from '../types';
import { weekdayName } from '../format';
import { useChartWidth } from './chartWidth';
import { useChartHover } from './useChartHover';
import { niceTicks, tsAtX } from './chartMath';
import { GB, buildDailySeries, dailyAxisMax, dateTicks, dayBudgetState, dayBudgetText, type DailyTimelineDay } from './quotaDaily';
import { fmtBudgetBytes, fmtQuotaPct } from '../clashBudget';

const props = defineProps<{
  view: QuotaDailyView | null;
  loading?: boolean;
  error?: string;
  /** 每日固定理想预算（字节）；仅当每日明细与额度快照属于同一周期时给出，用来画参考线并标出超预算的日期 */
  dailyBudget?: number | null;
}>();

// 上下两个面板共用横轴：上为累计用量（计划 / 实际 / 预测），下为每日用量（对比固定理想预算）
const H = 340;
const PAD = { l: 56, r: 24, t: 22, b: 34 };
const CUM_H = 176;
const GAP = 30;
const DAILY_H = 78;
const CUM_TOP = PAD.t;
const CUM_BOTTOM = CUM_TOP + CUM_H;
const DAILY_TOP = CUM_BOTTOM + GAP;
const DAILY_BOTTOM = DAILY_TOP + DAILY_H;
const MB = 1024 ** 2;
const { wrap, width: W } = useChartWidth(760);
const plotW = computed(() => Math.max(160, W.value - PAD.l - PAD.r));

const series = computed(() => buildDailySeries(props.view));
const hasData = computed(() => !!series.value);
/** 参考线预算：无效值按没有预算处理（不画参考线，也不给日期判定超预算） */
const budget = computed(() => {
  const b = props.dailyBudget ?? null;
  return b !== null && Number.isFinite(b) && b > 0 ? b : null;
});

function x(ts: number): number {
  const s = series.value;
  if (!s) return PAD.l;
  const span = s.endTs - s.startTs || 1;
  return PAD.l + Math.max(0, Math.min(1, (ts - s.startTs) / span)) * plotW.value;
}
/** 上方面板：累计用量 → 纵坐标 */
function y(bytes: number): number {
  const s = series.value;
  const total = s?.totalBytes || 1;
  const f = Math.max(0, Math.min(1, bytes / total));
  return CUM_TOP + (1 - f) * CUM_H;
}
/** 下方面板：单日用量 → 纵坐标（刻度覆盖预算参考线与最大单日用量） */
const dailyMax = computed(() => dailyAxisMax(series.value?.days ?? [], budget.value));
function yd(bytes: number): number {
  const max = dailyMax.value || 1;
  const f = Math.max(0, Math.min(1, bytes / max));
  return DAILY_BOTTOM - f * DAILY_H;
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
      const base = CUM_BOTTOM.toFixed(1);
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

/** 下方面板的纵轴刻度：不足 1 GB 用 MB，否则 GB */
const dailyTicks = computed(() => {
  const max = dailyMax.value;
  if (max <= 0) return [];
  if (max < GB) return niceTicks(0, max / MB, 2).map((v) => ({ y: yd(v * MB), label: `${v} MB` }));
  return niceTicks(0, max / GB, 2).map((v) => ({ y: yd(v * GB), label: `${v} GB` }));
});

/** 每日用量柱：没有明细的日期不画（不补零）；最后一天贴齐右边界 */
const bars = computed(() => {
  const s = series.value;
  if (!s || s.days.length < 2 || dailyMax.value <= 0) return [];
  const step = plotW.value / (s.days.length - 1);
  const w = Math.max(2, step * 0.62);
  const right = PAD.l + plotW.value;
  return s.days
    .filter((d) => d.dayBytes !== null)
    .map((d) => {
      const cx = x(d.ts);
      const h = Math.max(1, Math.min(DAILY_H, ((d.dayBytes ?? 0) / dailyMax.value) * DAILY_H));
      return {
        key: d.date,
        x: Math.min(Math.max(PAD.l, cx - w / 2), right - w),
        y: DAILY_BOTTOM - h,
        w,
        h,
        state: dayBudgetState(d, budget.value),
        today: d.date === props.view?.today,
      };
    });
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
function weekdayOf(ts: number): string {
  return weekdayName(new Date(ts * 1000));
}

const { svgEl, tipEl, hover, tipPos, onPointerMove, onPointerLeave } = useChartHover(() => ({
  left: PAD.l,
  width: plotW.value,
  viewW: W.value,
  top: PAD.t + 12,
  bottom: DAILY_BOTTOM,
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
const hoverIsForecast = computed(
  () => hoverDay.value !== null && hoverDay.value.cumulative === null && hoverDay.value.forecast !== null,
);
/** 悬停日期相对固定理想预算的差额；没有预算时为 null（提示框不显示这一列） */
const hoverBudget = computed(() => (hoverDay.value ? dayBudgetText(hoverDay.value.dayBytes, budget.value) : null));
</script>

<template>
  <div ref="wrap" class="chart-wrap quota-daily-chart">
    <div v-if="series" class="chart-meta">
      <span>{{ view?.cycle_start }} → {{ view?.cycle_end }}</span>
      <span class="sep">·</span>
      <span>总额度 {{ fmtBudgetBytes(series.totalBytes) }}</span>
      <span class="sep">·</span>
      <span>已用 {{ fmtBudgetBytes(series.usedBytes) }}（{{ ((series.usedBytes / (series.totalBytes || 1)) * 100).toFixed(1) }}%）</span>
      <span class="sep">·</span>
      <span>剩余 {{ fmtBudgetBytes(series.remainingBytes) }}</span>
    </div>

    <svg
      ref="svgEl"
      :viewBox="`0 0 ${W} ${H}`"
      xmlns="http://www.w3.org/2000/svg"
      role="img"
      aria-label="机场套餐本周期每日用量、累计用量与预测"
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
        <text :x="W - PAD.r" :y="totalY - 6" text-anchor="end" font-size="10.5" fill="var(--text3)">总额度 {{ fmtBudgetBytes(series.totalBytes) }}</text>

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
          {{ fmtBudgetBytes(lastActual.value) }}
        </text>

        <!-- 下方面板：每日用量对比固定理想预算（参考线只在预算可靠时出现） -->
        <text :x="PAD.l" :y="DAILY_TOP - 9" font-size="10.5" fill="var(--text3)">每日用量</text>
        <text v-if="budget !== null" :x="PAD.l + 48" :y="DAILY_TOP - 9" font-size="10.5" fill="var(--chart-2)">
          理想 {{ fmtBudgetBytes(budget) }} / 天
        </text>
        <g v-for="t in dailyTicks" :key="`d-${t.label}`">
          <line :x1="PAD.l" :x2="W - PAD.r" :y1="t.y" :y2="t.y" stroke="var(--border)" stroke-width="1" />
          <text :x="PAD.l - 8" :y="t.y + 3.5" text-anchor="end" font-size="11" fill="var(--text3)">{{ t.label }}</text>
        </g>
        <line
          v-if="budget !== null"
          :x1="PAD.l"
          :x2="W - PAD.r"
          :y1="yd(budget)"
          :y2="yd(budget)"
          stroke="var(--chart-2)"
          stroke-width="1.5"
          stroke-dasharray="5 4"
        />
        <rect
          v-for="b in bars"
          :key="`bar-${b.key}`"
          :x="b.x"
          :y="b.y"
          :width="b.w"
          :height="b.h"
          rx="1.5"
          :fill="b.state === 'over' ? 'var(--warn)' : 'var(--chart-3)'"
          :opacity="b.today || b.state === 'over' ? 0.9 : 0.5"
          :stroke="b.today ? 'var(--brand)' : 'none'"
          :stroke-width="b.today ? 1.5 : 0"
        />

        <!-- 今天：贯穿两个面板的竖线；当天用量柱另有品牌色描边 -->
        <template v-if="todayX !== null">
          <line :x1="todayX" :x2="todayX" :y1="PAD.t - 3" :y2="DAILY_BOTTOM" stroke="var(--text2)" stroke-width="1" stroke-dasharray="2 3" />
          <rect :x="Math.min(todayX + 4, W - PAD.r - 36)" :y="PAD.t - 9" width="32" height="16" rx="4" fill="var(--text)" />
          <text :x="Math.min(todayX + 20, W - PAD.r - 20)" :y="PAD.t + 2.5" text-anchor="middle" font-size="10" fill="var(--bg)">今天</text>
        </template>

        <g v-if="hoverDay && hoverX !== null" class="chart-cursor">
          <line :x1="hoverX" :x2="hoverX" :y1="CUM_TOP" :y2="DAILY_BOTTOM" stroke="var(--border-focus)" stroke-width="1" />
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
      <div class="chart-tip-metrics" :class="budget !== null ? 'three' : 'two'">
        <div class="chart-tip-metric">
          <div class="k">当日用量</div>
          <div class="v">{{ hoverDay.dayBytes === null ? '无明细' : fmtBudgetBytes(hoverDay.dayBytes) }}</div>
          <div v-if="hoverDay.dayBytes !== null" class="s">↑ {{ fmtBudgetBytes(hoverDay.up) }} · ↓ {{ fmtBudgetBytes(hoverDay.down) }}</div>
        </div>
        <div class="chart-tip-metric">
          <div class="k">{{ hoverIsForecast ? '累计（预测）' : '累计已用' }}</div>
          <div class="v">{{ fmtBudgetBytes(hoverValue) }}</div>
          <div v-if="hoverValue !== null && series" class="s">剩余 {{ fmtBudgetBytes(Math.max(0, series.totalBytes - hoverValue)) }}</div>
        </div>
        <div v-if="budget !== null" class="chart-tip-metric">
          <div class="k">较理想预算</div>
          <div class="v" :class="hoverBudget ? `tone-${hoverBudget.tone}` : 'tone-muted'">{{ hoverBudget ? hoverBudget.text : '无明细' }}</div>
          <div class="s">理想 {{ fmtBudgetBytes(budget) }} / 天</div>
        </div>
      </div>
      <div v-if="series" class="chart-tip-foot">
        <span>计划累计 {{ fmtBudgetBytes(hoverDay.planned) }}</span>
        <span>总额度 {{ fmtBudgetBytes(series.totalBytes) }}</span>
        <span v-if="series.totalBytes > 0">已用 {{ fmtQuotaPct((series.usedBytes / series.totalBytes) * 100) }}</span>
      </div>
    </div>

    <div class="legend chart-legend">
      <span class="legend-item"><span class="swatch plan"></span>计划累计</span>
      <span class="legend-item"><span class="swatch actual"></span>实际累计</span>
      <span class="legend-item"><span class="swatch forecast"></span>预测</span>
      <span class="legend-item"><span class="swatch limit"></span>总额度</span>
      <span class="legend-item"><span class="swatch daily"></span>每日用量</span>
      <span class="legend-item"><span class="swatch daily-over"></span>超预算</span>
      <span v-if="budget !== null" class="legend-item"><span class="swatch budget"></span>理想预算 / 天</span>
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
/* 每日用量柱：预算内淡绿、超预算橙色、参考线与计划累计同为蓝色虚线 */
.quota-daily-chart .swatch.daily { background: var(--chart-3); opacity: 0.5; }
.quota-daily-chart .swatch.daily-over { background: var(--warn); }
.quota-daily-chart .swatch.budget {
  width: 14px;
  height: 0;
  border-radius: 0;
  border-top: 2px dashed var(--chart-2);
  background: none;
}
/* 提示框里「较理想预算」的取色：结余绿色、超用橙色 */
.quota-daily-chart .chart-tip-metric .v.tone-ok { color: var(--ok); }
.quota-daily-chart .chart-tip-metric .v.tone-warn { color: var(--warn); }
.quota-daily-chart .chart-tip-metric .v.tone-muted { color: var(--text3); }
</style>

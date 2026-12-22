<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref } from 'vue';
import { api } from '../api';
import type { TrafficOverview } from '../types';
import { fmtClock, fmtDateTime, fmtRelative } from '../format';

const props = defineProps<{ now: number }>();

const overview = ref<TrafficOverview | null>(null);
let timer: number | undefined;

async function loadOverview() {
  try {
    overview.value = await api.trafficOverview();
  } catch {
    /* 保留上一份数据 */
  }
}
onMounted(() => {
  void loadOverview();
  timer = window.setInterval(loadOverview, 5000);
});
onUnmounted(() => {
  if (timer) window.clearInterval(timer);
});

function fmtBytes(n: number | null | undefined): string {
  const v = Math.max(0, Number(n) || 0);
  if (v < 1024) return `${v} B`;
  if (v < 1024 ** 2) return `${(v / 1024).toFixed(1)} KB`;
  if (v < 1024 ** 3) return `${(v / 1024 ** 2).toFixed(1)} MB`;
  return `${(v / 1024 ** 3).toFixed(2)} GB`;
}
function fmtRate(n: number | null | undefined): string {
  return `${fmtBytes(n)}/s`;
}

const totalToday = computed(() => (overview.value?.today_up ?? 0) + (overview.value?.today_down ?? 0));
const totalWeek = computed(() => (overview.value?.week_up ?? 0) + (overview.value?.week_down ?? 0));
const attributedToday = computed(
  () => (overview.value?.attributed_today_up ?? 0) + (overview.value?.attributed_today_down ?? 0)
);
const attributedWeek = computed(
  () => (overview.value?.attributed_week_up ?? 0) + (overview.value?.attributed_week_down ?? 0)
);
const unattributedToday = computed(() => Math.max(0, totalToday.value - attributedToday.value));
const sourceLabel = computed(() => {
  const s = overview.value?.source;
  if (s === 'clash') return 'Clash 代理';
  if (s === 'nic') return '系统网卡（含非代理）';
  return '—';
});

function share(n: number, total: number): string {
  if (!total) return '0%';
  return `${((n / total) * 100).toFixed(1)}%`;
}

type RankRow = { key: string; label: string; up: number; down: number; total: number; share: string; unattr?: boolean };

function rankRows(hosts: { host: string; up: number; down: number }[], total: number): RankRow[] {
  return hosts.map((h) => {
    const t = h.up + h.down;
    return { key: h.host, label: h.host, up: h.up, down: h.down, total: t, share: share(t, total) };
  });
}

const todayRows = computed<RankRow[]>(() => {
  const rows = rankRows(overview.value?.hosts_today ?? [], totalToday.value);
  if (unattributedToday.value > 0) {
    const t = unattributedToday.value;
    rows.push({
      key: '__unattributed__',
      label: '未归属（短连接 / 采样间隙 / 网卡兜底）',
      up: 0,
      down: 0,
      total: t,
      share: share(t, totalToday.value),
      unattr: true,
    });
  }
  return rows;
});
const weekRows = computed<RankRow[]>(() => rankRows(overview.value?.hosts_week ?? [], totalWeek.value));
const dayMax = computed(() => Math.max(1, ...todayRows.value.map((r) => r.total)));
const weekMax = computed(() => Math.max(1, ...weekRows.value.map((r) => r.total)));

// 近 24 小时柱图：横轴固定为 [now-24h, now]，每分钟 1 个视图单位（viewBox 宽 1440）；
// 没有采样的分钟留空，不把稀疏数据挤在一起。
const chart = computed(() => {
  const m = overview.value?.minutes ?? [];
  const now = overview.value?.now ?? props.now;
  const end = Math.floor(now / 60) * 60 + 60;
  const start = end - 24 * 3600;
  const rows = m.filter((p) => p.ts >= start && p.ts < end);
  const ticks = [0, 12, 24].map((h) => ({ x: h * 60, label: fmtClock(start + h * 3600) }));
  if (rows.length === 0) return { bars: [], max: 1, ticks };
  const max = Math.max(1, ...rows.map((p) => p.up + p.down));
  const bars = rows.map((p) => {
    const total = p.up + p.down;
    return { x: (p.ts - start) / 60, h: (total / max) * 70, ts: p.ts, total };
  });
  return { bars, max, ticks };
});
</script>

<template>
  <div class="traffic-view">
    <div v-if="overview && !overview.enabled" class="notice">
      <div class="body">
        <div class="notice-title">流量监控已关闭</div>
        <div class="notice-text">可在「设置 → 数据采集 → 本机代理流量」中打开。</div>
      </div>
    </div>
    <div v-else-if="overview && overview.error && overview.source === 'nic'" class="notice">
      <div class="body">
        <div class="notice-title">Clash 不可用，已回退系统网卡总量</div>
        <div class="notice-text">{{ overview.error }}。当前统计的是本机物理网卡总收发（含直连与非代理流量），没有域名归属；Clash 恢复后自动切回。</div>
      </div>
    </div>
    <div v-else-if="overview && overview.error" class="notice error">
      <div class="body">
        <div class="notice-title">流量采集异常</div>
        <div class="notice-text">{{ overview.error }}。请确认 Clash Verge 正在运行、external-controller 与 secret 可读取；已采集的历史不受影响。</div>
      </div>
    </div>

    <!-- 只保留一行总量与实时速率，不做额度式卡片 -->
    <div class="tv-head">
      <div class="tv-total">
        <span class="tv-label">今日</span>
        <b>{{ fmtBytes(totalToday) }}</b>
        <span class="tv-split"><span class="down">↓ {{ fmtBytes(overview?.today_down) }}</span> · <span class="up">↑ {{ fmtBytes(overview?.today_up) }}</span></span>
      </div>
      <div class="tv-live">
        <span>当前 <span class="down">↓ {{ fmtRate(overview?.rate_down) }}</span> · <span class="up">↑ {{ fmtRate(overview?.rate_up) }}</span></span>
        <span class="tv-dot">·</span>
        <span>近 7 天 {{ fmtBytes(totalWeek) }}</span>
        <span class="tv-dot">·</span>
        <span>来源 {{ sourceLabel }}</span>
        <span class="tv-dot">·</span>
        <span>每 {{ overview?.poll_seconds ?? 2 }} 秒采样</span>
      </div>
    </div>

    <section class="traffic-panel">
      <h2>今日谁用得最多 <span>按下载 + 上传合计 · 已归属 {{ share(attributedToday, totalToday) }}</span></h2>
      <div v-if="todayRows.length === 0" class="traffic-empty">今天还没有采样数据。</div>
      <div v-else class="rank-list">
        <div v-for="r in todayRows" :key="r.key" class="rank-row" :class="{ unattr: r.unattr }">
          <span class="rank-host" :title="r.label">
            {{ r.label }}
            <small v-if="!r.unattr">↑ {{ fmtBytes(r.up) }} · ↓ {{ fmtBytes(r.down) }}</small>
          </span>
          <span class="rank-track"><i :style="{ width: Math.max(2, (r.total / dayMax) * 100) + '%' }"></i></span>
          <span class="rank-num">{{ fmtBytes(r.total) }}<small>{{ r.share }}</small></span>
        </div>
      </div>
    </section>

    <section class="traffic-panel">
      <h2>近 7 天排行 <span>已归属 {{ share(attributedWeek, totalWeek) }}</span></h2>
      <div v-if="weekRows.length === 0" class="traffic-empty">近 7 天还没有可归属的域名流量。</div>
      <div v-else class="rank-list compact">
        <div v-for="r in weekRows" :key="r.key" class="rank-row">
          <span class="rank-host" :title="r.label">{{ r.label }}</span>
          <span class="rank-track"><i :style="{ width: Math.max(2, (r.total / weekMax) * 100) + '%' }"></i></span>
          <span class="rank-num">{{ fmtBytes(r.total) }}<small>{{ r.share }}</small></span>
        </div>
      </div>
    </section>

    <section class="traffic-panel">
      <h2>近 24 小时 <span>每分钟上下行合计</span></h2>
      <div v-if="chart.bars.length === 0" class="traffic-empty">还没有采样数据，运行片刻后会自动出现。</div>
      <template v-else>
        <svg class="traffic-chart" viewBox="0 0 1440 78" preserveAspectRatio="none" role="img" aria-label="近 24 小时每分钟流量">
          <line x1="0" y1="70" x2="1440" y2="70" class="axis" />
          <rect v-for="b in chart.bars" :key="b.ts" :x="b.x" :y="70 - b.h" width="0.9" :height="Math.max(0.5, b.h)" class="bar">
            <title>{{ fmtDateTime(b.ts) }} · {{ fmtBytes(b.total) }}</title>
          </rect>
        </svg>
        <div class="traffic-axis">
          <span v-for="t in chart.ticks" :key="t.x">{{ t.label }}</span>
        </div>
      </template>
      <div class="traffic-foot">
        <template v-if="overview?.source === 'nic'">
          当前为系统网卡兜底：统计物理网卡总收发，含直连与非代理流量，无域名归属；Clash 恢复后自动切回 mihomo 计数。
        </template>
        <template v-else>
          总量为 mihomo 核心计数，包含直连与代理；域名归属来自连接采样，短连接可能未归属。
        </template>
        <template v-if="overview?.last_ok_at"> · 最近成功 {{ fmtRelative(overview.last_ok_at, now) }}</template>
      </div>
    </section>
  </div>
</template>

<style scoped>
.tv-head {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: 16px;
  flex-wrap: wrap;
  padding: 2px 2px 14px;
  border-bottom: 1px solid var(--border);
  margin-bottom: 14px;
}
.tv-total { display: flex; align-items: baseline; gap: 9px; }
.tv-label { font-size: 12px; color: var(--text3); }
.tv-total b { font-size: 30px; font-weight: 650; letter-spacing: -0.6px; }
.tv-split { font-size: 12px; color: var(--text3); }
.tv-live { font-size: 11.5px; color: var(--text3); display: flex; gap: 7px; flex-wrap: wrap; }
.tv-dot { color: var(--text4); }
.down { color: var(--chart-1); }
.up { color: var(--chart-2); }

.traffic-panel {
  border: 1px solid var(--border);
  background: var(--surface);
  border-radius: 13px;
  padding: 14px 16px;
  margin-bottom: 14px;
}
.traffic-panel h2 { font-size: 13px; font-weight: 600; margin: 0 0 12px; }
.traffic-panel h2 span { font-weight: 400; color: var(--text4); font-size: 11px; margin-left: 6px; }

.traffic-chart { width: 100%; height: 78px; display: block; }
.traffic-chart .axis { stroke: var(--track); stroke-width: 1; }
.traffic-chart .bar { fill: var(--chart-1); opacity: 0.82; }
.traffic-axis { display: flex; justify-content: space-between; font-size: 10.5px; color: var(--text4); margin-top: 4px; font-variant-numeric: tabular-nums; }
.traffic-foot { font-size: 11px; color: var(--text4); line-height: 1.6; margin-top: 10px; }
.traffic-empty { font-size: 12px; color: var(--text4); padding: 8px 0; }

.rank-list { display: flex; flex-direction: column; gap: 10px; }
.rank-list.compact { gap: 7px; }
.rank-row { display: grid; grid-template-columns: minmax(160px, 42%) 1fr 92px; gap: 12px; align-items: center; font-size: 12px; }
.rank-host { color: var(--text2); font-size: 12px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.rank-host small { display: block; font-size: 10.5px; color: var(--text4); margin-top: 2px; font-variant-numeric: tabular-nums; }
.rank-track { height: 9px; background: var(--track); border-radius: 5px; overflow: hidden; }
.rank-track i { display: block; height: 100%; border-radius: 5px; background: var(--chart-1); }
.rank-num { text-align: right; color: var(--text2); font-size: 12px; font-variant-numeric: tabular-nums; }
.rank-num small { display: block; font-size: 10.5px; color: var(--text4); margin-top: 2px; }
.rank-row.unattr .rank-host { color: var(--text4); }
.rank-row.unattr .rank-track i { background: var(--text4); }
@media (max-width: 860px) {
  .rank-row { grid-template-columns: minmax(120px, 40%) 1fr 76px; }
}
</style>

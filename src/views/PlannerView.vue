<script setup lang="ts">
import { computed, ref, watch } from 'vue';
import type { Dashboard, PlannerView } from '../types';
import { api } from '../api';
import LineChart from '../components/LineChart.vue';
import {
  fmtShortDateTime,
  fmtDateTime,
  fmtPct,
  fmtSigned,
  statusLabel,
  statusHint,
  eventKindLabel,
  platformLabel,
} from '../format';

const props = defineProps<{ dashboard: Dashboard; now: number }>();

const poolId = ref<string>('');
const windowKind = ref<string>('');
const view = ref<PlannerView | null>(null);
const error = ref<string | null>(null);
const loading = ref(false);

const poolOptions = computed(() =>
  props.dashboard.pools.map((p) => ({
    id: p.snapshot.pool_id,
    label: `${p.snapshot.pool_label} · ${p.snapshot.source === 'codex-app-server' ? '真实采集' : p.snapshot.source === 'manual' ? '手动输入' : '模拟数据'}`,
    platform: p.snapshot.platform,
  }))
);

watch(
  () => props.dashboard.pools,
  (pools) => {
    if (!pools.length) {
      poolId.value = '';
      view.value = null;
      return;
    }
    if (!poolId.value || !pools.some((p) => p.snapshot.pool_id === poolId.value)) {
      poolId.value = pools[0].snapshot.pool_id;
      windowKind.value = pools[0].windows[0]?.window.kind ?? '';
    } else {
      const cur = pools.find((p) => p.snapshot.pool_id === poolId.value)!;
      if (!cur.windows.some((w) => w.window.kind === windowKind.value)) {
        windowKind.value = cur.windows[0]?.window.kind ?? '';
      }
    }
  },
  { immediate: true }
);

function isShortWindow(mins: number | null): boolean {
  return mins !== null && mins < 1440;
}

function findPool(id: string) {
  return props.dashboard.pools.find((p) => p.snapshot.pool_id === id);
}

async function load() {
  const pool = findPool(poolId.value);
  if (!pool) {
    view.value = null;
    return;
  }
  if (!windowKind.value) windowKind.value = pool.windows[0]?.window.kind ?? '';
  if (!windowKind.value) return;
  loading.value = true;
  error.value = null;
  try {
    view.value = await api.planner(pool.snapshot.platform, pool.snapshot.pool_id, windowKind.value);
  } catch (e) {
    error.value = String(e);
    view.value = null;
  } finally {
    loading.value = false;
  }
}

watch([poolId, windowKind, () => props.dashboard], load, { immediate: true });

function selectPool(e: Event) {
  poolId.value = (e.target as HTMLSelectElement).value;
  const pool = findPool(poolId.value);
  windowKind.value = pool?.windows[0]?.window.kind ?? '';
}

const windowStart = computed(() => {
  const v = view.value;
  if (!v || !v.window.resets_at || !v.window.window_minutes) return null;
  return v.window.resets_at - v.window.window_minutes * 60;
});

const modeLabel = computed(() => (view.value?.plan.mode === 'uniform' ? '均匀消耗' : '前置消耗'));
const shareSum = computed(() => (view.value ? view.value.plan.phases.reduce((a, b) => a + b.share_percent, 0) : 0));
const maxWeight = computed(() => Math.max(1, ...(view.value?.daily_budgets.map((d) => d.weight_percent) ?? [1])));

function dayRange(v: PlannerView, startOffset: number, endOffset: number): string {
  if (!v.eval) return '—';
  const resets = v.window.resets_at!;
  const dur = (v.window.window_minutes ?? 0) * 60;
  const start = resets - dur;
  const total = dur;
  const a = start + (startOffset / (dur / 86400)) * total;
  const b = start + (endOffset / (dur / 86400)) * total;
  return `${fmtShortDateTime(a)} – ${fmtShortDateTime(Math.min(b, resets))}`;
}

const historySamples = computed(() => {
  const list = view.value ? view.value.samples.slice() : [];
  return list.reverse().slice(0, 16);
});
</script>

<template>
  <div>
    <div v-if="!poolOptions.length" class="card">
      <div class="empty">
        <h3>暂无可规划的数据</h3>
        <p class="muted" style="margin: 0">请先在总览页完成一次采集，或在设置中填写 Antigravity 手动数据 / 启用模拟数据。</p>
      </div>
    </div>

    <template v-else>
      <div class="card" style="padding: 12px 16px; margin-bottom: 14px">
        <div class="row wrap">
          <span class="small muted">额度池</span>
          <select class="select" :value="poolId" @change="selectPool" style="min-width: 210px">
            <option v-for="o in poolOptions" :key="o.id" :value="o.id">{{ o.label }}</option>
          </select>
          <div class="seg" v-if="view">
            <button v-for="w in view.windows" :key="w.kind" :class="{ on: windowKind === w.kind }" @click="windowKind = w.kind">{{ w.label }}</button>
          </div>
          <div class="spacer"></div>
          <template v-if="view">
            <span v-if="view.source === 'mock'" class="pill warn">模拟数据</span>
            <span v-else-if="view.source === 'manual'" class="pill info">手动输入</span>
            <span v-else class="pill ok">真实采集</span>
            <span class="small muted">{{ view.source_label }}</span>
          </template>
        </div>
      </div>

      <div v-if="error" class="card"><div class="empty">{{ error }}</div></div>

      <template v-if="view">
        <!-- 摘要 -->
        <div class="metrics" style="grid-template-columns: repeat(5, minmax(0, 1fr)); margin-top: 0">
          <div class="metric">
            <div class="k">实际剩余</div>
            <div class="v">{{ fmtPct(view.window.remaining_percent, 1) }}</div>
            <div class="s">{{ view.window.label }}</div>
          </div>
          <div class="metric">
            <div class="k">计划剩余</div>
            <div class="v">{{ view.eval ? fmtPct(view.eval.plan_remaining, 1) : '—' }}</div>
            <div class="s">{{ view.eval ? `含应急储备 ${view.eval.reserve_percent}%` : '缺少重置时间' }}</div>
          </div>
          <div class="metric">
            <div class="k">偏差（实际 − 计划）</div>
            <div class="v">{{ view.eval ? `${fmtSigned(view.eval.deviation)} pp` : '—' }}</div>
            <div class="s">{{ view.eval ? statusLabel(view.eval.status) : '—' }}</div>
          </div>
          <div class="metric">
            <div class="k">周期进度</div>
            <div class="v">{{ view.eval ? fmtPct(view.eval.progress * 100, 1) : '—' }}</div>
            <div class="s" v-if="view.eval && isShortWindow(view.window.window_minutes)">已过 {{ (view.eval.elapsed_days * 24).toFixed(1) }} 小时 / {{ Math.round((view.window.window_minutes ?? 0) / 60) }} 小时</div>
            <div class="s" v-else-if="view.eval">第 {{ view.eval.day_index }} 天 / 共 {{ Math.ceil(view.eval.total_days) }} 天 · 已过 {{ view.eval.elapsed_days.toFixed(2) }} 天</div>
            <div class="s" v-else>—</div>
          </div>
          <div class="metric">
            <div class="k">{{ isShortWindow(view.window.window_minutes) ? '本窗口剩余建议可用' : '今日剩余建议可用' }}</div>
            <div class="v">{{ view.eval ? fmtPct(view.eval.today_budget, 1) : '—' }}</div>
            <div class="s">重置 {{ fmtShortDateTime(view.window.resets_at) }}</div>
          </div>
        </div>
        <div v-if="view.eval" class="small muted" style="margin: 8px 2px 0">
          <span class="pill" :class="view.eval.status === 'on_track' ? 'ok' : view.eval.status === 'under' ? 'info' : view.eval.status === 'fast' ? 'warn' : 'bad'">{{ statusLabel(view.eval.status) }}</span>
          <span style="margin-left: 6px">{{ statusHint(view.eval.status) }}；周期进度按实际重置时间换算，而非星期或自然日。</span>
        </div>

        <!-- 曲线 -->
        <div class="card" style="margin-top: 14px">
          <div class="card-head">
            <div class="card-title">实际额度消耗曲线 vs 计划额度消耗曲线</div>
            <span class="small muted">当前周期：{{ view.window.label }} · 采样 {{ view.samples.length }} 点</span>
          </div>
          <LineChart
            :curve="view.curve"
            :samples="view.samples"
            :now="now"
            :window-start="windowStart"
            :resets-at="view.window.resets_at"
            :reserve="view.plan.reserve_percent"
          />
        </div>

        <div class="grid-2" style="margin-top: 14px">
          <!-- 策略 -->
          <div class="card" style="margin-top: 0">
            <div class="card-head">
              <div class="card-title">前中后期分配策略</div>
              <span class="pill accent">{{ modeLabel }}</span>
            </div>
            <template v-if="view.plan.mode === 'front_loaded'">
              <div class="phase-list">
                <div v-for="p in view.plan.phases" :key="p.key" class="phase-row">
                  <span>{{ p.label }}</span>
                  <div class="phase-bar"><div :style="{ width: Math.min(100, p.share_percent) + '%' }"></div></div>
                  <span class="mono">占 {{ p.share_percent.toFixed(0) }}% · {{ p.days }} 天</span>
                </div>
              </div>
            </template>
            <div v-else class="small muted">均匀消耗模式：整个周期按时间线性消耗，忽略前中后期比例。</div>
            <div class="small muted" style="margin-top: 10px; line-height: 1.7">
              总周期 {{ view.eval ? view.eval.total_days.toFixed(2) : '—' }} 天 · 应急储备 <b>{{ view.plan.reserve_percent }}%</b> · 偏差预警阈值 <b>±{{ view.plan.deviation_threshold_percent }} pp</b>
              <template v-if="view.plan.temp_boost"> · <span class="pill accent">临时加速消耗已启用</span></template>
              <br />
              计划剩余 = 应急储备 + (100% − 应急储备) × 原始理想剩余比例；应急储备与预警阈值分开判定。
              <template v-if="shareSum !== 100">当前占比合计 {{ shareSum.toFixed(1) }}%，保存时会自动归一化。</template>
            </div>
            <div class="small" style="margin-top: 8px">
              <span class="muted">在「设置 → 额度分配策略」中可修改该额度池的阶段天数、比例、储备、阈值与模式。</span>
            </div>
          </div>

          <!-- 每日预算 -->
          <div class="card" style="margin-top: 0">
            <div class="card-head">
              <div class="card-title">每日额度预算</div>
              <span class="small muted">按周期内第 N 天（非自然日）</span>
            </div>
            <table class="day-table">
              <thead>
                <tr><th>周期日</th><th>时间范围</th><th style="width: 44%">预算占比</th></tr>
              </thead>
              <tbody>
                <tr v-for="d in view.daily_budgets" :key="d.day_index" :class="{ current: view.eval && !view.eval.window_ended && view.eval.day_index === d.day_index }">
                  <td>第 {{ d.day_index }} 天</td>
                  <td class="muted">{{ dayRange(view, d.start_offset_days, d.end_offset_days) }}</td>
                  <td>
                    <div class="bar-cell">
                      <div class="bar-track"><div :style="{ width: (d.weight_percent / maxWeight) * 100 + '%' }"></div></div>
                      <span style="width: 44px; text-align: right">{{ d.weight_percent.toFixed(1) }}%</span>
                    </div>
                  </td>
                </tr>
              </tbody>
            </table>
          </div>
        </div>

        <!-- 历史记录 -->
        <div class="card" style="margin-top: 14px">
          <div class="card-head">
            <div class="card-title">历史额度变化记录</div>
            <span class="small muted">保留最近 60 天采样</span>
          </div>
          <div v-if="historySamples.length === 0" class="small muted">当前窗口内暂无采样记录。</div>
          <table v-else class="history-table">
            <thead>
              <tr><th>采集时间</th><th>剩余</th><th>已用</th><th>窗口重置时间</th><th>来源</th></tr>
            </thead>
            <tbody>
              <tr v-for="s in historySamples" :key="s.captured_at">
                <td>{{ fmtDateTime(s.captured_at) }}</td>
                <td>{{ fmtPct(s.remaining_percent, 1) }}</td>
                <td>{{ fmtPct(s.used_percent, 1) }}</td>
                <td class="muted">{{ fmtDateTime(s.resets_at) }}</td>
                <td class="muted">{{ s.source === 'codex-app-server' ? '真实采集' : s.source === 'manual' ? '手动输入' : '模拟数据' }}</td>
              </tr>
            </tbody>
          </table>

          <div style="margin-top: 14px">
            <div class="card-title" style="margin-bottom: 6px; font-size: 13px">重置 / 异常事件</div>
            <div v-if="view.events.length === 0" class="small muted">尚未检测到重置或异常恢复事件（异常恢复需要二次采样确认）。</div>
            <div v-for="e in view.events" :key="e.id" class="status-item">
              <span class="dot" :class="e.kind === 'normal_reset' ? 'ok' : e.kind === 'early_reset' ? 'warn' : 'bad'"></span>
              <div>
                <div class="status-name">{{ e.title }} <span class="pill" style="height: 18px; margin-left: 4px">{{ eventKindLabel(e.kind) }}</span></div>
                <div class="status-detail">{{ fmtDateTime(e.detected_at) }} · {{ platformLabel(e.platform) }} · {{ e.detail }}</div>
              </div>
            </div>
          </div>
        </div>
      </template>
    </template>
  </div>
</template>

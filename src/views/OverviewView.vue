<script setup lang="ts">
import { computed } from 'vue';
import type { Dashboard, PoolView, WindowView } from '../types';
import ProgressBar from '../components/ProgressBar.vue';
import Icon from '../components/Icon.vue';
import {
  fmtDateTime,
  fmtShortDateTime,
  fmtBeijingShort,
  fmtDuration,
  statusLabel,
  statusHint,
  platformLabel,
} from '../format';

const props = defineProps<{ dashboard: Dashboard; now: number }>();
const emit = defineEmits<{
  (e: 'refresh'): void;
  (e: 'go', tab: string): void;
  (e: 'detail', target: { poolId: string; windowKind: string }): void;
}>();

function statusTone(s: string): 'ok' | 'info' | 'warn' | 'bad' {
  return s === 'on_track' ? 'ok' : s === 'under' ? 'info' : s === 'fast' ? 'warn' : 'bad';
}
function sourceShort(pool: PoolView): string {
  return pool.snapshot.source === 'codex-app-server' || pool.snapshot.source === 'agy-cli' ? '真实采集' : pool.snapshot.source === 'manual' ? '手动输入' : '模拟数据';
}
function sourceTone(pool: PoolView): 'ok' | 'info' | 'warn' | 'err' {
  if (pool.data_status === 'error_stale') return 'err';
  if (pool.data_status === 'stale' || pool.data_status === 'stale_manual' || pool.data_status === 'mock') return 'warn';
  if (pool.data_status === 'manual') return 'info';
  return 'ok';
}

function pctNumber(wv: WindowView): string {
  const v = wv.eval ? wv.eval.actual_remaining : wv.window.remaining_percent;
  return String(Math.round(v));
}
function deviationText(wv: WindowView): string {
  if (!wv.eval) return '';
  const d = wv.eval.deviation;
  return `${d >= 0 ? '比计划多' : '比计划少'} ${Math.abs(d).toFixed(1)} pp`;
}
function resetText(wv: WindowView): string {
  if (!wv.window.resets_at) return '缺少重置时间';
  return `${fmtDuration(wv.window.resets_at - props.now)}后重置`;
}
function barPlan(wv: WindowView): number | null {
  return wv.eval && !wv.eval.window_ended ? wv.eval.plan_remaining : null;
}
function barTone(wv: WindowView): 'ok' | 'warn' | 'bad' | 'muted' | 'info' {
  return wv.eval && !wv.eval.window_ended ? statusTone(wv.eval.status) : 'muted';
}

// 公告提醒优先展示周额度（较长周期）的重置时间，缺失时退回第一个窗口
function alertWindow(pool: PoolView): WindowView | undefined {
  return pool.windows.find((w) => w.window.kind === 'weekly') ?? pool.windows[0];
}

const pools = computed(() => props.dashboard.pools);
const hasErrors = computed(() => pools.value.some((p) => p.data_status === 'error_stale' || p.data_status === 'stale'));
</script>

<template>
  <div>
    <!-- 采集异常提示 -->
    <div v-if="hasErrors" class="notice error slim" style="margin-bottom: 8px">
      <div class="body">
        <div class="notice-title">部分额度数据不是最新的</div>
        <div class="notice-text">下方标有“数据已过期 / 采集失败”的额度池显示的是上一次成功采集的数据，不代表额度耗尽；详情可在额度详情页或设置中查看。</div>
      </div>
    </div>

    <!-- 空状态 -->
    <div v-if="pools.length === 0" class="empty-state">
      <h3>尚未采集到额度数据</h3>
      <p>
        Codex 通过官方 App Server 只读接口自动采集；Antigravity 可在设置中选择官方 CLI（<code>agy usage --json</code>）、手动填写或模拟数据。
      </p>
      <div class="empty-actions">
        <button class="btn primary" @click="emit('refresh')">立即刷新</button>
        <button class="btn" @click="emit('go', 'settings')">前往设置</button>
      </div>
    </div>

    <!-- 所有额度池同时可见 -->
    <div v-else class="column overview-column">
      <section v-for="pool in pools" :key="pool.snapshot.pool_id" class="pool">
        <div class="pool-head">
          <span class="pool-name">{{ pool.snapshot.pool_label }}</span>
          <span class="pool-meta">
            <template v-if="pool.snapshot.plan_type">{{ pool.snapshot.plan_type }} · </template>{{ sourceShort(pool) }}
            <template v-if="pool.data_status !== 'live'"> · <span class="pool-state" :class="sourceTone(pool)">{{ pool.data_status_text }}</span></template>
          </span>
        </div>

        <!-- 官方重置公告提醒 -->
        <div v-if="pool.intel_alert" class="notice slim intel-alert">
          <div class="body">
            <div class="notice-title">检测到 {{ platformLabel(pool.snapshot.platform) }} 重置相关公告（{{ fmtShortDateTime(pool.intel_alert.posted_at) }} 发布）</div>
            <div class="notice-text">{{ pool.intel_alert.title }}。{{ pool.intel_alert.summary }}</div>
            <div class="notice-text">
              正常重置时间：<b>{{ alertWindow(pool)?.window.resets_at ? fmtDateTime(alertWindow(pool)!.window.resets_at) : '未知' }}</b>
              <template v-if="alertWindow(pool)?.eval?.temp_boost"> · <b>已启用临时加速消耗策略</b>（应急储备 {{ alertWindow(pool)!.eval!.reserve_percent }}% 仍保留）</template>
              · 请核实公告是否覆盖当前账户，不要因此把额度耗尽。
            </div>
            <div class="notice-actions">
              <button class="btn sm" @click="emit('go', 'intel')">查看情报</button>
              <button class="btn sm" @click="emit('go', 'settings')">调整策略</button>
            </div>
          </div>
        </div>

        <div class="windows">
          <button
            v-for="wv in pool.windows"
            :key="wv.window.kind"
            type="button"
            class="window"
            :title="`查看 ${wv.window.label} 详情`"
            @click="emit('detail', { poolId: pool.snapshot.pool_id, windowKind: wv.window.kind })"
          >
            <span class="w-head">
              <span class="w-label">{{ wv.window.label }}</span>
              <Icon name="arrow-right" :size="15" class="w-arrow" />
            </span>

            <span class="w-num">{{ pctNumber(wv) }}<span class="w-unit">%</span></span>

            <ProgressBar
              :remaining="wv.window.remaining_percent"
              :plan="barPlan(wv)"
              :reserve="0"
              :tone="barTone(wv)"
              plan-label
            />

            <span class="w-meta">
              <template v-if="wv.eval && wv.eval.window_ended">
                <span class="status muted">周期已结束 · 等待新数据</span>
              </template>
              <template v-else-if="wv.eval">
                <span class="status" :class="statusTone(wv.eval.status)" :title="statusHint(wv.eval.status)">
                  <i class="dot" :class="statusTone(wv.eval.status)"></i>{{ statusLabel(wv.eval.status) }}
                </span>
                <span class="fact">{{ deviationText(wv) }}</span>
                <span class="vsep"></span>
                <span class="fact">{{ resetText(wv) }}</span>
                <span v-if="wv.window.resets_at" class="fact reset-at">北京时间 {{ fmtBeijingShort(wv.window.resets_at) }}</span>
                <span v-if="wv.eval.temp_boost" class="fact boost">临时加速中</span>
              </template>
              <template v-else>
                <span class="status muted">缺少重置时间</span>
              </template>
            </span>
          </button>
        </div>
      </section>
    </div>
  </div>
</template>

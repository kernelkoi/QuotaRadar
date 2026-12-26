<script setup lang="ts">
import { computed } from 'vue';
import type { Dashboard, IntelReadPayload } from '../types';
import ProgressBar from '../components/ProgressBar.vue';
import Icon from '../components/Icon.vue';
import IntelAlert from '../components/IntelAlert.vue';
import ClashPoolCard from '../components/ClashPoolCard.vue';
import { fmtBeijingShort, statusLabel, statusHint } from '../format';
import { barPlan, barTone, deviationText, pctNumber, ratioPctText, ratioTooltip, resetText, sourceShort, sourceTone, statusTone } from '../present';
import type { PoolView } from '../types';
import { calculateClashBudget } from '../clashBudget';

const props = defineProps<{ dashboard: Dashboard; now: number }>();
const emit = defineEmits<{
  (e: 'refresh'): void;
  (e: 'go', tab: string): void;
  (e: 'detail', target: { poolId: string; windowKind: string }): void;
  (e: 'read', payload: IntelReadPayload): void;
}>();

const pools = computed(() => props.dashboard.pools);
const hasErrors = computed(() => pools.value.some((p) => p.data_status === 'error_stale' || p.data_status === 'stale'));
/** 机场额度池按「本期 / 今日」双栏展示；需要套餐总量，其他平台或总量缺失时走通用卡片 */
function hasClashBudget(pool: PoolView) {
  return pool.snapshot.platform === 'clash' && calculateClashBudget(pool, props.now) !== null;
}
</script>

<template>
  <div>
    <!-- 采集异常提示 -->
    <div v-if="hasErrors" class="notice error slim overview-error-notice">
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
            <template v-if="pool.snapshot.platform === 'clash'"> · 更新 {{ fmtBeijingShort(pool.snapshot.captured_at) }}</template>
            <template v-if="pool.data_status !== 'live'"> · <span class="pool-state" :class="sourceTone(pool)">{{ pool.data_status_text }}</span></template>
          </span>
        </div>

        <!-- 官方重置公告提醒 -->
        <IntelAlert :pool="pool" @go="(t) => emit('go', t)" @read="(p) => emit('read', p)" />

        <div class="windows">
          <!-- 机场套餐：本期流量 / 今日流量双栏（固定每日预算） -->
          <ClashPoolCard v-if="hasClashBudget(pool)" :pool="pool" :now="now" @detail="(t) => emit('detail', t)" />

          <template v-else>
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

              <span class="w-num-row">
                <!-- 机场池只有在这里（套餐总量缺失、无法计算预算）才走通用卡片，仍保留用量摘要 -->
                <span class="w-num">{{ pctNumber(wv) }}<span class="w-unit">%</span><span v-if="pool.snapshot.platform === 'clash' && pool.snapshot.account_hint" class="w-sub">{{ pool.snapshot.account_hint }}</span></span>
                <!-- 5 小时卡片内展示与周额度的换算估算（仅真实采集且样本足够时；悬停看采样依据与周期波动） -->
                <span
                  v-if="wv.window.kind === 'short' && pool.ratio_estimate"
                  class="w-ratio"
                  :title="ratioTooltip(pool.ratio_estimate)"
                >
                  <span class="w-ratio-label">1 个完整 5 小时额度</span>
                  <span class="w-ratio-val">≈ {{ ratioPctText(pool.ratio_estimate) }} 周额度</span>
                </span>
              </span>

              <ProgressBar
                :remaining="wv.window.remaining_percent"
                :plan="barPlan(wv)"
                :tone="barTone(wv)"
                plan-label
              />

              <span class="w-meta">
                <template v-if="wv.eval && wv.eval.window_ended">
                  <span class="status muted">周期已结束 · 等待新数据</span>
                </template>
                <template v-else-if="wv.eval">
                  <span class="status" :class="statusTone(wv.eval.status)" :title="statusHint(wv.eval.status, wv.eval)">
                    <i class="dot" :class="statusTone(wv.eval.status)"></i>{{ statusLabel(wv.eval.status) }}
                  </span>
                  <span class="fact">{{ deviationText(wv) }}</span>
                  <span class="vsep"></span>
                  <span class="fact">{{ resetText(wv, now) }}</span>
                  <span v-if="wv.window.resets_at" class="fact reset-at">北京时间 {{ fmtBeijingShort(wv.window.resets_at) }}</span>
                  <span v-if="wv.eval.temp_boost" class="fact boost">临时加速中</span>
                </template>
                <template v-else>
                  <span class="status muted">{{ wv.window.resets_at ? resetText(wv, now) : '缺少重置时间' }}</span>
                </template>
              </span>
            </button>
          </template>
        </div>
      </section>
    </div>
  </div>
</template>

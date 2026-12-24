<script setup lang="ts">
import { computed } from 'vue';
import type { Dashboard, IntelReadPayload } from '../types';
import ProgressBar from '../components/ProgressBar.vue';
import Icon from '../components/Icon.vue';
import IntelAlert from '../components/IntelAlert.vue';
import { fmtBeijingShort, statusLabel, statusHint } from '../format';
import { barPlan, barTone, clashDailyAvg, clashDailyTooltip, clashIdealDelta, clashIdealTooltip, clashPerDayParts, clashTodayDelta, clashTodayLabel, clashUsedLabel, deviationText, pctNumber, ratioPctText, ratioTooltip, resetText, sourceShort, sourceTone, statusTone } from '../present';
import type { PoolView } from '../types';

const props = defineProps<{ dashboard: Dashboard; now: number }>();
const emit = defineEmits<{
  (e: 'refresh'): void;
  (e: 'go', tab: string): void;
  (e: 'detail', target: { poolId: string; windowKind: string }): void;
  (e: 'read', payload: IntelReadPayload): void;
}>();

const pools = computed(() => props.dashboard.pools);
const hasErrors = computed(() => pools.value.some((p) => p.data_status === 'error_stale' || p.data_status === 'stale'));
/** 机场额度池的当天平均可用额度与已用占比（其他平台返回 null） */
function clashOf(pool: PoolView) {
  return clashDailyAvg(pool, props.now);
}
/** 机场额度池的累计差额：理想累计已用 − 实际已用（正数表示还可以多用） */
function clashIdealOf(pool: PoolView) {
  return clashIdealDelta(pool, props.now);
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
              <!-- 机场套餐：累计口径的理想使用差额（理想已用 − 实际已用） -->
              <span
                v-else-if="clashIdealOf(pool)"
                class="w-ratio"
                :title="clashIdealTooltip(clashIdealOf(pool)!)"
              >
                <span class="w-ratio-label">较理想累计</span>
                <span class="w-ratio-val" :class="`tone-${clashIdealOf(pool)!.tone}`">{{ clashIdealOf(pool)!.text }}</span>
              </span>
            </span>

            <!-- 机场套餐：进度条按已用额度占套餐总额填充，并标注已用流量 -->
            <template v-if="pool.snapshot.platform === 'clash' && clashOf(pool)">
              <ProgressBar
                :remaining="clashOf(pool)!.usedPct"
                :plan="null"
                tone="muted"
                :label="clashUsedLabel(clashOf(pool)!)"
              />
              <span class="w-used">{{ clashUsedLabel(clashOf(pool)!) }}</span>
            </template>
            <ProgressBar
              v-else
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

          <!-- 机场套餐：右侧列展示当天平均可用额度（剩余 ÷ 剩余天数）与已用占比 -->
          <div
            v-if="pool.snapshot.platform === 'clash' && clashOf(pool)"
            class="window clash-stat"
            :title="clashDailyTooltip(clashOf(pool)!)"
          >
            <span class="w-head">
              <span class="w-label">当天平均可用</span>
            </span>
            <span class="w-num-row">
              <span class="w-num">
                {{ clashPerDayParts(clashOf(pool)!).value }}<span class="w-unit">{{ clashPerDayParts(clashOf(pool)!).unit }}</span>
              </span>
            </span>
            <!-- 今日已用占当天平均可用：状态条按占比填充 -->
            <ProgressBar
              v-if="clashOf(pool)!.todayPct !== null"
              :remaining="clashOf(pool)!.todayPct!"
              :plan="null"
              tone="muted"
              :label="clashTodayLabel(clashOf(pool)!)"
            />
            <span class="w-meta">
              <template v-if="clashOf(pool)!.todayUsedBytes !== null">
                <span class="fact">{{ clashTodayLabel(clashOf(pool)!) }}</span>
                <span v-if="clashTodayDelta(clashOf(pool)!)" class="fact" :class="{ over: clashTodayDelta(clashOf(pool)!)!.over }">{{ clashTodayDelta(clashOf(pool)!)!.text }}</span>
              </template>
              <span v-else class="fact muted">今日已用 —（暂无今日明细）</span>
            </span>
          </div>
        </div>
      </section>
    </div>
  </div>
</template>

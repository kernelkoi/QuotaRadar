<script setup lang="ts">
import { computed } from 'vue';
import type { PoolView } from '../types';
import ProgressBar from './ProgressBar.vue';
import Icon from './Icon.vue';
import { calculateClashBudget, clashCardModel } from '../clashBudget';

/**
 * 总览的机场套餐卡片：左栏「本期流量」、右栏「今日流量」。
 * 两栏的行结构完全一致（标题 / 大数字 / 进度条 / 理想与差额 / 事实），保证纵向对齐；
 * 文案与取色统一由 clashBudget.clashCardModel 给出（固定每日预算），这里只做绑定。
 * 父组件在 calculateClashBudget 返回 null（总量缺失）时不挂载本组件，改走通用卡片。
 */
const props = defineProps<{ pool: PoolView; now: number }>();
const emit = defineEmits<{
  (e: 'detail', target: { poolId: string; windowKind: string }): void;
}>();

const model = computed(() => {
  const b = calculateClashBudget(props.pool, props.now);
  return b ? clashCardModel(b, props.now) : null;
});

const windowKind = computed(() => props.pool.windows[0]?.window.kind ?? '');
const detailTitle = computed(() => `查看${props.pool.windows[0]?.window.label ?? '套餐'}详情`);

/** 大数字右侧的「已用 xx%」按醒目元素展示（.w-pct + 状态色）；其余说明（暂无今日明细 / 理想预算未知 / 已用 —）保持小号灰字 */
function isPctSub(sub: string): boolean {
  return sub.startsWith('已用 ') && !sub.endsWith('—');
}
</script>

<template>
  <template v-if="model">
    <!-- 左栏：本期流量（点击进入额度详情） -->
    <button
      type="button"
      class="window clash-col"
      :title="detailTitle"
      :disabled="!windowKind"
      @click="emit('detail', { poolId: pool.snapshot.pool_id, windowKind })"
    >
      <span class="w-head">
        <span class="w-label">本期流量</span>
        <Icon name="arrow-right" :size="15" class="w-arrow" />
      </span>

      <span class="w-num-row">
        <span class="w-num" :class="model.cycle.sizeClass">
          {{ model.cycle.value }}<span class="w-unit">{{ model.cycle.unit }}</span><span v-if="isPctSub(model.cycle.sub)" class="w-pct" :class="model.cycle.deltaTone">{{ model.cycle.sub }}</span><span v-else class="w-sub">{{ model.cycle.sub }}</span>
        </span>
      </span>

      <!-- 进度条按已用占套餐总量填充，竖线标记为当前周期进度对应的理想位置 -->
      <ProgressBar
        :remaining="model.cycle.fill"
        :plan="model.cycle.plan"
        tone="muted"
        :class="model.cycle.barClass"
        :label="model.cycle.barLabel"
      />

      <span class="clash-row">
        <span class="cb-ideal mark" :title="model.cycle.idealTitle">理想 {{ model.cycle.idealText }}</span>
        <span class="vsep"></span>
        <span class="status" :class="model.cycle.deltaTone" :title="model.cycle.deltaTitle">
          <i class="dot"></i>{{ model.cycle.deltaText }}
        </span>
      </span>

      <span class="w-meta">
        <span v-if="model.cycle.exhausted" class="status bad" title="套餐真实剩余为 0；重置后才会恢复">
          <i class="dot"></i>套餐流量已用尽
        </span>
        <span v-else class="fact" title="套餐真实剩余 / 套餐总量（来自机场计费数据）">{{ model.cycle.remainingText }}</span>
        <template v-if="model.cycle.windowEnded">
          <span class="vsep"></span>
          <span class="status muted">周期已结束 · 等待新数据</span>
        </template>
        <template v-else>
          <span class="vsep"></span>
          <span class="fact">{{ model.cycle.resetText }}</span>
          <span v-if="model.cycle.resetAtText" class="fact reset-at">{{ model.cycle.resetAtText }}</span>
        </template>
      </span>
    </button>

    <!-- 右栏：今日流量（北京时间自然日，只展示、不可点击） -->
    <div class="window clash-col clash-stat">
      <span class="w-head">
        <span class="w-label">今日流量</span>
      </span>

      <span class="w-num-row">
        <span class="w-num" :class="model.today.sizeClass">
          {{ model.today.value }}<span class="w-unit">{{ model.today.unit }}</span><span v-if="isPctSub(model.today.sub)" class="w-pct" :class="model.today.deltaTone">{{ model.today.sub }}</span><span v-else class="w-sub">{{ model.today.sub }}</span>
        </span>
      </span>

      <!-- 进度条总长对应每日固定理想预算；超过预算时填充最多 100%，文字仍显示真实比例 -->
      <ProgressBar
        :remaining="model.today.fill"
        :plan="null"
        tone="muted"
        :class="model.today.barClass"
        :label="model.today.barLabel"
      />

      <span class="clash-row">
        <span class="cb-ideal" :title="model.today.idealTitle">理想 {{ model.today.idealText }}</span>
        <span class="vsep"></span>
        <span class="status" :class="model.today.deltaTone" :title="model.today.deltaTitle">
          <i class="dot"></i>{{ model.today.deltaText }}
        </span>
      </span>

      <span class="w-meta">
        <template v-if="model.today.referenceText">
          <span class="fact muted" title="套餐已用尽，这里的预算余额只是参考值，实际可用以套餐剩余为准">{{ model.today.referenceText }}</span>
          <span class="vsep"></span>
        </template>
        <template v-else-if="model.today.lowWarning">
          <span class="fact warn" title="今日预算余额超过套餐真实剩余：预算只是规划参考，实际可用以套餐剩余为准">{{ model.today.lowWarning }}</span>
          <span class="vsep"></span>
        </template>
        <span class="fact" :title="model.today.midnightTitle">北京时间 00:00 重新统计</span>
        <span class="vsep"></span>
        <span class="fact">{{ model.today.midnightText }}</span>
      </span>
    </div>
  </template>
</template>

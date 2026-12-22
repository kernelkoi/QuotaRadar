<script setup lang="ts">
import { computed } from 'vue';

const props = defineProps<{
  remaining: number;
  plan: number | null;
  tone: 'ok' | 'warn' | 'bad' | 'muted' | 'info';
  planLabel?: boolean;
  /** 自定义无障碍文案；缺省按「实际剩余 X%」生成 */
  label?: string;
}>();
const width = computed(() => Math.max(0, Math.min(100, props.remaining)));
const planLeft = computed(() => (props.plan === null ? null : Math.max(0, Math.min(100, props.plan))));
// 计划标记上方的数值标签，横向夹紧避免超出边界
const chipLeft = computed(() => Math.max(8, Math.min(92, planLeft.value ?? 50)));
const planText = computed(() => (props.plan === null ? '' : `理想 ${Math.round(props.plan)}%`));
const ariaText = computed(
  () =>
    props.label ??
    (`实际剩余 ${props.remaining.toFixed(0)}%` +
      (props.plan === null ? '' : `，计划剩余 ${props.plan.toFixed(1)}%`))
);
</script>

<template>
  <div class="progress" role="img" :aria-label="ariaText">
    <div class="fill" :style="{ width: width + '%' }"></div>
    <div v-if="planLeft !== null" class="plan-marker" :style="{ left: `calc(${planLeft}% - 1px)` }"></div>
    <span v-if="planLabel && planLeft !== null" class="plan-chip" :style="{ left: chipLeft + '%' }">{{ planText }}</span>
  </div>
</template>

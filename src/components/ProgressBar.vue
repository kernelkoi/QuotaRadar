<script setup lang="ts">
import { computed } from 'vue';

const props = defineProps<{
  remaining: number;
  plan: number | null;
  reserve: number;
  tone: 'ok' | 'warn' | 'bad' | 'muted' | 'info';
  planLabel?: boolean;
}>();
const width = computed(() => Math.max(0, Math.min(100, props.remaining)));
const planLeft = computed(() => (props.plan === null ? null : Math.max(0, Math.min(100, props.plan))));
const reserveWidth = computed(() => Math.max(0, Math.min(100, props.reserve)));
// 计划标记上方的数值标签，横向夹紧避免超出边界
const chipLeft = computed(() => Math.max(8, Math.min(92, planLeft.value ?? 50)));
const planText = computed(() => (props.plan === null ? '' : `理想 ${Math.round(props.plan)}%`));
const label = computed(
  () =>
    `实际剩余 ${props.remaining.toFixed(0)}%` +
    (props.plan === null ? '' : `，计划剩余 ${props.plan.toFixed(1)}%`) +
    (props.reserve > 0 ? `，应急储备 ${props.reserve.toFixed(0)}%` : '')
);
</script>

<template>
  <div class="progress" role="img" :aria-label="label">
    <div class="fill" :style="{ width: width + '%' }"></div>
    <div v-if="reserveWidth > 0" class="reserve-zone" :style="{ width: reserveWidth + '%' }"></div>
    <div v-if="planLeft !== null" class="plan-marker" :style="{ left: `calc(${planLeft}% - 1px)` }"></div>
    <span v-if="planLabel && planLeft !== null" class="plan-chip" :style="{ left: chipLeft + '%' }">{{ planText }}</span>
  </div>
</template>

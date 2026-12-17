<script setup lang="ts">
import { computed } from 'vue';

const props = defineProps<{
  remaining: number;
  plan: number | null;
  reserve: number;
  tone: 'ok' | 'warn' | 'bad' | 'muted' | 'info';
}>();
const width = computed(() => Math.max(0, Math.min(100, props.remaining)));
const planLeft = computed(() => (props.plan === null ? null : Math.max(0, Math.min(100, props.plan))));
const reserveWidth = computed(() => Math.max(0, Math.min(100, props.reserve)));
</script>

<template>
  <div class="progress" role="img" :aria-label="`实际剩余 ${remaining.toFixed(0)}%`">
    <div class="fill" :class="tone" :style="{ width: width + '%' }"></div>
    <div v-if="reserveWidth > 0" class="reserve-zone" :style="{ width: reserveWidth + '%' }"></div>
    <div v-if="planLeft !== null" class="plan-marker" :style="{ left: `calc(${planLeft}% - 1px)` }"></div>
  </div>
</template>

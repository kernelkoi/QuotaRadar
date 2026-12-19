<script setup lang="ts">
// 总览卡片与额度详情页共用的「官方重置公告提醒」块
import { ref } from 'vue';
import { api } from '../api';
import { fmtDateTime, fmtShortDateTime, platformLabel } from '../format';
import type { IntelReadPayload, PoolView } from '../types';

const props = defineProps<{ pool: PoolView }>();
const emit = defineEmits<{ (e: 'go', tab: string): void; (e: 'read', payload: IntelReadPayload): void }>();
const dismissing = ref(false);

// 与情报页「标为已读」一致：已读后总览不再展示这条公告
async function dismiss() {
  const alert = props.pool.intel_alert;
  if (!alert || dismissing.value) return;
  dismissing.value = true;
  try {
    const unread = await api.markRead(alert.uid);
    emit('read', { uid: alert.uid, platform: null, unread });
  } catch {
    // 标记失败时保留提醒
  } finally {
    dismissing.value = false;
  }
}

// 公告提醒优先展示周额度（较长周期）的重置时间，缺失时退回第一个窗口
function alertWindow() {
  return props.pool.windows.find((w) => w.window.kind === 'weekly') ?? props.pool.windows[0];
}
</script>

<template>
  <div v-if="pool.intel_alert" class="notice slim intel-alert">
    <div class="body">
      <div class="notice-title">检测到 {{ platformLabel(pool.snapshot.platform) }} 重置相关公告（{{ fmtShortDateTime(pool.intel_alert.posted_at) }} 发布）</div>
      <div class="notice-text">{{ pool.intel_alert.title }}。{{ pool.intel_alert.summary }}</div>
      <div class="notice-text">
        正常重置时间：<b>{{ alertWindow()?.window.resets_at ? fmtDateTime(alertWindow()!.window.resets_at) : '未知' }}</b>
        <template v-if="alertWindow()?.eval?.temp_boost"> · <b>已启用临时加速消耗策略</b>（应急储备 {{ alertWindow()!.eval!.reserve_percent }}% 仍保留）</template>
        · 请核实公告是否覆盖当前账户，不要因此把额度耗尽。
      </div>
      <div class="notice-actions">
        <button class="btn sm" @click="emit('go', 'intel')">查看情报</button>
        <button class="btn sm" @click="emit('go', 'settings')">调整策略</button>
        <button class="btn sm" :disabled="dismissing" @click="dismiss">知道了</button>
      </div>
    </div>
  </div>
</template>

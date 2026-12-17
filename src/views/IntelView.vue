<script setup lang="ts">
import { computed, ref, watch } from 'vue';
import type { Dashboard, IntelItem } from '../types';
import { api } from '../api';
import { fmtDateTime, fmtShortDateTime, fmtRelative, intelEventLabel, intelCredibilityLabel, platformLabel, eventKindLabel, pad } from '../format';

const props = defineProps<{ dashboard: Dashboard; now: number }>();
const emit = defineEmits<{ (e: 'refresh'): void }>();

const filter = ref<'all' | 'codex' | 'agy'>('all');
const unreadOnly = ref(false);
const items = ref<IntelItem[]>([]);
const loading = ref(false);

async function load() {
  loading.value = true;
  try {
    items.value = await api.intel(filter.value === 'all' ? null : filter.value, unreadOnly.value);
  } finally {
    loading.value = false;
  }
}
watch([filter, unreadOnly, () => props.dashboard], load, { immediate: true });

const groups = computed(() => {
  const map = new Map<string, IntelItem[]>();
  for (const it of items.value) {
    const d = new Date(it.posted_at * 1000);
    const key = `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
    if (!map.has(key)) map.set(key, []);
    map.get(key)!.push(it);
  }
  return Array.from(map.entries()).map(([date, list]) => ({ date, list }));
});

const unreadShown = computed(() => items.value.filter((i) => !i.is_read).length);

function typePill(t: string): string {
  if (t === 'official_reset') return 'ok';
  if (t === 'banked_reset_grant' || t === 'official_reset_and_bank') return 'accent';
  return 'info';
}

async function openItem(it: IntelItem) {
  if (!it.is_read) {
    await api.markRead(it.uid);
  }
  await api.openExternal(it.url);
}

async function markRead(it: IntelItem, ev: Event) {
  ev.stopPropagation();
  await api.markRead(it.uid);
}

async function markAll() {
  await api.markRead(null);
}

function openLink(url: string) {
  api.openExternal(url);
}
</script>

<template>
  <div>
    <div class="card" style="padding: 12px 16px; margin-bottom: 14px">
      <div class="row wrap">
        <div class="seg">
          <button :class="{ on: filter === 'all' }" @click="filter = 'all'">全部平台</button>
          <button :class="{ on: filter === 'codex' }" @click="filter = 'codex'">Codex</button>
          <button :class="{ on: filter === 'agy' }" @click="filter = 'agy'">Antigravity</button>
        </div>
        <div class="seg">
          <button :class="{ on: !unreadOnly }" @click="unreadOnly = false">全部</button>
          <button :class="{ on: unreadOnly }" @click="unreadOnly = true">仅未读</button>
        </div>
        <span class="small muted">当前显示 {{ items.length }} 条<template v-if="unreadShown">，其中未读 {{ unreadShown }} 条</template></span>
        <div class="spacer"></div>
        <button class="btn" :disabled="unreadShown === 0" @click="markAll">全部标为已读</button>
        <button class="btn" @click="emit('refresh')">立即检查</button>
      </div>
    </div>

    <div class="note-box">
      <b>情报来源与可信度说明：</b>本页情报来自社区监测站 <a href="#" @click.prevent="openLink('https://tokenusage.dev/developers')">tokenusage.dev</a> 对官方账号公开帖的记录，属于<b>官方公告的第三方监测转述</b>，有明确原始帖子链接。
      它<b>不等于</b>官方已确认覆盖你的账户，也不是历史规律推测；请打开原帖核实适用条件与是否已完成。
      通知规则：首次同步的历史消息全部标为已读、不弹通知；之后每 5 分钟检查一次，只有新出现的情报才会提醒。
    </div>

    <div class="card">
      <div class="card-head">
        <div class="card-title">重置情报时间线</div>
        <span class="small muted">{{ loading ? '加载中…' : `共 ${items.length} 条` }}</span>
      </div>
      <div v-if="items.length === 0" class="muted small" style="padding: 12px 0">
        暂无符合条件的情报。若刚启动，请点击「立即检查」。
      </div>
      <template v-for="g in groups" :key="g.date">
        <div class="small muted" style="padding: 10px 0 2px; font-weight: 500">{{ g.date }}</div>
        <div class="timeline">
          <div v-for="it in g.list" :key="it.uid" class="timeline-item" :class="{ unread: !it.is_read }" @click="openItem(it)">
            <div class="tl-head">
              <span v-if="!it.is_read" class="unread-dot" style="margin-top: 0"></span>
              <span class="pill" :class="it.platform === 'codex' ? 'ok' : 'accent'">{{ platformLabel(it.platform) }}</span>
              <span class="pill" :class="typePill(it.event_type)">{{ intelEventLabel(it.event_type) }}</span>
              <span class="tl-title">{{ it.title }}</span>
            </div>
            <div class="tl-summary">{{ it.summary }}</div>
            <div class="tl-meta">
              <span>原始发布：{{ fmtDateTime(it.posted_at) }}（{{ fmtRelative(it.posted_at, now) }}）</span>
              <span>发现于：{{ fmtDateTime(it.discovered_at) }}</span>
              <span>来源：{{ it.source }}</span>
              <span>可信度：{{ intelCredibilityLabel(it.credibility) }}</span>
              <span>适用账户：公告未说明，请以原帖为准</span>
              <span class="spacer"></span>
              <a href="#" @click.prevent="openItem(it)">打开原始公告 ↗</a>
              <a v-if="!it.is_read" href="#" @click.prevent="markRead(it, $event)">标为已读</a>
            </div>
          </div>
        </div>
      </template>
    </div>

    <div class="card">
      <div class="card-head">
        <div class="card-title">历史重置记录（本机采集识别）</div>
        <span class="small muted">来自历史额度快照对比 · 异常恢复需二次采样确认</span>
      </div>
      <div v-if="dashboard.events.length === 0" class="muted small">暂无记录。正常重置、疑似提前重置、部分额度恢复、重置时间变化、账户切换与额度规则变化会记录在这里。</div>
      <div v-else class="timeline">
        <div v-for="e in dashboard.events" :key="e.id" class="timeline-item" style="cursor: default">
          <div class="tl-head">
            <span class="pill" :class="e.platform === 'codex' ? 'ok' : 'accent'">{{ platformLabel(e.platform) }}</span>
            <span class="pill" :class="e.kind === 'normal_reset' ? 'info' : e.kind === 'early_reset' ? 'warn' : 'bad'">{{ eventKindLabel(e.kind) }}</span>
            <span class="tl-title">{{ e.title }}</span>
            <span class="small muted" style="margin-left: auto">{{ fmtDateTime(e.detected_at) }}</span>
          </div>
          <div class="tl-summary">{{ e.detail }}</div>
        </div>
      </div>
    </div>

    <div class="card" style="font-size: 12px" v-if="dashboard.credits.length">
      <div class="card-head"><div class="card-title">数据署名</div></div>
      <div class="row wrap">
        <a v-for="c in dashboard.credits" :key="c.url" href="#" @click.prevent="openLink(c.url)">{{ c.label }} ↗</a>
      </div>
      <div class="faint small" style="margin-top: 6px">数据复用条件：转载或展示 tokenusage.dev 数据时保留署名链接。</div>
    </div>
  </div>
</template>

<script setup lang="ts">
import { computed, ref, watch } from 'vue';
import type { Dashboard, IntelItem, IntelReadPayload } from '../types';
import { api } from '../api';
import Icon from '../components/Icon.vue';
import { fmtDateTime, fmtRelative, intelEventLabel, intelCredibilityLabel, platformLabel, eventKindLabel, pad } from '../format';

const props = defineProps<{ dashboard: Dashboard; now: number }>();
// read：标记已读后回传标记范围与最新未读数，由 App 就地更新角标并清除总览提醒
const emit = defineEmits<{ (e: 'refresh'): void; (e: 'read', payload: IntelReadPayload): void }>();

const filter = ref<'all' | 'codex' | 'agy'>('all');
const unreadOnly = ref(false);
const noteOpen = ref(false);
const items = ref<IntelItem[]>([]);
const loading = ref(false);
let loadSeq = 0;

async function load() {
  const seq = ++loadSeq;
  loading.value = true;
  try {
    const res = await api.intel(filter.value === 'all' ? null : filter.value, unreadOnly.value);
    if (seq === loadSeq) items.value = res;
  } catch {
    // 加载失败时保留上一次列表
  } finally {
    if (seq === loadSeq) loading.value = false;
  }
}
// 后台每个情报周期会更新 last_intel_cycle_at，届时重新拉取；标记已读不再触发全量 dashboard 刷新，
// 所以这里只在这些真正改变列表的时机加载
watch([filter, unreadOnly, () => props.dashboard.runtime.last_intel_cycle_at], load, { immediate: true });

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

function typeTone(t: string): string {
  if (t === 'official_reset') return 'ok';
  if (t === 'banked_reset_grant' || t === 'official_reset_and_bank') return 'accent';
  return 'info';
}

/** 标记已读：用后端返回的未读数就地更新角标，并清除总览对应的公告提醒，再刷新列表 */
async function markRead(uid: string | null, platform: string | null = null) {
  try {
    const unread = await api.markRead(uid, platform);
    emit('read', { uid, platform, unread });
    await load();
  } catch {
    // 标记失败时保持页面状态
  }
}

async function openItem(it: IntelItem) {
  if (!it.is_read) await markRead(it.uid);
  try {
    await api.openExternal(it.url);
  } catch {
    // 打开浏览器失败时保持页面状态
  }
}

// 与当前平台筛选保持一致：筛选某平台时只标记该平台，全部平台时标记所有
function markAll() {
  markRead(null, filter.value === 'all' ? null : filter.value);
}

async function openLink(url: string) {
  try {
    await api.openExternal(url);
  } catch {
    // 忽略打开失败
  }
}
</script>

<template>
  <div class="intel-view">
    <div class="note-box">
      <button class="note-head" :aria-expanded="noteOpen" @click="noteOpen = !noteOpen">
        <span><b>情报来源与可信度说明</b>：来自 tokenusage.dev 对官方公开帖的第三方监测转述，不等于官方已覆盖你的账户</span>
        <span class="note-more">
          {{ noteOpen ? '收起' : '展开' }}
          <Icon name="chevron-down" :size="13" :stroke="2" :class="{ flip: noteOpen }" />
        </span>
      </button>
      <div v-if="noteOpen" class="note-body">
        本页情报来自社区监测站 <a href="#" @click.prevent="openLink('https://tokenusage.dev/developers')">tokenusage.dev</a> 对官方账号公开帖的记录，属于<b>官方公告的第三方监测转述</b>，有明确原始帖子链接。
        它<b>不等于</b>官方已确认覆盖你的账户，也不是历史规律推测；请打开原帖核实适用条件与是否已完成。
        适用账户：公告未说明，请以原帖为准。
        通知规则：首次同步的历史消息全部标为已读、不弹通知；之后每 {{ dashboard.settings.refresh_intel_minutes }} 分钟检查一次，只有新出现的情报才会提醒。
      </div>
    </div>

    <section class="section first">
      <div class="filter-bar">
        <div class="seg">
          <button :class="{ on: filter === 'all' }" :aria-pressed="filter === 'all'" @click="filter = 'all'">全部平台</button>
          <button :class="{ on: filter === 'codex' }" :aria-pressed="filter === 'codex'" @click="filter = 'codex'">Codex</button>
          <button :class="{ on: filter === 'agy' }" :aria-pressed="filter === 'agy'" @click="filter = 'agy'">Antigravity</button>
        </div>
        <div class="seg">
          <button :class="{ on: !unreadOnly }" :aria-pressed="!unreadOnly" @click="unreadOnly = false">全部</button>
          <button :class="{ on: unreadOnly }" :aria-pressed="unreadOnly" @click="unreadOnly = true">仅未读</button>
        </div>
        <span class="meta-text">当前显示 {{ items.length }} 条<template v-if="unreadShown">，其中未读 {{ unreadShown }} 条</template></span>
        <div class="spacer"></div>
        <button class="btn sm" :disabled="unreadShown === 0" @click="markAll">{{ filter === 'all' ? '全部标为已读' : `将 ${platformLabel(filter)} 标为已读` }}</button>
        <button class="btn sm" @click="emit('refresh')">立即刷新</button>
      </div>

      <div class="section-head timeline-head">
        <span class="section-title">重置情报时间线</span>
        <span class="section-meta">{{ loading ? '加载中…' : '' }}</span>
      </div>
      <div v-if="items.length === 0" class="empty-inline">暂无符合条件的情报。若刚启动，请点击「立即刷新」。</div>
      <template v-for="g in groups" :key="g.date">
        <div class="date-group">{{ g.date }}</div>
        <div class="timeline">
          <div
            v-for="it in g.list"
            :key="it.uid"
            class="timeline-item"
            :class="{ unread: !it.is_read }"
            role="button"
            tabindex="0"
            :aria-label="`打开公告：${it.title}`"
            @click="openItem(it)"
            @keydown.enter.self="openItem(it)"
            @keydown.space.prevent.self="openItem(it)"
          >
            <div class="tl-head">
              <span v-if="!it.is_read" class="unread-dot"></span>
              <span class="tag" :class="it.platform === 'codex' ? 'ok' : 'accent'">{{ platformLabel(it.platform) }}</span>
              <span class="tag" :class="typeTone(it.event_type)">{{ intelEventLabel(it.event_type) }}</span>
              <span class="tl-title">{{ it.title }}</span>
              <span class="tl-actions">
                <a href="#" @click.stop.prevent="openItem(it)" @keydown.stop>打开原始公告 ↗</a>
                <a v-if="!it.is_read" href="#" @click.prevent.stop="markRead(it.uid)" @keydown.stop>标为已读</a>
              </span>
            </div>
            <div class="tl-summary">{{ it.summary }}</div>
            <div class="tl-meta">
              <span>原始发布：{{ fmtDateTime(it.posted_at) }}（{{ fmtRelative(it.posted_at, now) }}）</span>
              <span>发现于：{{ fmtDateTime(it.discovered_at) }}</span>
              <span>来源：{{ it.source }}</span>
              <span>可信度：{{ intelCredibilityLabel(it.credibility) }}</span>
            </div>
          </div>
        </div>
      </template>
    </section>

    <section class="section">
      <div class="section-head">
        <span class="section-title">历史重置记录（本机采集识别）</span>
        <span class="section-meta">来自历史额度快照对比 · 异常恢复需二次采样确认</span>
      </div>
      <div v-if="dashboard.events.length === 0" class="empty-inline">暂无记录。正常重置、疑似提前重置、部分额度恢复、重置时间变化、账户切换与额度规则变化会记录在这里。</div>
      <div v-else class="timeline">
        <div v-for="e in dashboard.events" :key="e.id" class="timeline-item static">
          <div class="tl-head">
            <span class="tag" :class="e.platform === 'codex' ? 'ok' : 'accent'">{{ platformLabel(e.platform) }}</span>
            <span class="tag" :class="e.kind === 'normal_reset' ? 'info' : e.kind === 'early_reset' ? 'warn' : 'bad'">{{ eventKindLabel(e.kind) }}</span>
            <span class="tl-title">{{ e.title }}</span>
            <span class="tl-time">{{ fmtDateTime(e.detected_at) }}</span>
          </div>
          <div class="tl-summary">{{ e.detail }}</div>
        </div>
      </div>
    </section>

    <section v-if="dashboard.credits.length" class="section">
      <div class="section-head">
        <span class="section-title">数据署名</span>
      </div>
      <div class="credits-links">
        <a v-for="c in dashboard.credits" :key="c.url" href="#" @click.prevent="openLink(c.url)">{{ c.label }} ↗</a>
      </div>
      <div class="note-text">数据复用条件：转载或展示 tokenusage.dev 数据时保留署名链接。</div>
    </section>
  </div>
</template>

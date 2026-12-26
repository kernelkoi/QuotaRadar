<script setup lang="ts">
import { computed, onUnmounted, reactive, ref, watch } from 'vue';
import type { Dashboard, PlanConfig, Settings } from '../types';
import { api } from '../api';
import { toLocalInput, fromLocalInput, clamp, fmtShortDateTime } from '../format';
import { sourceShortOf, sourceToneOf } from '../present';
import type { Tone } from '../present';

type SettingsSection = 'collect' | 'plans' | 'notify';
const props = defineProps<{ dashboard: Dashboard; now: number; section: SettingsSection }>();
const emit = defineEmits<{ (e: 'refresh'): void; (e: 'update:section', section: SettingsSection): void }>();

watch(
  () => props.section,
  () => {
    const el = document.querySelector('.content');
    if (el) el.scrollTop = 0;
  }
);

function defaultPlan(): PlanConfig {
  return {
    mode: 'front_loaded',
    phases: [
      { key: 'early', label: '前期', days: 2, share_percent: 45 },
      { key: 'middle', label: '中期', days: 3, share_percent: 38 },
      { key: 'late', label: '后期', days: 2, share_percent: 17 },
    ],
    deviation_threshold_percent: 5,
    temp_boost: false,
  };
}

function clone<T>(v: T): T {
  return JSON.parse(JSON.stringify(v)) as T;
}

const local = reactive<Settings>(clone(props.dashboard.settings));
const toast = ref('');
let toastTimer: number | undefined;
// 自动保存：改动后短暂防抖即写入后端并立即生效，不再需要手动保存 / 放弃按钮。
// baseline 是最近一次与后端同步（或保存成功）后的规范化快照，用于避免程序性补默认策略触发保存，
// 以及外部设置更新覆盖用户正在编辑的内容。
let baseline = '';
// 原始表单快照：清空数字框等「规范化后与后端一致、但界面仍显示空值」的改动也要视为脏，触发保存流程回写规范化值
let rawBaseline = '';
let saveTimer: number | undefined;
let saving = false;
const AUTOSAVE_DELAY_MS = 350;

function snapshot(): string {
  return JSON.stringify(sanitizeForSave());
}
function rawSnapshot(): string {
  return JSON.stringify(local);
}
function isDirty(): boolean {
  return snapshot() !== baseline || rawSnapshot() !== rawBaseline;
}

function showToast(msg: string) {
  toast.value = msg;
  if (toastTimer) window.clearTimeout(toastTimer);
  toastTimer = window.setTimeout(() => (toast.value = ''), 2400);
}

interface EditingPlan {
  id: string;
  label: string;
  platform: string;
  source: string;
  tone: Tone;
}

const editingPlans = computed<EditingPlan[]>(() => {
  const list: EditingPlan[] = props.dashboard.pools.map((p) => ({
    id: p.snapshot.pool_id,
    label: p.snapshot.pool_label,
    platform: p.snapshot.platform,
    source: sourceShortOf(p.snapshot.source),
    tone: sourceToneOf(p.snapshot.source),
  }));
  // 手动 / 模拟模式下尚未采集的占位池，也允许提前配置策略
  if (local.agy_mode === 'manual' && !list.some((x) => x.id === 'agy:default')) {
    list.push({ id: 'agy:default', label: 'Antigravity', platform: 'agy', source: '手动输入（尚未填写数据）', tone: 'info' });
  }
  if (local.agy_mode === 'mock' && !list.some((x) => x.id === 'agy:mock')) {
    list.push({ id: 'agy:mock', label: 'Antigravity', platform: 'agy', source: '模拟数据', tone: 'warn' });
  }
  return list;
});

/** 当前设置页会渲染的全部额度池 id（含占位池） */
function editingIds(): string[] {
  return editingPlans.value.map((p) => p.id);
}

/** 为尚无策略的额度池补默认：已采集的池沿用其当前策略，其余用默认模板 */
function ensurePlans(ids: string[]) {
  for (const id of ids) {
    if (local.plans[id]) continue;
    const pool = props.dashboard.pools.find((p) => p.snapshot.pool_id === id);
    local.plans[id] = pool ? clone(pool.windows[0]?.plan ?? defaultPlan()) : defaultPlan();
  }
}

/** 把规范化后的值写回表单（不请求后端） */
function applyLocal(s: Settings) {
  Object.assign(local, clone(s));
  ensurePlans(editingIds());
  baseline = snapshot();
  rawBaseline = rawSnapshot();
}

/** 用后端返回的设置重置表单（首次加载、外部更新、保存失败后对齐） */
function syncFrom(s: Settings) {
  applyLocal(s);
}

// 首次与外部更新时同步；有尚未落库的本地修改时不覆盖
watch(
  () => props.dashboard.settings,
  (s) => {
    if (!isDirty()) syncFrom(s);
  },
  { immediate: true, deep: true }
);

// 为新出现的额度池（含切到手动 / 模拟后的占位池）补默认策略。这是自动预置而非用户修改：
// 原本干净的表单保持干净，原本有改动的继续保留改动
watch(
  editingIds,
  (ids) => {
    if (!ids.some((id) => !local.plans[id])) return;
    const wasDirty = isDirty();
    ensurePlans(ids);
    if (!wasDirty) {
      baseline = snapshot();
      rawBaseline = rawSnapshot();
    }
  },
  { immediate: true }
);

/** 纯读取：缺失的策略已由上方 watch 在渲染前补齐，这里不在渲染过程中写响应式状态 */
function planOf(id: string): PlanConfig {
  return local.plans[id];
}

function shareSum(plan: PlanConfig): number {
  return plan.phases.reduce((a, b) => a + (Number(b.share_percent) || 0), 0);
}

function daySum(plan: PlanConfig): number {
  return plan.phases.reduce((a, b) => a + (Number(b.days) || 0), 0);
}

function numOrNull(v: unknown): number | null {
  if (v === '' || v === null || v === undefined) return null;
  const n = Number(v);
  return Number.isFinite(n) ? n : null;
}

function sanitizeForSave(): Settings {
  const s = clone(local);
  s.refresh_provider_minutes = clamp(Math.round(Number(s.refresh_provider_minutes) || 5), 1, 240);
  s.refresh_intel_minutes = clamp(Math.round(Number(s.refresh_intel_minutes) || 5), 5, 240);
  s.traffic_retention_days = clamp(Math.round(Number(s.traffic_retention_days) || 30), 1, 365);
  s.clash_config_dir = String(s.clash_config_dir ?? '').trim();
  s.agy_manual.short_remaining_percent = numOrNull(s.agy_manual.short_remaining_percent);
  s.agy_manual.weekly_remaining_percent = numOrNull(s.agy_manual.weekly_remaining_percent);
  s.agy_manual.short_window_minutes = clamp(Math.round(numOrNull(s.agy_manual.short_window_minutes) ?? 300), 1, 43200);
  s.agy_manual.weekly_window_minutes = clamp(Math.round(numOrNull(s.agy_manual.weekly_window_minutes) ?? 10080), 1, 43200);
  s.agy_manual.short_resets_at = numOrNull(s.agy_manual.short_resets_at);
  s.agy_manual.weekly_resets_at = numOrNull(s.agy_manual.weekly_resets_at);
  if (s.agy_manual.short_remaining_percent !== null) s.agy_manual.short_remaining_percent = clamp(s.agy_manual.short_remaining_percent, 0, 100);
  if (s.agy_manual.weekly_remaining_percent !== null) s.agy_manual.weekly_remaining_percent = clamp(s.agy_manual.weekly_remaining_percent, 0, 100);
  for (const plan of Object.values(s.plans)) {
    plan.mode = plan.mode === 'uniform' ? 'uniform' : 'front_loaded';
    for (const ph of plan.phases) {
      ph.days = clamp(Number(ph.days) || 1, 0.1, 60);
      ph.share_percent = clamp(Number(ph.share_percent) || 0, 0, 100);
    }
    plan.deviation_threshold_percent = clamp(Number(plan.deviation_threshold_percent) || 0, 0, 50);
  }
  return s;
}

function scheduleSave(delay = AUTOSAVE_DELAY_MS) {
  if (saveTimer) window.clearTimeout(saveTimer);
  saveTimer = window.setTimeout(() => {
    saveTimer = undefined;
    void save();
  }, delay);
}

// 用户改动 local 后自动保存；程序性同步（syncFrom / 补默认策略）会同时刷新 baseline，不会触发保存
watch(
  local,
  () => {
    if (!isDirty()) return;
    scheduleSave();
  },
  { deep: true }
);

async function save() {
  if (saving) return; // 保存期间的新改动由本次完成后的检查补存
  const snap = snapshot();
  const raw = rawSnapshot();
  if (snap === baseline) {
    // 规范化后与后端一致（例如清空数字框被回退为默认值）：不请求后端，只把规范化结果写回表单
    if (raw !== rawBaseline) applyLocal(sanitizeForSave());
    return;
  }
  saving = true;
  try {
    const cleaned = sanitizeForSave();
    await api.saveSettings(cleaned);
    baseline = snap;
    rawBaseline = raw;
    // 表单里有被规范化的原始值（超范围数字、空值回退等）且期间没有新改动时，回写为实际保存的值
    if (rawSnapshot() === raw && JSON.stringify(cleaned) !== raw) applyLocal(cleaned);
  } catch (e) {
    showToast('保存失败：' + String(e));
    // 与后端实际状态对齐（例如开机自启登记失败时开关回退）
    try {
      syncFrom(await api.settings());
    } catch {
      /* 二次读取失败时保留当前表单，等待下次改动重试 */
    }
  } finally {
    saving = false;
    if (isDirty()) scheduleSave(0);
  }
}

onUnmounted(() => {
  if (toastTimer) window.clearTimeout(toastTimer);
  if (saveTimer) {
    window.clearTimeout(saveTimer);
    saveTimer = undefined;
  }
  // 离开设置页时把尚未落库的改动立即写入
  if (isDirty()) void save();
});

// 主题由右上角按钮即时切换（set_theme 独立保存）。后端保存整份设置时会保留已存储的主题，
// 表单里的 theme 只是原样带回去的副本，不需要跟随同步。

function fillAgyNow(kind: 'short' | 'weekly') {
  // 便捷：把重置时间设为当前时间 + 一个周期
  const mins = kind === 'short' ? numOrNull(local.agy_manual.short_window_minutes) ?? 300 : numOrNull(local.agy_manual.weekly_window_minutes) ?? 10080;
  const t = props.now + mins * 60;
  if (kind === 'short') local.agy_manual.short_resets_at = t;
  else local.agy_manual.weekly_resets_at = t;
}

function togglePoolBoost(id: string) {
  const plan = planOf(id);
  plan.temp_boost = !plan.temp_boost;
}

function providerLabel(p: string) {
  if (p === 'codex') return 'Codex';
  if (p === 'agy') return 'Antigravity';
  if (p === 'clash') return '机场额度';
  return p;
}
function providerStateText(s: string) {
  return s === 'ok' ? '正常' : s === 'error' ? '采集失败' : s === 'disabled' ? '已关闭' : s === 'unconfigured' ? '未配置' : s === 'idle' ? '等待采集' : s;
}
function providerDot(s: string) {
  return s === 'ok' ? 'ok' : s === 'error' ? 'err' : s === 'disabled' ? '' : 'warn';
}
</script>

<template>
  <div class="settings-view">
    <nav class="settings-section-tabs" aria-label="设置分组">
      <button class="settings-section-tab" :class="{ active: section === 'collect' }" :aria-current="section === 'collect' ? 'page' : undefined" @click="emit('update:section', 'collect')">数据采集</button>
      <button class="settings-section-tab" :class="{ active: section === 'plans' }" :aria-current="section === 'plans' ? 'page' : undefined" @click="emit('update:section', 'plans')">额度策略</button>
      <button class="settings-section-tab" :class="{ active: section === 'notify' }" :aria-current="section === 'notify' ? 'page' : undefined" @click="emit('update:section', 'notify')">通知</button>
    </nav>

      <div class="settings-body">
        <p class="note-text auto-save-hint">更改会立即生效并自动保存</p>
        <template v-if="section === 'collect'">
          <!-- 数据采集 -->
          <section class="settings-section first">
            <div class="section-head">
              <span class="section-title">数据采集</span>
              <button class="btn sm" @click="emit('refresh')">立即刷新</button>
            </div>
            <div class="setting-row">
              <div>
                <div class="row-label">启用 OpenAI GPT / Codex 真实采集</div>
                <div class="row-desc">通过官方 <code>codex app-server</code> 的只读接口 <code>account/rateLimits/read</code> 读取；不读取凭证、不发推理请求、不兑换重置卡。</div>
              </div>
              <button class="switch" :class="{ on: local.codex_enabled }" role="switch" :aria-checked="local.codex_enabled" aria-label="启用 OpenAI GPT / Codex 真实采集" @click="local.codex_enabled = !local.codex_enabled"></button>
            </div>
            <div class="setting-row">
              <div>
                <div class="row-label">额度采集间隔</div>
                <div class="row-desc">日常监控默认 5 分钟；检测到异常恢复时会 15 秒后二次采样确认。</div>
              </div>
              <div class="inline-control">
                <input class="input num" type="number" min="1" max="240" aria-label="额度采集间隔（分钟）" v-model.number="local.refresh_provider_minutes" />
                <span class="unit">分钟</span>
              </div>
            </div>
            <div class="setting-row">
              <div>
                <div class="row-label">开机自动启动</div>
                <div class="row-desc">登录 Windows 后在后台启动 QuotaRadar 并驻留系统托盘（不弹出窗口）。额度只在程序运行时采集，开启后历史曲线不会因为忘记打开程序而出现空档。</div>
              </div>
              <button class="switch" :class="{ on: local.autostart }" role="switch" :aria-checked="local.autostart" aria-label="开机自动启动" @click="local.autostart = !local.autostart"></button>
            </div>
            <div v-for="rt in dashboard.runtime.providers" :key="rt.platform" class="provider-status">
              <span class="dot" :class="providerDot(rt.state)"></span>
              <span>
                {{ providerLabel(rt.platform) }} 状态：{{ providerStateText(rt.state) }}<template v-if="rt.last_success_at"> · 最近成功 {{ fmtShortDateTime(rt.last_success_at) }}</template><template v-if="rt.message"> · {{ rt.message }}</template>
                <template v-if="rt.next_retry_at"> · 连续失败，{{ fmtShortDateTime(rt.next_retry_at) }} 起自动重试（立即刷新不受限制）</template>
              </span>
            </div>
          </section>

          <!-- Antigravity -->
          <section class="settings-section">
            <div class="section-head">
              <span class="section-title">Antigravity（AGY）数据来源</span>
            </div>
            <div class="choice-grid">
              <button class="choice" :class="{ on: local.agy_mode === 'cli' }" :aria-pressed="local.agy_mode === 'cli'" @click="local.agy_mode = 'cli'">
                <span class="choice-title">官方 CLI 采集（推荐）</span>
                <span class="choice-desc">调用已登录的 agy 只读命令 usage --json，界面标记“真实采集”</span>
              </button>
              <button class="choice" :class="{ on: local.agy_mode === 'manual' }" :aria-pressed="local.agy_mode === 'manual'" @click="local.agy_mode = 'manual'">
                <span class="choice-title">手动输入</span>
                <span class="choice-desc">自行填写剩余额度，界面会标记“手动输入”</span>
              </button>
              <button class="choice" :class="{ on: local.agy_mode === 'mock' }" :aria-pressed="local.agy_mode === 'mock'" @click="local.agy_mode = 'mock'">
                <span class="choice-title">模拟数据</span>
                <span class="choice-desc">仅用于体验规划流程，会明确标记“模拟数据”</span>
              </button>
              <button class="choice" :class="{ on: local.agy_mode === 'off' }" :aria-pressed="local.agy_mode === 'off'" @click="local.agy_mode = 'off'">
                <span class="choice-title">关闭</span>
                <span class="choice-desc">不显示 Antigravity 卡片</span>
              </button>
            </div>
            <div class="note-inline">
              出于安全考虑，QuotaRadar 不读取 Antigravity 的本地登录凭证 / keyring，也不调用其内部接口。官方 CLI 采集只调用 agy 自带的只读 <code>usage --json</code> 命令（需 agy ≥ 1.5.22 并已登录）。
            </div>
            <div v-if="local.agy_mode === 'cli'" class="note-text note-gap">
              自动查找 PATH 中的 <code>agy</code> 或 <code>%LOCALAPPDATA%\magpie-agy-cli\agy.exe</code>（可用环境变量 <code>ANTIGRAVITY_CLI_PATH</code> 指定）。返回的每个模型组（Gemini Models、Claude and GPT models）作为独立额度池，各自包含 5 小时与周额度；满额窗口可能没有重置时间。
            </div>

            <template v-if="local.agy_mode === 'manual'">
              <div class="setting-block">
                <div class="block-title">短周期（默认 5 小时）</div>
                <div class="field-grid">
                  <label class="field">
                    <span>剩余额度 (%)</span>
                    <input class="input num" type="number" min="0" max="100" placeholder="如 70" aria-label="短周期剩余额度（%）" v-model.number="local.agy_manual.short_remaining_percent" />
                  </label>
                  <label class="field">
                    <span>窗口时长（分钟）</span>
                    <input class="input num" type="number" min="1" max="43200" aria-label="短周期窗口时长（分钟）" v-model.number="local.agy_manual.short_window_minutes" />
                  </label>
                  <label class="field grow">
                    <span>重置时间</span>
                    <input class="input" type="datetime-local" aria-label="短周期重置时间" :value="toLocalInput(local.agy_manual.short_resets_at)" @input="local.agy_manual.short_resets_at = fromLocalInput(($event.target as HTMLInputElement).value)" />
                  </label>
                  <button class="btn sm field-btn" @click="fillAgyNow('short')">设为现在 + 1 周期</button>
                </div>
              </div>
              <div class="setting-block">
                <div class="block-title">周额度（默认 7 天）</div>
                <div class="field-grid">
                  <label class="field">
                    <span>剩余额度 (%)</span>
                    <input class="input num" type="number" min="0" max="100" placeholder="如 40" aria-label="周额度剩余（%）" v-model.number="local.agy_manual.weekly_remaining_percent" />
                  </label>
                  <label class="field">
                    <span>窗口时长（分钟）</span>
                    <input class="input num" type="number" min="1" max="43200" aria-label="周额度窗口时长（分钟）" v-model.number="local.agy_manual.weekly_window_minutes" />
                  </label>
                  <label class="field grow">
                    <span>重置时间</span>
                    <input class="input" type="datetime-local" aria-label="周额度重置时间" :value="toLocalInput(local.agy_manual.weekly_resets_at)" @input="local.agy_manual.weekly_resets_at = fromLocalInput(($event.target as HTMLInputElement).value)" />
                  </label>
                  <button class="btn sm field-btn" @click="fillAgyNow('weekly')">设为现在 + 1 周期</button>
                </div>
              </div>
              <div class="note-text">更改后立即按手动数据计算计划；若重置时间已过，卡片会标记“手动数据已过期”而不是当作额度耗尽。</div>
            </template>
            <div v-else-if="local.agy_mode === 'mock'" class="note-text note-gap">
              模拟数据随真实时间推进（短周期 5 小时 / 周额度 7 天），卡片与规划页均会显示“模拟数据”标记。
            </div>
          </section>

          <!-- 情报源 -->
          <section class="settings-section">
            <div class="section-head">
              <span class="section-title">重置情报数据源</span>
            </div>
            <div class="setting-row">
              <div>
                <div class="row-label">tokenusage.dev 公开 JSON API</div>
                <div class="row-desc">官方账号重置公告的第三方监测记录（Codex / Antigravity）。只读、无需密钥；展示时保留来源署名链接。</div>
              </div>
              <button class="switch" :class="{ on: local.tokenusage_enabled }" role="switch" :aria-checked="local.tokenusage_enabled" aria-label="启用 tokenusage.dev 情报源" @click="local.tokenusage_enabled = !local.tokenusage_enabled"></button>
            </div>
            <div class="setting-row">
              <div>
                <div class="row-label">情报检查间隔</div>
                <div class="row-desc">默认 5 分钟；低于 5 分钟会按 5 分钟处理，以遵守数据源访问频率限制。</div>
              </div>
              <div class="inline-control">
                <input class="input num" type="number" min="5" max="240" aria-label="情报检查间隔（分钟）" v-model.number="local.refresh_intel_minutes" />
                <span class="unit">分钟</span>
              </div>
            </div>
            <div class="provider-status">
              <span class="dot" :class="dashboard.runtime.intel_error ? 'err' : dashboard.runtime.intel_last_success_at ? 'ok' : ''"></span>
              <span>
                最近检查：{{ fmtShortDateTime(dashboard.runtime.intel_last_poll_at) }}
                <template v-if="dashboard.runtime.intel_error"> · <span class="bad-text">{{ dashboard.runtime.intel_error }}</span></template>
              </span>
            </div>
          </section>

          <!-- 机场额度与 7897 流量 -->
          <section class="settings-section">
            <div class="section-head">
              <span class="section-title">机场额度与 7897 流量</span>
            </div>
            <div class="setting-row">
              <div>
                <div class="row-label">机场订阅额度</div>
                <div class="row-desc">优先直连机场面板只读接口获取已用 / 总额 / 到期（凭据仅在内存中使用）；失败时回退只读解析 Clash Verge 的 profiles.yaml。</div>
              </div>
              <button class="switch" :class="{ on: local.clash_quota_enabled }" role="switch" :aria-checked="local.clash_quota_enabled" aria-label="启用机场订阅额度采集" @click="local.clash_quota_enabled = !local.clash_quota_enabled"></button>
            </div>
            <div class="setting-row">
              <div>
                <div class="row-label">Clash 配置目录</div>
                <div class="row-desc">留空自动使用 %APPDATA%\io.github.clash-verge-rev.clash-verge-rev。</div>
              </div>
              <div class="inline-control">
                <input class="input" type="text" aria-label="Clash 配置目录" placeholder="自动探测" v-model="local.clash_config_dir" />
              </div>
            </div>
            <div class="setting-row">
              <div>
                <div class="row-label">本机代理流量监控</div>
                <div class="row-desc">只读访问本机 mihomo external-controller，记录经过代理的流量与域名归属（含直连）；Clash 不可用时回退读取系统物理网卡总收发（含非代理流量）。不会修改任何代理配置。</div>
              </div>
              <button class="switch" :class="{ on: local.traffic_enabled }" role="switch" :aria-checked="local.traffic_enabled" aria-label="启用本机代理流量监控" @click="local.traffic_enabled = !local.traffic_enabled"></button>
            </div>
            <div class="setting-row">
              <div>
                <div class="row-label">流量历史保留</div>
                <div class="row-desc">超期自动清理，数据仅保留在本机。</div>
              </div>
              <div class="inline-control">
                <input class="input num" type="number" min="1" max="365" aria-label="流量历史保留天数" v-model.number="local.traffic_retention_days" />
                <span class="unit">天</span>
              </div>
            </div>
          </section>
        </template>

        <template v-else-if="section === 'plans'">
          <!-- 额度分配策略 -->
          <section class="settings-section first">
            <div class="section-head">
              <span class="section-title">各平台 / 额度池消耗策略</span>
              <span class="section-meta">默认：前期 45% / 中期 38% / 后期 17%</span>
            </div>
            <div v-if="editingPlans.length === 0" class="note-text">
              暂无可编辑的额度池。新额度池默认使用：前期 2 天 45%、中期 3 天 38%、后期 2 天 17%，对应每日 25/20/15/13/10/9/8%。
            </div>
            <div v-for="p in editingPlans" :key="p.id" class="plan-edit">
              <div class="plan-edit-head">
                <span class="plan-edit-name">{{ p.label }}</span>
                <span class="source-text" :class="p.tone">{{ p.source }}</span>
                <div class="spacer"></div>
                <div class="seg">
                  <button :class="{ on: planOf(p.id).mode === 'front_loaded' }" :aria-pressed="planOf(p.id).mode === 'front_loaded'" @click="planOf(p.id).mode = 'front_loaded'">前置消耗</button>
                  <button :class="{ on: planOf(p.id).mode === 'uniform' }" :aria-pressed="planOf(p.id).mode === 'uniform'" @click="planOf(p.id).mode = 'uniform'">均匀消耗</button>
                </div>
              </div>
              <template v-if="planOf(p.id).mode === 'front_loaded'">
                <div class="phase-edit" v-for="ph in planOf(p.id).phases" :key="ph.key">
                  <span class="phase-edit-label">{{ ph.label }}</span>
                  <label class="inline-field">
                    <input class="input num" type="number" step="0.5" min="0.1" max="60" :aria-label="`${ph.label}天数`" v-model.number="ph.days" />
                    <span>天</span>
                  </label>
                  <label class="inline-field">
                    <input class="input num" type="number" step="1" min="0" max="100" :aria-label="`${ph.label}占比（%）`" v-model.number="ph.share_percent" />
                    <span>%</span>
                  </label>
                </div>
                <div class="phase-sum" :class="{ warn: Math.abs(shareSum(planOf(p.id)) - 100) > 0.01 }">
                  占比合计 {{ shareSum(planOf(p.id)).toFixed(1) }}%，共 {{ daySum(planOf(p.id)).toFixed(1) }} 天<template v-if="Math.abs(shareSum(planOf(p.id)) - 100) > 0.01">（自动归一化到 100%）</template>
                </div>
              </template>
              <div v-else class="note-text">均匀消耗：按周期进度线性消耗，不受前中后期比例影响（占比合计 {{ shareSum(planOf(p.id)).toFixed(0) }}% 仅保留不生效）。</div>
              <div class="plan-params">
                <label class="field">
                  <span>消耗偏差预警阈值 (pp)</span>
                  <input class="input num" type="number" min="0" max="50" step="1" :aria-label="`${p.label} 消耗偏差预警阈值（pp）`" v-model.number="planOf(p.id).deviation_threshold_percent" />
                </label>
                <div class="boost-toggle">
                  <span>临时加速消耗</span>
                  <button class="switch" :class="{ on: planOf(p.id).temp_boost }" role="switch" :aria-checked="planOf(p.id).temp_boost" :aria-label="`${p.label} 临时加速消耗`" @click="togglePoolBoost(p.id)"></button>
                </div>
              </div>
              <p class="note-text">偏差超过阈值记为偏快/偏慢；实际剩余耗尽或按平均速度预计重置前会耗尽时记为“消耗过快”。</p>
            </div>
          </section>
        </template>

        <template v-else>
          <!-- 通知 -->
          <section class="settings-section first">
            <div class="section-head">
              <span class="section-title">系统通知</span>
            </div>
            <div class="setting-row">
              <div><div class="row-label">启用 Windows 系统通知</div></div>
              <button class="switch" :class="{ on: local.notifications.enabled }" role="switch" :aria-checked="local.notifications.enabled" aria-label="启用 Windows 系统通知" @click="local.notifications.enabled = !local.notifications.enabled"></button>
            </div>
            <div class="setting-row">
              <div><div class="row-label">发现新重置情报时提醒</div></div>
              <button class="switch" :class="{ on: local.notifications.intel_new }" role="switch" :aria-checked="local.notifications.intel_new" aria-label="发现新重置情报时提醒" @click="local.notifications.intel_new = !local.notifications.intel_new" :disabled="!local.notifications.enabled"></button>
            </div>
            <div class="setting-row">
              <div>
                <div class="row-label">额度重置时提醒（5 小时 / 周期额度）</div>
                <div class="row-desc">本机采样确认某个额度池进入新的重置周期时通知，包含 Codex 5 小时窗口、周额度与 Antigravity 各模型组。</div>
              </div>
              <button class="switch" :class="{ on: local.notifications.reset }" role="switch" :aria-checked="local.notifications.reset" aria-label="额度重置时提醒" @click="local.notifications.reset = !local.notifications.reset" :disabled="!local.notifications.enabled"></button>
            </div>
            <div class="setting-row">
              <div><div class="row-label">疑似提前重置 / 额度恢复等异常时提醒（二次采样确认后）</div></div>
              <button class="switch" :class="{ on: local.notifications.anomaly }" role="switch" :aria-checked="local.notifications.anomaly" aria-label="疑似提前重置或额度恢复等异常时提醒" @click="local.notifications.anomaly = !local.notifications.anomaly" :disabled="!local.notifications.enabled"></button>
            </div>
            <p class="note-text">首次同步情报历史时不会产生通知。关闭窗口后程序留在系统托盘继续后台调度。</p>
          </section>
        </template>
      </div>

    <div v-if="toast" class="toast">{{ toast }}</div>
  </div>
</template>

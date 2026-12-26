// 机场流量额度的预算与差额（方案 A：固定每日理想预算）。
// 代理流量与 AI 额度的业务语义不同，这里独立建模，不与 AI 卡片的计划 / 偏差口径混用：
//   本期：理想已用 = 套餐总量 × 周期进度（线性均匀消耗），差额 = 理想已用 − 实际已用；
//   今日：理想预算 = 套餐总量 ÷ 周期天数（周期内固定，不随时间或用量变化），差额 = 理想预算 − 今日已用。
// 两组差额相互独立、不可相加；今日预算只是规划参考，套餐真实剩余以实际值为准。
// 纯函数、显式接收当前时间，便于 node:test 直接执行；总览、详情、规划页与每日图表共用这一份计算。
// 显式 .ts 扩展名：pnpm test 由 Node 直接加载本模块，需能解析相对导入
import { fmtBeijingShort, fmtDuration, pad } from './format.ts';
import { fmtQuotaTotal, quotaBytesParts } from './present.ts';
import type { PoolView, QuotaDailyView } from './types';

const DAY = 86400;
/** 北京时间 = UTC+8（中国无夏令时）；日期换算全部用纯算术，不依赖系统时区 */
const BEIJING_OFFSET = 8 * 3600;
const MB = 1024 ** 2;
/** 差额的持平阈值：0.5 MiB 以内视为与理想持平（沿用原累计差额阈值，也避免格式化后出现「可多用 0 MB」） */
const NEAR_ZERO_BYTES = 0.5 * MB;

/** 正数为绿色（低于理想），负数为橙色（超出理想），持平为中性色 */
export type DeltaTone = 'ok' | 'warn' | 'muted';
export type DeltaState = 'under' | 'over' | 'even';

export interface BudgetDelta {
  /** 理想 − 实际（字节）：正数为低于理想（有冗余 / 余额），负数为超出理想；持平时为 0 */
  bytes: number;
  state: DeltaState;
  tone: DeltaTone;
}

export interface ClashCycleBudget {
  totalBytes: number;
  usedBytes: number | null;
  /** 套餐真实剩余 = max(0, 总量 − 已用)，不出现负数 */
  remainingBytes: number | null;
  /** 已用 ÷ 总量 × 100，不截断（可超过 100） */
  usedPct: number | null;
  /** 周期起止时间（秒级时间戳）；无法确定时为 null */
  start: number | null;
  end: number | null;
  /** 周期天数 D = 周期时长 ÷ 86400 */
  days: number | null;
  /** 周期进度（0..100）；周期未知、已结束或起点在未来时为 null */
  progressPct: number | null;
  /** 本期理想已用 = 总量 × 周期进度 */
  idealUsedBytes: number | null;
  /** 本期差额 = 理想已用 − 实际已用 */
  delta: BudgetDelta | null;
  /** 当前时间已到达周期结束时间：等待新周期数据，不再沿用本周期预算 */
  windowEnded: boolean;
  /** 周期进度所依据的时刻：数据过期时取采集时间，保证理想与实际按同一时刻比较 */
  asOf: number;
  /** 进度按采集时刻而非当前时间计算（数据已过期 / 采集失败后保留的快照） */
  staleData: boolean;
  /** 套餐流量已用尽（真实剩余为 0） */
  exhausted: boolean;
}

export interface ClashTodayBudget {
  /** 今日理想预算 = 总量 ÷ 周期天数，周期内固定；周期未知 / 已结束 / 不足一天时为 null */
  idealBytes: number | null;
  /** 今日实际已用；没有今天的明细、或明细仍属于昨天时为 null（与真实的 0 区分） */
  usedBytes: number | null;
  /** 今日已用 ÷ 理想预算 × 100，不截断（可超过 100） */
  usedPct: number | null;
  /** 今日预算差额 = 理想预算 − 今日已用 */
  delta: BudgetDelta | null;
  /** 缓存的今日明细所属日期不是今天（跨北京时间零点后尚未刷新），已按无数据处理 */
  staleDate: boolean;
}

export interface ClashBudget {
  cycle: ClashCycleBudget;
  today: ClashTodayBudget;
  /** 距下次流量重置的秒数；缺重置时间或已到重置时间时为 null */
  resetInSec: number | null;
  /** 距重置的天数（可小于 1） */
  daysLeft: number | null;
  /** 剩余时间日均可用 = 真实剩余 ÷ 剩余天数：随时间与用量变化的动态参考值，不是今日预算；
   *  临近重置不足一天或已耗尽时不折算（避免折算出明显超过实际剩余的数字） */
  sustainableDailyBytes: number | null;
}

function finiteOrNull(v: number | null | undefined): number | null {
  return v === null || v === undefined || !Number.isFinite(v) ? null : v;
}

/** 由「理想 − 实际」得到差额及其状态：|差额| < 0.5 MiB 视为持平 */
export function budgetDelta(bytes: number): BudgetDelta {
  if (!Number.isFinite(bytes) || Math.abs(bytes) < NEAR_ZERO_BYTES) return { bytes: 0, state: 'even', tone: 'muted' };
  return bytes > 0 ? { bytes, state: 'under', tone: 'ok' } : { bytes, state: 'over', tone: 'warn' };
}

/** 把时间戳平移到 UTC+8 后用 UTC 取值，得到北京时间的各字段（与系统时区无关） */
function beijingDate(ts: number): Date {
  return new Date((ts + BEIJING_OFFSET) * 1000);
}

/** 时间戳所在的北京时间日期键（YYYY-MM-DD） */
export function beijingDayKey(ts: number): string {
  return fmtBeijingDate(ts);
}

/** 北京时间的日期（YYYY-MM-DD） */
export function fmtBeijingDate(ts: number): string {
  const d = beijingDate(ts);
  return `${d.getUTCFullYear()}-${pad(d.getUTCMonth() + 1)}-${pad(d.getUTCDate())}`;
}

/** 下一个北京时间零点（严格晚于 ts） */
export function nextBeijingMidnight(ts: number): number {
  return (Math.floor((ts + BEIJING_OFFSET) / DAY) + 1) * DAY - BEIJING_OFFSET;
}

/** 时间戳是否落在北京时间的零点。允许不到 1 分钟的误差：周期时长按整分钟推算，算出的起点可能比真实零点晚几秒 */
export function isBeijingMidnight(ts: number): boolean {
  return (ts + BEIJING_OFFSET) % DAY < 60;
}

/** 北京时间的完整日期时间（YYYY-MM-DD HH:mm），用于周期起止等需要写全的场景 */
export function fmtBeijingDateTime(ts: number | null | undefined): string {
  if (ts === null || ts === undefined || !Number.isFinite(ts)) return '—';
  const d = beijingDate(ts);
  return `${fmtBeijingDate(ts)} ${pad(d.getUTCHours())}:${pad(d.getUTCMinutes())}`;
}

/** 周期开始时间的文案：起点恰好落在零点时只知道日期，不写成精确到分的时间 */
export function cycleStartLabel(start: number | null): string {
  if (start === null) return '暂无法确定';
  return isBeijingMidnight(start) ? fmtBeijingDate(start) : fmtBeijingDateTime(start);
}

/** 今日统计时间范围：北京时间今天 00:00 → 24:00 */
export function todayRangeLabel(now: number): string {
  return `${beijingDayKey(now)} 00:00 – 24:00（北京时间）`;
}

/** 预算 / 用量文案：< 1 GB 用 MB（非零但取整后为 0 记为 <1 MB）；< 10 GB 保留 2 位小数；≥ 10 GB 保留 1 位且不写 .0 */
export function fmtBudgetBytes(bytes: number | null | undefined): string {
  if (bytes === null || bytes === undefined || !Number.isFinite(bytes)) return '—';
  const b = Math.max(0, bytes);
  const p = quotaBytesParts(b);
  if (p.unit === 'MB') return p.value === '0' && b > 0 ? '<1 MB' : `${p.value} MB`;
  return `${p.value.replace(/\.0$/, '')} GB`;
}

/** 预算 / 用量的大数字与单位拆开，便于分别排版；缺失时数值为 — */
export function splitQuotaBytes(bytes: number | null | undefined): { value: string; unit: string } {
  if (bytes === null || bytes === undefined || !Number.isFinite(bytes)) return { value: '—', unit: '' };
  const p = quotaBytesParts(Math.max(0, bytes));
  return { value: p.unit === 'GB' ? p.value.replace(/\.0$/, '') : p.value, unit: p.unit };
}

/** 套餐剩余等「拥有量」文案：去掉尾随零（2 GB / 86.1 GB / 512 MB），比用量 / 预算更简洁 */
export function fmtQuotaAmount(bytes: number | null | undefined): string {
  if (bytes === null || bytes === undefined || !Number.isFinite(bytes)) return '—';
  const b = Math.max(0, bytes);
  const p = quotaBytesParts(b);
  const value = p.value.replace(/(\.\d*?)0+$/, '$1').replace(/\.$/, '');
  if (p.unit === 'MB') return value === '0' && b > 0 ? '<1 MB' : `${value} MB`;
  return `${value} GB`;
}

/** 大数字过长（如 TB 级用量）时缩小字号，避免挤出所在栏 */
export function numSizeClass(value: string): string {
  return value.length > 6 ? 'long' : '';
}

/** 已用比例文案：最多 2 位小数、不写无意义的尾随零（56.95% / 123%）；缺失为 — */
export function fmtQuotaPct(pct: number | null | undefined): string {
  if (pct === null || pct === undefined || !Number.isFinite(pct)) return '—';
  const s = Math.max(0, pct).toFixed(2);
  return `${s.replace(/0+$/, '').replace(/\.$/, '')}%`;
}

/** 本期差额文案：可多用 X / 已超用 X / 与理想持平；无法计算时为 暂无法计算 */
export function cycleDeltaText(d: BudgetDelta | null): string {
  if (!d) return '暂无法计算';
  if (d.state === 'even') return '与理想持平';
  return d.state === 'under' ? `可多用 ${fmtBudgetBytes(d.bytes)}` : `已超用 ${fmtBudgetBytes(-d.bytes)}`;
}

/** 今日预算差额文案：还可用 X / 已超用 X / 与理想持平；无法计算时为 暂无法计算 */
export function todayDeltaText(d: BudgetDelta | null): string {
  if (!d) return '暂无法计算';
  if (d.state === 'even') return '与理想持平';
  return d.state === 'under' ? `还可用 ${fmtBudgetBytes(d.bytes)}` : `已超用 ${fmtBudgetBytes(-d.bytes)}`;
}

/** 距下一次流量重置的倒计时文案；已到重置时间或缺少重置时间时为空串 */
export function cycleResetText(b: ClashBudget): string {
  return b.resetInSec === null ? '' : `${fmtDuration(b.resetInSec)}后重置`;
}

/** 距下一个北京时间零点的倒计时文案：今日用量在零点重新统计 */
export function nextMidnightText(now: number): string {
  return `距零点 ${fmtDuration(nextBeijingMidnight(now) - now)}`;
}

/** 本期理想标记旁的提示：理想与差额的计算口径（过期数据注明按采集时刻计算） */
export function cycleIdealTooltip(c: ClashCycleBudget): string {
  if (c.idealUsedBytes === null) return '缺少可靠的周期起点，暂无法计算理想用量与差额';
  return (
    `理想已用 ${fmtBudgetBytes(c.idealUsedBytes)}（套餐总量 × 周期进度 ${fmtQuotaPct(c.progressPct)}）` +
    ` − 实际已用 ${fmtBudgetBytes(c.usedBytes)}；正数为可多用，负数为已超用` +
    (c.staleData ? `；数据已过期，按 ${fmtBeijingDateTime(c.asOf)} 的采集数据计算` : '')
  );
}

/** 今日预算旁的提示：固定日预算与差额的计算口径 */
export function todayIdealTooltip(t: ClashTodayBudget, cycle: ClashCycleBudget): string {
  if (t.idealBytes === null) return '缺少可靠的周期起点，暂无法计算今日理想预算与差额';
  return (
    `今日理想预算 ${fmtBudgetBytes(t.idealBytes)}（套餐总量 ${fmtBudgetBytes(cycle.totalBytes)} ÷ 周期 ${cycleDaysLabel(cycle.days)}，周期内固定）` +
    ` − 今日已用 ${fmtBudgetBytes(t.usedBytes)}；正数为还可用，负数为已超用`
  );
}

/** 周期天数文案：整数天不带小数（30 天），否则保留 2 位（34.37 天） */
export function cycleDaysLabel(days: number | null): string {
  if (days === null) return '未知';
  return `${Number.isInteger(days) ? days.toFixed(0) : days.toFixed(2)} 天`;
}

/** 带符号的差额数值（规划页指标卡）：+16.2 GB / −10 GB / 持平；无法计算为 — */
export function deltaAmountText(d: BudgetDelta | null): string {
  if (!d) return '—';
  if (d.state === 'even') return '持平';
  return `${d.state === 'under' ? '+' : '−'}${fmtBudgetBytes(Math.abs(d.bytes))}`;
}

/** 机场额度池的预算与差额；非机场平台或套餐总量缺失 / 为 0 时返回 null（此时只展示已知信息） */
export function calculateClashBudget(pool: PoolView, now: number): ClashBudget | null {
  const snap = pool.snapshot;
  if (snap.platform !== 'clash') return null;
  const total = finiteOrNull(snap.total_bytes);
  if (total === null || total <= 0) return null;
  const usedRaw = finiteOrNull(snap.used_bytes);
  const used = usedRaw === null ? null : Math.max(0, usedRaw);

  const wv = pool.windows.find((w) => w.window.kind === 'billing') ?? pool.windows[0];
  const win = wv?.window;
  const end = finiteOrNull(win?.resets_at);
  const minutes = finiteOrNull(win?.window_minutes);
  const spanSec = minutes !== null && minutes > 0 ? minutes * 60 : null;
  const start = end !== null && spanSec !== null ? end - spanSec : null;
  const days = spanSec === null ? null : spanSec / DAY;
  const windowEnded = end !== null && now >= end;
  // 实时数据按当前时间；过期数据按采集时间，理想与实际才是同一时刻的对比
  const captured = finiteOrNull(snap.captured_at);
  const asOf = pool.data_status === 'live' || captured === null ? now : Math.min(now, captured);
  const cycleKnown = start !== null && end !== null && now >= start && !windowEnded;
  const progressPct = cycleKnown && start !== null && end !== null && end > start ? clamp01((asOf - start) / (end - start)) * 100 : null;
  const idealUsedBytes = progressPct === null ? null : (total * progressPct) / 100;
  const remainingBytes = used !== null ? Math.max(0, total - used) : null;
  // 周期不足一天时没有「每日」预算可言
  const todayIdealBytes = cycleKnown && days !== null && days >= 1 ? total / days : null;

  // 跨北京时间零点后，缓存里仍属于昨天的明细不能当成今天的数据
  const todayKey = beijingDayKey(now);
  const rawTodayUsed = finiteOrNull(pool.today_used_bytes);
  const staleDate = rawTodayUsed !== null && pool.today_used_date !== todayKey;
  const todayUsed = staleDate ? null : rawTodayUsed;

  const resetInSec = end !== null && end > now ? end - now : null;
  const daysLeft = resetInSec === null ? null : resetInSec / DAY;

  return {
    cycle: {
      totalBytes: total,
      usedBytes: used,
      remainingBytes,
      usedPct: used === null ? null : (used / total) * 100,
      start,
      end,
      days,
      progressPct,
      idealUsedBytes,
      delta: idealUsedBytes === null || used === null ? null : budgetDelta(idealUsedBytes - used),
      windowEnded,
      asOf,
      staleData: asOf !== now,
      exhausted: remainingBytes !== null && remainingBytes <= 0,
    },
    today: {
      idealBytes: todayIdealBytes,
      usedBytes: todayUsed,
      usedPct: todayIdealBytes === null || todayUsed === null || todayIdealBytes <= 0 ? null : (todayUsed / todayIdealBytes) * 100,
      delta: todayIdealBytes === null || todayUsed === null ? null : budgetDelta(todayIdealBytes - todayUsed),
      staleDate,
    },
    resetInSec,
    daysLeft,
    sustainableDailyBytes:
      remainingBytes === null || daysLeft === null || daysLeft < 1 ? null : remainingBytes / daysLeft,
  };
}

function clamp01(v: number): number {
  return Math.min(1, Math.max(0, v));
}

/** 每日图表的固定预算参考线：仅当每日明细与额度快照属于同一周期时给出，避免把当前预算套到别的周期 */
export function chartDailyBudget(b: ClashBudget | null, view: QuotaDailyView | null): number | null {
  if (!b || !view || !view.available) return null;
  // 周期已结束（窗口过期）时旧周期图不再画预算参考线
  if (b.cycle.windowEnded) return null;
  const ideal = b.today.idealBytes;
  const end = b.cycle.end;
  if (ideal === null || end === null) return null;
  return beijingDayKey(end) === view.cycle_end ? ideal : null;
}

/** 今日预算余额是否超过套餐真实剩余（此时预算只是参考，实际可用以套餐剩余为准）；
 *  套餐已耗尽时不属于这种情况，由 exhausted 单独提示 */
export function budgetExceedsRemaining(b: ClashBudget): boolean {
  const d = b.today.delta;
  const remaining = b.cycle.remainingBytes;
  return !b.cycle.exhausted && d !== null && d.state === 'under' && remaining !== null && d.bytes > remaining;
}

/** 总览机场卡片一栏的展示模型：大数字、进度条、理想 / 差额与底部事实的文案和取色都在这里决定，模板只做绑定 */
export interface ClashColumnCard {
  /** 大数字与单位（已用流量）；缺失时数值为 — */
  value: string;
  unit: string;
  /** 大数字过长时缩小字号 */
  sizeClass: string;
  /** 大数字旁的说明：已用 66.45% / 暂无今日明细 / 理想预算未知 */
  sub: string;
  /** 进度条填充比例（0..100，已截断；文本里的比例不截断） */
  fill: number;
  /** 进度条附加状态类：'' | is-over | is-exhausted */
  barClass: string;
  /** 进度条的无障碍文案 */
  barLabel: string;
  /** 理想值文案：149.1 GB；预算无法计算时为 — */
  idealText: string;
  idealTitle: string;
  /** 差额标签文案与颜色（ok / warn / muted / bad） */
  deltaText: string;
  deltaTone: string;
  deltaTitle: string;
}

export interface ClashCardModel {
  cycle: ClashColumnCard & {
    /** 理想标记在进度条上的位置（0..100）；无法计算时为 null */
    plan: number | null;
    /** 套餐流量已用尽：底部以红色状态优先提示 */
    exhausted: boolean;
    /** 已到周期结束时间：等待新周期数据 */
    windowEnded: boolean;
    /** 剩余 67.1 / 200 GB */
    remainingText: string;
    /** 距重置倒计时 / 周期已结束 · 等待新数据 / 缺少重置时间 */
    resetText: string;
    /** 北京时间 12-31 00:00（重置的具体时间）；没有或不适用时为空串 */
    resetAtText: string;
  };
  today: ClashColumnCard & {
    /** 预算余额超过套餐真实剩余时的提示：套餐仅剩 2 GB */
    lowWarning: string;
    /** 套餐耗尽时保留的参考差额：预算余额 5.67 GB（参考） */
    referenceText: string;
    /** 距零点 12 小时 0 分 */
    midnightText: string;
    /** 今日统计口径的说明 */
    midnightTitle: string;
  };
}

function clampPct(v: number | null): number {
  return v === null ? 0 : Math.min(100, Math.max(0, v));
}

function deltaOf(text: string, tone: string, title: string): Pick<ClashColumnCard, 'deltaText' | 'deltaTone' | 'deltaTitle'> {
  return { deltaText: text, deltaTone: tone, deltaTitle: title };
}

export function clashCardModel(b: ClashBudget, now: number): ClashCardModel {
  const c = b.cycle;
  const t = b.today;
  const cycleParts = splitQuotaBytes(c.usedBytes);
  const todayParts = splitQuotaBytes(t.usedBytes);
  const cycleOver = c.delta !== null && c.delta.state === 'over';
  const cycleTitle = cycleIdealTooltip(c);
  const todayTitle = todayIdealTooltip(t, c);
  // 预算算不出来时理想值记为「—」，差额标签改说原因，避免同一行出现两遍「暂无法计算」
  const unknownDelta = c.windowEnded ? '等待新周期数据' : '缺少周期起点，暂无法计算差额';
  const unknownTitle = c.windowEnded
    ? '已到周期结束时间，收到新周期数据后再计算理想用量与差额'
    : cycleTitle;

  const cycle = {
    value: cycleParts.value,
    unit: cycleParts.unit,
    sizeClass: numSizeClass(cycleParts.value),
    sub: c.usedPct === null ? '已用 —' : `已用 ${fmtQuotaPct(c.usedPct)}`,
    fill: clampPct(c.usedPct),
    plan: c.progressPct === null ? null : clampPct(c.progressPct),
    barClass: c.exhausted ? 'is-exhausted' : cycleOver ? 'is-over' : '',
    barLabel: `本期已用 ${fmtQuotaPct(c.usedPct)}${c.progressPct === null ? '' : `，理想进度 ${fmtQuotaPct(c.progressPct)}`}`,
    idealText: c.idealUsedBytes === null ? '—' : fmtBudgetBytes(c.idealUsedBytes),
    idealTitle: cycleTitle,
    ...(c.idealUsedBytes === null
      ? deltaOf(unknownDelta, 'muted', unknownTitle)
      : deltaOf(cycleDeltaText(c.delta), c.delta?.tone ?? 'muted', cycleTitle)),
    exhausted: c.exhausted,
    windowEnded: c.windowEnded,
    remainingText: c.remainingBytes === null ? '剩余 —' : `剩余 ${fmtQuotaAmount(c.remainingBytes)} / ${fmtQuotaTotal(c.totalBytes)}`,
    resetText: c.windowEnded ? '周期已结束 · 等待新数据' : c.end === null ? '缺少重置时间' : cycleResetText(b),
    resetAtText: c.end !== null && !c.windowEnded ? `北京时间 ${fmtBeijingShort(c.end)}` : '',
  };

  const todayDelta = c.exhausted
    ? deltaOf('套餐流量已用尽', 'bad', '套餐真实剩余为 0，预算余额只是参考值；实际可用以套餐剩余为准')
    : t.usedBytes === null
      ? deltaOf('暂无法计算', 'muted', '机场每日明细里还没有今天（北京时间）的记录，不按 0 处理')
      : t.idealBytes === null
        ? deltaOf(unknownDelta, 'muted', todayTitle)
        : deltaOf(todayDeltaText(t.delta), t.delta?.tone ?? 'muted', todayTitle);
  const todayOver = t.usedPct !== null && t.usedPct > 100;
  const today = {
    value: todayParts.value,
    unit: todayParts.unit,
    sizeClass: numSizeClass(todayParts.value),
    sub: t.usedBytes === null ? '暂无今日明细' : t.usedPct === null ? '理想预算未知' : `已用 ${fmtQuotaPct(t.usedPct)}`,
    fill: clampPct(t.usedPct),
    barClass: todayOver ? 'is-over' : '',
    barLabel: `今日已用 ${fmtQuotaPct(t.usedPct)}${t.idealBytes === null ? '' : `，理想预算 ${fmtBudgetBytes(t.idealBytes)}`}`,
    idealText: t.idealBytes === null ? '—' : fmtBudgetBytes(t.idealBytes),
    idealTitle: todayTitle,
    ...todayDelta,
    lowWarning: budgetExceedsRemaining(b) ? `套餐仅剩 ${fmtQuotaAmount(c.remainingBytes)}` : '',
    referenceText:
      c.exhausted && t.delta !== null
        ? t.delta.state === 'over'
          ? `预算超支 ${fmtBudgetBytes(-t.delta.bytes)}（参考）`
          : `预算余额 ${fmtBudgetBytes(t.delta.bytes)}（参考）`
        : '',
    midnightText: nextMidnightText(now),
    midnightTitle: '今日用量按北京时间自然日统计，00:00 起重新计数；这只是统计口径，机场不会因此发放新的流量',
  };
  return { cycle, today };
}

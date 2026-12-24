// 额度池 / 窗口的展示辅助：来源文案、状态色与摘要数值。
// App、Overview、PoolDetail、Planner、Settings 共用，避免各视图各写一份。
// 显式 .ts 扩展名：pnpm test 由 Node 直接加载本模块，需能解析相对导入
import { fmtDuration } from './format.ts';
import type { PoolView, RatioEstimate, WindowView } from './types';

/** 标签色（含数据来源用的 muted / err） */
export type Tone = StatusTone | 'muted' | 'err';

/** 计划状态标签色 */
export type StatusTone = 'ok' | 'info' | 'warn' | 'bad';

/** 额度条颜色（ProgressBar 的 tone 取值） */
export type BarTone = StatusTone | 'muted' | 'info';

/** 数据来源短标签：真实采集 / 手动输入 / 模拟数据 */
export function sourceShortOf(source: string): string {
  return source === 'codex-app-server' || source === 'agy-cli' || source === 'clash-profile' || source === 'clash-panel'
    ? '真实采集'
    : source === 'manual'
      ? '手动输入'
      : '模拟数据';
}

export function sourceShort(pool: PoolView): string {
  return sourceShortOf(pool.snapshot.source);
}

/** 数据状态标签色：采集失败 → 红，过期 / 模拟 → 黄，手动 → 蓝，其余 → 绿 */
export function sourceTone(pool: PoolView): Tone {
  const s = pool.data_status;
  if (s === 'error_stale') return 'err';
  if (s === 'stale' || s === 'stale_manual' || s === 'mock') return 'warn';
  if (s === 'manual') return 'info';
  return 'ok';
}

/** 仅按来源判断的标签色（不看数据状态） */
export function sourceToneOf(source: string): 'ok' | 'info' | 'warn' {
  return source === 'mock' ? 'warn' : source === 'manual' ? 'info' : 'ok';
}

/** 计划状态（符合 / 偏慢 / 偏快 / 过快）标签色 */
export function statusTone(status: string): StatusTone {
  return status === 'on_track' ? 'ok' : status === 'under' ? 'info' : status === 'fast' ? 'warn' : 'bad';
}

/** 短周期窗口（不足 24 小时） */
export function isShortWindow(minutes: number | null | undefined): boolean {
  return minutes !== null && minutes !== undefined && minutes < 1440;
}

/** 额度卡与详情页的大数字：取整的剩余百分比 */
export function pctNumber(wv: WindowView): string {
  const v = wv.eval ? wv.eval.actual_remaining : wv.window.remaining_percent;
  return String(Math.round(v));
}

/** 相对计划的偏差文案（百分点） */
export function deviationText(wv: WindowView): string {
  if (!wv.eval) return '';
  const d = wv.eval.deviation;
  return `${d >= 0 ? '比计划多' : '比计划少'} ${Math.abs(d).toFixed(1)} pp`;
}

/** 相对计划的偏差方向文案；缺失时为空串 */
export function deviationDirText(deviation: number | null): string {
  if (deviation === null) return '';
  if (Math.abs(deviation) < 0.05) return '与计划一致';
  return deviation > 0 ? '比计划多' : '比计划少';
}

/** 额度条上的计划剩余标记位置；周期已结束或无法评估时不显示 */
export function barPlan(wv: WindowView): number | null {
  return wv.eval && !wv.eval.window_ended ? wv.eval.plan_remaining : null;
}

/** 额度条颜色 */
export function barTone(wv: WindowView): BarTone {
  return wv.eval && !wv.eval.window_ended ? statusTone(wv.eval.status) : 'muted';
}

/** 距重置的倒计时文案 */
export function resetText(wv: WindowView, now: number): string {
  if (!wv.window.resets_at) return '缺少重置时间';
  return `${fmtDuration(wv.window.resets_at - now)}后重置`;
}

function ratioDays(r: RatioEstimate): number {
  return Math.max(1, Math.round((r.last_at - r.first_at) / 86400));
}

function ratioWindowsPerWeek(r: RatioEstimate): number {
  return r.ratio > 0 ? 1 / r.ratio : 0;
}

function ratioRangeSuffix(r: RatioEstimate): string {
  if (r.cycle_min_ratio === null || r.cycle_max_ratio === null) return '';
  return ` · 各 5 小时周期 ${(r.cycle_min_ratio * 100).toFixed(1)}%–${(r.cycle_max_ratio * 100).toFixed(1)}%`;
}

/** 「5 小时额度 ↔ 周额度」换算主文案：1 个完整 5 小时额度 ≈ X% 周额度（约 Y 个/周） */
export function ratioMainText(r: RatioEstimate): string {
  return `1 个完整 5 小时额度 ≈ ${(r.ratio * 100).toFixed(1)}% 周额度 · 约 ${ratioWindowsPerWeek(r).toFixed(1)} 个/周`;
}

/** 换算估算的依据说明：采样天数与各 5 小时周期的波动范围 */
export function ratioBasisText(r: RatioEstimate): string {
  return `按本机 ${ratioDays(r)} 天历史采样估算${ratioRangeSuffix(r)}`;
}

/** 总览 5 小时卡片内换算的百分比文案：15.7% */
export function ratioPctText(r: RatioEstimate): string {
  return `${(r.ratio * 100).toFixed(1)}%`;
}

/** 总览 5 小时卡片内换算的悬停提示：采样依据 + 约多少个 5 小时窗口/周 + 周期波动范围 */
export function ratioTooltip(r: RatioEstimate): string {
  return `按本机 ${ratioDays(r)} 天历史采样估算 · 约 ${ratioWindowsPerWeek(r).toFixed(1)} 个/周${ratioRangeSuffix(r)}`;
}

/** 机场套餐每日可用额度估算：剩余额度按剩余天数平摊，附已用占比 */
export interface ClashDailyAvg {
  perDayBytes: number;
  remainingBytes: number;
  totalBytes: number;
  usedBytes: number;
  daysLeft: number;
  /** 已用额度占比（0..100） */
  usedPct: number;
  /** 今天已用流量（字节）；没有今天的每日明细时为 null */
  todayUsedBytes: number | null;
  /** 今天已用占当天平均可用的百分比；无今日数据时或平均可用为 0 时为 null */
  todayPct: number | null;
  /** 当天平均可用扣掉今天已用后的剩余（不小于 0）；无今日数据时为 null */
  todayRemainingBytes: number | null;
}

/** 机场套餐：当天平均可用额度 = 剩余额度 ÷ 剩余天数；缺额度、缺到期时间或已到期时返回 null */
export function clashDailyAvg(pool: PoolView, now: number): ClashDailyAvg | null {
  const s = pool.snapshot;
  if (s.platform !== 'clash') return null;
  const total = s.total_bytes;
  const used = s.used_bytes;
  if (total === null || total === undefined || used === null || used === undefined || total <= 0) return null;
  const resetsAt = s.windows[0]?.resets_at ?? null;
  if (!resetsAt) return null;
  const left = resetsAt - now;
  if (left <= 0) return null;
  const daysLeft = left / 86400;
  const remainingBytes = Math.max(0, total - used);
  const perDayBytes = remainingBytes / daysLeft;
  const todayUsedBytes = pool.today_used_bytes ?? null;
  return {
    perDayBytes,
    remainingBytes,
    totalBytes: total,
    usedBytes: used,
    daysLeft,
    usedPct: Math.min(100, Math.max(0, (used / total) * 100)),
    todayUsedBytes,
    todayPct: todayUsedBytes !== null && perDayBytes > 0 ? (todayUsedBytes / perDayBytes) * 100 : null,
    todayRemainingBytes: todayUsedBytes !== null ? Math.max(0, perDayBytes - todayUsedBytes) : null,
  };
}

/** 字节额度文案（机场套餐）：≥1 GB 用 GB，否则 MB */
export function fmtQuotaBytes(bytes: number): string {
  const GB = 1024 ** 3;
  if (bytes < GB) return `${(bytes / (1024 ** 2)).toFixed(0)} MB`;
  return `${(bytes / GB).toFixed(bytes >= 10 * GB ? 1 : 2)} GB`;
}

/** 套餐总额度文案：整数 GB 不带小数（200 GB），否则保留 1 位（100.5 GB） */
export function fmtQuotaTotal(bytes: number): string {
  const GB = 1024 ** 3;
  if (bytes < GB) return `${(bytes / (1024 ** 2)).toFixed(0)} MB`;
  const s = (bytes / GB).toFixed(bytes >= 10 * GB ? 1 : 2);
  return `${s.replace(/\.0+$/, '')} GB`;
}

/** 套餐已用文案：已用 113.9 GB / 200 GB（56.9%） */
export function clashUsedLabel(c: ClashDailyAvg): string {
  return `已用 ${fmtQuotaBytes(c.usedBytes)} / ${fmtQuotaTotal(c.totalBytes)}（${c.usedPct.toFixed(1)}%）`;
}

/** 今日已用文案：今日已用 2.55 GB / 6.89 GB（37.0%） */
export function clashTodayLabel(c: ClashDailyAvg): string {
  if (c.todayUsedBytes === null) return '今日已用 —（暂无今日明细）';
  const pct = c.todayPct !== null ? `（${c.todayPct.toFixed(1)}%）` : '';
  return `今日已用 ${fmtQuotaBytes(c.todayUsedBytes)} / ${fmtQuotaBytes(c.perDayBytes)}${pct}`;
}

/** 今日消耗状态：按今日已用占当天平均可用判定 */
export function clashTodayStatus(c: ClashDailyAvg): { label: string; tone: 'ok' | 'warn' | 'bad' | 'muted' } {
  if (c.todayPct === null) return { label: '暂无明细', tone: 'muted' };
  if (c.todayPct <= 100) return { label: '正常', tone: 'ok' };
  if (c.todayPct <= 130) return { label: '今日偏快', tone: 'warn' };
  return { label: '今日超量', tone: 'bad' };
}

/** 机场卡片「当天平均可用」大数字与单位拆开，便于分别排版 */
export function clashPerDayParts(c: ClashDailyAvg): { value: string; unit: string } {
  const GB = 1024 ** 3;
  if (c.perDayBytes < GB) {
    return { value: (c.perDayBytes / (1024 ** 2)).toFixed(0), unit: 'MB/天' };
  }
  return { value: (c.perDayBytes / GB).toFixed(c.perDayBytes >= 10 * GB ? 1 : 2), unit: 'GB/天' };
}

/** 机场卡片「当天平均可用」悬停说明：计算口径 */
export function clashDailyTooltip(c: ClashDailyAvg): string {
  return `剩余 ${fmtQuotaBytes(c.remainingBytes)} ÷ 剩余 ${c.daysLeft.toFixed(1)} 天，按到期前每天平均可用估算`;
}

/** 机场套餐今日差额：当天平均可用 − 今日已用；正数为今日剩余，负数为今日超支 */
export interface ClashTodayDelta {
  bytes: number;
  over: boolean;
  text: string;
}

export function clashTodayDelta(c: ClashDailyAvg): ClashTodayDelta | null {
  if (c.todayUsedBytes === null) return null;
  const diff = c.perDayBytes - c.todayUsedBytes;
  const over = diff < -0.5 * 1024 ** 2;
  const bytes = Math.abs(diff);
  return { bytes, over, text: over ? `今日超支 ${fmtQuotaBytes(bytes)}` : `今日剩余 ${fmtQuotaBytes(bytes)}` };
}

/** 机场套餐累计差额：理想累计已用 − 实际已用；正数表示还可以多用，负数表示已超出理想 */
export interface ClashIdealDelta {
  progressPct: number;
  idealUsedBytes: number;
  actualUsedBytes: number;
  deltaBytes: number;
  tone: 'ok' | 'warn' | 'muted';
  text: string;
}

export function clashIdealDelta(pool: PoolView, now: number): ClashIdealDelta | null {
  const s = pool.snapshot;
  if (s.platform !== 'clash') return null;
  const total = s.total_bytes;
  const used = s.used_bytes;
  if (total === null || total === undefined || used === null || used === undefined || total <= 0) return null;
  const w = pool.windows[0]?.window;
  const resetsAt = w?.resets_at ?? null;
  const minutes = w?.window_minutes ?? null;
  if (!resetsAt || !minutes || minutes <= 0) return null;
  const start = resetsAt - minutes * 60;
  if (now < start || now >= resetsAt) return null;
  const progress = (now - start) / (resetsAt - start);
  const idealUsed = total * Math.max(0, Math.min(1, progress));
  const delta = idealUsed - used;
  const near = Math.abs(delta) < 0.5 * 1024 ** 2;
  const tone = near ? 'muted' : delta > 0 ? 'ok' : 'warn';
  const text = near ? '与理想持平' : delta > 0 ? `还可以多用 ${fmtQuotaBytes(delta)}` : `已多用 ${fmtQuotaBytes(-delta)}`;
  return {
    progressPct: progress * 100,
    idealUsedBytes: idealUsed,
    actualUsedBytes: used,
    deltaBytes: delta,
    tone,
    text,
  };
}

/** 累计差额悬停说明：计算口径与正负含义 */
export function clashIdealTooltip(d: ClashIdealDelta): string {
  return `理想已用 ${fmtQuotaBytes(d.idealUsedBytes)}（周期进度 ${d.progressPct.toFixed(1)}%）− 实际已用 ${fmtQuotaBytes(d.actualUsedBytes)}；正数为还可以多用，负数为已超出理想`;
}

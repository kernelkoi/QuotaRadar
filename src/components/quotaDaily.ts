// 机场套餐每日额度序列：把后端的每日明细整理成「计划 / 实际累计 / 预测」三条线，
// 并按固定每日理想预算（clashBudget）标出每天的用量是否超预算。
// 纯函数，便于 node:test 直接执行。
import type { QuotaDailyView } from '../types.ts';
import { budgetDelta, fmtBudgetBytes } from '../clashBudget.ts';

export const GB = 1024 ** 3;

export interface DailyLinePoint {
  ts: number;
  value: number;
}

export interface DailyTimelineDay {
  date: string;
  ts: number;
  up: number | null;
  down: number | null;
  dayBytes: number | null;
  /** 实际累计；没有明细的日期为 null */
  cumulative: number | null;
  /** 计划累计 */
  planned: number;
  /** 预测累计；只从最后一个实际点之后出现 */
  forecast: number | null;
}

export interface DailySeries {
  startTs: number;
  endTs: number;
  todayTs: number | null;
  totalBytes: number;
  usedBytes: number;
  remainingBytes: number;
  dailyAvgBytes: number | null;
  days: DailyTimelineDay[];
  actualRuns: DailyLinePoint[][];
  forecast: DailyLinePoint[];
}

/** `YYYY-MM-DD` → 本地当天 0 点的时间戳（秒） */
export function parseDay(date: string): number | null {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(date);
  if (!m) return null;
  const d = new Date(Number(m[1]), Number(m[2]) - 1, Number(m[3]));
  const ts = d.getTime() / 1000;
  return Number.isFinite(ts) ? ts : null;
}

function dayKey(ts: number): string {
  const d = new Date(ts * 1000);
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;
}

function addDays(ts: number, n: number): number {
  const d = new Date(ts * 1000);
  d.setDate(d.getDate() + n);
  return d.getTime() / 1000;
}

/** 计划累计：从周期开始 0 线性升到周期结束 total */
export function plannedAt(ts: number, startTs: number, endTs: number, total: number): number {
  if (!(endTs > startTs)) return total;
  const f = Math.max(0, Math.min(1, (ts - startTs) / (endTs - startTs)));
  return total * f;
}

/**
 * 构建每日序列。只有实际有明细的日期才有累计值；缺失日期为断点，不补零。
 * 预测用「今天之前最近 7 个完整日」的平均值，从最后一个实际点延伸到周期结束。
 */
export function buildDailySeries(view: QuotaDailyView | null): DailySeries | null {
  if (!view || !view.available) return null;
  const startTs = parseDay(view.cycle_start);
  const endTs = parseDay(view.cycle_end);
  if (startTs === null || endTs === null || endTs <= startTs) return null;
  const total = Math.max(0, view.total_bytes);

  const observed = new Map<string, { up: number; down: number }>();
  for (const d of view.days) {
    const ts = parseDay(d.date);
    if (ts === null || ts < startTs || ts > endTs) continue;
    observed.set(d.date, { up: d.up, down: d.down });
  }

  const todayTs = parseDay(view.today);
  const dayCount = Math.round((endTs - startTs) / 86400) + 1;
  const days: DailyTimelineDay[] = [];
  let cumulative = 0;
  for (let i = 0; i < dayCount; i++) {
    const ts = addDays(startTs, i);
    const key = dayKey(ts);
    const rec = observed.get(key);
    if (rec) cumulative += rec.up + rec.down;
    days.push({
      date: key,
      ts,
      up: rec ? rec.up : null,
      down: rec ? rec.down : null,
      dayBytes: rec ? rec.up + rec.down : null,
      cumulative: rec ? cumulative : null,
      planned: plannedAt(ts, startTs, endTs, total),
      forecast: null,
    });
  }

  // 实际折线按连续日期切段，缺日断开
  const actualRuns: DailyLinePoint[][] = [];
  let run: DailyLinePoint[] = [];
  for (const d of days) {
    if (d.cumulative === null) {
      if (run.length) actualRuns.push(run);
      run = [];
    } else {
      run.push({ ts: d.ts, value: d.cumulative });
    }
  }
  if (run.length) actualRuns.push(run);

  let lastActualIndex = -1;
  for (let i = 0; i < days.length; i++) {
    if (days[i].cumulative !== null) lastActualIndex = i;
  }

  // 完整日平均：今天之前的最近 7 个有明细日；没有历史时退回全部有明细日
  const todayKey = todayTs === null ? null : dayKey(todayTs);
  let samples = days.filter((d) => d.dayBytes !== null && (todayKey === null || d.date < todayKey));
  if (!samples.length) samples = days.filter((d) => d.dayBytes !== null);
  const recent = samples.slice(-7);
  const dailyAvgBytes = recent.length
    ? recent.reduce((s, d) => s + (d.dayBytes ?? 0), 0) / recent.length
    : null;

  const forecast: DailyLinePoint[] = [];
  if (lastActualIndex >= 0 && dailyAvgBytes && dailyAvgBytes > 0) {
    const last = days[lastActualIndex];
    forecast.push({ ts: last.ts, value: last.cumulative ?? 0 });
    for (let i = lastActualIndex + 1; i < days.length; i++) {
      const value = (last.cumulative ?? 0) + dailyAvgBytes * (i - lastActualIndex);
      days[i].forecast = value;
      forecast.push({ ts: days[i].ts, value });
    }
  }

  return {
    startTs,
    endTs,
    todayTs,
    totalBytes: total,
    usedBytes: view.used_bytes,
    remainingBytes: Math.max(0, total - view.used_bytes),
    dailyAvgBytes,
    days,
    actualRuns,
    forecast,
  };
}

/** 横轴日期刻度：约每 5 天一个，只标 MM-DD。 */
export function dateTicks(startTs: number, endTs: number, max = 7): { ts: number; label: string }[] {
  const spanDays = Math.round((endTs - startTs) / 86400);
  if (spanDays < 1 || max < 2) return [];
  const step = [1, 2, 3, 5, 7, 10, 14, 21].find((s) => Math.floor(spanDays / s) + 1 <= max) ?? 30;
  const out: { ts: number; label: string }[] = [];
  for (let i = 0; i <= spanDays; i += step) {
    const ts = addDays(startTs, i);
    const d = new Date(ts * 1000);
    out.push({ ts, label: `${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}` });
  }
  const last = out[out.length - 1];
  if (last && endTs - last.ts >= 86400) {
    const d = new Date(endTs * 1000);
    out.push({ ts: endTs, label: `${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}` });
  }
  return out;
}

export type DayBudgetState = 'over' | 'within' | 'unknown';

/** 某天的用量是否超过固定每日理想预算；没有明细或没有可靠预算时为 unknown */
export function dayBudgetState(day: Pick<DailyTimelineDay, 'dayBytes'>, budgetBytes: number | null): DayBudgetState {
  if (budgetBytes === null || !(budgetBytes > 0) || day.dayBytes === null) return 'unknown';
  return day.dayBytes > budgetBytes ? 'over' : 'within';
}

/** 某天相对固定理想预算的差额文案：超用 X / 结余 X / 与理想持平；无明细或无预算时为 null */
export function dayBudgetText(
  dayBytes: number | null,
  budgetBytes: number | null
): { text: string; tone: 'ok' | 'warn' | 'muted' } | null {
  if (dayBytes === null || budgetBytes === null || !(budgetBytes > 0)) return null;
  const d = budgetDelta(budgetBytes - dayBytes);
  if (d.state === 'even') return { text: '与理想持平', tone: 'muted' };
  return d.state === 'under' ? { text: `结余 ${fmtBudgetBytes(d.bytes)}`, tone: 'ok' } : { text: `超用 ${fmtBudgetBytes(-d.bytes)}`, tone: 'warn' };
}

/** 每日用量面板的纵轴上限（字节）：覆盖预算参考线与最大单日用量，并留出约 15% 的顶部空间；没有可画的数据时为 0 */
export function dailyAxisMax(days: Pick<DailyTimelineDay, 'dayBytes'>[], budgetBytes: number | null): number {
  let max = 0;
  for (const d of days) {
    if (d.dayBytes !== null && Number.isFinite(d.dayBytes) && d.dayBytes > max) max = d.dayBytes;
  }
  if (budgetBytes !== null && Number.isFinite(budgetBytes) && budgetBytes > max) max = budgetBytes;
  return max > 0 ? max * 1.15 : 0;
}

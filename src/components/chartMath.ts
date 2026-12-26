// 两个 SVG 图表组件（LineChart / MultiLineChart）共用的纯计算：时间域、Y 轴范围、
// 计划曲线插值、刻度与标记抽稀，以及悬停时点的取值与提示框定位。不依赖 Vue，便于单测。
import { dayKey, pad, weekdayName } from '../format.ts';
import type { CurvePoint, PlannerSample } from '../types';

export interface Domain {
  a: number;
  b: number;
}

export interface YRange {
  min: number;
  max: number;
}

/** 按时间升序的副本（不改动原数组） */
export function sortByTs<T extends { ts: number }>(curve: T[]): T[] {
  return curve.slice().sort((a, b) => a.ts - b.ts);
}

export function sortByCaptured<T extends { captured_at: number }>(samples: T[]): T[] {
  return samples.slice().sort((a, b) => a.captured_at - b.captured_at);
}

/** 计划剩余在任意时刻的值（线性插值）；curve 需已按 ts 升序，曲线两端之外沿用端点值 */
export function planAt(sortedCurve: CurvePoint[], ts: number): number | null {
  const c = sortedCurve;
  if (!c.length) return null;
  if (ts <= c[0].ts) return c[0].plan_remaining;
  if (ts >= c[c.length - 1].ts) return c[c.length - 1].plan_remaining;
  let lo = 0;
  let hi = c.length - 1;
  while (hi - lo > 1) {
    const mid = (lo + hi) >> 1;
    if (c[mid].ts <= ts) lo = mid;
    else hi = mid;
  }
  const p0 = c[lo];
  const p1 = c[hi];
  const t = (ts - p0.ts) / (p1.ts - p0.ts || 1);
  return p0.plan_remaining + (p1.plan_remaining - p0.plan_remaining) * t;
}

/** 像素横坐标 → 时间戳（各图表 x() 的反函数），夹在时间域内 */
export function tsAtX(px: number, domain: Domain, plotLeft: number, plotWidth: number): number {
  const f = plotWidth > 0 ? (px - plotLeft) / plotWidth : 0;
  const { a, b } = domain;
  return a + Math.max(0, Math.min(1, f)) * (b - a);
}

/**
 * 实际剩余在任意时刻的值：相邻两个采样之间线性插值，与折线画法一致；samples 需已按 captured_at 升序。
 * 首个采样之前 / 最后一个采样之后没有数据，返回 null。
 */
/** ts 所在的两个相邻采样下标；samples 已按 captured_at 升序，且 ts 在首尾采样之间 */
function neighborIndexes(sortedSamples: PlannerSample[], ts: number): [number, number] {
  let lo = 0;
  let hi = sortedSamples.length - 1;
  while (hi - lo > 1) {
    const mid = (lo + hi) >> 1;
    if (sortedSamples[mid].captured_at <= ts) lo = mid;
    else hi = mid;
  }
  return [lo, hi];
}

export function actualAt(sortedSamples: PlannerSample[], ts: number): number | null {
  const s = sortedSamples;
  if (!s.length || ts < s[0].captured_at || ts > s[s.length - 1].captured_at) return null;
  const [lo, hi] = neighborIndexes(s, ts);
  const p0 = s[lo];
  const p1 = s[hi];
  const t = (ts - p0.captured_at) / (p1.captured_at - p0.captured_at || 1);
  return p0.remaining_percent + (p1.remaining_percent - p0.remaining_percent) * t;
}

/** 某时刻的周期进度 0..1；缺少窗口或时长非法时为 null */
export function progressAt(ts: number, windowStart: number | null, resetsAt: number | null): number | null {
  if (windowStart === null || resetsAt === null) return null;
  const span = resetsAt - windowStart;
  if (span <= 0) return null;
  return Math.max(0, Math.min(1, (ts - windowStart) / span));
}

/** 悬停时点的额度信息（百分点） */
export interface HoverPoint {
  /** 实际剩余；该时刻没有采样时为 null */
  actual: number | null;
  /** 计划剩余；没有计划曲线时为 null */
  plan: number | null;
  /** 实际 − 计划；任一缺失时为 null */
  deviation: number | null;
  /** 周期进度 0..1 */
  progress: number | null;
}

/** 某时刻的实际 / 计划剩余、偏差与周期进度；两个入参需已分别按 captured_at / ts 升序 */
export function pointAt(
  sortedSamples: PlannerSample[],
  sortedCurve: CurvePoint[],
  ts: number,
  windowStart: number | null,
  resetsAt: number | null
): HoverPoint {
  const actual = actualAt(sortedSamples, ts);
  const plan = planAt(sortedCurve, ts);
  return {
    actual,
    plan,
    deviation: actual !== null && plan !== null ? actual - plan : null,
    progress: progressAt(ts, windowStart, resetsAt),
  };
}

/** 悬停提示框与指针 / 参考线的间距（CSS 像素） */
const TIP_GAP = 12;

/** 提示框定位用的图框尺寸与允许纵向摆放的范围 */
export interface TipBounds {
  /** 图框宽高 */
  w: number;
  h: number;
  /** 纵向范围（避开绘图区上方的「现在」标签与下方的 x 轴刻度）；提示框比它还高时放宽到整个图框 */
  top: number;
  bottom: number;
}

/**
 * 悬停提示框相对图框左上角的位置（CSS 像素）。cx / cy 为指针位置，tw / th 为提示框尺寸。
 * 优先整体放在参考线某一侧，不遮挡参考线上的取值点，纵向以指针为中心；
 * 两侧都放不下（提示框比半个图还宽）时放到指针下方或上方，不压指针；始终夹在图框内。
 */
export function placeTip(cx: number, cy: number, b: TipBounds, tw: number, th: number): { left: number; top: number } {
  const atMost = (v: number, max: number) => Math.max(0, Math.min(v, Math.max(0, max)));
  const fitsPlot = th <= b.bottom - b.top;
  const lo = fitsPlot ? b.top : 0;
  const hi = fitsPlot ? b.bottom : b.h;
  const centered = lo + atMost(cy - th / 2 - lo, hi - lo - th);
  if (cx + TIP_GAP + tw <= b.w) return { left: cx + TIP_GAP, top: centered };
  if (cx - TIP_GAP - tw >= 0) return { left: cx - TIP_GAP - tw, top: centered };
  const left = atMost(cx + TIP_GAP + tw > b.w ? cx - TIP_GAP - tw : cx + TIP_GAP, b.w - tw);
  const below = cy + TIP_GAP + 4;
  const above = cy - TIP_GAP - 4 - th;
  for (const [top, bottom] of [
    [b.top, b.bottom],
    [0, b.h],
  ]) {
    if (below + th <= bottom) return { left, top: below };
    if (above >= top) return { left, top: above };
  }
  // 图框内怎么放都会压到指针：贴底
  return { left, top: atMost(below, b.h - th) };
}

/**
 * 「最近」视图的时间域：从首个采样（没有采样则从窗口起点）到 now（不超过窗口结束），
 * 两侧留 2% 边距让曲线铺满宽度。跨度不足时至少取 1 小时，仍不成立则退回整个窗口。
 */
export function recentDomain(firstSampleTs: number | null, windowStart: number, resetsAt: number, now: number): Domain {
  let a = firstSampleTs ?? windowStart;
  let b = Math.min(now, resetsAt);
  if (b <= a) b = Math.min(resetsAt, a + 3600); // 至少 1 小时跨度
  if (b <= a) return { a: windowStart, b: resetsAt };
  const pad = (b - a) * 0.02;
  return { a: Math.max(windowStart, a - pad), b };
}

/**
 * 规划图时间域起点：有窗口时长时用 resetsAt - 时长；
 * 没有窗口时长（如机场套餐按到期时间展示）时用最早采样时间，仅画实际剩余曲线。
 */
export function plannerWindowStart(
  resetsAt: number | null | undefined,
  windowMinutes: number | null | undefined,
  samples: { captured_at: number }[]
): number | null {
  if (!resetsAt) return null;
  if (windowMinutes) return resetsAt - windowMinutes * 60;
  if (!samples.length) return null;
  // 不用 Math.min(...arr) 展开：超长窗口 + 多池叠加时数组可能超过调用参数上限
  let first = samples[0].captured_at;
  for (const s of samples) {
    if (s.captured_at < first) first = s.captured_at;
  }
  return first < resetsAt ? first : null;
}

/** 按数据范围自适应 Y 轴：至少 8 个百分点跨度，两侧留 padRatio 边距，并夹在 0–100 */
export function fitYRange(vals: number[], padRatio: number): YRange {
  if (!vals.length) return { min: 0, max: 100 };
  let mn = vals[0];
  let mx = vals[0];
  for (let i = 1; i < vals.length; i++) {
    const v = vals[i];
    if (v < mn) mn = v;
    if (v > mx) mx = v;
  }
  const minSpan = 8;
  if (mx - mn < minSpan) {
    const c = (mn + mx) / 2;
    mn = c - minSpan / 2;
    mx = c + minSpan / 2;
  }
  const pad = (mx - mn) * padRatio;
  return { min: Math.max(0, mn - pad), max: Math.min(100, mx + pad) };
}

/** 取「整」的 Y 轴刻度（步长取 1 / 2 / 5 / 10 × 数量级） */
export function niceTicks(min: number, max: number, target = 4): number[] {
  const span = max - min;
  if (span <= 0) return [Math.round(min)];
  const raw = span / target;
  const mag = Math.pow(10, Math.floor(Math.log10(raw)));
  const norm = raw / mag;
  let step: number;
  if (norm < 1.5) step = 1 * mag;
  else if (norm < 3) step = 2 * mag;
  else if (norm < 7) step = 5 * mag;
  else step = 10 * mag;
  const out: number[] = [];
  for (let v = Math.ceil(min / step) * step; v <= max + 1e-9; v += step) out.push(Math.round(v * 100) / 100);
  return out;
}

export interface MarkerPoint {
  x: number;
  y: number;
  at: number;
  remaining: number;
  /** 去重用的稳定键（采样时间） */
  key: number;
}

/** 规划图采样标记上限：长窗口约每天一个，短窗口固定 8 个，避免大量采样堆成密密麻麻的点 */
export function markerLimit(spanSeconds: number): number {
  const days = Math.max(1, Math.round(spanSeconds / 86400));
  return Math.max(8, Math.min(16, days + 1));
}

/** 采样点多于 maxMarkers 时按序号等距抽取并保留首尾，避免标记重叠成杂乱形状 */
export function pickMarkers(pts: MarkerPoint[], maxMarkers: number): MarkerPoint[] {
  if (pts.length <= maxMarkers) return pts;
  if (maxMarkers < 2) return pts.slice(0, Math.max(0, maxMarkers));
  const out: MarkerPoint[] = [];
  const last = pts.length - 1;
  for (let i = 0; i < maxMarkers; i++) {
    const idx = Math.round((last * i) / (maxMarkers - 1));
    const p = pts[idx];
    if (!out.length || out[out.length - 1].key !== p.key) out.push(p);
  }
  return out;
}

/**
 * 去掉横向像素间距小于 minGapPx 的相邻标记（保留首尾），避免样本只覆盖窄区间时圆点挤成一团。
 * pts 需按 x 升序。
 */
export function thinMarkers(pts: MarkerPoint[], minGapPx: number): MarkerPoint[] {
  if (pts.length <= 2 || !(minGapPx > 0)) return pts;
  const out: MarkerPoint[] = [pts[0]];
  for (let i = 1; i < pts.length - 1; i++) {
    if (pts[i].x - out[out.length - 1].x >= minGapPx) out.push(pts[i]);
  }
  const last = pts[pts.length - 1];
  if (out[out.length - 1].key !== last.key) {
    if (out.length > 1 && last.x - out[out.length - 1].x < minGapPx) out.pop();
    out.push(last);
  }
  return out;
}

/**
 * 道格拉斯–普克折线简化：保留偏离首尾连线超过 tol（与 px / py 同单位，通常为像素）的点，
 * 其余视为冗余去掉。平稳段会被压成一条直线，变化剧烈的拐点附近则保留密集点。
 * 点按给定顺序（通常按时间升序）；少于 3 个点或 tol 非正时原样返回。
 */
export function simplifyPoints<T>(pts: T[], px: (p: T) => number, py: (p: T) => number, tol: number): T[] {
  const n = pts.length;
  if (n <= 2 || !(tol > 0)) return pts.slice();
  const xs = pts.map(px);
  const ys = pts.map(py);
  const keep = new Array<boolean>(n).fill(false);
  keep[0] = true;
  keep[n - 1] = true;
  // 用显式栈代替递归，避免超长采样（周窗口上千点）时压爆调用栈
  const stack: Array<[number, number]> = [[0, n - 1]];
  while (stack.length) {
    const [lo, hi] = stack.pop() as [number, number];
    if (hi - lo < 2) continue;
    const x1 = xs[lo];
    const y1 = ys[lo];
    const dx = xs[hi] - x1;
    const dy = ys[hi] - y1;
    const seg = Math.hypot(dx, dy);
    let maxDist = -1;
    let maxIdx = -1;
    for (let i = lo + 1; i < hi; i++) {
      const d =
        seg === 0
          ? Math.hypot(xs[i] - x1, ys[i] - y1)
          : Math.abs(dy * xs[i] - dx * ys[i] + xs[hi] * y1 - ys[hi] * x1) / seg;
      if (d > maxDist) {
        maxDist = d;
        maxIdx = i;
      }
    }
    if (maxDist > tol) {
      keep[maxIdx] = true;
      stack.push([lo, maxIdx], [maxIdx, hi]);
    }
  }
  const out: T[] = [];
  for (let i = 0; i < n; i++) if (keep[i]) out.push(pts[i]);
  return out;
}

// ============================ 视图模式 ============================

/** 图表时间范围：最近（有数据的时段）/ 全周期（当前周期）/ 近 N 天（跨周期滚动回看） */
export type ChartMode = 'recent' | 'full' | 'days';

/** 一天的分钟数：不短于一天的窗口称为长窗口 */
const DAY_MINUTES = 1440;

/** 「近 N 天」只对长窗口开放；短窗口（如 5 小时）的当前周期本身就是最近的全部数据 */
export function supportsDaysMode(minutes: number | null | undefined): boolean {
  return typeof minutes === 'number' && minutes >= DAY_MINUTES;
}

/** 默认视图：长窗口看整个周期（数据从左往右逐步填满），短窗口聚焦有数据的时段 */
export function defaultChartMode(minutes: number | null | undefined): ChartMode {
  return supportsDaysMode(minutes) ? 'full' : 'recent';
}

/** 校验外部传入的视图值（如本地存储里的旧值）；窗口不支持「近 N 天」时退回默认视图 */
export function normalizeChartMode(mode: unknown, minutes: number | null | undefined): ChartMode {
  if (mode === 'recent' || mode === 'full') return mode;
  if (mode === 'days' && supportsDaysMode(minutes)) return 'days';
  return defaultChartMode(minutes);
}

/** 「近 N 天」按钮文案，按窗口时长换算 */
export function daysModeLabel(minutes: number | null | undefined): string {
  const days = (minutes ?? 0) / DAY_MINUTES;
  return `近 ${Number.isInteger(days) ? days : days.toFixed(1)} 天`;
}

// ============================ 采样缺口 ============================

/** 采样缺口判定阈值：采集间隔的 3 倍，至少 30 分钟（采集耗时抖动、失败退避造成的小空档不算缺口） */
export function gapThresholdSec(intervalMinutes: number | null | undefined): number {
  const m = typeof intervalMinutes === 'number' && intervalMinutes > 0 ? intervalMinutes : 5;
  return Math.max(30 * 60, Math.round(m * 60 * 3));
}

/** 两端剩余相同（百分点）的判定容差 */
const FLAT_EPS = 0.05;

export interface SampleBridge {
  from: PlannerSample;
  to: PlannerSample;
  /** 缺口宽度（秒） */
  span: number;
  /** 两端剩余相同：周期内剩余只降不升（重置 / 恢复除外），这段时间画平线是准确的 */
  flat: boolean;
}

export interface SampleSplit {
  /** 连续采样段，每段内相邻采样间隔不超过 gapSec */
  runs: PlannerSample[][];
  /** 段之间的缺口，按时间升序；bridges[i] 连接 runs[i] 与 runs[i + 1] */
  bridges: SampleBridge[];
}

/** 按采样缺口把有序采样切成连续段；相邻采样间隔超过 gapSec 记为一段缺口 */
export function splitByGaps(sorted: PlannerSample[], gapSec: number): SampleSplit {
  const runs: PlannerSample[][] = [];
  const bridges: SampleBridge[] = [];
  let cur: PlannerSample[] = [];
  for (const s of sorted) {
    if (cur.length) {
      const prev = cur[cur.length - 1];
      const span = s.captured_at - prev.captured_at;
      if (span > gapSec) {
        bridges.push({ from: prev, to: s, span, flat: Math.abs(prev.remaining_percent - s.remaining_percent) < FLAT_EPS });
        runs.push(cur);
        cur = [];
      }
    }
    cur.push(s);
  }
  if (cur.length) runs.push(cur);
  return { runs, bridges };
}

/** 把连续段重新接起来：keep 为真的缺口不断开（如图上把两端剩余相同的缺口画成平线） */
export function joinRuns(split: SampleSplit, keep: (bridge: SampleBridge) => boolean): PlannerSample[][] {
  const out: PlannerSample[][] = [];
  let cur: PlannerSample[] = [];
  split.runs.forEach((run, i) => {
    if (cur.length && keep(split.bridges[i - 1])) {
      cur = cur.concat(run);
      return;
    }
    if (cur.length) out.push(cur);
    cur = run;
  });
  if (cur.length) out.push(cur);
  return out;
}

/** 某时刻是否落在采样缺口内（相邻两个采样间隔超过 gapSec）；首尾采样之外与只有单个采样时不算 */
export function inSampleGap(sorted: PlannerSample[], ts: number, gapSec: number): boolean {
  if (sorted.length < 2 || ts < sorted[0].captured_at || ts > sorted[sorted.length - 1].captured_at) return false;
  const [lo, hi] = neighborIndexes(sorted, ts);
  return sorted[hi].captured_at - sorted[lo].captured_at > gapSec;
}

export interface Range {
  a: number;
  b: number;
}

export interface UncoveredRange extends Range {
  /** 缺口两端有采样且剩余相同（画平线即可，不必标成未采集） */
  flat: boolean;
}

/**
 * 时间域内没有采样的时段：首个采样之前、末个采样到 now 之间，以及超过 gapSec 的采样缺口。
 * now 之后的未来时段不算，不足 gapSec 的首尾空档也不算。sorted 需已按时间升序且落在时间域内。
 */
export function uncoveredRanges(sorted: PlannerSample[], domain: Range, now: number, gapSec: number): UncoveredRange[] {
  const out: UncoveredRange[] = [];
  if (!(domain.b > domain.a)) return out;
  const push = (a: number, b: number, flat: boolean) => {
    const lo = Math.max(a, domain.a);
    const hi = Math.min(b, domain.b);
    if (hi - lo > gapSec) out.push({ a: lo, b: hi, flat });
  };
  for (const br of splitByGaps(sorted, gapSec).bridges) push(br.from.captured_at, br.to.captured_at, br.flat);
  const dataEnd = Math.min(now, domain.b);
  if (!sorted.length) {
    push(domain.a, dataEnd, false);
  } else {
    push(domain.a, sorted[0].captured_at, false);
    push(sorted[sorted.length - 1].captured_at, dataEnd, false);
  }
  return out.sort((x, y) => x.a - y.a);
}

/** 两组各自升序且互不重叠的区间的交集 */
export function intersectRanges(x: Range[], y: Range[]): Range[] {
  const out: Range[] = [];
  let i = 0;
  let j = 0;
  while (i < x.length && j < y.length) {
    const a = Math.max(x[i].a, y[j].a);
    const b = Math.min(x[i].b, y[j].b);
    if (b > a) out.push({ a, b });
    if (x[i].b < y[j].b) i++;
    else j++;
  }
  return out;
}

// ============================ 时间刻度 ============================

export interface TimeTick {
  ts: number;
  label: string;
}

type TickKind = 'minute' | 'hour' | 'halfday' | 'day';

interface TickStep {
  sec: number;
  kind: TickKind;
}

/** 由密到疏的候选步长：分钟级对齐钟表刻度，小时级对齐整点，12 小时级对齐 0 点 / 12 点，天级对齐本地 0 点 */
const TICK_STEPS: TickStep[] = [
  { sec: 60, kind: 'minute' },
  { sec: 120, kind: 'minute' },
  { sec: 300, kind: 'minute' },
  { sec: 600, kind: 'minute' },
  { sec: 900, kind: 'minute' },
  { sec: 1800, kind: 'minute' },
  { sec: 3600, kind: 'hour' },
  { sec: 7200, kind: 'hour' },
  { sec: 10800, kind: 'hour' },
  { sec: 21600, kind: 'hour' },
  { sec: 43200, kind: 'halfday' },
  { sec: 86400, kind: 'day' },
  { sec: 2 * 86400, kind: 'day' },
  { sec: 7 * 86400, kind: 'day' },
];

/** 把游标推进一个步长：按本地时间逐级累加，夏令时切换日也能落在整点 / 0 点 */
function advanceStep(d: Date, step: TickStep) {
  if (step.kind === 'minute') d.setMinutes(d.getMinutes() + step.sec / 60);
  else if (step.kind === 'hour') d.setHours(d.getHours() + step.sec / 3600);
  else if (step.kind === 'halfday') d.setHours(d.getHours() + 12);
  else d.setDate(d.getDate() + step.sec / 86400);
}

/** [a, b] 内对齐到步长刻度的时间戳（秒） */
function alignedTicks(a: number, b: number, step: TickStep): number[] {
  const d = new Date(a * 1000);
  if (step.kind === 'minute') {
    const m = step.sec / 60;
    d.setSeconds(0, 0);
    d.setMinutes(Math.floor(d.getMinutes() / m) * m);
  } else if (step.kind === 'hour') {
    const h = step.sec / 3600;
    d.setMinutes(0, 0, 0);
    d.setHours(Math.floor(d.getHours() / h) * h);
  } else if (step.kind === 'halfday') {
    d.setHours(d.getHours() < 12 ? 0 : 12, 0, 0, 0);
  } else {
    d.setHours(0, 0, 0, 0);
  }
  const out: number[] = [];
  // 最疏的步长下数十年也只有一个多世纪份的刻度；上限只为防御异常输入
  for (let guard = 0; d.getTime() <= b * 1000 && guard < 10000; guard++) {
    const ts = d.getTime() / 1000;
    if (ts >= a) out.push(ts);
    advanceStep(d, step);
  }
  return out;
}

function tickLabel(ts: number, step: TickStep): string {
  const d = new Date(ts * 1000);
  const date = `${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
  if (step.kind === 'day') return `${date} ${weekdayName(d)}`;
  const clock = `${pad(d.getHours())}:${pad(d.getMinutes())}`;
  if (step.kind === 'minute') return clock;
  // 小时级 / 12 小时级：0 点标日期以交代换日，其余只标时刻
  return d.getHours() === 0 ? date : `${date} ${clock}`;
}

/** 时间轴刻度：由密到疏取第一个不超过 maxTicks 个的步长；跨多天时落在本地 0 点并标注日期与星期 */
export function timeTicks(a: number, b: number, maxTicks = 6): TimeTick[] {
  if (!(b > a) || maxTicks < 1) return [];
  // 跨度不短于 4 天时最密到一天：再密只会挤满「12:00」，看不出按天的节奏
  const candidates = TICK_STEPS.filter((s) => s.sec >= (b - a >= 4 * 86400 ? 86400 : 0));
  const last = candidates[candidates.length - 1];
  const step = candidates.find((s) => alignedTicks(a, b, s).length <= maxTicks) ?? last;
  return alignedTicks(a, b, step).map((ts) => ({ ts, label: tickLabel(ts, step) }));
}

// ============================ 跨周期（近 N 天）====================

/** 多段计划曲线（各周期一段，按时间升序且互不重叠）中包含 ts 的那个周期；不在任何周期内为 null */
export function cycleSpanAt(curves: CurvePoint[][], ts: number): Range | null {
  for (const c of curves) {
    if (c.length < 2) continue;
    const start = c[0].ts;
    const end = c[c.length - 1].ts;
    if (ts < start) return null;
    if (ts <= end) return { a: start, b: end };
  }
  return null;
}

/** ts 所在周期的计划剩余与周期进度；不在任何周期内（或该周期没有窗口时长）为 null */
export function cyclePointAt(curves: CurvePoint[][], ts: number): { plan: number | null; progress: number | null } {
  const none = { plan: null, progress: null };
  for (const c of curves) {
    if (!c.length) continue;
    if (ts < c[0].ts) return none;
    const end = c[c.length - 1].ts;
    if (ts <= end) {
      const span = cycleSpanAt([c], ts);
      return { plan: planAt(c, ts), progress: span ? progressAt(ts, span.a, span.b) : null };
    }
  }
  return none;
}

/** 相邻采样间剩余上升超过该值（百分点）视为重置 / 额度恢复，与后端 events.rs 的 FULL_JUMP 一致 */
const RECOVERY_JUMP = 20;

/** 重置标记去重半径（秒） */
const MARK_MERGE_SECS = 600;

/**
 * 「近 N 天」视图里的重置位置：各周期计划曲线的起点，以及相邻采样间剩余大幅上升处。
 * 上升处若能由新采样的重置时间推出周期起点且落在两个采样之间就用它，否则取两个采样的中点；
 * 与已有标记相近的不重复，不晚于回看起点 since。
 */
export function resetMarks(sorted: PlannerSample[], curves: CurvePoint[][], since: number, windowMinutes: number | null): number[] {
  const marks: number[] = [];
  const add = (t: number) => {
    if (t > since + 60 && !marks.some((m) => Math.abs(m - t) < MARK_MERGE_SECS)) marks.push(t);
  };
  for (const c of curves) if (c.length) add(c[0].ts);
  for (let i = 1; i < sorted.length; i++) {
    const prev = sorted[i - 1];
    const cur = sorted[i];
    if (cur.remaining_percent - prev.remaining_percent < RECOVERY_JUMP) continue;
    let at = (prev.captured_at + cur.captured_at) / 2;
    if (cur.resets_at !== null && windowMinutes !== null) {
      const start = cur.resets_at - windowMinutes * 60;
      if (start >= prev.captured_at - 120 && start <= cur.captured_at + 120) at = start;
    }
    add(at);
  }
  return marks.sort((x, y) => x - y);
}

// ============================ 按日汇总 ============================

/** 剩余上升超过该值（百分点）记为当日出现重置 / 额度恢复，与后端 events.rs 的 PARTIAL_JUMP 一致 */
const DAY_RECOVERY_JUMP = 5;

export interface DaySummary {
  /** 本地日期 YYYY-MM-DD */
  day: string;
  count: number;
  firstAt: number;
  lastAt: number;
  /** 当日首个 / 末个采样的剩余（百分点） */
  startRemaining: number;
  endRemaining: number;
  minRemaining: number;
  /** 当日消耗（百分点）：相邻采样间剩余下降量之和；上升视为重置 / 恢复，不计入 */
  consumed: number;
  recovered: boolean;
  /** 当日内断档的采样缺口数（相邻采样间隔超过 gapSec），跨午夜的缺口记在后一天 */
  gaps: number;
}

/** 把有序采样按本地自然日汇总；时间升序输入，输出按日期升序 */
export function summarizeByDay(sorted: PlannerSample[], gapSec: number): DaySummary[] {
  const out: DaySummary[] = [];
  let cur: DaySummary | null = null;
  for (let i = 0; i < sorted.length; i++) {
    const s = sorted[i];
    const prev = i > 0 ? sorted[i - 1] : null;
    const key = dayKey(s.captured_at);
    if (!cur || cur.day !== key) {
      cur = {
        day: key,
        count: 0,
        firstAt: s.captured_at,
        lastAt: s.captured_at,
        startRemaining: s.remaining_percent,
        endRemaining: s.remaining_percent,
        minRemaining: s.remaining_percent,
        consumed: 0,
        recovered: false,
        gaps: 0,
      };
      out.push(cur);
    }
    cur.count++;
    cur.lastAt = s.captured_at;
    cur.endRemaining = s.remaining_percent;
    cur.minRemaining = Math.min(cur.minRemaining, s.remaining_percent);
    if (prev) {
      const delta = prev.remaining_percent - s.remaining_percent;
      if (delta > 0) cur.consumed += delta;
      else if (-delta >= DAY_RECOVERY_JUMP) cur.recovered = true;
      if (s.captured_at - prev.captured_at > gapSec) cur.gaps++;
    }
  }
  return out;
}

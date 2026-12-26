import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  actualAt,
  cyclePointAt,
  cycleSpanAt,
  daysModeLabel,
  defaultChartMode,
  fitYRange,
  gapThresholdSec,
  inSampleGap,
  intersectRanges,
  joinRuns,
  markerLimit,
  niceTicks,
  normalizeChartMode,
  pickMarkers,
  planAt,
  plannerWindowStart,
  placeTip,
  pointAt,
  progressAt,
  recentDomain,
  resetMarks,
  simplifyPoints,
  sortByCaptured,
  sortByTs,
  splitByGaps,
  summarizeByDay,
  supportsDaysMode,
  thinMarkers,
  timeTicks,
  tsAtX,
  uncoveredRanges,
} from './chartMath.ts';
import type { HoverPoint } from './chartMath.ts';
import type { CurvePoint, PlannerSample } from '../types.ts';

const WS = 1_797_400_000; // 窗口起点
const DUR = 7 * 86400;
const RE = WS + DUR; // 窗口结束

function curve(): CurvePoint[] {
  // 0% → 100%，三个点，中间点在 50%
  return [
    { ts: 0, plan_remaining: 0 },
    { ts: 100, plan_remaining: 50 },
    { ts: 200, plan_remaining: 100 },
  ];
}

test('simplifyPoints：共线点只留首尾，超出容差的拐点保留', () => {
  const x = (p: { x: number; y: number }) => p.x;
  const y = (p: { x: number; y: number }) => p.y;
  // 完全共线的三点 → 只保留首尾
  const collinear = [
    { x: 0, y: 0 },
    { x: 1, y: 1 },
    { x: 2, y: 2 },
  ];
  assert.deepEqual(simplifyPoints(collinear, x, y, 0.5), [collinear[0], collinear[2]]);
  // 中间点偏离直线 2px，容差 1px → 保留拐点
  const bend = [
    { x: 0, y: 0 },
    { x: 1, y: 2 },
    { x: 2, y: 0 },
  ];
  assert.deepEqual(simplifyPoints(bend, x, y, 1), bend);
  // 同一拐点，容差 3px → 视为冗余，只留首尾
  assert.deepEqual(simplifyPoints(bend, x, y, 3), [bend[0], bend[2]]);
});

test('simplifyPoints：少于三点或容差非正时原样返回', () => {
  const x = (p: { x: number; y: number }) => p.x;
  const y = (p: { x: number; y: number }) => p.y;
  const two = [
    { x: 0, y: 0 },
    { x: 5, y: 5 },
  ];
  assert.deepEqual(simplifyPoints(two, x, y, 1), two);
  const three = [
    { x: 0, y: 0 },
    { x: 1, y: 5 },
    { x: 2, y: 0 },
  ];
  assert.deepEqual(simplifyPoints(three, x, y, 0), three);
});

test('simplifyPoints：结果保持原顺序且不改动原数组', () => {
  const x = (p: { x: number; y: number }) => p.x;
  const y = (p: { x: number; y: number }) => p.y;
  const pts = [
    { x: 0, y: 0 },
    { x: 1, y: 0.2 },
    { x: 2, y: 5 },
    { x: 3, y: 0.2 },
    { x: 4, y: 0 },
  ];
  const snapshot = pts.slice();
  const out = simplifyPoints(pts, x, y, 1);
  assert.deepEqual(pts, snapshot); // 未改动原数组
  assert.deepEqual(out, [pts[0], pts[2], pts[4]]); // 保留尖峰，两侧小幅波动去掉
  for (let i = 1; i < out.length; i++) assert.ok(out[i].x > out[i - 1].x); // 顺序递增
});

test('planAt：空曲线、两端外侧与线性插值', () => {
  assert.equal(planAt([], 10), null);
  const c = curve();
  assert.equal(planAt(c, -5), 0);
  assert.equal(planAt(c, 500), 100);
  assert.equal(planAt(c, 0), 0);
  assert.equal(planAt(c, 200), 100);
  assert.equal(planAt(c, 50), 25);
  assert.equal(planAt(c, 150), 75);
  assert.equal(planAt(c, 100), 50);
});

test('sortByTs / sortByCaptured 返回有序副本且不改动原数组', () => {
  const c = curve();
  const shuffled = [c[2], c[0], c[1]];
  const sorted = sortByTs(shuffled);
  assert.deepEqual(sorted.map((p) => p.ts), [0, 100, 200]);
  assert.deepEqual(shuffled.map((p) => p.ts), [200, 0, 100]);
  const s = sortByCaptured([{ captured_at: 3 }, { captured_at: 1 }, { captured_at: 2 }]);
  assert.deepEqual(s.map((p) => p.captured_at), [1, 2, 3]);
});

/** 浮点边距计算会有尾差，用容差比较范围 */
function assertRange(actual: { a?: number; b?: number; min?: number; max?: number }, expected: Record<string, number>) {
  for (const key of Object.keys(expected)) {
    assert.ok(Math.abs((actual as Record<string, number>)[key] - expected[key]) < 1e-9, `${key}: 实际 ${(actual as Record<string, number>)[key]}，期望 ${expected[key]}`);
  }
}

test('recentDomain：从首个采样到 now，两侧留 2% 边距', () => {
  const now = WS + 100_000;
  // 左边距 99_000 × 2% = 1980 > 采样距起点的 1000，被夹到窗口起点
  assertRange(recentDomain(WS + 1000, WS, RE, now), { a: WS, b: now });
  // 采样离起点足够远时才留出左边距
  assertRange(recentDomain(WS + 100_000, WS, RE, WS + 200_000), { a: WS + 100_000 - 2000, b: WS + 200_000 });
  // 没有采样时从窗口起点开始
  assertRange(recentDomain(null, WS, RE, now), { a: WS, b: now });
});

test('recentDomain：now 已超过窗口结束则截到窗口结束', () => {
  const d = recentDomain(WS + 1000, WS, RE, RE + 5000);
  assert.equal(d.b, RE);
});

test('recentDomain：跨度不足时至少取 1 小时，仍不成立则退回整个窗口', () => {
  // 首个采样在 now 之后：b <= a → 取 a + 1h
  assertRange(recentDomain(WS + 100_000, WS, RE, WS + 1000), { a: WS + 100_000 - 3600 * 0.02, b: WS + 100_000 + 3600 });
  // 窗口本身不足 1 小时且采样在末尾：a + 1h 超出窗口 → 整个窗口
  const shortEnd = WS + 1800;
  assert.deepEqual(recentDomain(shortEnd, WS, shortEnd, WS + 100), { a: WS, b: shortEnd });
});

test('fitYRange：空数据、最小跨度、边距与 0–100 夹取', () => {
  assert.deepEqual(fitYRange([], 0.18), { min: 0, max: 100 });
  // 范围过窄时以中心撑开到 8 个百分点（46.5–54.5），再加 18% 边距
  assertRange(fitYRange([50, 51], 0.18), { min: 45.06, max: 55.94 });
  // 正常边距：span 40 → 上下各 40 × 0.18 = 7.2
  assertRange(fitYRange([30, 70], 0.18), { min: 22.8, max: 77.2 });
  // 夹到 0–100
  assert.deepEqual(fitYRange([2, 98], 0.18), { min: 0, max: 100 });
  // 不同组件使用不同边距
  assertRange(fitYRange([30, 70], 0.15), { min: 24, max: 76 });
});

test('niceTicks：步长取整且覆盖区间', () => {
  assert.deepEqual(niceTicks(0, 100), [0, 20, 40, 60, 80, 100]);
  assert.deepEqual(niceTicks(37.2, 61.9), [40, 45, 50, 55, 60]);
  // 跨度 8：raw = 2 → 步长 2
  assert.deepEqual(niceTicks(46.5, 54.5), [48, 50, 52, 54]);
  assert.deepEqual(niceTicks(5, 5), [5]);
});

function sample(at: number, remaining: number): PlannerSample {
  return { captured_at: at, used_percent: 100 - remaining, remaining_percent: remaining, resets_at: null, source: 'mock', is_real: false };
}

test('tsAtX：像素 → 时间戳，绘图区之外夹在时间域两端', () => {
  const d = { a: 1000, b: 2000 };
  assert.equal(tsAtX(40, d, 40, 200), 1000);
  assert.equal(tsAtX(240, d, 40, 200), 2000);
  assert.equal(tsAtX(140, d, 40, 200), 1500);
  assert.equal(tsAtX(0, d, 40, 200), 1000);
  assert.equal(tsAtX(999, d, 40, 200), 2000);
  // 宽度为 0 时不除零
  assert.equal(tsAtX(140, d, 40, 0), 1000);
});

test('actualAt：采样之间线性插值，采样范围之外无数据', () => {
  const s = [sample(100, 80), sample(200, 60), sample(300, 70)];
  assert.equal(actualAt([], 150), null);
  assert.equal(actualAt(s, 99), null);
  assert.equal(actualAt(s, 301), null);
  assert.equal(actualAt(s, 100), 80);
  assert.equal(actualAt(s, 300), 70);
  assert.equal(actualAt(s, 150), 70);
  assert.equal(actualAt(s, 250), 65);
  // 只有一个采样时仅在该时刻有值
  const one = [sample(100, 42)];
  assert.equal(actualAt(one, 100), 42);
  assert.equal(actualAt(one, 101), null);
});

test('progressAt：按窗口换算并夹在 0–1，窗口未知或时长非法时为 null', () => {
  assert.equal(progressAt(1000, 1000, 2000), 0);
  assert.equal(progressAt(1500, 1000, 2000), 0.5);
  assert.equal(progressAt(2000, 1000, 2000), 1);
  assert.equal(progressAt(500, 1000, 2000), 0);
  assert.equal(progressAt(2500, 1000, 2000), 1);
  assert.equal(progressAt(1500, null, 2000), null);
  assert.equal(progressAt(1500, 1000, null), null);
  assert.equal(progressAt(1500, 2000, 1000), null);
});

/** 插值有浮点尾差，用容差逐字段比较 */
function assertPoint(actual: HoverPoint, expected: HoverPoint) {
  assert.deepEqual(Object.keys(actual).sort(), Object.keys(expected).sort());
  for (const key of Object.keys(expected) as (keyof HoverPoint)[]) {
    const e = expected[key];
    const a = actual[key];
    if (e === null) assert.equal(a, null, key);
    else assert.ok(Math.abs((a as number) - e) < 1e-9, `${key}: 实际 ${a}，期望 ${e}`);
  }
}

test('pointAt：组合实际 / 计划 / 偏差 / 进度，实际缺失时偏差也为 null', () => {
  const curve: CurvePoint[] = [
    { ts: 1000, plan_remaining: 100 },
    { ts: 2000, plan_remaining: 0 },
  ];
  const s = [sample(1200, 90), sample(1800, 30)];
  assertPoint(pointAt(s, curve, 1500, 1000, 2000), { actual: 60, plan: 50, deviation: 10, progress: 0.5 });
  // 最后一个采样之后（如未来时点）：只有计划值
  assertPoint(pointAt(s, curve, 1900, 1000, 2000), { actual: null, plan: 10, deviation: null, progress: 0.9 });
  // 首个采样之前
  assertPoint(pointAt(s, curve, 1100, 1000, 2000), { actual: null, plan: 90, deviation: null, progress: 0.1 });
  // 没有计划曲线与窗口信息
  assertPoint(pointAt(s, [], 1500, null, null), { actual: 60, plan: null, deviation: null, progress: null });
});

// 提示框定位用：图 740×300，允许纵向范围避开顶部「现在」标签与底部 x 轴刻度
const BOX = { w: 740, h: 300, top: 26, bottom: 272 };
const TIP = [372, 134] as const;

test('placeTip：放得下时整体在参考线一侧，纵向以指针为中心且不出绘图区', () => {
  // 右侧刚好放得下
  assert.deepEqual(placeTip(356, 150, BOX, ...TIP), { left: 368, top: 83 });
  // 左侧刚好放得下
  assert.deepEqual(placeTip(384, 150, BOX, ...TIP), { left: 0, top: 83 });
  // 纵向夹在绘图区内：靠上不压「现在」标签，靠下不压 x 轴刻度
  assert.deepEqual(placeTip(100, 10, BOX, ...TIP), { left: 112, top: 26 });
  assert.deepEqual(placeTip(100, 295, BOX, ...TIP), { left: 112, top: 138 });
  // 提示框比绘图区还高：放宽到整个图框
  assert.deepEqual(placeTip(100, 150, BOX, 372, 260), { left: 112, top: 20 });
});

test('placeTip：两侧都放不下时放到指针下方 / 上方，不压指针；绘图区内放不下再放宽', () => {
  // 正中偏上：指针下方、绘图区内
  assert.deepEqual(placeTip(370, 10, BOX, ...TIP), { left: 0, top: 26 });
  // 正中：下方在绘图区放不下，但整个图框内放得下 → 仍放下方
  assert.deepEqual(placeTip(370, 150, BOX, ...TIP), { left: 0, top: 166 });
  // 靠下：翻到指针上方
  assert.deepEqual(placeTip(370, 290, BOX, ...TIP), { left: 0, top: 140 });
  // 提示框比图还大：怎么放都压指针，贴左上角且不出负坐标
  assert.deepEqual(placeTip(370, 150, BOX, 800, 400), { left: 0, top: 0 });
});

function pts(n: number) {
  return Array.from({ length: n }, (_, i) => ({ x: i * 10, y: i, at: 1000 + i * 60, remaining: 50, key: 1000 + i * 60 }));
}

test('pickMarkers：点数不足时全部保留，超出时等距抽稀并保留首尾', () => {
  const few = pts(5);
  assert.equal(pickMarkers(few, 8), few);
  const many = pts(2016);
  const picked = pickMarkers(many, 48);
  assert.ok(picked.length <= 48 && picked.length >= 47);
  assert.equal(picked[0].key, many[0].key);
  assert.equal(picked[picked.length - 1].key, many[many.length - 1].key);
  for (let i = 1; i < picked.length; i++) assert.ok(picked[i].key > picked[i - 1].key, '标记按键严格递增（无重复）');
  // 极端上限不除零
  assert.deepEqual(pickMarkers(many, 1).map((p) => p.key), [many[0].key]);
});

test('markerLimit：短窗口固定 8 个，长窗口约每天一个并封顶 16', () => {
  assert.equal(markerLimit(5 * 3600), 8);
  assert.equal(markerLimit(86400), 8);
  assert.equal(markerLimit(7 * 86400), 8);
  assert.equal(markerLimit(14 * 86400), 15);
  assert.equal(markerLimit(60 * 86400), 16);
});

test('thinMarkers：按像素间距剔除过近标记，保留首尾，窄区间不再堆叠', () => {
  const dense = Array.from({ length: 12 }, (_, i) => ({
    x: 318 + i * 2,
    y: i,
    at: 1000 + i * 60,
    remaining: 50,
    key: 1000 + i * 60,
  }));
  const thinned = thinMarkers(dense, 22);
  assert.deepEqual(thinned.map((p) => p.key), [dense[0].key, dense[dense.length - 1].key]);
  // 间距足够时保留全部
  const spread = pts(8).map((p) => ({ ...p, x: p.x * 3 }));
  assert.equal(thinMarkers(spread, 22).length, 8);
  // 间距不足时保留首尾，且任意相邻标记间距不小于阈值
  const narrow = pts(12);
  const out = thinMarkers(narrow, 22);
  assert.equal(out[0].key, narrow[0].key);
  assert.equal(out[out.length - 1].key, narrow[11].key);
  for (let i = 1; i < out.length; i++) assert.ok(out[i].x - out[i - 1].x >= 22);
  // 点数过少或阈值非正时原样返回
  assert.deepEqual(thinMarkers(pts(2), 22), pts(2));
  assert.deepEqual(thinMarkers(pts(5), 0), pts(5));
});

// ============================ 视图模式 ============================

test('视图模式：长窗口默认全周期并可切「近 N 天」，短窗口默认最近且不支持跨周期', () => {
  assert.equal(supportsDaysMode(10080), true);
  assert.equal(supportsDaysMode(1440), true);
  assert.equal(supportsDaysMode(300), false);
  assert.equal(supportsDaysMode(null), false);
  assert.equal(supportsDaysMode(undefined), false);
  assert.equal(defaultChartMode(10080), 'full');
  assert.equal(defaultChartMode(300), 'recent');
  assert.equal(defaultChartMode(null), 'recent');
  // 本地存储里的值
  assert.equal(normalizeChartMode('days', 10080), 'days');
  assert.equal(normalizeChartMode('recent', 300), 'recent');
  assert.equal(normalizeChartMode('full', 300), 'full');
  // 窗口不支持 / 值非法 → 默认视图
  assert.equal(normalizeChartMode('days', 300), 'recent');
  assert.equal(normalizeChartMode('week', 10080), 'full');
  assert.equal(normalizeChartMode(null, 10080), 'full');
  assert.equal(daysModeLabel(10080), '近 7 天');
  assert.equal(daysModeLabel(1440), '近 1 天');
  assert.equal(daysModeLabel(2160), '近 1.5 天');
  assert.equal(daysModeLabel(null), '近 0 天');
});

// ============================ 采样缺口 ============================

test('gapThresholdSec：采集间隔的 3 倍，至少 30 分钟；非法间隔按 5 分钟算', () => {
  assert.equal(gapThresholdSec(3), 1800);
  assert.equal(gapThresholdSec(5), 1800);
  assert.equal(gapThresholdSec(10), 1800);
  assert.equal(gapThresholdSec(20), 3600);
  assert.equal(gapThresholdSec(240), 43200);
  assert.equal(gapThresholdSec(0), 1800);
  assert.equal(gapThresholdSec(null), 1800);
  assert.equal(gapThresholdSec(undefined), 1800);
});

test('splitByGaps / joinRuns：按缺口切段并判断两端是否持平，可把持平缺口接回实线', () => {
  const s = [sample(1000, 80), sample(1300, 78), sample(9000, 78), sample(9300, 60), sample(9900, 60), sample(30000, 40)];
  const split = splitByGaps(s, 1800);
  assert.deepEqual(split.runs.map((r) => r.length), [2, 3, 1]);
  assert.deepEqual(
    split.bridges.map((b) => [b.from.captured_at, b.to.captured_at, b.span, b.flat]),
    [
      [1300, 9000, 7700, true], // 间隔 7700 > 1800，两端都是 78 → 持平
      [9900, 30000, 20100, false],
    ]
  );
  // 不动原数组
  assert.equal(s.length, 6);
  // 全部接回 / 只接回持平缺口 / 都不接
  assert.deepEqual(joinRuns(split, () => true).map((r) => r.length), [6]);
  assert.deepEqual(joinRuns(split, (b) => b.flat).map((r) => r.map((p) => p.captured_at)), [[1000, 1300, 9000, 9300, 9900], [30000]]);
  assert.deepEqual(joinRuns(split, () => false).map((r) => r.length), [2, 3, 1]);
  // 空输入与单点
  assert.deepEqual(splitByGaps([], 1800), { runs: [], bridges: [] });
  assert.deepEqual(splitByGaps([sample(5, 1)], 1800).runs, [[sample(5, 1)]]);
});

test('inSampleGap：落在超过阈值的相邻采样之间才算；首尾之外与单点不算', () => {
  const s = [sample(1000, 80), sample(1300, 78), sample(9000, 60), sample(9300, 58)];
  assert.equal(inSampleGap(s, 1150, 1800), false);
  assert.equal(inSampleGap(s, 5000, 1800), true);
  assert.equal(inSampleGap(s, 1300, 1800), true); // 恰在缺口左端的采样时刻：向右看就是缺口
  assert.equal(inSampleGap(s, 9150, 1800), false);
  assert.equal(inSampleGap(s, 999, 1800), false);
  assert.equal(inSampleGap(s, 9999, 1800), false);
  assert.equal(inSampleGap([sample(1000, 80)], 1000, 1800), false);
  assert.equal(inSampleGap([], 1000, 1800), false);
});

test('uncoveredRanges：首尾空档与断档缺口，持平缺口带 flat 标记，未来时段与短空档不算', () => {
  const s = [sample(20000, 80), sample(20300, 80), sample(70000, 80), sample(70300, 60)];
  const domain = { a: 0, b: 100000 };
  const all = uncoveredRanges(s, domain, 90000, 1800);
  assert.deepEqual(all, [
    { a: 0, b: 20000, flat: false },
    { a: 20300, b: 70000, flat: true }, // 缺口两端都是 80
    { a: 70300, b: 90000, flat: false }, // 截到 now，不含 now 之后的未来时段
  ]);
  // 缺口两端剩余不同的不是持平
  assert.deepEqual(uncoveredRanges([sample(20000, 80), sample(20300, 80), sample(70000, 30), sample(70300, 30)], domain, 90000, 1800), [
    { a: 0, b: 20000, flat: false },
    { a: 20300, b: 70000, flat: false },
    { a: 70300, b: 90000, flat: false },
  ]);
  // 没有采样：整个已过去的时段
  assert.deepEqual(uncoveredRanges([], domain, 90000, 1800), [{ a: 0, b: 90000, flat: false }]);
  // 首尾空档不足阈值时不标
  assert.deepEqual(uncoveredRanges([sample(1000, 80), sample(1300, 79)], domain, 2000, 1800), []);
  assert.deepEqual(uncoveredRanges([sample(1000, 80), sample(1300, 79)], domain, 5000, 1800), [{ a: 1300, b: 5000, flat: false }]);
  // 夹在时间域内；非法时间域返回空
  assert.deepEqual(uncoveredRanges([], { a: 5000, b: 6000 }, 9000, 100), [{ a: 5000, b: 6000, flat: false }]);
  assert.deepEqual(uncoveredRanges([], { a: 6000, b: 5000 }, 9000, 100), []);
});

test('intersectRanges：两组有序区间的交集', () => {
  const x = [
    { a: 0, b: 10 },
    { a: 20, b: 40 },
    { a: 50, b: 60 },
  ];
  const y = [
    { a: 5, b: 25 },
    { a: 30, b: 55 },
  ];
  assert.deepEqual(intersectRanges(x, y), [
    { a: 5, b: 10 },
    { a: 20, b: 25 },
    { a: 30, b: 40 },
    { a: 50, b: 55 },
  ]);
  assert.deepEqual(intersectRanges(x, []), []);
  // 全部重叠
  assert.deepEqual(intersectRanges([{ a: 0, b: 10 }], [{ a: 0, b: 10 }]), [{ a: 0, b: 10 }]);
});

// ============================ 时间刻度 ============================

/** 用本地时间构造时间戳，测试不依赖运行环境的时区 */
function at(day: number, hour: number, minute: number, sec = 0): number {
  return new Date(2026, 11, day, hour, minute, sec).getTime() / 1000;
}

test('timeTicks：跨多天时落在本地 0 点并标日期与星期；放不下时放宽步长', () => {
  const a = at(16, 9, 11, 51);
  const b = at(23, 9, 11, 51);
  const ticks = timeTicks(a, b, 8);
  assert.deepEqual(ticks.map((t) => t.label), ['12-17 周四', '12-18 周五', '12-19 周六', '12-20 周日', '12-21 周一', '12-22 周二', '12-23 周三']);
  for (const t of ticks) {
    const d = new Date(t.ts * 1000);
    assert.equal(d.getHours() * 3600 + d.getMinutes() * 60 + d.getSeconds(), 0, '刻度在本地 0 点');
    assert.ok(t.ts > a && t.ts < b);
  }
  // 只放得下 6 个：两天一个
  assert.deepEqual(timeTicks(a, b, 6).map((t) => t.label), ['12-18 周五', '12-20 周日', '12-22 周二']);
  // 放得下更多也不会比一天更密
  assert.equal(timeTicks(a, b, 20).length, 7);
});

test('timeTicks：不足两天时对齐整点，0 点只标日期', () => {
  const a = at(18, 9, 29, 9);
  const b = a + 36 * 3600;
  assert.deepEqual(timeTicks(a, b, 8).map((t) => t.label), ['12-18 12:00', '12-18 18:00', '12-19', '12-19 06:00', '12-19 12:00', '12-19 18:00']);
  // 两到四天：12 小时级，0 点标日期，正午标日期 + 时刻
  assert.deepEqual(timeTicks(a, a + 3 * 86400, 8).map((t) => t.label), ['12-18 12:00', '12-19', '12-19 12:00', '12-20', '12-20 12:00', '12-21']);
  // 满 4 天起按天
  assert.deepEqual(timeTicks(a, a + 4 * 86400, 8).map((t) => t.label), ['12-19 周六', '12-20 周日', '12-21 周一', '12-22 周二']);
});

test('timeTicks：几小时内对齐钟表刻度；参数非法时不产生刻度', () => {
  const a = at(19, 20, 8, 55);
  // 两小时：15 分钟一个
  assert.deepEqual(timeTicks(a, a + 2 * 3600, 8).map((t) => t.label), ['20:15', '20:30', '20:45', '21:00', '21:15', '21:30', '21:45', '22:00']);
  // 五小时：整点，跨过的 0 点标日期
  assert.deepEqual(timeTicks(a, a + 5 * 3600, 8).map((t) => t.label), ['12-19 21:00', '12-19 22:00', '12-19 23:00', '12-20', '12-20 01:00']);
  assert.deepEqual(timeTicks(5, 5, 8), []);
  assert.deepEqual(timeTicks(10, 5, 8), []);
  assert.deepEqual(timeTicks(0, 1000, 0), []);
});

// ============================ 跨周期（近 N 天）====================

function seg(a: number, b: number): CurvePoint[] {
  return [
    { ts: a, plan_remaining: 100 },
    { ts: b, plan_remaining: 5 },
  ];
}

test('cycleSpanAt / cyclePointAt：在某个周期内取该周期的计划值与进度，周期之外为 null', () => {
  const curves = [seg(1000, 2000), [seg(3000, 4000)[1]], seg(5000, 6000)];
  assert.deepEqual(cycleSpanAt(curves, 1500), { a: 1000, b: 2000 });
  assert.deepEqual(cycleSpanAt(curves, 3000), null); // 中间那段只有一个点，没有跨度
  assert.deepEqual(cycleSpanAt(curves, 5500), { a: 5000, b: 6000 });
  assert.equal(cycleSpanAt(curves, 999), null);
  assert.equal(cycleSpanAt(curves, 4500), null);
  assert.equal(cycleSpanAt(curves, 9999), null);
  assert.equal(cycleSpanAt([], 1500), null);
  // 第一个周期中点：计划 52.5，进度 0.5
  assert.deepEqual(cyclePointAt(curves, 1500), { plan: 52.5, progress: 0.5 });
  // 周期之间与之外
  assert.deepEqual(cyclePointAt(curves, 2500), { plan: null, progress: null });
  assert.deepEqual(cyclePointAt(curves, 500), { plan: null, progress: null });
  assert.deepEqual(cyclePointAt(curves, 7000), { plan: null, progress: null });
  // 空段被跳过；只有一个点的段有计划值但没有进度
  assert.deepEqual(cyclePointAt([[], [seg(3000, 4000)[1]]], 4000), { plan: 5, progress: null });
});

test('resetMarks：周期起点、剩余大幅上升处，相近的合并，早于回看起点的不要', () => {
  const curves = [seg(5000, 6000), seg(7000, 8000)];
  // 周期起点 5000 恰在回看起点上 → 不要；7000 要
  assert.deepEqual(resetMarks([], curves, 5000, null), [7000]);
  const s = [
    sample(1000, 100),
    sample(2000, 40),
    sample(2600, 90), // +50：上升处，新采样的重置时间能推出周期起点 2520（落在两采样之间）
    sample(3000, 95), // +5：不算
    sample(3600, 100), // +5：不算
  ].map((p, i) => (i === 2 ? { ...p, resets_at: 2520 + 7 * 86400 } : p));
  assert.deepEqual(resetMarks(s, [], 500, 7 * 1440), [2520]);
  // 推不出周期起点（没有重置时间）→ 取两个采样的中点
  assert.deepEqual(resetMarks(s.map((p) => ({ ...p, resets_at: null })), [], 500, null), [2300]);
  // 周期起点落在两个采样之外 → 不用
  const off = [
    sample(1000, 100),
    sample(2000, 40),
    { ...sample(2600, 90), resets_at: 1000 + 7 * 86400 },
  ];
  assert.deepEqual(resetMarks(off, [], 500, 7 * 1440), [2300]);
  // 与已有标记相近（10 分钟内）的不重复
  assert.deepEqual(resetMarks([sample(6900, 40), { ...sample(7100, 100), resets_at: 7040 + 7 * 86400 }], [seg(7000, 8000)], 500, 7 * 1440), [7000]);
});

// ============================ 按日汇总 ============================

test('summarizeByDay：按本地自然日汇总期初 / 期末 / 消耗，重置不计入消耗，缺口记在后一天', () => {
  const s = [
    sample(at(18, 9, 29), 68),
    sample(at(18, 10, 35), 68),
    sample(at(18, 16, 30), 66),
    sample(at(19, 13, 46), 66),
    sample(at(19, 14, 25), 65),
    sample(at(19, 15, 27), 50),
    sample(at(19, 18, 22), 50),
  ];
  const rows = summarizeByDay(s, 1800);
  assert.equal(rows.length, 2);
  assert.equal(rows[0].day, `2026-12-18`);
  assert.deepEqual(
    { count: rows[0].count, start: rows[0].startRemaining, end: rows[0].endRemaining, min: rows[0].minRemaining, consumed: rows[0].consumed, recovered: rows[0].recovered, gaps: rows[0].gaps },
    // 09:29 → 10:35 与 10:35 → 16:30 两处缺口
    { count: 3, start: 68, end: 66, min: 66, consumed: 2, recovered: false, gaps: 2 }
  );
  assert.equal(rows[1].day, `2026-12-19`);
  assert.deepEqual(
    { count: rows[1].count, start: rows[1].startRemaining, end: rows[1].endRemaining, min: rows[1].minRemaining, consumed: rows[1].consumed, recovered: rows[1].recovered, gaps: rows[1].gaps },
    // 跨午夜的缺口、13:46 → 14:25、14:25 → 15:27、15:27 → 18:22 四处缺口都记在 19 日
    { count: 4, start: 66, end: 50, min: 50, consumed: 16, recovered: false, gaps: 4 }
  );
  assert.deepEqual(summarizeByDay([], 1800), []);
});

test('summarizeByDay：当日重置后期末高于期初，消耗只累计下降部分', () => {
  const s = [sample(at(20, 1, 0), 10), sample(at(20, 1, 5), 100), sample(at(20, 2, 0), 90), sample(at(20, 2, 30), 92)];
  const [row] = summarizeByDay(s, 1800);
  assert.deepEqual({ start: row.startRemaining, end: row.endRemaining, consumed: row.consumed, recovered: row.recovered, gaps: row.gaps }, { start: 10, end: 92, consumed: 10, recovered: true, gaps: 1 });
});

test('plannerWindowStart：有窗口时长按重置时间反推，无时长时退回最早采样', () => {
  const samples = [{ captured_at: WS + 3600 }, { captured_at: WS + 7200 }];
  assert.equal(plannerWindowStart(RE, 300, samples), RE - 300 * 60);
  // 机场套餐：没有 window_minutes，用最早采样作为时间域起点
  assert.equal(plannerWindowStart(RE, null, samples), WS + 3600);
  assert.equal(plannerWindowStart(RE, undefined, []), null);
  assert.equal(plannerWindowStart(null, 300, samples), null);
  // 采样时间晚于重置时间（异常数据）时不画
  assert.equal(plannerWindowStart(WS, null, samples), null);
});

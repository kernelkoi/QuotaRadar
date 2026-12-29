import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  beijingDayKey,
  budgetExceedsRemaining,
  calculateClashBudget,
  chartDailyBudget,
  clashCardModel,
  cycleDaysLabel,
  cycleDeltaText,
  cycleResetText,
  cycleStartLabel,
  fmtBeijingDate,
  fmtBeijingDateTime,
  fmtBudgetBytes,
  fmtQuotaAmount,
  fmtQuotaPct,
  isBeijingMidnight,
  nextBeijingMidnight,
  nextMidnightText,
  numSizeClass,
  splitQuotaBytes,
  todayDeltaText,
  todayRangeLabel,
  type ClashBudget,
} from './clashBudget.ts';
import type { IntelItem, PoolView, QuotaDailyView } from './types.ts';
import { groupIntelByBeijingDay } from './intelGroup.ts';

const GB = 1024 ** 3;
const MB = 1024 ** 2;
const DAY = 86400;
/** 2026-12-01 00:00 北京时间（= 2026-11-30 16:00 UTC） */
const S0 = Date.UTC(2026, 10, 30, 16) / 1000;
/** 2026-12-26 12:00 北京时间 */
const NOW = S0 + 25 * DAY + 12 * 3600;

/** 相对误差容限（默认 1e-9）：字节级数值很大，不能用固定的绝对容差 */
function closeTo(actual: number | null, expected: number | null, rel = 1e-9): void {
  assert.ok(actual !== null, `期望 ${expected}，实际为 null`);
  assert.ok(expected !== null);
  const tol = Math.max(1e-9, Math.abs(expected!) * rel);
  assert.ok(Math.abs(actual! - expected!) <= tol, `期望 ${expected}，实际 ${actual}`);
}

interface PoolOpts {
  total?: number | null;
  used?: number | null;
  resetsAt?: number | null;
  minutes?: number | null;
  todayUsed?: number | null;
  todayDate?: string | null;
  dataStatus?: PoolView['data_status'];
  capturedAt?: number;
  platform?: string;
}

/** 默认：200 GB / 30 天周期（12-01 起），今天（12-26）无明细，数据实时 */
function clashPool(o: PoolOpts = {}): PoolView {
  const resetsAt = o.resetsAt === undefined ? S0 + 30 * DAY : o.resetsAt;
  const minutes = o.minutes === undefined ? 30 * 1440 : o.minutes;
  return {
    snapshot: {
      platform: o.platform ?? 'clash',
      pool_id: 'clash:test',
      pool_label: '测试机场 · 机场额度',
      plan_type: '订阅套餐',
      account_hint: null,
      windows: [
        {
          kind: 'billing',
          label: '本周期流量额度',
          used_percent: 0,
          remaining_percent: 100,
          window_minutes: null,
          resets_at: resetsAt,
        },
      ],
      reset_credits: null,
      captured_at: o.capturedAt ?? NOW,
      source: 'clash-panel',
      is_real: true,
      status: 'ok',
      error: null,
      total_bytes: o.total === undefined ? 200 * GB : o.total,
      used_bytes: o.used === undefined ? 0 : o.used,
    },
    source_label: '',
    data_status: o.dataStatus ?? 'live',
    data_status_text: '',
    windows: [
      {
        window: {
          kind: 'billing',
          label: '本周期流量额度',
          used_percent: 0,
          remaining_percent: 100,
          window_minutes: minutes,
          resets_at: resetsAt,
        },
        eval: null,
        pace: {
          sufficient_history: false,
          sample_count: 0,
          span_hours: 0,
          burn_per_hour: null,
          burn_per_day: null,
          required_per_hour: null,
          speed_ratio: null,
          eta_exhaust_at: null,
          projected_reset_remaining: null,
          exhausted_before_reset: null,
        },
        plan: { mode: 'uniform', phases: [], deviation_threshold_percent: 5, temp_boost: false },
        anchor: null,
        card_deadline: null,
      },
    ],
    intel_alert: null,
    ratio_estimate: null,
    today_used_bytes: o.todayUsed === undefined ? null : o.todayUsed,
    today_used_date: o.todayDate === undefined ? '2026-12-26' : o.todayDate,
  };
}

function budget(o: PoolOpts = {}, now = NOW): ClashBudget {
  const b = calculateClashBudget(clashPool(o), now);
  assert.ok(b, '机场额度池应能算出预算');
  return b!;
}

test('calculateClashBudget：非机场平台、总量缺失或为 0 时返回 null', () => {
  assert.equal(calculateClashBudget(clashPool({ platform: 'codex' }), NOW), null);
  assert.equal(calculateClashBudget(clashPool({ total: null }), NOW), null);
  assert.equal(calculateClashBudget(clashPool({ total: 0 }), NOW), null);
  assert.equal(calculateClashBudget(clashPool({ total: -1 }), NOW), null);
});

// ---------- 11.1 固定日预算 ----------

test('今日理想预算 = 套餐总量 ÷ 周期天数，全天固定、与已用量无关', () => {
  const expected = (200 * GB) / 30;
  // 凌晨 / 中午 / 傍晚 / 深夜：预算完全一致
  for (const [day, hour] of [
    [5, 1],
    [5, 12],
    [10, 18],
    [25, 23],
  ] as const) {
    const now = S0 + day * DAY + hour * 3600;
    const b = budget({}, now);
    closeTo(b.today.idealBytes, expected);
  }
  // 今日已用变化：预算不变
  for (const todayUsed of [null, 0, 2 * GB, 8.2 * GB, 20 * GB, 190 * GB]) {
    closeTo(budget({ todayUsed }).today.idealBytes, expected);
  }
  // 累计已用变化（含已超出理想 = 历史欠额、远低于理想 = 历史冗余）：预算不变
  for (const used of [0, 10 * GB, 60 * GB, 100 * GB, 150 * GB, 195 * GB]) {
    closeTo(budget({ used }).today.idealBytes, expected);
  }
  // 剩余很少 / 剩余天数很短时也不改成「剩余 ÷ 剩余天数」
  closeTo(budget({ used: 199.9 * GB }, S0 + 29.9 * DAY).today.idealBytes, expected);
});

test('今日预算不是「每日预算 × 当日时间进度」', () => {
  const a = budget({}, S0 + 25 * DAY + 1 * 3600).today.idealBytes;
  const b = budget({}, S0 + 25 * DAY + 23 * 3600 + 59 * 60).today.idealBytes;
  assert.equal(a, b);
});

// ---------- 11.2 本期理想进度 ----------

test('本期理想已用按周期进度线性推进：0 / 50 / 100 / 120 GB', () => {
  closeTo(budget({}, S0).cycle.idealUsedBytes, 0);
  closeTo(budget({}, S0 + 7.5 * DAY).cycle.idealUsedBytes, 50 * GB);
  closeTo(budget({}, S0 + 15 * DAY).cycle.idealUsedBytes, 100 * GB);
  closeTo(budget({}, S0 + 18 * DAY).cycle.idealUsedBytes, 120 * GB);
  assert.equal(budget({}, S0).cycle.progressPct, 0);
  closeTo(budget({}, S0 + 15 * DAY).cycle.progressPct, 50);
  // 重置前一刻仍在旧周期内，接近 100%
  const last = budget({}, S0 + 30 * DAY - 1).cycle;
  closeTo(last.progressPct, 100, 1e-6); // 差 1 秒到重置：99.99996%
  closeTo(last.idealUsedBytes, 200 * GB, 1e-6);
});

test('到达重置时间后不再使用旧周期：进度、理想、今日预算全部置空', () => {
  for (const now of [S0 + 30 * DAY, S0 + 30 * DAY + 3600]) {
    const b = budget({}, now);
    assert.equal(b.cycle.windowEnded, true);
    assert.equal(b.cycle.progressPct, null);
    assert.equal(b.cycle.idealUsedBytes, null);
    assert.equal(b.cycle.delta, null);
    assert.equal(b.today.idealBytes, null);
    assert.equal(b.today.delta, null);
    assert.equal(b.resetInSec, null);
    assert.equal(b.sustainableDailyBytes, null);
    // 真实用量与剩余仍然展示
    assert.equal(b.cycle.totalBytes, 200 * GB);
    assert.equal(b.cycle.usedBytes, 0);
  }
});

test('进度夹在 0..100，周期起点晚于当前时间时不计算', () => {
  // 当前时间早于周期开始（起点在未来）：不计算理想
  const b = calculateClashBudget(clashPool({ minutes: 40 * 1440, resetsAt: S0 + 70 * DAY }), S0 + 25 * DAY);
  assert.ok(b);
  assert.equal(b!.cycle.progressPct, null);
  assert.equal(b!.cycle.idealUsedBytes, null);
  assert.equal(b!.today.idealBytes, null);
});

// ---------- 11.3 差额 ----------

test('本期差额：可多用 6.10 GB / 已超用 10 GB / 与理想持平', () => {
  const at18 = S0 + 18 * DAY;
  const saved = budget({ used: 113.9 * GB }, at18).cycle;
  closeTo(saved.idealUsedBytes, 120 * GB, 1e-6);
  assert.equal(cycleDeltaText(saved.delta!), '可多用 6.10 GB');
  assert.equal(saved.delta!.tone, 'ok');
  const over = budget({ used: 130 * GB }, at18).cycle;
  assert.equal(cycleDeltaText(over.delta!), '已超用 10 GB');
  assert.equal(over.delta!.tone, 'warn');
  assert.ok(over.delta!.bytes < 0);
  const even = budget({ used: 120 * GB }, at18).cycle;
  assert.equal(cycleDeltaText(even.delta!), '与理想持平');
  assert.equal(even.delta!.tone, 'muted');
});

test('今日差额：还可用 4.67 GB / 已超用 1.53 GB / 与理想持平 / 300%', () => {
  const low = budget({ todayUsed: 2 * GB }).today;
  assert.equal(todayDeltaText(low.delta!), '还可用 4.67 GB');
  assert.equal(low.delta!.tone, 'ok');
  closeTo(low.usedPct, 30);
  const high = budget({ todayUsed: 8.2 * GB }).today;
  assert.equal(todayDeltaText(high.delta!), '已超用 1.53 GB');
  assert.equal(high.delta!.tone, 'warn');
  closeTo(high.usedPct, 123, 1e-6);
  const even = budget({ todayUsed: (200 * GB) / 30 }).today;
  assert.equal(todayDeltaText(even.delta!), '与理想持平');
  assert.equal(even.delta!.tone, 'muted');
  const triple = budget({ todayUsed: 20 * GB }).today;
  closeTo(triple.usedPct, 300, 1e-9);
  assert.equal(fmtQuotaPct(triple.usedPct), '300%');
});

// ---------- 11.4 四种联动状态：两组差额相互独立 ----------

test('本期与今日差额相互独立，四种组合各自取色', () => {
  const at18 = S0 + 18 * DAY;
  const combos = [
    { used: 100 * GB, todayUsed: 2 * GB, cycle: 'under', today: 'under' },
    { used: 100 * GB, todayUsed: 8.2 * GB, cycle: 'under', today: 'over' },
    { used: 130 * GB, todayUsed: 2 * GB, cycle: 'over', today: 'under' },
    { used: 130 * GB, todayUsed: 8.2 * GB, cycle: 'over', today: 'over' },
  ] as const;
  for (const c of combos) {
    const b = budget({ used: c.used, todayUsed: c.todayUsed, todayDate: '2026-12-19' }, at18);
    assert.equal(b.cycle.delta!.state, c.cycle, `本期 ${c.cycle}`);
    assert.equal(b.today.delta!.state, c.today, `今日 ${c.today}`);
    assert.equal(b.cycle.delta!.tone, c.cycle === 'under' ? 'ok' : 'warn');
    assert.equal(b.today.delta!.tone, c.today === 'under' ? 'ok' : 'warn');
  }
});

// ---------- 11.5 周期与时间 ----------

test('周期 28 / 29 / 30 / 31 天与自定义周期：预算 = 总量 ÷ 实际天数', () => {
  for (const days of [28, 29, 30, 31]) {
    const b = budget({ minutes: days * 1440, resetsAt: S0 + days * DAY });
    assert.equal(b.cycle.days, days);
    closeTo(b.today.idealBytes, (200 * GB) / days);
  }
  // 自定义（真实数据：49490 分钟 ≈ 34.37 天，重置时刻不是整点）
  const minutes = 49490;
  const custom = budget({ minutes, resetsAt: S0 + minutes * 60 }, S0 + 25 * DAY + 3600);
  assert.equal(custom.cycle.days, minutes / 1440);
  closeTo(custom.today.idealBytes, (200 * GB) / (minutes / 1440));
  assert.equal(custom.cycle.start, S0);
  assert.equal(isBeijingMidnight(custom.cycle.start), true);
  assert.equal(isBeijingMidnight(custom.cycle.end!), false);
  // 真实数据：时长按整分钟推算后起点落在零点后 33 秒，仍按「只精确到日期」处理
  const truncatedStart = 1799023833 - 49490 * 60;
  assert.equal(truncatedStart - S0, 33);
  assert.equal(isBeijingMidnight(truncatedStart), true);
  assert.equal(cycleStartLabel(truncatedStart), '2026-12-01');
  assert.equal(isBeijingMidnight(S0 + 59), true);
  assert.equal(isBeijingMidnight(S0 + 60), false);
  // 周期跨月、跨年：2026-11-20 → 2026-12-20、2026-12-15 → 2027-01-15
  const nov20 = Date.UTC(2026, 10, 19, 16) / 1000;
  closeTo(budget({ minutes: 30 * 1440, resetsAt: nov20 + 30 * DAY }, nov20 + 10 * DAY).today.idealBytes, (200 * GB) / 30);
  const dec15 = Date.UTC(2026, 11, 14, 16) / 1000;
  closeTo(budget({ minutes: 31 * 1440, resetsAt: dec15 + 31 * DAY }, dec15 + 20 * DAY).cycle.idealUsedBytes, 200 * GB * (20 / 31));
  // 闰年二月：2028-02-01 → 2028-03-01 共 29 天
  const feb1 = Date.UTC(2028, 1, 31, 16) / 1000;
  const leap = budget({ minutes: 29 * 1440, resetsAt: feb1 + 29 * DAY }, feb1 + 14 * DAY);
  assert.equal(leap.cycle.days, 29);
  closeTo(leap.today.idealBytes, (200 * GB) / 29);
});

test('北京时间零点切换：昨天的用量不会被当成今天的数据，预算保持不变', () => {
  const pool = clashPool({ todayUsed: 5 * GB, todayDate: '2026-12-26' });
  const before = calculateClashBudget(pool, S0 + 25 * DAY + DAY - 1);
  assert.equal(beijingDayKey(S0 + 25 * DAY + DAY - 1), '2026-12-26');
  assert.equal(before!.today.usedBytes, 5 * GB);
  assert.equal(before!.today.staleDate, false);
  const after = calculateClashBudget(pool, S0 + 26 * DAY);
  assert.equal(beijingDayKey(S0 + 26 * DAY), '2026-12-27');
  assert.equal(after!.today.usedBytes, null);
  assert.equal(after!.today.usedPct, null);
  assert.equal(after!.today.delta, null);
  assert.equal(after!.today.staleDate, true);
  // 预算不依赖当日时间，也不依赖日期切换
  assert.equal(after!.today.idealBytes, before!.today.idealBytes);
  // 明细日期字段缺失时同样不把数据当成今天
  const undated = calculateClashBudget(clashPool({ todayUsed: 5 * GB, todayDate: null }), NOW);
  assert.equal(undated!.today.usedBytes, null);
  assert.equal(undated!.today.staleDate, true);
});

test('beijingDayKey / nextBeijingMidnight：只按 UTC+8 计算，与系统时区无关', () => {
  // 2026-12-26 23:59:59 北京时间 = 15:59:59 UTC
  const t = Date.UTC(2026, 11, 26, 15, 59, 59) / 1000;
  assert.equal(beijingDayKey(t), '2026-12-26');
  assert.equal(beijingDayKey(t + 1), '2026-12-27');
  assert.equal(beijingDayKey(0), '1970-01-01');
  // 1969-12-31 23:59:59 北京时间（= 15:59:59 UTC）
  assert.equal(beijingDayKey(-28801), '1969-12-31');
  // 下一个零点严格晚于当前时刻，距离不超过一天；整点时返回下一天
  assert.equal(nextBeijingMidnight(t), t + 1);
  assert.equal(beijingDayKey(nextBeijingMidnight(t)), '2026-12-27');
  const midnight = Date.UTC(2026, 11, 26, 16) / 1000;
  assert.equal(nextBeijingMidnight(midnight), midnight + DAY);
  for (const off of [0, 3600, 12 * 3600, 86399]) {
    const n = nextBeijingMidnight(midnight - 7 * 3600 + off);
    assert.ok(n > midnight - 7 * 3600 + off && n - (midnight - 7 * 3600 + off) <= DAY);
    assert.equal(isBeijingMidnight(n), true);
  }
  assert.equal(fmtBeijingDate(midnight), '2026-12-27');
  assert.equal(fmtBeijingDateTime(midnight), '2026-12-27 00:00');
  assert.equal(fmtBeijingDateTime(midnight + 8 * 3600 + 5 * 60), '2026-12-27 08:05');
  assert.equal(fmtBeijingDateTime(null), '—');
});

test('情报时间线分组：按北京时间日期分日，与系统时区无关（IntelView 复用 beijingDayKey）', () => {
  const item = (posted_at: number): IntelItem => ({ uid: `u${posted_at}`, source: 'tokenusage.dev', platform: 'codex', post_id: 'p', url: 'https://tokenusage.dev/resets', event_type: 'official_reset', reset_type: null, title: 't', summary: 's', posted_at, discovered_at: posted_at, credibility: 'community', is_read: false });
  // 2026-12-26 23:59:59 北京时间 = 15:59:59 UTC：归 12-26；下一秒归 12-27
  const late = Date.UTC(2026, 11, 26, 15, 59, 59) / 1000;
  const early = late + 1;
  const groups = groupIntelByBeijingDay([item(early), item(late), item(late)]);
  assert.deepEqual(groups.map((g) => g.date), ['2026-12-27', '2026-12-26']);
  assert.deepEqual(groups[1].list.map((i) => i.uid), [`u${late}`, `u${late}`]);
  assert.equal(groups[0].list.length, 1);
  assert.deepEqual(groupIntelByBeijingDay([]), []);
});

test('时间与说明文案：周期起点、重置倒计时、今日统计范围', () => {
  // 起点恰好是零点：只知道日期，不写成精确到分
  assert.equal(cycleStartLabel(S0), '2026-12-01');
  assert.equal(cycleStartLabel(S0 + 8 * 3600 + 50 * 60 + 33), '2026-12-01 08:50');
  assert.equal(cycleStartLabel(null), '暂无法确定');
  // NOW = 第 26 天 12:00，距 30 天周期的重置还有 4 天 12 小时
  assert.equal(cycleResetText(budget()), '4 天 12 小时后重置');
  assert.equal(cycleResetText(budget({}, S0 + 30 * DAY)), '');
  assert.equal(nextMidnightText(NOW), '距零点 12 小时 0 分');
  assert.equal(nextMidnightText(S0 + 25 * DAY + 23 * 3600 + 59 * 60), '距零点 1 分 0 秒');
  assert.equal(todayRangeLabel(NOW), '2026-12-26 00:00 – 24:00（北京时间）');
  assert.equal(cycleDaysLabel(30), '30 天');
  assert.equal(cycleDaysLabel(49490 / 1440), '34.37 天');
  assert.equal(cycleDaysLabel(null), '未知');
  // 预算余额超过真实剩余：提示；套餐耗尽另有提示，不再算作这种情况
  assert.equal(budgetExceedsRemaining(budget({ used: 198 * GB, todayUsed: 1 * GB })), true);
  assert.equal(budgetExceedsRemaining(budget({ used: 100 * GB, todayUsed: 1 * GB })), false);
  assert.equal(budgetExceedsRemaining(budget({ used: 205 * GB, todayUsed: 1 * GB })), false);
  assert.equal(budgetExceedsRemaining(budget({ used: 100 * GB, todayUsed: null })), false);
});

test('周期信息不完整：保留总量 / 已用 / 剩余，理想与差额暂无法计算', () => {
  // 缺周期时长：不知道周期起点
  const noMinutes = budget({ used: 40 * GB, minutes: null, todayUsed: 3 * GB });
  assert.equal(noMinutes.cycle.totalBytes, 200 * GB);
  assert.equal(noMinutes.cycle.usedBytes, 40 * GB);
  assert.equal(noMinutes.cycle.remainingBytes, 160 * GB);
  closeTo(noMinutes.cycle.usedPct, 20);
  assert.equal(noMinutes.cycle.days, null);
  assert.equal(noMinutes.cycle.start, null);
  assert.equal(noMinutes.cycle.progressPct, null);
  assert.equal(noMinutes.cycle.idealUsedBytes, null);
  assert.equal(noMinutes.cycle.delta, null);
  assert.equal(noMinutes.today.idealBytes, null);
  assert.equal(noMinutes.today.usedBytes, 3 * GB);
  assert.equal(noMinutes.today.usedPct, null);
  assert.equal(noMinutes.today.delta, null);
  // 重置倒计时仍可展示
  assert.equal(noMinutes.resetInSec, 30 * DAY - (25 * DAY + 12 * 3600));
  // 缺重置时间
  const noReset = budget({ used: 40 * GB, resetsAt: null });
  assert.equal(noReset.cycle.end, null);
  assert.equal(noReset.cycle.days, 30);
  assert.equal(noReset.cycle.start, null);
  assert.equal(noReset.cycle.progressPct, null);
  assert.equal(noReset.resetInSec, null);
  assert.equal(noReset.sustainableDailyBytes, null);
  assert.equal(noReset.daysLeft, null);
  // 时长为 0 或负数同样不计算
  assert.equal(budget({ minutes: 0 }).today.idealBytes, null);
  assert.equal(budget({ minutes: -1440 }).cycle.days, null);
});

test('周期切换后：快照仍是旧周期时不套用旧预算，新周期按新总量 / 新时长计算', () => {
  // 旧周期 200 GB / 30 天；新周期 300 GB / 31 天，重置时间后移
  const newStart = S0 + 30 * DAY;
  const fresh = budget({ total: 300 * GB, used: 5 * GB, minutes: 31 * 1440, resetsAt: newStart + 31 * DAY }, newStart + 2 * DAY);
  assert.equal(fresh.cycle.start, newStart);
  assert.equal(fresh.cycle.days, 31);
  closeTo(fresh.today.idealBytes, (300 * GB) / 31);
  closeTo(fresh.cycle.idealUsedBytes, (300 * GB) * (2 / 31));
  // 新周期数据尚未同步（时长还没重新推算出来）：不沿用旧周期的 30 天
  const unsynced = budget({ total: 300 * GB, used: 5 * GB, minutes: null, resetsAt: newStart + 31 * DAY }, newStart + 2 * DAY);
  assert.equal(unsynced.today.idealBytes, null);
  assert.equal(unsynced.cycle.idealUsedBytes, null);
  assert.equal(unsynced.cycle.remainingBytes, 295 * GB);
});

test('数据过期时：本期进度按采集时刻计算，理想与实际同一时刻比较', () => {
  const capturedAt = S0 + 10 * DAY;
  const stale = budget({ used: 50 * GB, dataStatus: 'stale', capturedAt }, S0 + 12 * DAY).cycle;
  closeTo(stale.progressPct, (10 / 30) * 100, 1e-9);
  closeTo(stale.idealUsedBytes, (200 * GB) / 3, 1e-6);
  assert.equal(stale.asOf, capturedAt);
  const errStale = budget({ used: 50 * GB, dataStatus: 'error_stale', capturedAt }, S0 + 12 * DAY).cycle;
  assert.equal(errStale.asOf, capturedAt);
  // 实时数据按当前时间
  const live = budget({ used: 50 * GB, dataStatus: 'live', capturedAt }, S0 + 12 * DAY).cycle;
  closeTo(live.progressPct, 40, 1e-9);
  assert.equal(live.asOf, S0 + 12 * DAY);
});

// ---------- 11.6 数据异常与显示 ----------

test('null 与 0 的区别：缺失不等于 0', () => {
  const missingUsed = budget({ used: null }).cycle;
  assert.equal(missingUsed.usedBytes, null);
  assert.equal(missingUsed.usedPct, null);
  assert.equal(missingUsed.remainingBytes, null);
  assert.equal(missingUsed.delta, null);
  assert.equal(missingUsed.exhausted, false);
  closeTo(missingUsed.idealUsedBytes, 200 * GB * (25.5 / 30));
  const zeroUsed = budget({ used: 0 }).cycle;
  assert.equal(zeroUsed.usedBytes, 0);
  assert.equal(zeroUsed.usedPct, 0);
  assert.equal(zeroUsed.remainingBytes, 200 * GB);
  assert.equal(zeroUsed.delta!.state, 'under');
  // 今日：无明细 → null（不是 0）；真实的 0 字节记录 → 0，且有完整的预算余额
  const noToday = budget({ todayUsed: null }).today;
  assert.equal(noToday.usedBytes, null);
  assert.equal(noToday.usedPct, null);
  assert.equal(noToday.delta, null);
  assert.ok(noToday.idealBytes !== null, '周期有效时仍给出今日理想预算');
  const zeroToday = budget({ todayUsed: 0 }).today;
  assert.equal(zeroToday.usedBytes, 0);
  assert.equal(zeroToday.usedPct, 0);
  assert.equal(todayDeltaText(zeroToday.delta!), '还可用 6.67 GB');
});

test('已用超过总量 / 套餐耗尽：比例超过 100%，剩余不出现负数', () => {
  const over = budget({ used: 206.4 * GB }).cycle;
  closeTo(over.usedPct, 103.2, 1e-9);
  assert.equal(fmtQuotaPct(over.usedPct), '103.2%');
  assert.equal(over.remainingBytes, 0);
  assert.equal(over.exhausted, true);
  const exact = budget({ used: 200 * GB }).cycle;
  assert.equal(exact.usedPct, 100);
  assert.equal(exact.remainingBytes, 0);
  assert.equal(exact.exhausted, true);
  const almost = budget({ used: 200 * GB - 1 }).cycle;
  assert.equal(almost.exhausted, false);
  assert.ok(almost.remainingBytes! > 0);
  assert.ok(Object.is(almost.remainingBytes, -0) === false);
});

test('今日预算余额超过套餐真实剩余：差额不截断，由调用方提示', () => {
  // 预算 6.67 GB，今日已用 1 GB → 预算余额 5.67 GB；套餐实际只剩 2 GB
  const b = budget({ used: 198 * GB, todayUsed: 1 * GB });
  assert.equal(b.cycle.remainingBytes, 2 * GB);
  assert.equal(b.cycle.exhausted, false);
  assert.equal(todayDeltaText(b.today.delta!), '还可用 5.67 GB');
  assert.ok(b.today.delta!.bytes > b.cycle.remainingBytes!, '预算余额大于真实剩余，差额本身不被截断');
  // 套餐耗尽时：预算余额照常计算（作为参考），耗尽标记为 true
  const gone = budget({ used: 205 * GB, todayUsed: 1 * GB });
  assert.equal(gone.cycle.exhausted, true);
  assert.equal(gone.today.delta!.state, 'under');
});

test('剩余时间日均可用 = 剩余 ÷ 剩余天数；不足一天或已耗尽时不折算', () => {
  const b = budget({ used: 100 * GB }, S0 + 20 * DAY);
  assert.equal(b.daysLeft, 10);
  closeTo(b.sustainableDailyBytes, 10 * GB);
  // 临近重置不足一天：不给折算值
  const soon = budget({ used: 100 * GB }, S0 + 30 * DAY - 6 * 3600);
  assert.equal(soon.daysLeft, 0.25);
  assert.equal(soon.sustainableDailyBytes, null);
  assert.equal(soon.resetInSec, 6 * 3600);
  // 已耗尽：日均可用 0
  closeTo(budget({ used: 200 * GB }).sustainableDailyBytes, 0);
});

test('格式化：字节、百分比、大小数字与差额文案', () => {
  assert.equal(fmtBudgetBytes(200 * GB), '200 GB');
  assert.equal(fmtBudgetBytes(113.9 * GB), '113.9 GB');
  assert.equal(fmtBudgetBytes(8.2 * GB), '8.20 GB');
  assert.equal(fmtBudgetBytes((200 * GB) / 30), '6.67 GB');
  assert.equal(fmtBudgetBytes(1.533 * GB), '1.53 GB');
  assert.equal(fmtBudgetBytes(256 * MB), '256 MB');
  assert.equal(fmtBudgetBytes(0.4 * MB), '<1 MB');
  assert.equal(fmtBudgetBytes(0), '0 MB');
  assert.equal(fmtBudgetBytes(null), '—');
  assert.equal(fmtBudgetBytes(Number.NaN), '—');
  assert.equal(fmtBudgetBytes(Number.POSITIVE_INFINITY), '—');
  assert.equal(fmtBudgetBytes(-5 * GB), '0 MB');
  // 拥有量（剩余等）去掉尾随零
  assert.equal(fmtQuotaAmount(2 * GB), '2 GB');
  assert.equal(fmtQuotaAmount(1.5 * GB), '1.5 GB');
  assert.equal(fmtQuotaAmount((200 * GB) / 30), '6.67 GB');
  assert.equal(fmtQuotaAmount(86.1 * GB), '86.1 GB');
  assert.equal(fmtQuotaAmount(200 * GB), '200 GB');
  assert.equal(fmtQuotaAmount(0.5 * GB), '512 MB');
  assert.equal(fmtQuotaAmount(0.4 * MB), '<1 MB');
  assert.equal(fmtQuotaAmount(0), '0 MB');
  assert.equal(fmtQuotaAmount(null), '—');
  assert.deepEqual(splitQuotaBytes(132.91 * GB), { value: '132.9', unit: 'GB' });
  assert.deepEqual(splitQuotaBytes(8.2 * GB), { value: '8.20', unit: 'GB' });
  assert.deepEqual(splitQuotaBytes(0.5 * GB), { value: '512', unit: 'MB' });
  assert.equal(fmtQuotaPct(123.004), '123%');
  assert.equal(fmtQuotaPct(56.95), '56.95%');
  assert.equal(fmtQuotaPct(56.5), '56.5%');
  assert.equal(fmtQuotaPct(0), '0%');
  assert.equal(fmtQuotaPct(100), '100%');
  assert.equal(fmtQuotaPct(300), '300%');
  assert.equal(fmtQuotaPct(null), '—');
  assert.equal(fmtQuotaPct(Number.NaN), '—');
  assert.equal(numSizeClass('132.9'), '');
  assert.equal(numSizeClass('1234.5'), '');
  assert.equal(numSizeClass('12345.6'), 'long');
});

test('差额近零：微小差额不显示成「可多用 0 MB」', () => {
  const tiny = budget({ todayUsed: (200 * GB) / 30 - 0.49 * MB }).today.delta!;
  assert.equal(tiny.state, 'even');
  assert.equal(todayDeltaText(tiny), '与理想持平');
  const small = budget({ todayUsed: (200 * GB) / 30 - 0.6 * MB }).today.delta!;
  assert.equal(todayDeltaText(small), '还可用 1 MB');
  const smallOver = budget({ todayUsed: (200 * GB) / 30 + 0.6 * MB }).today.delta!;
  assert.equal(todayDeltaText(smallOver), '已超用 1 MB');
  // 恰好持平：bytes 归零，不出现 -0
  const even = budget({ todayUsed: (200 * GB) / 30 }).today.delta!;
  assert.equal(even.bytes, 0);
  assert.equal(Object.is(even.bytes, -0), false);
});

test('极端输入下不产生 NaN / Infinity / -0', () => {
  const cases: PoolOpts[] = [
    { total: 1, used: 0, todayUsed: 0 },
    { total: 1, used: 1, todayUsed: 1 },
    { total: Number.MAX_SAFE_INTEGER, used: Number.MAX_SAFE_INTEGER, todayUsed: Number.MAX_SAFE_INTEGER },
    { total: 1024 ** 5, used: 1024 ** 5 - 1, minutes: 366 * 1440, resetsAt: S0 + 366 * DAY },
    { used: -(1024 ** 4) },
    { total: 0.5, used: 0.25 },
    { minutes: 1440, resetsAt: S0 + DAY, todayUsed: 0 },
    { minutes: 1439, resetsAt: S0 + 1439 * 60 },
    { minutes: 1, resetsAt: S0 + 60 },
  ];
  for (const c of cases) {
    const pool = clashPool(c);
    const now = c.minutes !== undefined && c.minutes !== null && c.minutes < 1440 ? S0 + 30 : S0 + 0.5 * DAY;
    const b = calculateClashBudget(pool, Math.min(now, (c.resetsAt ?? NOW) - 1));
    assert.ok(b, JSON.stringify(c));
    const walk = (v: unknown, path: string): void => {
      if (v === null || typeof v === 'string' || typeof v === 'boolean') return;
      if (typeof v === 'number') {
        assert.ok(Number.isFinite(v), `${path} 应为有限数：${v}`);
        assert.equal(Object.is(v, -0), false, `${path} 不应为 -0`);
        return;
      }
      if (typeof v === 'object' && v !== null) {
        for (const [k, x] of Object.entries(v)) walk(x, `${path}.${k}`);
      }
    };
    walk(b, 'b');
    assert.ok(b.cycle.remainingBytes === null || b.cycle.remainingBytes >= 0, '剩余不为负');
    for (const text of [cycleDeltaText(b.cycle.delta), todayDeltaText(b.today.delta)]) {
      assert.ok(!/NaN|Infinity|-0/.test(text), `文案含非法数值：${text}`);
    }
  }
});

test('chartDailyBudget：只在每日明细与额度快照属于同一周期时给出参考线预算', () => {
  const view = (over: Partial<QuotaDailyView> = {}): QuotaDailyView => ({
    available: true,
    source: '',
    error: null,
    plan_name: '测试',
    cycle_start: '2026-12-01',
    cycle_end: '2026-12-31',
    today: '2026-12-26',
    total_bytes: 200 * GB,
    used_bytes: 100 * GB,
    earliest_date: '2026-12-01',
    latest_date: '2026-12-26',
    days: [],
    note: '',
    ...over,
  });
  const b = budget({ used: 100 * GB });
  assert.equal(b.cycle.end, S0 + 30 * DAY);
  closeTo(chartDailyBudget(b, view()), (200 * GB) / 30);
  // 周期不一致（新周期快照 + 旧周期明细）：不套用
  assert.equal(chartDailyBudget(b, view({ cycle_end: '2027-01-31' })), null);
  assert.equal(chartDailyBudget(b, view({ available: false })), null);
  assert.equal(chartDailyBudget(b, null), null);
  assert.equal(chartDailyBudget(null, view()), null);
  // 周期信息缺失时没有预算
  assert.equal(chartDailyBudget(budget({ minutes: null }), view()), null);
  // 周期已结束（等待新数据）
  assert.equal(chartDailyBudget(budget({}, S0 + 31 * DAY), view()), null);
  // 周期已结束标记为 true 时，即使今日预算值仍在也不画参考线
  const endedMarked = { ...b, cycle: { ...b.cycle, windowEnded: true } };
  assert.notEqual(endedMarked.today.idealBytes, null);
  assert.equal(chartDailyBudget(endedMarked, view()), null);
});

test('clashCardModel：正常 / 今日超预算 / 套餐耗尽 / 周期结束 / 数据缺失时的卡片文案与取色', () => {
  // 本期有冗余、今日超预算：两栏各自取色
  const at18 = S0 + 18 * DAY;
  const at18_20 = at18 + 20 * 3600;
  const m = clashCardModel(budget({ used: 113.9 * GB, todayUsed: 8.2 * GB, todayDate: '2026-12-19' }, at18_20), at18_20);
  assert.equal(m.cycle.value, '113.9');
  assert.equal(m.cycle.unit, 'GB');
  assert.equal(m.cycle.sub, '已用 56.95%');
  closeTo(m.cycle.fill, 56.95);
  // 已过 18 天 20 小时（62.78%）→ 理想已用 125.6 GB
  closeTo(m.cycle.plan, (18 + 20 / 24) * (100 / 30));
  assert.equal(m.cycle.barClass, '');
  assert.equal(m.cycle.idealText, '125.6 GB');
  assert.equal(m.cycle.deltaText, '可多用 11.7 GB');
  assert.equal(m.cycle.deltaTone, 'ok');
  assert.equal(m.cycle.remainingText, '剩余 86.1 GB / 200 GB');
  assert.equal(m.cycle.resetText, '11 天 4 小时后重置');
  assert.equal(m.cycle.resetAtText, '北京时间 12-31 00:00');
  assert.equal(m.today.value, '8.20');
  assert.equal(m.today.sub, '已用 123%');
  assert.equal(m.today.fill, 100, '进度条填充最多 100%');
  assert.equal(m.today.barClass, 'is-over');
  assert.equal(m.today.idealText, '6.67 GB');
  assert.equal(m.today.deltaText, '已超用 1.53 GB');
  assert.equal(m.today.deltaTone, 'warn');
  assert.equal(m.today.lowWarning, '');
  assert.equal(m.today.referenceText, '');
  assert.equal(m.today.midnightText, '距零点 4 小时 0 分');
  // 套餐耗尽：红色优先提示，预算余额降为参考
  const gone = clashCardModel(budget({ used: 205 * GB, todayUsed: 1 * GB }), NOW);
  assert.equal(gone.cycle.exhausted, true);
  assert.equal(gone.cycle.barClass, 'is-exhausted');
  assert.equal(gone.cycle.sub, '已用 102.5%');
  assert.equal(gone.cycle.fill, 100);
  assert.equal(gone.today.deltaText, '套餐流量已用尽');
  assert.equal(gone.today.deltaTone, 'bad');
  assert.equal(gone.today.referenceText, '预算余额 5.67 GB（参考）');
  assert.equal(gone.today.lowWarning, '');
  // 预算余额超过套餐真实剩余：差额不截断，另给提示
  const low = clashCardModel(budget({ used: 198 * GB, todayUsed: 1 * GB }), NOW);
  assert.equal(low.today.lowWarning, '套餐仅剩 2 GB');
  assert.equal(low.today.deltaText, '还可用 5.67 GB');
  // 周期结束：等待新周期数据，不沿用旧周期预算
  const endNow = S0 + 30 * DAY + 60;
  const ended = clashCardModel(budget({ used: 150 * GB }, endNow), endNow);
  assert.equal(ended.cycle.windowEnded, true);
  assert.equal(ended.cycle.resetText, '周期已结束 · 等待新数据');
  assert.equal(ended.cycle.resetAtText, '');
  assert.equal(ended.cycle.deltaText, '等待新周期数据');
  assert.equal(ended.cycle.deltaTone, 'muted');
  assert.equal(ended.cycle.plan, null);
  assert.equal(ended.cycle.idealText, '—');
  assert.equal(ended.cycle.remainingText, '剩余 50 GB / 200 GB');
  assert.equal(ended.today.idealText, '—');
  assert.equal(ended.today.deltaText, '暂无法计算');
  // 周期结束但今日有明细：用量照常显示，预算与差额等待新周期数据
  const endedToday = clashCardModel(budget({ used: 150 * GB, todayUsed: 3 * GB, todayDate: '2026-12-31' }, endNow), endNow);
  assert.equal(endedToday.today.value, '3.00');
  assert.equal(endedToday.today.sub, '理想预算未知');
  assert.equal(endedToday.today.deltaText, '等待新周期数据');
  // 周期起点缺失：保留真实用量与剩余；理想值记为「—」，差额标签说明原因而不是重复「暂无法计算」
  const unknown = clashCardModel(budget({ used: 40 * GB, minutes: null }), NOW);
  assert.equal(unknown.cycle.value, '40');
  assert.equal(unknown.cycle.sub, '已用 20%');
  assert.equal(unknown.cycle.plan, null);
  assert.equal(unknown.cycle.idealText, '—');
  assert.equal(unknown.cycle.deltaText, '缺少周期起点，暂无法计算差额');
  assert.equal(unknown.cycle.deltaTone, 'muted');
  assert.equal(unknown.cycle.remainingText, '剩余 160 GB / 200 GB');
  assert.equal(unknown.cycle.resetText, '4 天 12 小时后重置');
  assert.equal(unknown.today.idealText, '—');
  assert.equal(unknown.today.deltaText, '暂无法计算');
  // 周期起点缺失但今日有明细：用量照常显示，预算与差额标为未知并说明原因
  const unknownToday = clashCardModel(budget({ used: 40 * GB, minutes: null, todayUsed: 3 * GB, todayDate: '2026-12-26' }), NOW);
  assert.equal(unknownToday.today.value, '3.00');
  assert.equal(unknownToday.today.sub, '理想预算未知');
  assert.equal(unknownToday.today.fill, 0);
  assert.equal(unknownToday.today.deltaText, '缺少周期起点，暂无法计算差额');
  assert.equal(unknownToday.today.deltaTone, 'muted');
  // 今日无明细：不按 0 处理；周期有效时仍给出预算。原因写在大数字旁，差额标签只说算不出来
  const none = clashCardModel(budget({ todayUsed: null }), NOW);
  assert.equal(none.today.value, '—');
  assert.equal(none.today.unit, '');
  assert.equal(none.today.sub, '暂无今日明细');
  assert.equal(none.today.fill, 0);
  assert.equal(none.today.barClass, '');
  assert.equal(none.today.deltaText, '暂无法计算');
  assert.equal(none.today.deltaTitle, '机场每日明细里还没有今天（北京时间）的记录，不按 0 处理');
  assert.equal(none.today.idealText, '6.67 GB');
  // 今日真实为 0：正常显示 0，并有完整的预算余额
  const zero = clashCardModel(budget({ todayUsed: 0 }), NOW);
  assert.equal(zero.today.value, '0');
  assert.equal(zero.today.unit, 'MB');
  assert.equal(zero.today.sub, '已用 0%');
  assert.equal(zero.today.deltaText, '还可用 6.67 GB');
  // 本期超用但未耗尽：橙色
  const over = clashCardModel(budget({ used: 130 * GB }, at18), at18);
  assert.equal(over.cycle.barClass, 'is-over');
  assert.equal(over.cycle.deltaTone, 'warn');
  assert.equal(over.cycle.deltaText, '已超用 10 GB');
  // 缺少重置时间
  const noReset = clashCardModel(budget({ resetsAt: null }), NOW);
  assert.equal(noReset.cycle.resetText, '缺少重置时间');
  assert.equal(noReset.cycle.resetAtText, '');
});

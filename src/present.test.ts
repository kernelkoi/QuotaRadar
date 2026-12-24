import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  barPlan,
  barTone,
  clashDailyAvg,
  clashDailyTooltip,
  clashIdealDelta,
  clashIdealTooltip,
  clashPerDayParts,
  clashTodayDelta,
  clashTodayLabel,
  clashTodayStatus,
  clashUsedLabel,
  fmtQuotaTotal,
  deviationDirText,
  deviationText,
  fmtQuotaBytes,
  isShortWindow,
  pctNumber,
  ratioBasisText,
  ratioMainText,
  ratioPctText,
  ratioTooltip,
  resetText,
  sourceShort,
  sourceShortOf,
  sourceTone,
  sourceToneOf,
  statusTone,
} from './present.ts';
import type { Pace, PlanConfig, PlanEval, PoolView, QuotaWindow, WindowView } from './types.ts';

function poolOf(source: string, dataStatus: PoolView['data_status']): PoolView {
  return {
    snapshot: {
      platform: 'antigravity',
      pool_id: 'gemini',
      pool_label: 'Gemini Models',
      plan_type: null,
      account_hint: null,
      windows: [],
      reset_credits: null,
      captured_at: 1_700_000_000,
      source,
      is_real: false,
      status: 'ok',
      error: null,
      total_bytes: null,
      used_bytes: null,
    },
    source_label: '',
    data_status: dataStatus,
    data_status_text: '',
    windows: [],
    intel_alert: null,
    ratio_estimate: null,
    today_used_bytes: null,
  };
}

const NO_PACE: Pace = {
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
};

const PLAN: PlanConfig = { mode: 'uniform', phases: [], deviation_threshold_percent: 5, temp_boost: false };

const NOW = 1_700_000_000;

function windowOf(window: Partial<QuotaWindow> = {}, evalView: PlanEval | null = null): WindowView {
  return {
    window: {
      kind: 'weekly',
      label: '周额度',
      used_percent: 60,
      remaining_percent: 40,
      window_minutes: 10_080,
      resets_at: NOW + 90_000,
      ...window,
    },
    eval: evalView,
    pace: NO_PACE,
    plan: PLAN,
    anchor: null,
    card_deadline: null,
  };
}

function evalOf(status: PlanEval['status'], deviation: number, windowEnded = false): PlanEval {
  return {
    progress: 0.5,
    elapsed_days: 3.5,
    total_days: 7,
    day_index: 4,
    actual_remaining: 40,
    actual_used: 60,
    raw_ideal_remaining: 50,
    plan_remaining: 36.825,
    deviation,
    status,
    today_budget: 7,
    threshold: 5,
    projected_reset_remaining: 3.2,
    window_ended: windowEnded,
    temp_boost: false,
    anchored: false,
    anchor_reason: null,
    anchor_at: null,
    plan_deadline: null,
    anchor_remaining: null,
  };
}

test('sourceShortOf 按来源给出短标签：真实采集 / 手动输入 / 模拟数据', () => {
  assert.equal(sourceShortOf('codex-app-server'), '真实采集');
  assert.equal(sourceShortOf('agy-cli'), '真实采集');
  assert.equal(sourceShortOf('manual'), '手动输入');
  assert.equal(sourceShortOf('mock'), '模拟数据');
  assert.equal(sourceShort(poolOf('manual', 'stale_manual')), '手动输入');
});

test('sourceTone 随数据状态变化：采集失败红色、过期 / 手动过期 / 模拟黄色、手动蓝色、其余绿色', () => {
  assert.equal(sourceTone(poolOf('agy-cli', 'error_stale')), 'err');
  assert.equal(sourceTone(poolOf('codex-app-server', 'stale')), 'warn');
  assert.equal(sourceTone(poolOf('manual', 'stale_manual')), 'warn');
  assert.equal(sourceTone(poolOf('mock', 'mock')), 'warn');
  assert.equal(sourceTone(poolOf('manual', 'manual')), 'info');
  assert.equal(sourceTone(poolOf('codex-app-server', 'live')), 'ok');
});

test('sourceToneOf 只看来源：模拟黄色、手动蓝色、其余绿色', () => {
  assert.equal(sourceToneOf('mock'), 'warn');
  assert.equal(sourceToneOf('manual'), 'info');
  assert.equal(sourceToneOf('codex-app-server'), 'ok');
  assert.equal(sourceToneOf('agy-cli'), 'ok');
});

test('statusTone 按计划状态取色', () => {
  assert.equal(statusTone('on_track'), 'ok');
  assert.equal(statusTone('under'), 'info');
  assert.equal(statusTone('fast'), 'warn');
  assert.equal(statusTone('over'), 'bad');
});

test('isShortWindow：不足 24 小时为短周期，空值不算', () => {
  assert.equal(isShortWindow(300), true);
  assert.equal(isShortWindow(1439), true);
  assert.equal(isShortWindow(1440), false);
  assert.equal(isShortWindow(10_080), false);
  assert.equal(isShortWindow(null), false);
  assert.equal(isShortWindow(undefined), false);
});

test('pctNumber 取整，有评估时用评估后的剩余', () => {
  assert.equal(pctNumber(windowOf({ remaining_percent: 12.5 })), '13');
  const wv = windowOf({ remaining_percent: 12.5 }, { ...evalOf('on_track', 0), actual_remaining: 39.4 });
  assert.equal(pctNumber(wv), '39');
});

test('deviationText 用正负区分多 / 少，无评估时为空', () => {
  assert.equal(deviationText(windowOf()), '');
  assert.equal(deviationText(windowOf({}, evalOf('on_track', 1.24))), '比计划多 1.2 pp');
  assert.equal(deviationText(windowOf({}, evalOf('fast', -3.45))), '比计划少 3.5 pp');
  assert.equal(deviationText(windowOf({}, evalOf('on_track', 0))), '比计划多 0.0 pp');
});

test('deviationDirText 按偏差符号给出方向，缺失为空', () => {
  assert.equal(deviationDirText(null), '');
  assert.equal(deviationDirText(6.2), '比计划多');
  assert.equal(deviationDirText(-6.2), '比计划少');
  // 显示为 0.0 pp 时不算多也不算少
  assert.equal(deviationDirText(0.04), '与计划一致');
});

test('barPlan / barTone：周期结束或无法评估时计划标记消失、额度条置灰', () => {
  assert.equal(barPlan(windowOf()), null);
  assert.equal(barTone(windowOf()), 'muted');
  assert.equal(barPlan(windowOf({}, evalOf('on_track', 0, true))), null);
  assert.equal(barTone(windowOf({}, evalOf('on_track', 0, true))), 'muted');
  assert.equal(barPlan(windowOf({}, evalOf('on_track', 0))), 36.825);
  assert.equal(barTone(windowOf({}, evalOf('fast', -5))), 'warn');
  assert.equal(barTone(windowOf({}, evalOf('over', -20))), 'bad');
});

test('resetText：缺少重置时间时明确提示，已过期按 0 秒处理', () => {
  assert.equal(resetText(windowOf({ resets_at: null }), NOW), '缺少重置时间');
  assert.equal(resetText(windowOf(), NOW), '1 天 1 小时后重置');
  assert.equal(resetText(windowOf({ resets_at: NOW - 3600 }), NOW), '0 秒后重置');
});

test('ratioMainText / ratioBasisText：换算文案与估算依据', () => {
  const est = {
    ratio: 0.157,
    short_span_pp: 178,
    weekly_span_pp: 28,
    interval_count: 13,
    first_at: NOW - 2 * 86400,
    last_at: NOW,
    cycle_min_ratio: null,
    cycle_max_ratio: null,
  };
  assert.equal(ratioMainText(est), '1 个完整 5 小时额度 ≈ 15.7% 周额度 · 约 6.4 个/周');
  assert.equal(ratioBasisText(est), '按本机 2 天历史采样估算');
  assert.equal(ratioPctText(est), '15.7%');
  assert.equal(ratioTooltip(est), '按本机 2 天历史采样估算 · 约 6.4 个/周');
  // 多个 5 小时周期时附带波动范围；跨度不足 1 天按 1 天显示
  const ranged = { ...est, last_at: NOW - 86400 + 3600, cycle_min_ratio: 0.217, cycle_max_ratio: 0.387 };
  assert.equal(ratioBasisText(ranged), '按本机 1 天历史采样估算 · 各 5 小时周期 21.7%–38.7%');
  assert.equal(ratioTooltip(ranged), '按本机 1 天历史采样估算 · 约 6.4 个/周 · 各 5 小时周期 21.7%–38.7%');
});

test('clashTodayDelta：今日剩余 / 今日超支带符号，无今日明细返回 null', () => {
  const GB = 1024 ** 3;
  const base = {
    perDayBytes: 17 * GB,
    remainingBytes: 60 * GB,
    totalBytes: 100 * GB,
    usedBytes: 40 * GB,
    daysLeft: 3.5,
    usedPct: 40,
    todayUsedBytes: 5 * GB,
    todayPct: (5 / 17) * 100,
    todayRemainingBytes: 12 * GB,
  };
  assert.deepEqual(clashTodayDelta(base), { bytes: 12 * GB, over: false, text: '今日剩余 12.0 GB' });
  assert.deepEqual(
    clashTodayDelta({ ...base, todayUsedBytes: 20 * GB, todayPct: (20 / 17) * 100, todayRemainingBytes: 0 }),
    { bytes: 3 * GB, over: true, text: '今日超支 3.00 GB' }
  );
  assert.equal(clashTodayDelta({ ...base, todayUsedBytes: null, todayPct: null, todayRemainingBytes: null }), null);
});

test('clashIdealDelta：理想累计已用 − 实际已用，正数还可以多用、负数已多用', () => {
  const GB = 1024 ** 3;
  const DAY = 86400;
  const NOW = 1_800_000_000;
  // 周期 10 天，已过 30%（3 天），总额 100 GB → 理想已用 30 GB
  const resetsAt = NOW + 7 * DAY;
  const pool = (used: number, opts: { minutes?: number | null; resetsAt?: number | null; platform?: string } = {}): PoolView => {
    const p = poolOf('clash-panel', 'live');
    return {
      ...p,
      snapshot: {
        ...p.snapshot,
        platform: opts.platform ?? 'clash',
        total_bytes: 100 * GB,
        used_bytes: used,
        windows: [
          {
            kind: 'billing',
            label: '套餐额度',
            used_percent: 0,
            remaining_percent: 0,
            window_minutes: opts.minutes === undefined ? 10 * 1440 : opts.minutes,
            resets_at: opts.resetsAt === undefined ? resetsAt : opts.resetsAt,
          },
        ],
      },
      windows: [
        {
          ...(p.windows[0] ?? ({} as WindowView)),
          window: {
            kind: 'billing',
            label: '套餐额度',
            used_percent: 0,
            remaining_percent: 0,
            window_minutes: opts.minutes === undefined ? 10 * 1440 : opts.minutes,
            resets_at: opts.resetsAt === undefined ? resetsAt : opts.resetsAt,
          },
        } as WindowView,
      ],
    };
  };
  // 实际已用 20 GB < 理想 30 GB → 还可以多用 10 GB
  const saved = clashIdealDelta(pool(20 * GB), NOW);
  assert.ok(saved);
  assert.equal(saved!.text, '还可以多用 10.0 GB');
  assert.equal(saved!.tone, 'ok');
  assert.ok(Math.abs(saved!.idealUsedBytes / GB - 30) < 1e-6);
  assert.ok(Math.abs(saved!.progressPct - 30) < 1e-6);
  assert.equal(
    clashIdealTooltip(saved!),
    '理想已用 30.0 GB（周期进度 30.0%）− 实际已用 20.0 GB；正数为还可以多用，负数为已超出理想'
  );
  // 实际已用 40 GB > 理想 30 GB → 已多用 10 GB
  const over = clashIdealDelta(pool(40 * GB), NOW);
  assert.equal(over!.text, '已多用 10.0 GB');
  assert.equal(over!.tone, 'warn');
  // 实际已用恰好等于理想已用 → 持平
  const flat = clashIdealDelta(pool(30 * GB), NOW);
  assert.equal(flat!.text, '与理想持平');
  assert.equal(flat!.tone, 'muted');
  // 缺周期时长、已到期、非机场平台返回 null
  assert.equal(clashIdealDelta(pool(20 * GB, { minutes: null }), NOW), null);
  assert.equal(clashIdealDelta(pool(20 * GB, { resetsAt: NOW - 60 }), NOW), null);
  assert.equal(clashIdealDelta(pool(20 * GB, { platform: 'antigravity' }), NOW), null);
});

test('clashDailyAvg：剩余额度 ÷ 剩余天数，附已用占比；缺数据或已到期返回 null', () => {
  const GB = 1024 ** 3;
  const clashPool = (total: number | null, used: number | null, resetsAt: number | null, todayUsed: number | null = null): PoolView => {
    const p = poolOf('clash-panel', 'live');
    return {
      ...p,
      today_used_bytes: todayUsed,
      snapshot: {
        ...p.snapshot,
        platform: 'clash',
        total_bytes: total,
        used_bytes: used,
        windows: [{ kind: 'billing', label: '本周期流量额度', used_percent: 0, remaining_percent: 0, window_minutes: null, resets_at: resetsAt }],
      },
    };
  };
  // 剩 60 GB，还有 3.5 天 → 约 17.14 GB/天；已用 40%；今天已用 5 GB
  const r = clashDailyAvg(clashPool(100 * GB, 40 * GB, NOW + 3.5 * 86400, 5 * GB), NOW);
  assert.ok(r);
  assert.ok(Math.abs(r!.perDayBytes / GB - 60 / 3.5) < 1e-6);
  assert.ok(Math.abs(r!.usedPct - 40) < 1e-9);
  assert.equal(r!.todayUsedBytes, 5 * GB);
  assert.ok(Math.abs(r!.todayPct! - (5 / (60 / 3.5)) * 100) < 1e-6);
  assert.ok(Math.abs(r!.todayRemainingBytes! / GB - (60 / 3.5 - 5)) < 1e-6);
  assert.equal(fmtQuotaBytes(r!.perDayBytes), '17.1 GB');
  assert.equal(fmtQuotaBytes(r!.todayUsedBytes!), '5.00 GB');
  assert.equal(clashDailyTooltip(r!), '剩余 60.0 GB ÷ 剩余 3.5 天，按到期前每天平均可用估算');
  // 没有今日明细时今日相关字段为 null
  const noToday = clashDailyAvg(clashPool(100 * GB, 40 * GB, NOW + 3.5 * 86400), NOW);
  assert.equal(noToday!.todayUsedBytes, null);
  assert.equal(noToday!.todayPct, null);
  assert.equal(noToday!.todayRemainingBytes, null);
  // 小于 1 GB 用 MB
  assert.equal(fmtQuotaBytes(0.5 * GB), '512 MB');
  assert.equal(fmtQuotaBytes(2.5 * GB), '2.50 GB');
  assert.deepEqual(clashPerDayParts(r!), { value: '17.1', unit: 'GB/天' });
  assert.deepEqual(
    clashPerDayParts({ perDayBytes: 0.5 * GB, remainingBytes: 0.5 * GB, totalBytes: GB, usedBytes: 0.5 * GB, daysLeft: 1, usedPct: 0, todayUsedBytes: null, todayPct: null, todayRemainingBytes: null }),
    { value: '512', unit: 'MB/天' }
  );
  // 套餐已用 / 今日已用文案与状态
  assert.equal(r!.totalBytes, 100 * GB);
  assert.equal(r!.usedBytes, 40 * GB);
  assert.equal(fmtQuotaTotal(200 * GB), '200 GB');
  assert.equal(fmtQuotaTotal(100.5 * GB), '100.5 GB');
  assert.equal(fmtQuotaTotal(0.5 * GB), '512 MB');
  assert.equal(clashUsedLabel(r!), '已用 40.0 GB / 100 GB（40.0%）');
  assert.equal(clashTodayLabel(r!), '今日已用 5.00 GB / 17.1 GB（29.2%）');
  assert.equal(clashTodayLabel(noToday!), '今日已用 —（暂无今日明细）');
  assert.deepEqual(clashTodayStatus(r!), { label: '正常', tone: 'ok' });
  assert.deepEqual(clashTodayStatus(noToday!), { label: '暂无明细', tone: 'muted' });
  assert.deepEqual(
    clashTodayStatus({ ...r!, todayPct: 120 }),
    { label: '今日偏快', tone: 'warn' }
  );
  assert.deepEqual(
    clashTodayStatus({ ...r!, todayPct: 150 }),
    { label: '今日超量', tone: 'bad' }
  );
  // 缺字节、缺到期时间、已到期、非机场平台均不显示
  assert.equal(clashDailyAvg(clashPool(null, null, NOW + 86400), NOW), null);
  assert.equal(clashDailyAvg(clashPool(100 * GB, 40 * GB, null), NOW), null);
  assert.equal(clashDailyAvg(clashPool(100 * GB, 40 * GB, NOW - 60), NOW), null);
  assert.equal(clashDailyAvg(poolOf('codex-app-server', 'live'), NOW), null);
});

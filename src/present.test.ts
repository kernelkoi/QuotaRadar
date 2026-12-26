import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  barPlan,
  barTone,
  deviationDirText,
  deviationText,
  fmtQuotaBytes,
  fmtQuotaTotal,
  isShortWindow,
  pctNumber,
  quotaBytesParts,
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

test('quotaBytesParts / fmtQuotaBytes / fmtQuotaTotal：字节额度统一按 1024 换算', () => {
  const GB = 1024 ** 3;
  assert.deepEqual(quotaBytesParts(0.5 * GB), { value: '512', unit: 'MB' });
  assert.deepEqual(quotaBytesParts(2.5 * GB), { value: '2.50', unit: 'GB' });
  assert.deepEqual(quotaBytesParts(17.14 * GB), { value: '17.1', unit: 'GB' });
  // 小于 1 GB 用 MB
  assert.equal(fmtQuotaBytes(0.5 * GB), '512 MB');
  assert.equal(fmtQuotaBytes(2.5 * GB), '2.50 GB');
  // 整数 GB 不带小数（200 GB），否则保留 1 位（100.5 GB）
  assert.equal(fmtQuotaTotal(200 * GB), '200 GB');
  assert.equal(fmtQuotaTotal(100.5 * GB), '100.5 GB');
  assert.equal(fmtQuotaTotal(0.5 * GB), '512 MB');
});

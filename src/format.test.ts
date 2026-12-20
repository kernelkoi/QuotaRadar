import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  clamp,
  dayKey,
  fmtBeijingShort,
  fmtDateTime,
  fmtDateWithWeekday,
  fmtDuration,
  fmtPct,
  fmtRelative,
  fmtSigned,
  fmtSignedPp,
  fmtProgress,
  fromLocalInput,
  pad,
  statusHint,
  statusLabel,
  toLocalInput,
  weekdayName,
} from './format.ts';
import type { PlanEval } from './types.ts';

test('fmtDuration 按剩余时长选择单位，负数与空值不 panic', () => {
  assert.equal(fmtDuration(null), '—');
  assert.equal(fmtDuration(undefined), '—');
  assert.equal(fmtDuration(-5), '0 秒');
  assert.equal(fmtDuration(0), '0 秒');
  assert.equal(fmtDuration(59), '59 秒');
  assert.equal(fmtDuration(60), '1 分 0 秒');
  assert.equal(fmtDuration(3599), '59 分 59 秒');
  assert.equal(fmtDuration(3600), '1 小时 0 分');
  assert.equal(fmtDuration(90_000), '1 天 1 小时');
});

test('fmtRelative 按差距选择粒度', () => {
  assert.equal(fmtRelative(null, 1000), '—');
  assert.equal(fmtRelative(1000, 1000), '刚刚');
  assert.equal(fmtRelative(950, 1000), '50 秒前');
  assert.equal(fmtRelative(700, 1000), '5 分钟前');
  assert.equal(fmtRelative(1000 - 3 * 3600, 1000), '3 小时前');
  assert.equal(fmtRelative(1000 - 2 * 86400, 1000), '2 天前');
});

test('fmtPct / fmtSigned 处理空值与符号', () => {
  assert.equal(fmtPct(12.345, 1), '12.3%');
  assert.equal(fmtPct(12, 0), '12%');
  assert.equal(fmtPct(null), '—');
  assert.equal(fmtPct(Number.NaN), '—');
  assert.equal(fmtSigned(1.23), '+1.2');
  assert.equal(fmtSigned(-1.23), '-1.2');
  assert.equal(fmtSigned(0), '+0.0');
});

test('fmtSignedPp / fmtProgress：缺失为 —，否则带单位', () => {
  assert.equal(fmtSignedPp(6.25), '+6.3 pp');
  assert.equal(fmtSignedPp(-1.23), '-1.2 pp');
  assert.equal(fmtSignedPp(null), '—');
  assert.equal(fmtSignedPp(Number.NaN), '—');
  assert.equal(fmtProgress(0.423), '42.3%');
  assert.equal(fmtProgress(1), '100.0%');
  assert.equal(fmtProgress(null), '—');
});

test('fmtBeijingShort 固定按 UTC+8 输出，不受本机时区影响', () => {
  // 1970-01-02T00:00:00Z → 北京时间 01-02 08:00；2023-11-14T22:13:20Z（1.7e9）→ 次日 06:13
  assert.equal(fmtBeijingShort(86400), '01-02 08:00');
  assert.equal(fmtBeijingShort(1_700_000_000), '11-15 06:13');
  // 与所有时间格式化函数一致：0 与空值视为缺省
  assert.equal(fmtBeijingShort(0), '—');
  assert.equal(fmtBeijingShort(null), '—');
});

test('datetime-local 输入框的本地时间往返一致', () => {
  const ts = 1_797_400_000 - (1_797_400_000 % 60); // 取整到分钟
  assert.equal(toLocalInput(ts).length, 16);
  assert.equal(fromLocalInput(toLocalInput(ts)), ts);
  assert.equal(fromLocalInput(''), null);
  assert.equal(fromLocalInput('not a date'), null);
});

test('fmtDateTime / pad 对空值与个位数补零', () => {
  assert.equal(fmtDateTime(null), '—');
  assert.equal(pad(3), '03');
  assert.equal(pad(12), '12');
  assert.equal(clamp(5, 1, 240), 5);
  assert.equal(clamp(0, 1, 240), 1);
  assert.equal(clamp(999, 1, 240), 240);
});

test('statusLabel / statusHint 的基础映射保持不变', () => {
  assert.equal(statusLabel('under'), '消耗偏慢');
  assert.equal(statusLabel('on_track'), '符合计划');
  assert.equal(statusLabel('fast'), '消耗偏快');
  assert.equal(statusLabel('over'), '消耗过快');
  assert.equal(statusHint('fast'), '消耗快于计划，注意控制节奏');
  // 不带 eval 时保留笼统说明
  assert.equal(statusHint('over'), '已跌破应急储备或预计重置前会击穿储备');
  assert.equal(statusHint('unknown'), '');
});

function evalOf(remaining: number, reserve: number, projected: number): PlanEval {
  return {
    progress: 0.5,
    elapsed_days: 3.5,
    total_days: 7,
    day_index: 4,
    actual_remaining: remaining,
    actual_used: 100 - remaining,
    raw_ideal_remaining: 33.5,
    plan_remaining: 36.825,
    deviation: remaining - 36.825,
    status: 'over',
    today_budget: 7,
    reserve_percent: reserve,
    threshold: 5,
    projected_reset_remaining: projected,
    window_ended: false,
    temp_boost: false,
    anchored: false,
    anchor_reason: null,
    anchor_at: null,
    plan_deadline: null,
    anchor_remaining: null,
  };
}

test('statusHint 对「消耗过快」说明具体是哪条判定触发', () => {
  // 实际剩余已跌破储备
  assert.equal(statusHint('over', evalOf(4, 5, 100)), '实际剩余已跌破应急储备');
  // 储备未破，但按周期平均速度外推会跌破：点明口径，避免与详情页的近期速度口径看起来矛盾
  const hint = statusHint('over', evalOf(40, 5, 3.2));
  assert.equal(hint, '按周期平均速度外推，预计重置前会跌破应急储备（预计剩余 3%）');
  assert.equal(statusHint('over', null), '已跌破应急储备或预计重置前会击穿储备');
});

test('日期键与星期文案按本地时间计算', () => {
  // 用本地时间构造，不依赖运行环境的时区
  const ts = new Date(2026, 11, 19, 0, 0, 5).getTime() / 1000;
  assert.equal(dayKey(ts), '2026-12-19');
  assert.equal(dayKey(new Date(2026, 0, 3, 23, 59, 59).getTime() / 1000), '2026-01-03');
  assert.equal(weekdayName(new Date(2026, 11, 17)), '周四');
  assert.equal(weekdayName(new Date(2026, 11, 20)), '周日');
  assert.equal(fmtDateWithWeekday('2026-12-19'), '2026-12-19 周六');
  // 无法解析时原样返回
  assert.equal(fmtDateWithWeekday('not-a-date'), 'not-a-date');
});

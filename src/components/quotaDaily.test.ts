import test from 'node:test';
import assert from 'node:assert/strict';
import { buildDailySeries, dateTicks, parseDay, plannedAt } from './quotaDaily.ts';
import type { QuotaDailyView } from '../types.ts';

function view(over: Partial<QuotaDailyView> = {}): QuotaDailyView {
  return {
    available: true,
    source: '',
    error: null,
    plan_name: '测试',
    cycle_start: '2026-12-01',
    cycle_end: '2026-12-05',
    today: '2026-12-04',
    total_bytes: 1000,
    used_bytes: 400,
    earliest_date: '2026-12-01',
    latest_date: '2026-12-04',
    days: [
      { date: '2026-12-01', up: 30, down: 70 },
      { date: '2026-12-02', up: 80, down: 120 },
      { date: '2026-12-04', up: 40, down: 60 },
    ],
    note: '',
    ...over,
  };
}

test('parseDay 按本地自然日解析', () => {
  const ts = parseDay('2026-12-01');
  assert.ok(ts !== null);
  const d = new Date(ts * 1000);
  assert.equal(d.getFullYear(), 2026);
  assert.equal(d.getMonth(), 11);
  assert.equal(d.getDate(), 1);
  assert.equal(parseDay('2026/12/01'), null);
});

test('buildDailySeries 累计、断点、预测与平均', () => {
  const s = buildDailySeries(view());
  assert.ok(s);
  assert.equal(s.days.length, 5);
  assert.equal(s.days[0].cumulative, 100);
  assert.equal(s.days[1].cumulative, 300);
  assert.equal(s.days[2].cumulative, null); // 12-03 缺数据
  assert.equal(s.days[3].cumulative, 400);
  // 12-03 断点把实际折线切成两段
  assert.equal(s.actualRuns.length, 2);
  assert.equal(s.actualRuns[0].length, 2);
  assert.equal(s.actualRuns[1].length, 1);
  // 今日 12-04 是部分日，平均只用 12-01、12-02：(100+200)/2=150
  assert.equal(s.dailyAvgBytes, 150);
  // 从 12-04 的 400 预测 12-05
  assert.equal(s.forecast.length, 2);
  assert.equal(s.forecast[1].value, 550);
  assert.equal(s.remainingBytes, 600);
});

test('buildDailySeries 对不完整/无数据视图返回 null', () => {
  assert.equal(buildDailySeries(null), null);
  assert.equal(buildDailySeries(view({ available: false })), null);
  assert.equal(buildDailySeries(view({ cycle_end: '2026-12-01' })), null);
});

test('plannedAt 线性推进且夹在两端', () => {
  const a = parseDay('2026-12-01')!;
  const b = parseDay('2026-12-05')!;
  assert.equal(plannedAt(a, a, b, 1000), 0);
  assert.equal(plannedAt(b, a, b, 1000), 1000);
  assert.equal(plannedAt(a - 86400, a, b, 1000), 0);
  assert.equal(plannedAt(b + 86400, a, b, 1000), 1000);
});

test('dateTicks 数量受限且首尾落在周期内', () => {
  const a = parseDay('2026-12-01')!;
  const b = parseDay('2027-01-04')!;
  const ticks = dateTicks(a, b, 7);
  assert.ok(ticks.length >= 2 && ticks.length <= 8);
  assert.equal(ticks[0].label, '12-01');
  assert.equal(ticks[ticks.length - 1].label, '01-04');
  assert.equal(ticks[ticks.length - 1].ts, b);
});

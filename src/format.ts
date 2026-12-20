import type { PlanEval } from './types';

export function pad(n: number): string {
  return n < 10 ? '0' + n : '' + n;
}

export function fmtDateTime(ts: number | null | undefined): string {
  if (!ts) return '—';
  const d = new Date(ts * 1000);
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

export function fmtShortDateTime(ts: number | null | undefined): string {
  if (!ts) return '—';
  const d = new Date(ts * 1000);
  return `${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

// 北京时间（UTC+8，中国无夏令时）的短日期时间，用于与倒计时并排展示
export function fmtBeijingShort(ts: number | null | undefined): string {
  if (!ts) return '—';
  const d = new Date((ts + 8 * 3600) * 1000);
  return `${pad(d.getUTCMonth() + 1)}-${pad(d.getUTCDate())} ${pad(d.getUTCHours())}:${pad(d.getUTCMinutes())}`;
}

export function fmtClock(ts: number | null | undefined): string {
  if (!ts) return '—';
  const d = new Date(ts * 1000);
  return `${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

const WEEKDAYS = ['周日', '周一', '周二', '周三', '周四', '周五', '周六'];

/** 星期文案（周一 … 周日） */
export function weekdayName(d: Date): string {
  return WEEKDAYS[d.getDay()];
}

/** 时间戳所在的本地日期键（YYYY-MM-DD） */
export function dayKey(ts: number): string {
  const d = new Date(ts * 1000);
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
}

/** 日期键（YYYY-MM-DD）→ 带星期的展示文案；无法解析时原样返回 */
export function fmtDateWithWeekday(day: string): string {
  // 取当天正午，避开夏令时切换日的 0 点不存在的情况
  const d = new Date(`${day}T12:00:00`);
  return Number.isNaN(d.getTime()) ? day : `${day} ${WEEKDAYS[d.getDay()]}`;
}

export function fmtDuration(sec: number | null | undefined): string {
  if (sec === null || sec === undefined) return '—';
  const s = Math.max(0, Math.floor(sec));
  const d = Math.floor(s / 86400);
  const h = Math.floor((s % 86400) / 3600);
  const m = Math.floor((s % 3600) / 60);
  const ss = s % 60;
  if (d > 0) return `${d} 天 ${h} 小时`;
  if (h > 0) return `${h} 小时 ${m} 分`;
  if (m > 0) return `${m} 分 ${ss} 秒`;
  return `${ss} 秒`;
}

export function fmtRelative(ts: number | null | undefined, now: number): string {
  if (!ts) return '—';
  const diff = now - ts;
  if (diff < 5) return '刚刚';
  if (diff < 60) return `${diff} 秒前`;
  if (diff < 3600) return `${Math.floor(diff / 60)} 分钟前`;
  if (diff < 86400) return `${Math.floor(diff / 3600)} 小时前`;
  return `${Math.floor(diff / 86400)} 天前`;
}

export function fmtPct(n: number | null | undefined, digits = 0): string {
  if (n === null || n === undefined || Number.isNaN(n)) return '—';
  return `${n.toFixed(digits)}%`;
}

export function fmtSigned(n: number, digits = 1): string {
  const s = n >= 0 ? '+' : '';
  return `${s}${n.toFixed(digits)}`;
}

/** 带符号的百分点（如偏差「实际 − 计划」）；缺失时为 — */
export function fmtSignedPp(n: number | null | undefined, digits = 1): string {
  if (n === null || n === undefined || Number.isNaN(n)) return '—';
  return `${fmtSigned(n, digits)} pp`;
}

/** 周期进度（0..1）的百分比文案；缺失时为 — */
export function fmtProgress(p: number | null | undefined): string {
  return p === null || p === undefined ? '—' : fmtPct(p * 100, 1);
}

export function statusLabel(s: string): string {
  switch (s) {
    case 'under':
      return '消耗偏慢';
    case 'on_track':
      return '符合计划';
    case 'fast':
      return '消耗偏快';
    case 'over':
      return '消耗过快';
    default:
      return '—';
  }
}

/**
 * 状态说明。传入 eval 时，「消耗过快」会说明是哪条判定触发：
 * 实际剩余已跌破应急储备，或按周期平均速度外推预计重置前会跌破储备
 * （后者与详情页「预计重置时还剩」的近期速度口径不同，这里点明以免看起来矛盾）。
 */
export function statusHint(s: string, e?: PlanEval | null): string {
  switch (s) {
    case 'under':
      return '剩余多于计划，可适当加快使用，避免周期末浪费';
    case 'on_track':
      return '实际剩余与计划基本一致';
    case 'fast':
      return '消耗快于计划，注意控制节奏';
    case 'over':
      if (!e) return '已跌破应急储备或预计重置前会击穿储备';
      if (e.actual_remaining <= e.reserve_percent) return '实际剩余已跌破应急储备';
      return `按周期平均速度外推，预计重置前会跌破应急储备（预计剩余 ${fmtPct(e.projected_reset_remaining, 0)}）`;
    default:
      return '';
  }
}

export function eventKindLabel(kind: string): string {
  switch (kind) {
    case 'normal_reset':
      return '正常重置';
    case 'early_reset':
      return '疑似提前重置';
    case 'partial_recovery':
      return '部分额度恢复';
    case 'reset_time_changed':
      return '重置时间变化';
    case 'quota_rule_change':
      return '额度规则变化';
    case 'quota_drop':
      return '额度大幅回落';
    case 'account_switch':
      return '账户切换';
    default:
      return kind;
  }
}

export function intelEventLabel(t: string): string {
  switch (t) {
    case 'official_reset':
      return '官方宣布自动重置';
    case 'banked_reset_grant':
      return '重置卡发放';
    case 'official_reset_and_bank':
      return '自动重置 + 重置卡';
    case 'official_announcement':
      return '官方额度公告';
    default:
      return t;
  }
}

export function intelCredibilityLabel(c: string): string {
  switch (c) {
    case 'official_relayed':
      return '官方公告 · 第三方监测转述';
    default:
      return c;
  }
}

export function platformLabel(p: string): string {
  return p === 'codex' ? 'Codex' : p === 'agy' ? 'Antigravity' : p === 'clash' ? '机场额度' : p;
}

export function toLocalInput(ts: number | null | undefined): string {
  if (!ts) return '';
  const d = new Date(ts * 1000);
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}T${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

export function fromLocalInput(v: string): number | null {
  if (!v) return null;
  const t = new Date(v).getTime();
  if (Number.isNaN(t)) return null;
  return Math.floor(t / 1000);
}

export function clamp(n: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, n));
}

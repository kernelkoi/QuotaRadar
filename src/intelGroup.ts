// 情报时间线按日分组：按北京时间（与后端统计口径一致）分日，与系统时区无关。
// 显式 .ts 扩展名：pnpm test 由 Node 直接加载本模块，需能解析相对导入
import type { IntelItem } from './types';
import { beijingDayKey } from './clashBudget.ts';

/** 按发布时间（北京时间日期）分组，保持出现顺序 */
export function groupIntelByBeijingDay(items: readonly IntelItem[]): { date: string; list: IntelItem[] }[] {
  const map = new Map<string, IntelItem[]>();
  for (const it of items) {
    const key = beijingDayKey(it.posted_at);
    const list = map.get(key);
    if (list) list.push(it);
    else map.set(key, [it]);
  }
  return Array.from(map.entries()).map(([date, list]) => ({ date, list }));
}

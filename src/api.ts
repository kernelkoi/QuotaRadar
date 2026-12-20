import { invoke } from '@tauri-apps/api/core';
import type { Dashboard, HistoryView, IntelItem, PlanAnchor, PlannerView, Settings } from './types';

export const api = {
  dashboard: () => invoke<Dashboard>('get_dashboard'),
  refreshNow: () => invoke<void>('refresh_now'),
  planner: (platform: string, poolId: string, windowKind: string) =>
    invoke<PlannerView>('get_planner', { platform, poolId, windowKind }),
  /** 「近 N 天」跨周期历史：只在规划图切到该视图时调用 */
  history: (platform: string, poolId: string, windowKind: string) =>
    invoke<HistoryView>('get_history', { platform, poolId, windowKind }),
  /** 启用「按重置卡规划」：只重算计划曲线，不兑换重置卡 */
  startResetCardPlan: (platform: string, poolId: string, windowKind: string) =>
    invoke<PlanAnchor>('start_reset_card_plan', { platform, poolId, windowKind }),
  stopResetCardPlan: (platform: string, poolId: string, windowKind: string) =>
    invoke<void>('stop_reset_card_plan', { platform, poolId, windowKind }),
  intel: (platform: string | null, unreadOnly: boolean) =>
    invoke<IntelItem[]>('get_intel', { platform, unreadOnly }),
  /** 标记已读；返回标记后的未读总数，供界面就地更新角标 */
  markRead: (uid: string | null, platform: string | null = null) =>
    invoke<number>('mark_intel_read', { uid, platform }),
  settings: () => invoke<Settings>('get_settings'),
  saveSettings: (settings: Settings) => invoke<Settings>('save_settings', { settings }),
  setTheme: (theme: string) => invoke<Settings>('set_theme', { theme }),
  openExternal: (url: string) => invoke<void>('open_external', { url }),
};

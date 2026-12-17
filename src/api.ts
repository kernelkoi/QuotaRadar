import { invoke } from '@tauri-apps/api/core';
import type { Dashboard, IntelItem, PlannerView, Settings } from './types';

export const api = {
  dashboard: () => invoke<Dashboard>('get_dashboard'),
  refreshNow: () => invoke<void>('refresh_now'),
  planner: (platform: string, poolId: string, windowKind: string) =>
    invoke<PlannerView>('get_planner', { platform, poolId, windowKind }),
  intel: (platform: string | null, unreadOnly: boolean) =>
    invoke<IntelItem[]>('get_intel', { platform, unreadOnly }),
  markRead: (uid: string | null) => invoke<void>('mark_intel_read', { uid }),
  saveSettings: (settings: Settings) => invoke<Settings>('save_settings', { settings }),
  setTheme: (theme: string) => invoke<Settings>('set_theme', { theme }),
  setTempBoost: (poolId: string, enabled: boolean) => invoke<Settings>('set_temp_boost', { poolId, enabled }),
  openExternal: (url: string) => invoke<void>('open_external', { url }),
};

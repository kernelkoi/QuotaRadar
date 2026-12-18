export interface QuotaWindow {
  kind: string;
  label: string;
  used_percent: number;
  remaining_percent: number;
  window_minutes: number | null;
  resets_at: number | null;
}

export interface ResetCredit {
  id: string;
  title: string | null;
  description: string | null;
  status: string;
  granted_at: number | null;
  expires_at: number | null;
}

export interface ResetCredits {
  available_count: number;
  credits: ResetCredit[];
}

export interface PoolSnapshot {
  platform: string;
  pool_id: string;
  pool_label: string;
  plan_type: string | null;
  account_hint: string | null;
  windows: QuotaWindow[];
  reset_credits: ResetCredits | null;
  captured_at: number;
  source: string;
  is_real: boolean;
  status: string;
  error: string | null;
}

export interface Phase {
  key: string;
  label: string;
  days: number;
  share_percent: number;
}

export interface PlanConfig {
  mode: 'front_loaded' | 'uniform' | string;
  phases: Phase[];
  reserve_percent: number;
  deviation_threshold_percent: number;
  temp_boost: boolean;
}

export type PlanStatus = 'under' | 'on_track' | 'fast' | 'over';

export interface PlanEval {
  progress: number;
  elapsed_days: number;
  total_days: number;
  day_index: number;
  actual_remaining: number;
  actual_used: number;
  raw_ideal_remaining: number;
  plan_remaining: number;
  deviation: number;
  status: PlanStatus;
  today_budget: number;
  reserve_percent: number;
  threshold: number;
  projected_reset_remaining: number;
  window_ended: boolean;
  temp_boost: boolean;
}

export interface Pace {
  sufficient_history: boolean;
  sample_count: number;
  span_hours: number;
  burn_per_hour: number | null;
  burn_per_day: number | null;
  required_per_hour: number | null;
  speed_ratio: number | null;
  eta_exhaust_at: number | null;
  projected_reset_remaining: number | null;
  exhausted_before_reset: boolean | null;
}

export interface WindowView {
  window: QuotaWindow;
  eval: PlanEval | null;
  pace: Pace;
  plan: PlanConfig;
}

export interface IntelItem {
  uid: string;
  source: string;
  platform: string;
  post_id: string;
  url: string;
  event_type: string;
  reset_type: string | null;
  title: string;
  summary: string;
  posted_at: number;
  discovered_at: number;
  credibility: string;
  is_read: boolean;
}

export interface EventItem {
  id: number;
  platform: string;
  pool_id: string;
  kind: string;
  window_kind: string | null;
  detected_at: number;
  title: string;
  detail: string;
}

export interface PoolView {
  snapshot: PoolSnapshot;
  source_label: string;
  data_status: 'live' | 'stale' | 'error_stale' | 'manual' | 'stale_manual' | 'mock' | string;
  data_status_text: string;
  windows: WindowView[];
  intel_alert: IntelItem | null;
}

export interface ProviderRuntime {
  platform: string;
  state: string;
  message: string | null;
  last_attempt_at: number | null;
  last_success_at: number | null;
}

export interface RuntimeView {
  providers: ProviderRuntime[];
  intel_last_poll_at: number | null;
  intel_last_success_at: number | null;
  intel_error: string | null;
  last_provider_cycle_at: number | null;
  last_intel_cycle_at: number | null;
  recheck_pending: boolean;
}

export interface CreditLink {
  label: string;
  url: string;
}

export interface Dashboard {
  now: number;
  settings: Settings;
  runtime: RuntimeView;
  pools: PoolView[];
  intel_latest: IntelItem[];
  unread_count: number;
  events: EventItem[];
  credits: CreditLink[];
}

export interface NotificationSettings {
  enabled: boolean;
  intel_new: boolean;
  anomaly: boolean;
}

export interface AgyManual {
  short_remaining_percent: number | null;
  short_resets_at: number | null;
  short_window_minutes: number | null;
  weekly_remaining_percent: number | null;
  weekly_resets_at: number | null;
  weekly_window_minutes: number | null;
}

export interface Settings {
  refresh_provider_minutes: number;
  refresh_intel_minutes: number;
  notifications: NotificationSettings;
  theme: string;
  codex_enabled: boolean;
  agy_mode: string; // cli | manual | mock | off
  agy_manual: AgyManual;
  tokenusage_enabled: boolean;
  plans: Record<string, PlanConfig>;
}

export interface CurvePoint {
  ts: number;
  plan_remaining: number;
}

export interface PlannerSample {
  captured_at: number;
  used_percent: number;
  remaining_percent: number;
  resets_at: number | null;
  source: string;
  is_real: boolean;
}

export interface DayBudget {
  day_index: number;
  weight_percent: number;
  start_offset_days: number;
  end_offset_days: number;
}

export interface WindowRef {
  kind: string;
  label: string;
}

export interface MultiSeries {
  id: string;
  label: string;
  color: string;
  marker: 'circle' | 'square' | 'triangle';
  curve: CurvePoint[];
  samples: PlannerSample[];
  windowStart: number | null;
  resetsAt: number | null;
  reserve: number;
}

export interface PlannerView {
  now: number;
  platform: string;
  pool_id: string;
  pool_label: string;
  source: string;
  source_label: string;
  is_real: boolean;
  window: QuotaWindow;
  plan: PlanConfig;
  eval: PlanEval | null;
  pace: Pace;
  curve: CurvePoint[];
  samples: PlannerSample[];
  daily_budgets: DayBudget[];
  events: EventItem[];
  windows: WindowRef[];
}

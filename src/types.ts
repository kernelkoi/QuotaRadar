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
  /** 机场套餐总额度（字节）；仅机场额度池有值 */
  total_bytes: number | null;
  /** 机场套餐已用额度（字节）；仅机场额度池有值 */
  used_bytes: number | null;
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
  threshold: number;
  projected_reset_remaining: number;
  window_ended: boolean;
  temp_boost: boolean;
  /** 是否使用了外部额度突变后的重锚点 */
  anchored: boolean;
  anchor_reason: string | null;
  anchor_at: number | null;
  /** 本段计划的截止时间（重置卡临期规划时为卡过期时间） */
  plan_deadline: number | null;
  anchor_remaining: number | null;
}

/** 计划重锚点：外部额度突变或用户启用重置卡临期规划后重新计算计划的起点 */
export interface PlanAnchor {
  at: number;
  remaining: number;
  deadline: number;
  cycle_resets_at: number;
  reason: string;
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
  anchor: PlanAnchor | null;
  /** 可用重置卡中最早、且早于本窗口重置时间的过期时间 */
  card_deadline: number | null;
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

/** 标记已读后的回传：标记范围（uid 优先，否则按 platform，均为 null 表示全部）与最新未读数 */
export interface IntelReadPayload {
  uid: string | null;
  platform: string | null;
  unread: number;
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

/** 由本机历史采样估算的「5 小时额度 ↔ 周额度」换算（非官方数据） */
export interface RatioEstimate {
  /** 每消耗 1 个百分点的 5 小时额度对应消耗多少个百分点周额度（1 个完整 5 小时额度 ≈ ratio × 100% 周额度） */
  ratio: number;
  short_span_pp: number;
  weekly_span_pp: number;
  interval_count: number;
  first_at: number;
  last_at: number;
  /** 各 5 小时周期分别估算的比值范围（至少 2 个用量足够的周期时给出） */
  cycle_min_ratio: number | null;
  cycle_max_ratio: number | null;
}

export interface PoolView {
  snapshot: PoolSnapshot;
  source_label: string;
  data_status: 'live' | 'stale' | 'error_stale' | 'manual' | 'stale_manual' | 'mock' | string;
  data_status_text: string;
  windows: WindowView[];
  intel_alert: IntelItem | null;
  ratio_estimate: RatioEstimate | null;
  /** 机场套餐今天已用的流量（字节）；仅机场额度池有值，没有今天的每日明细时为 null（与真实的 0 区分） */
  today_used_bytes: number | null;
  /** today_used_bytes 所属的北京时间日期（YYYY-MM-DD）；跨零点后前端据此丢弃仍属于昨天的缓存数据 */
  today_used_date: string | null;
}

export interface ProviderRuntime {
  platform: string;
  state: string;
  message: string | null;
  last_attempt_at: number | null;
  last_success_at: number | null;
  /** 连续采集失败后的下次自动重试时间；null 表示不在退避期。手动刷新不受退避限制。 */
  next_retry_at: number | null;
}

export interface RuntimeView {
  providers: ProviderRuntime[];
  intel_last_poll_at: number | null;
  intel_last_success_at: number | null;
  intel_error: string | null;
  last_provider_cycle_at: number | null;
  last_intel_cycle_at: number | null;
  recheck_pending: boolean;
  /** 数据库完整性检查未通过时的问题描述；null 表示通过或尚未检查 */
  db_integrity_error: string | null;
}

export interface CreditLink {
  label: string;
  url: string;
}

export interface Dashboard {
  settings: Settings;
  runtime: RuntimeView;
  pools: PoolView[];
  unread_count: number;
  events: EventItem[];
  credits: CreditLink[];
}

export interface NotificationSettings {
  enabled: boolean;
  intel_new: boolean;
  anomaly: boolean;
  /** 额度池进入新的重置周期（含 5 小时短周期与周额度）时提醒 */
  reset: boolean;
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
  /** 登录 Windows 后在后台启动（驻留托盘）并开始采集 */
  autostart: boolean;
  /** 机场订阅额度（读 Clash Verge profiles.yaml，只读） */
  clash_quota_enabled: boolean;
  clash_config_dir: string;
  /** 本机代理端口流量（读 mihomo external-controller，只读） */
  traffic_enabled: boolean;
  traffic_retention_days: number;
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

export interface MultiSeries {
  id: string;
  label: string;
  color: string;
  curve: CurvePoint[];
  samples: PlannerSample[];
  windowStart: number | null;
  resetsAt: number | null;
  /** 窗口时长（分钟）；显式 null 表示没有窗口时长（如机场套餐），不开放「近 N 天」 */
  windowMinutes?: number | null;
  /** 「近 N 天」视图的数据（未加载时为 null 或缺省）：跨周期采样、各周期计划曲线与回看起点 */
  history?: PlannerSample[] | null;
  historyCurves?: CurvePoint[][] | null;
  historySince?: number | null;
}

/** 「近 N 天」跨周期历史：get_history 返回，不受当前周期限制 */
export interface HistoryView {
  now: number;
  platform: string;
  pool_id: string;
  pool_label: string;
  source: string;
  is_real: boolean;
  window_kind: string;
  window_minutes: number | null;
  /** 回看起点（秒级时间戳） */
  since: number;
  /** 回看范围内该窗口的全部采样，按时间升序 */
  samples: PlannerSample[];
  /** 各周期的计划剩余曲线，按时间升序、互不重叠；没有重置时间或窗口时长的周期为空数组 */
  curves: CurvePoint[][];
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
  anchor: PlanAnchor | null;
  card_deadline: number | null;
}

/** 7897 流量：每分钟总量点 */
export interface TrafficPoint {
  ts: number;
  up: number;
  down: number;
}

export interface TrafficHost {
  host: string;
  up: number;
  down: number;
}

/** 当前采样来源：Clash 接口 / 系统网卡兜底 / 无 */
export type TrafficSource = 'clash' | 'nic' | 'none';

export interface TrafficOverview {
  enabled: boolean;
  now: number;
  last_poll_at: number | null;
  last_ok_at: number | null;
  /** 当前来源；nic 时 error 保留 Clash 失败原因 */
  source: TrafficSource;
  error: string | null;
  today_up: number;
  today_down: number;
  week_up: number;
  week_down: number;
  /** 已归属到具体域名的字节数（短连接可能未归属） */
  attributed_today_up: number;
  attributed_today_down: number;
  attributed_week_up: number;
  attributed_week_down: number;
  /** 实际采样间隔（秒） */
  poll_seconds: number;
  rate_up: number;
  rate_down: number;
  minutes: TrafficPoint[];
  hosts_today: TrafficHost[];
  hosts_week: TrafficHost[];
}

export interface QuotaDailyPoint {
  date: string;
  up: number;
  down: number;
}

/** 机场套餐每日额度历史（来自 QuotaPilot 已同步的机场面板每日明细，只读导入） */
export interface QuotaDailyView {
  available: boolean;
  source: string;
  error: string | null;
  plan_name: string;
  cycle_start: string;
  cycle_end: string;
  today: string;
  total_bytes: number;
  used_bytes: number;
  earliest_date: string | null;
  latest_date: string | null;
  days: QuotaDailyPoint[];
  note: string;
}

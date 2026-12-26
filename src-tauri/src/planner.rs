use crate::models::{Phase, PlanConfig};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// 默认 7 天权重模板：前期 [25, 20]（45%）、中期 [15, 13, 10]（38%）、后期 [9, 8]（17%）。
pub const TEMPLATE_EARLY: [f64; 2] = [25.0, 20.0];
pub const TEMPLATE_MIDDLE: [f64; 3] = [15.0, 13.0, 10.0];
pub const TEMPLATE_LATE: [f64; 2] = [9.0, 8.0];

/// 周期进度低于该比例时不做平均速度外推，避免周期刚开始就误判“消耗过快”。
const MIN_PROJECTION_PROGRESS: f64 = 0.10;

pub fn default_plan() -> PlanConfig {
    PlanConfig {
        mode: "front_loaded".into(),
        phases: vec![
            Phase { key: "early".into(), label: "前期".into(), days: 2.0, share_percent: 45.0 },
            Phase { key: "middle".into(), label: "中期".into(), days: 3.0, share_percent: 38.0 },
            Phase { key: "late".into(), label: "后期".into(), days: 2.0, share_percent: 17.0 },
        ],
        deviation_threshold_percent: 5.0,
        temp_boost: false,
    }
}

/// `PlanConfig::default()` 即默认策略：serde 反序列化缺失字段时据此兜底。
impl Default for PlanConfig {
    fn default() -> Self {
        default_plan()
    }
}

fn template_for(key: &str) -> Option<&'static [f64]> {
    match key {
        "early" => Some(&TEMPLATE_EARLY),
        "middle" => Some(&TEMPLATE_MIDDLE),
        "late" => Some(&TEMPLATE_LATE),
        _ => None,
    }
}

/// 阶段内形状函数：按模板权重做分段线性累计，t ∈ [0,1]，返回 0..1。
fn shape(template: &[f64], t: f64) -> f64 {
    if template.is_empty() {
        return t.clamp(0.0, 1.0);
    }
    let t = t.clamp(0.0, 1.0);
    let sum: f64 = template.iter().sum();
    if sum <= 0.0 {
        return t;
    }
    let k = template.len() as f64;
    let pos = t * k;
    let mut idx = pos.floor() as usize;
    if idx >= template.len() {
        return 1.0;
    }
    let local = pos - idx as f64;
    let mut cum = 0.0;
    for w in &template[..idx] {
        cum += w;
    }
    // 防止浮点误差导致 idx 越界
    if idx >= template.len() {
        idx = template.len() - 1;
    }
    (cum + loop_part(template, idx, local)) / sum
}

fn loop_part(template: &[f64], idx: usize, local: f64) -> f64 {
    template[idx] * local.clamp(0.0, 1.0)
}

fn effective_phases(cfg: &PlanConfig) -> std::borrow::Cow<'_, [Phase]> {
    let valid = !cfg.phases.is_empty()
        && cfg.phases.iter().all(|p| p.days > 0.0 && p.share_percent >= 0.0)
        && cfg.phases.iter().map(|p| p.share_percent).sum::<f64>() > 0.0;
    if valid {
        std::borrow::Cow::Borrowed(&cfg.phases)
    } else {
        std::borrow::Cow::Owned(default_plan().phases)
    }
}

/// 原始理想消耗比例（0..1），progress 为周期已过比例（0..1）。
/// 基于实际重置时间对应的周期进度，而非自然日；非整数天位置使用分段线性插值。
pub fn used_fraction(cfg: &PlanConfig, progress: f64) -> f64 {
    let p = progress.clamp(0.0, 1.0);
    if cfg.mode == "uniform" {
        return p;
    }
    let phases = effective_phases(cfg);
    let total: f64 = phases.iter().map(|x| x.days).sum::<f64>();
    let share_sum: f64 = phases.iter().map(|x| x.share_percent).sum::<f64>();
    if total <= 0.0 || share_sum <= 0.0 {
        return p;
    }
    let pos_days = p * total;
    let mut acc_days = 0.0;
    let mut acc_share = 0.0;
    let last_idx = phases.len() - 1;
    for (i, ph) in phases.iter().enumerate() {
        if pos_days <= acc_days + ph.days || i == last_idx {
            let local = ((pos_days - acc_days) / ph.days).clamp(0.0, 1.0);
            let s = match template_for(&ph.key) {
                Some(t) => shape(t, local),
                None => local,
            };
            let used = acc_share + s * ph.share_percent;
            return (used / share_sum).clamp(0.0, 1.0);
        }
        acc_days += ph.days;
        acc_share += ph.share_percent;
    }
    1.0
}

/// 计划剩余额度 = 100% × 原始理想剩余比例。
/// 启用临时加速时对原始理想剩余比例做幂次压缩（更快消耗）。
pub fn plan_remaining_at(cfg: &PlanConfig, progress: f64) -> f64 {
    plan_remaining_with_baseline(cfg, 100.0, progress)
}

/// 以某个剩余额度为基线计算计划剩余：基线按同一形状消耗。
/// 临时重置、部分恢复后以观测到的剩余额度为新基线重算，避免继续沿用旧周期的满额曲线。
pub fn plan_remaining_with_baseline(cfg: &PlanConfig, baseline: f64, progress: f64) -> f64 {
    let baseline = baseline.clamp(0.0, 100.0);
    let raw_remaining = (1.0 - used_fraction(cfg, progress)).clamp(0.0, 1.0);
    let effective = if cfg.temp_boost { raw_remaining.powf(1.5) } else { raw_remaining };
    baseline * effective
}

/// 计划重锚点：外部额度突变（提前重置、部分恢复、重置时间变化、额度回落）或用户启用
/// 重置卡临期规划后，以当时观测到的剩余额度为起点重新计算计划曲线。
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct PlanAnchor {
    /// 重锚时刻
    pub at: i64,
    /// 重锚时观测到的剩余额度（0..100）
    pub remaining: f64,
    /// 本段计划的截止时间：通常是周期重置时间；重置卡临期规划时为卡过期时间
    pub deadline: i64,
    /// 重锚时接口返回的周期重置时间，用于识别锚点是否已过期 / 失效
    pub cycle_resets_at: i64,
    /// early_reset | partial_recovery | reset_time_changed | quota_rule_change | quota_drop | reset_card
    pub reason: String,
}

/// 锚点是否仍适用于当前窗口。周期重置时间变化、锚点过期或时间倒挂时退回普通周期曲线。
pub fn anchor_is_active(anchor: &PlanAnchor, resets_at: i64, now: i64) -> bool {
    const TOLERANCE: i64 = 120;
    // 固定窗口的重置时间不变；滚动窗口（如 Codex 5 小时额度）的重置时间随墙钟顺延，
    // 位移不超过经过时间时仍属同一周期（否则默认 5 分钟采集间隔下锚点两分钟内就会失效）。
    let same_cycle = (anchor.cycle_resets_at - resets_at).abs() <= TOLERANCE
        || (resets_at > anchor.cycle_resets_at
            && resets_at - anchor.cycle_resets_at <= (now - anchor.at).max(0) + TOLERANCE);
    anchor.deadline > now
        && anchor.at <= now + TOLERANCE
        && anchor.deadline > anchor.at
        && same_cycle
        && (0.0..=100.0).contains(&anchor.remaining)
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum PlanStatus {
    Under,
    OnTrack,
    Fast,
    Over,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PlanEval {
    /// 当前周期进度 0..1
    pub progress: f64,
    pub elapsed_days: f64,
    pub total_days: f64,
    pub day_index: u32,
    pub actual_remaining: f64,
    pub actual_used: f64,
    pub raw_ideal_remaining: f64,
    pub plan_remaining: f64,
    /// 实际剩余 - 计划剩余（百分点），正值=消耗偏慢，负值=消耗偏快
    pub deviation: f64,
    pub status: PlanStatus,
    /// 今日（当前周期日）剩余建议可用额度（百分点）
    pub today_budget: f64,
    pub threshold: f64,
    /// 按周期以来平均速度外推的重置时剩余（百分点）
    pub projected_reset_remaining: f64,
    pub window_ended: bool,
    pub temp_boost: bool,
    /// 是否使用了外部突变后的重锚点
    pub anchored: bool,
    pub anchor_reason: Option<String>,
    pub anchor_at: Option<i64>,
    /// 本段计划的截止时间（普通周期为重置时间；重置卡临期规划为卡过期时间）
    pub plan_deadline: Option<i64>,
    pub anchor_remaining: Option<f64>,
}

pub fn eval_plan(
    cfg: &PlanConfig,
    window_minutes: i64,
    resets_at: i64,
    actual_remaining: f64,
    now: i64,
) -> Option<PlanEval> {
    eval_plan_with_anchor(cfg, window_minutes, resets_at, actual_remaining, now, None)
}

/// 与 `eval_plan` 相同，但可传入外部额度突变后的重锚点。
pub fn eval_plan_with_anchor(
    cfg: &PlanConfig,
    window_minutes: i64,
    resets_at: i64,
    actual_remaining: f64,
    now: i64,
    anchor: Option<&PlanAnchor>,
) -> Option<PlanEval> {
    if window_minutes <= 0 {
        return None;
    }
    let window_secs = window_minutes as f64 * 60.0;
    let start = resets_at as f64 - window_secs;
    let progress = ((now as f64 - start) / window_secs).clamp(0.0, 1.0);
    let td = window_minutes as f64 / 1440.0;
    let actual_remaining = actual_remaining.clamp(0.0, 100.0);
    let actual_used = 100.0 - actual_remaining;

    let active = anchor.filter(|a| anchor_is_active(a, resets_at, now));
    let (plan_progress, plan_span_secs, baseline, deadline) = match active {
        Some(a) => (
            ((now - a.at) as f64 / (a.deadline - a.at) as f64).clamp(0.0, 1.0),
            (a.deadline - a.at) as f64,
            a.remaining.clamp(0.0, 100.0),
            a.deadline,
        ),
        None => (progress, window_secs, 100.0, resets_at),
    };
    let plan_td = plan_span_secs / 86400.0;

    let raw_ideal_remaining = (1.0 - used_fraction(cfg, plan_progress)) * 100.0;
    let plan_remaining = plan_remaining_with_baseline(cfg, baseline, plan_progress);
    let deviation = actual_remaining - plan_remaining;
    let threshold = cfg.deviation_threshold_percent.max(0.0);
    let projected_reset_remaining = if plan_progress >= MIN_PROJECTION_PROGRESS {
        (baseline - (baseline - actual_remaining) / plan_progress).clamp(0.0, 100.0)
    } else {
        baseline
    };
    let status = if deviation > threshold {
        PlanStatus::Under
    } else if deviation < -threshold {
        // 预计耗尽：实际已用完或按平均速度外推到重置时会归零 → 消耗过快（严重）
        if actual_remaining <= 0.0 || projected_reset_remaining <= 0.0 {
            PlanStatus::Over
        } else {
            PlanStatus::Fast
        }
    } else {
        PlanStatus::OnTrack
    };
    // 周期进度 / 第几天仍按接口返回的真实周期展示，重锚只影响计划曲线本身。
    let pos_days = progress * td;
    let day_idx = (pos_days.floor() as u32).min((td.ceil() as u32).saturating_sub(1));
    // 今日建议按当前计划段（重锚后到计划截止）的日界线计算。
    let plan_pos_days = plan_progress * plan_td;
    let plan_day_idx = (plan_pos_days.floor() as u32).min((plan_td.ceil() as u32).saturating_sub(1));
    let plan_day_end_days = ((plan_day_idx as f64) + 1.0).min(plan_td);
    let p_end = if plan_td > 0.0 { plan_day_end_days / plan_td } else { 1.0 };
    let today_budget =
        (plan_remaining - plan_remaining_with_baseline(cfg, baseline, p_end)).max(0.0);
    Some(PlanEval {
        progress,
        elapsed_days: pos_days,
        total_days: td,
        day_index: day_idx + 1,
        actual_remaining,
        actual_used,
        raw_ideal_remaining,
        plan_remaining,
        deviation,
        status,
        today_budget,
        threshold,
        projected_reset_remaining,
        window_ended: now >= resets_at,
        temp_boost: cfg.temp_boost,
        anchored: active.is_some(),
        anchor_reason: active.map(|a| a.reason.clone()),
        anchor_at: active.map(|a| a.at),
        plan_deadline: Some(deadline),
        anchor_remaining: active.map(|_| baseline),
    })
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DayBudget {
    pub day_index: u32,
    pub weight_percent: f64,
    pub start_offset_days: f64,
    pub end_offset_days: f64,
}

/// 当前周期内每天的预算（占整个周期额度的百分比）。
pub fn daily_budgets(cfg: &PlanConfig, window_minutes: i64) -> Vec<DayBudget> {
    let td = window_minutes as f64 / 1440.0;
    if td <= 0.0 {
        return vec![];
    }
    let n = td.ceil().max(1.0) as u32;
    (0..n)
        .map(|i| {
            let p0 = i as f64 / n as f64;
            let p1 = (i + 1) as f64 / n as f64;
            DayBudget {
                day_index: i + 1,
                // 与计划曲线同一口径：启用临时加速时同样做幂次压缩
                weight_percent: (plan_remaining_with_baseline(cfg, 100.0, p0)
                    - plan_remaining_with_baseline(cfg, 100.0, p1))
                    .max(0.0),
                start_offset_days: p0 * td,
                end_offset_days: p1 * td,
            }
        })
        .collect()
}

/// 重锚后的每日预算：把重锚时刻到计划截止之间的时段按 24 小时切块（与周期起点的 24 小时分块口径一致），
/// 首尾两段按实际剩余时段折算。
pub fn daily_budgets_with_anchor(
    cfg: &PlanConfig,
    window_minutes: i64,
    resets_at: i64,
    anchor: Option<&PlanAnchor>,
    now: i64,
) -> Vec<DayBudget> {
    let Some(a) = anchor.filter(|a| anchor_is_active(a, resets_at, now)) else {
        return daily_budgets(cfg, window_minutes);
    };
    let cycle_start = resets_at - window_minutes * 60;
    let span_start = a.at.max(cycle_start);
    let span_end = a.deadline.min(resets_at);
    if span_end <= span_start {
        return vec![];
    }
    let baseline = a.remaining.clamp(0.0, 100.0);
    let span_secs = (a.deadline - a.at).max(1) as f64;
    let mut out = Vec::new();
    let mut day_start = span_start;
    while day_start < span_end {
        let day_end = (day_start + 86400).min(span_end);
        let p0 = ((day_start - a.at) as f64 / span_secs).clamp(0.0, 1.0);
        let p1 = ((day_end - a.at) as f64 / span_secs).clamp(0.0, 1.0);
        let weight = (plan_remaining_with_baseline(cfg, baseline, p0)
            - plan_remaining_with_baseline(cfg, baseline, p1))
            .max(0.0);
        let offset_days = (day_start - cycle_start) as f64 / 86400.0;
        out.push(DayBudget {
            day_index: ((day_start - cycle_start) / 86400).max(0) as u32 + 1,
            weight_percent: weight,
            start_offset_days: offset_days,
            end_offset_days: (day_end - cycle_start) as f64 / 86400.0,
        });
        day_start = day_end;
    }
    out
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SamplePoint {
    pub captured_at: i64,
    pub used_percent: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Pace {
    pub sufficient_history: bool,
    pub sample_count: usize,
    pub span_hours: f64,
    pub burn_per_hour: Option<f64>,
    pub burn_per_day: Option<f64>,
    pub required_per_hour: Option<f64>,
    /// 近期消耗速度 / 维持到重置所需速度（>1 表示比所需更快）
    pub speed_ratio: Option<f64>,
    pub eta_exhaust_at: Option<i64>,
    /// 按近期消耗速度外推到重置时的剩余额度（百分点）；无足够历史或无重置时间时为 None
    pub projected_reset_remaining: Option<f64>,
    /// 预计重置时剩余为 0（会耗尽）时为 true
    pub exhausted_before_reset: Option<bool>,
}

/// 由历史采样估计近期消耗速度与预计耗尽时间。
/// 仅在采样跨度 >= 1 小时且至少 2 个有效点时才计算（足够历史数据）。
pub fn compute_pace(
    samples: &[SamplePoint],
    actual_remaining: f64,
    resets_at: Option<i64>,
    now: i64,
) -> Pace {
    let mut pts: Vec<&SamplePoint> = samples.iter().filter(|s| s.captured_at <= now + 5).collect();
    pts.sort_by_key(|s| s.captured_at);
    let empty = Pace {
        sufficient_history: false,
        sample_count: pts.len(),
        span_hours: 0.0,
        burn_per_hour: None,
        burn_per_day: None,
        required_per_hour: None,
        speed_ratio: None,
        eta_exhaust_at: None,
        projected_reset_remaining: None,
        exhausted_before_reset: None,
    };
    if pts.len() < 2 {
        return empty;
    }
    // 优先取最近 6 小时；不够 1 小时跨度则退到最近 24 小时
    let pick = |hours: i64| -> Vec<&SamplePoint> {
        let cut = now - hours * 3600;
        pts.iter().filter(|s| s.captured_at >= cut).cloned().collect()
    };
    let mut recent = pick(6);
    let span_of = |v: &Vec<&SamplePoint>| -> f64 {
        if v.len() < 2 { 0.0 } else { (v.last().unwrap().captured_at - v.first().unwrap().captured_at) as f64 / 3600.0 }
    };
    if span_of(&recent) < 1.0 {
        recent = pick(24);
    }
    let span_hours = span_of(&recent);
    if recent.len() < 2 || span_hours < 1.0 {
        return Pace { sample_count: recent.len(), span_hours, ..empty };
    }
    // 最小二乘斜率（百分点/小时）
    let t0 = recent.first().unwrap().captured_at as f64;
    let xs: Vec<f64> = recent.iter().map(|s| (s.captured_at as f64 - t0) / 3600.0).collect();
    let ys: Vec<f64> = recent.iter().map(|s| s.used_percent).collect();
    let n = xs.len() as f64;
    let mx: f64 = xs.iter().sum::<f64>() / n;
    let my: f64 = ys.iter().sum::<f64>() / n;
    let mut num = 0.0;
    let mut den = 0.0;
    for i in 0..xs.len() {
        num += (xs[i] - mx) * (ys[i] - my);
        den += (xs[i] - mx) * (xs[i] - mx);
    }
    if den <= 1e-9 {
        return Pace { sample_count: recent.len(), span_hours, ..empty };
    }
    let slope = (num / den).max(0.0);
    let remaining_hours = resets_at.map(|r| ((r - now) as f64 / 3600.0).max(0.0));
    let required = remaining_hours.and_then(|h| {
        if h > 0.01 {
            Some(actual_remaining.max(0.0) / h)
        } else {
            Some(0.0)
        }
    });
    let speed_ratio = required.and_then(|req| if req > 0.005 { Some(slope / req) } else if slope > 0.005 { Some(f64::INFINITY) } else { None });
    let eta = if slope > 0.01 && actual_remaining > 0.0 {
        Some(now + ((actual_remaining / slope) * 3600.0).round() as i64)
    } else {
        None
    };
    // 按近期斜率外推到重置时的剩余；为 0 表示预计重置前会耗尽，与「预计重置时还剩」展示口径一致
    let projected_reset_remaining = remaining_hours.map(|h| (actual_remaining - slope * h).clamp(0.0, 100.0));
    let exhausted_before_reset = projected_reset_remaining.map(|p| p <= 0.0);
    Pace {
        sufficient_history: true,
        sample_count: recent.len(),
        span_hours,
        burn_per_hour: Some(slope),
        burn_per_day: Some(slope * 24.0),
        required_per_hour: required,
        speed_ratio: speed_ratio.filter(|x| x.is_finite()),
        eta_exhaust_at: eta,
        projected_reset_remaining,
        exhausted_before_reset,
    }
}

/// 计算当前窗口内采样查询的起始时间（容忍少量时钟误差）。
/// 缺少重置时间或窗口时长时退回 `fallback_since`，避免把上一周期的采样算进近期速度。
pub fn window_sample_since(fallback_since: i64, resets_at: Option<i64>, window_minutes: Option<i64>) -> i64 {
    match (resets_at, window_minutes) {
        (Some(r), Some(m)) if m > 0 => fallback_since.max(r - m * 60 - 120),
        _ => fallback_since,
    }
}

/// 采样是否属于当前窗口周期：窗口重置时间与时长已知时，要求采样记录的重置时间落在本周期内。
/// 只按「周期起点 - 120 秒」过滤时，重置前 2 分钟内采到的上一周期采样也会被算进来，
/// 重置跳变会把近期速度的斜率带偏；上一周期采样的重置时间约等于本周期起点，因此必须严格晚于起点。
/// 缺少重置时间信息时不做拦截。
pub fn sample_in_current_cycle(
    sample_resets_at: Option<i64>,
    resets_at: Option<i64>,
    window_minutes: Option<i64>,
) -> bool {
    match (sample_resets_at, resets_at, window_minutes) {
        (Some(sr), Some(r), Some(m)) if m > 0 => {
            let start = r - m * 60;
            sr > start && sr <= r + 120
        }
        _ => true,
    }
}

/// 5 小时窗口与周窗口的配对采样（同一额度池、同一采集时刻）。
#[derive(Clone, Debug, PartialEq)]
pub struct RatioPair {
    pub captured_at: i64,
    pub short_used_percent: f64,
    pub short_resets_at: Option<i64>,
    pub weekly_used_percent: f64,
    pub weekly_resets_at: Option<i64>,
}

/// 由历史采样估算的「5 小时额度 ↔ 周额度」换算。
/// 官方接口只给百分比、没有绝对额度；同一笔用量同时计入两个窗口，
/// 因此在两个窗口都未重置的区间内，Δ周额度% / Δ5小时% 即为两者的容量比。
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct RatioEstimate {
    /// 每消耗 1 个百分点的 5 小时额度对应消耗多少个百分点周额度
    /// （1 个完整 5 小时额度 ≈ ratio × 100% 周额度）
    pub ratio: f64,
    /// 累计计入的 5 小时已用百分点
    pub short_span_pp: f64,
    /// 累计计入的周已用百分点
    pub weekly_span_pp: f64,
    /// 计入的增量区间数
    pub interval_count: usize,
    /// 参与估算的最早 / 最新采样时间
    pub first_at: i64,
    pub last_at: i64,
    /// 各 5 小时周期分别估算的比值范围（至少 2 个用量足够的周期时给出）
    pub cycle_min_ratio: Option<f64>,
    pub cycle_max_ratio: Option<f64>,
}

/// 估算换算比所需的最小累计用量（百分点），避免舍入噪声主导结果。
const RATIO_MIN_SHORT_SPAN_PP: f64 = 20.0;
const RATIO_MIN_WEEKLY_SPAN_PP: f64 = 2.0;
/// 单个 5 小时周期至少累计这么多 5 小时用量，才参与周期波动范围统计。
const RATIO_MIN_CYCLE_SHORT_PP: f64 = 5.0;

/// 用同一池的配对采样估算 5 小时额度与周额度的容量比。
/// `pairs` 需按采集时间升序；只统计两个窗口重置时间均未变化且已用比例未下降的区间。
/// 累计用量不足时返回 None（界面显示「样本不足」）。
pub fn estimate_ratio(pairs: &[RatioPair]) -> Option<RatioEstimate> {
    if pairs.len() < 2 {
        return None;
    }
    let mut short_span = 0.0;
    let mut weekly_span = 0.0;
    let mut interval_count = 0usize;
    let mut cycles: BTreeMap<i64, (f64, f64)> = BTreeMap::new();
    let mut first_at = i64::MAX;
    let mut last_at = i64::MIN;
    for w in pairs.windows(2) {
        let (a, b) = (&w[0], &w[1]);
        if b.captured_at <= a.captured_at {
            continue;
        }
        // 两个窗口都必须有重置时间且前后一致：否则增量里混入了重置（或无法判断是否重置）
        let (Some(short_reset), Some(weekly_reset)) = (a.short_resets_at, a.weekly_resets_at) else { continue };
        if b.short_resets_at != Some(short_reset) || b.weekly_resets_at != Some(weekly_reset) {
            continue;
        }
        // 额度恢复 / 提前重置等下降不计入，只累加正向增量
        let ds = b.short_used_percent - a.short_used_percent;
        let dw = b.weekly_used_percent - a.weekly_used_percent;
        if ds < 0.0 || dw < 0.0 || (ds == 0.0 && dw == 0.0) {
            continue;
        }
        short_span += ds;
        weekly_span += dw;
        interval_count += 1;
        first_at = first_at.min(a.captured_at);
        last_at = last_at.max(b.captured_at);
        let cycle = cycles.entry(short_reset).or_insert((0.0, 0.0));
        cycle.0 += ds;
        cycle.1 += dw;
    }
    if short_span < RATIO_MIN_SHORT_SPAN_PP || weekly_span < RATIO_MIN_WEEKLY_SPAN_PP {
        return None;
    }
    let ratio = weekly_span / short_span;
    let cycle_ratios: Vec<f64> = cycles
        .values()
        .filter(|(ds, dw)| *ds >= RATIO_MIN_CYCLE_SHORT_PP && *dw > 0.0)
        .map(|(ds, dw)| dw / ds)
        .collect();
    let (cycle_min_ratio, cycle_max_ratio) = if cycle_ratios.len() >= 2 {
        let min = cycle_ratios.iter().cloned().fold(f64::INFINITY, f64::min);
        let max = cycle_ratios.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
        (Some(min), Some(max))
    } else {
        (None, None)
    };
    Some(RatioEstimate {
        ratio,
        short_span_pp: short_span,
        weekly_span_pp: weekly_span,
        interval_count,
        first_at,
        last_at,
        cycle_min_ratio,
        cycle_max_ratio,
    })
}

/// 按周期切分采样所需的字段。
#[derive(Clone, Debug, PartialEq)]
pub struct CycleSample {
    pub captured_at: i64,
    pub resets_at: Option<i64>,
    pub window_minutes: Option<i64>,
}

/// 一组采样所属的周期：由重置时间与窗口时长确定。
#[derive(Clone, Debug, PartialEq)]
pub struct Cycle {
    pub resets_at: Option<i64>,
    pub window_minutes: Option<i64>,
}

/// 重置时间的位移容差（秒），与异常检测一致：覆盖接口返回的 ±1 秒抖动。
const CYCLE_SHIFT_TOLERANCE: i64 = 120;

/// 把按时间升序的采样归入各自周期，返回（每条采样的周期下标，周期列表）。
/// 周期按首次出现的先后排列。
///
/// 周期以重置时间与窗口时长区分。滚动窗口（如 Codex 5 小时额度）的 resetsAt 会随读取时间顺延：
/// 位移与两条采样的经过时间一致（容差 120 秒）时视为同一周期，周期采用最新的重置时间。
/// 没有重置时间的采样归入「无重置时间」的周期，不与有重置时间的周期合并。
pub fn group_by_cycle(samples: &[CycleSample]) -> (Vec<usize>, Vec<Cycle>) {
    let mut index = Vec::with_capacity(samples.len());
    let mut cycles: Vec<Cycle> = Vec::new();
    // 上一条采样的时间（周期在时间上连续，上一条必属于当前周期）
    let mut last_at: Option<i64> = None;
    for s in samples {
        let new_cycle = match cycles.last_mut() {
            None => true,
            Some(cur) if cur.window_minutes != s.window_minutes => true,
            Some(cur) => match (cur.resets_at, s.resets_at) {
                (None, None) => false,
                (None, Some(_)) | (Some(_), None) => true,
                (Some(prev_resets), Some(resets)) => {
                    let shift = resets - prev_resets;
                    if shift.abs() <= CYCLE_SHIFT_TOLERANCE {
                        false
                    } else {
                        let elapsed = last_at.map(|t| s.captured_at - t).unwrap_or(0);
                        // 位移与经过时间一致，且上一周期的重置时间尚未过去 → 滚动窗口自然顺延，仍是同一周期。
                        // 上一重置时间已过期时属于下一周期（空闲一个周期后重新使用），不能合并进旧周期。
                        let sliding = shift > 0
                            && prev_resets > s.captured_at
                            && (shift - elapsed).abs() <= CYCLE_SHIFT_TOLERANCE;
                        if sliding {
                            cur.resets_at = Some(resets);
                        }
                        !sliding
                    }
                }
            },
        };
        if new_cycle {
            cycles.push(Cycle { resets_at: s.resets_at, window_minutes: s.window_minutes });
        }
        index.push(cycles.len() - 1);
        last_at = Some(s.captured_at);
    }
    (index, cycles)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Phase;

    fn approx(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-6, "expected {b}, got {a}");
    }

    #[test]
    fn default_weights_match_spec() {
        let cfg = default_plan();
        // 7 天，每天边界上的累计理想消耗
        let expect = [25.0, 45.0, 60.0, 73.0, 83.0, 92.0, 100.0];
        for (i, e) in expect.iter().enumerate() {
            let p = (i + 1) as f64 / 7.0;
            approx(used_fraction(&cfg, p) * 100.0, *e);
        }
        // 每日预算 [25,20,15,13,10,9,9?] -> 最后一天 8
        let b = daily_budgets(&cfg, 10080);
        let ws: Vec<f64> = b.iter().map(|d| d.weight_percent).collect();
        for (a, e) in ws.iter().zip([25.0, 20.0, 15.0, 13.0, 10.0, 9.0, 8.0]) {
            approx(*a, e);
        }
    }

    #[test]
    fn phase_shares_and_remaining() {
        let cfg = default_plan();
        approx(used_fraction(&cfg, 2.0 / 7.0) * 100.0, 45.0);
        approx(used_fraction(&cfg, 5.0 / 7.0) * 100.0, 83.0);
        approx(used_fraction(&cfg, 1.0) * 100.0, 100.0);
        // progress=0 → 计划剩余 100；progress=1 → 0
        approx(plan_remaining_at(&cfg, 0.0), 100.0);
        approx(plan_remaining_at(&cfg, 1.0), 0.0);
        // 中途：raw=1-0.45=0.55 → 100*0.55 = 55
        approx(plan_remaining_at(&cfg, 2.0 / 7.0), 55.0);
    }

    #[test]
    fn non_integer_day_linear_interpolation() {
        let cfg = default_plan();
        // 第 1.5 天：25% + 0.5*20% = 35%
        approx(used_fraction(&cfg, 1.5 / 7.0) * 100.0, 35.0);
        // 第 3.5 天：45% + 15% + 13%*0.5 = 66.5%
        approx(used_fraction(&cfg, 3.5 / 7.0) * 100.0, 66.5);
    }

    #[test]
    fn uniform_mode_is_linear() {
        let mut cfg = default_plan();
        cfg.mode = "uniform".into();
        approx(used_fraction(&cfg, 0.37), 0.37);
        approx(plan_remaining_at(&cfg, 0.5), 50.0);
    }

    #[test]
    fn custom_phases_rescale() {
        let mut cfg = default_plan();
        cfg.phases = vec![
            Phase { key: "early".into(), label: "前期".into(), days: 3.0, share_percent: 50.0 },
            Phase { key: "middle".into(), label: "中期".into(), days: 2.0, share_percent: 30.0 },
            Phase { key: "late".into(), label: "后期".into(), days: 2.0, share_percent: 20.0 },
        ];
        approx(used_fraction(&cfg, 3.0 / 7.0) * 100.0, 50.0);
        approx(used_fraction(&cfg, 5.0 / 7.0) * 100.0, 80.0);
        approx(used_fraction(&cfg, 1.0) * 100.0, 100.0);
        // 非整数天：第 0-3 天 50% 由模板 [25,20] 重采样成 3 天
        let half = used_fraction(&cfg, 1.5 / 7.0) * 100.0;
        assert!(half > 0.0 && half < 50.0);
    }

    #[test]
    fn status_threshold_rules() {
        let cfg = default_plan();
        // 窗口：7 天；now 在周期起点 (progress=0)，plan=100
        let resets = 1_000_000_000i64;
        let wmin = 10080i64;
        let start = resets - wmin * 60;
        // 进度 0，实际剩余 93 → 偏差 -7 < -5，且 projected=100-(7/0)=... progress<... 用进度稍后
        let now = start; // progress 0
        let e = eval_plan(&cfg, wmin, resets, 93.0, now).unwrap();
        assert!(e.deviation < -5.0);
        // progress ~0 时 projected=100 不触发 Over，属于偏快
        assert_eq!(e.status, PlanStatus::Fast);

        // 周期中点：progress=0.5 (3.5 天)，理想消耗 66.5%，plan_remaining = 100*0.335 = 33.5
        let now = start + (wmin * 60) / 2;
        let e = eval_plan(&cfg, wmin, resets, 36.0, now).unwrap();
        approx(e.plan_remaining, 33.5);
        approx(e.deviation, 2.5);
        assert_eq!(e.status, PlanStatus::OnTrack);

        // 实际剩余极低 → 消耗过快
        let e = eval_plan(&cfg, wmin, resets, 4.0, now).unwrap();
        assert_eq!(e.status, PlanStatus::Over);

        // 剩余高于计划 + 阈值 → 消耗偏慢
        let e = eval_plan(&cfg, wmin, resets, 70.0, now).unwrap();
        assert_eq!(e.status, PlanStatus::Under);
    }

    #[test]
    fn over_when_projected_exhausts() {
        let cfg = default_plan();
        let wmin = 10080i64;
        let resets = 2_000_000_000i64;
        let start = resets - wmin * 60;
        // progress=0.25 (1.75 天)：理想消耗 = 25 + 0.75*20 = 40 → plan_rem = 100*0.6 = 60
        // 实际剩余 50 → 已用 50%；按进度外推 used_at_reset = 50/0.25 = 200 → projected=0 → Over
        let now = start + (wmin * 60) / 4;
        let e = eval_plan(&cfg, wmin, resets, 50.0, now).unwrap();
        approx(e.plan_remaining, 60.0);
        assert!(e.deviation < -5.0);
        assert_eq!(e.status, PlanStatus::Over);
        approx(e.projected_reset_remaining, 0.0);
    }

    #[test]
    fn early_progress_does_not_trigger_over_by_projection() {
        let cfg = default_plan();
        let wmin = 10080i64;
        let resets = 2_000_000_000i64;
        let start = resets - wmin * 60;
        // progress = 5%，剩余 85%：偏差已低于 -5，但周期进度不足 10%，不做平均速度外推
        let now = start + (wmin * 60) / 20;
        let e = eval_plan(&cfg, wmin, resets, 85.0, now).unwrap();
        assert!(e.deviation < -5.0);
        approx(e.projected_reset_remaining, 100.0);
        assert_eq!(e.status, PlanStatus::Fast);
    }

    #[test]
    fn window_reset_and_expired() {
        let cfg = default_plan();
        let wmin = 300i64; // 5 小时短周期
        let resets = 1_700_000_000i64;
        let start = resets - wmin * 60;
        // 周期中点
        let e = eval_plan(&cfg, wmin, resets, 50.0, start + wmin * 30).unwrap();
        assert!(!e.window_ended);
        assert!(e.progress > 0.49 && e.progress < 0.51);
        // 已过期
        let e = eval_plan(&cfg, wmin, resets, 0.0, resets + 100).unwrap();
        assert!(e.window_ended);
        approx(e.progress, 1.0);
        approx(e.plan_remaining, 0.0);
    }

    #[test]
    fn today_budget_shrinks_over_day() {
        let cfg = default_plan();
        let wmin = 10080i64;
        let resets = 1_800_000_000i64;
        let start = resets - wmin * 60;
        // day 1 起点：今日预算 = 第 1 天权重 25 = 25
        let e = eval_plan(&cfg, wmin, resets, 100.0, start).unwrap();
        approx(e.today_budget, 25.0);
        // day 1 过半：12.5
        let e = eval_plan(&cfg, wmin, resets, 100.0, start + 86400 / 2).unwrap();
        approx(e.today_budget, 12.5);
        // 最后一天：8
        let e = eval_plan(&cfg, wmin, resets, 10.0, start + 6 * 86400).unwrap();
        approx(e.today_budget, 8.0);
    }

    #[test]
    fn temporary_boost_lowers_plan() {
        let mut cfg = default_plan();
        cfg.temp_boost = true;
        approx(plan_remaining_at(&cfg, 1.0), 0.0);
        approx(plan_remaining_at(&cfg, 0.0), 100.0);
        let normal = default_plan();
        assert!(plan_remaining_at(&cfg, 0.5) < plan_remaining_at(&normal, 0.5));
    }

    #[test]
    fn pace_requires_enough_history() {
        let now = 1_000_000i64;
        let p = compute_pace(&[], 80.0, Some(now + 86400), now);
        assert!(!p.sufficient_history);
        let short = vec![
            SamplePoint { captured_at: now - 1800, used_percent: 10.0 },
            SamplePoint { captured_at: now, used_percent: 12.0 },
        ];
        let p = compute_pace(&short, 80.0, Some(now + 86400), now);
        assert!(!p.sufficient_history);
        assert!(p.eta_exhaust_at.is_none());
    }

    #[test]
    fn pace_burn_and_eta() {
        let now = 1_000_000i64;
        // 3 小时消耗 6 个百分点 → 2 pp/小时
        let s = vec![
            SamplePoint { captured_at: now - 3 * 3600, used_percent: 10.0 },
            SamplePoint { captured_at: now - 2 * 3600, used_percent: 12.0 },
            SamplePoint { captured_at: now - 3600, used_percent: 14.0 },
            SamplePoint { captured_at: now, used_percent: 16.0 },
        ];
        let p = compute_pace(&s, 84.0, Some(now + 100 * 3600), now);
        assert!(p.sufficient_history);
        approx(p.burn_per_hour.unwrap(), 2.0);
        approx(p.burn_per_day.unwrap(), 48.0);
        // eta = now + 84/2 h = now + 42h < reset(100h)
        approx(p.eta_exhaust_at.unwrap() as f64, (now + 42 * 3600) as f64);
        // 外推到重置时剩余 = 84 - 2*100 → 0 → 会耗尽
        approx(p.projected_reset_remaining.unwrap(), 0.0);
        assert_eq!(p.exhausted_before_reset, Some(true));
        // required = 84/100 = 0.84 pp/h → ratio = 2/0.84
        approx(p.required_per_hour.unwrap(), 0.84);
        approx(p.speed_ratio.unwrap(), 2.0 / 0.84);
    }

    #[test]
    fn window_sample_since_clamps_to_window_start() {
        let now = 1_000_000i64;
        let fallback = now - 24 * 3600;
        let resets = now + 3 * 3600;
        // 5 小时窗口：起点为 resets - 300 分钟，并保留 120 秒时钟容差
        assert_eq!(window_sample_since(fallback, Some(resets), Some(300)), resets - 300 * 60 - 120);
        // 周窗口起点早于 24 小时回看 → 仍使用 fallback
        assert_eq!(window_sample_since(fallback, Some(now + 86400), Some(10080)), fallback);
        // 缺少窗口信息时不收窄
        assert_eq!(window_sample_since(fallback, None, Some(300)), fallback);
        assert_eq!(window_sample_since(fallback, Some(resets), None), fallback);
    }

    #[test]
    fn pace_flat_usage_has_no_eta() {
        let now = 1_000_000i64;
        let s = vec![
            SamplePoint { captured_at: now - 4 * 3600, used_percent: 20.0 },
            SamplePoint { captured_at: now - 2 * 3600, used_percent: 20.0 },
            SamplePoint { captured_at: now, used_percent: 20.0 },
        ];
        let p = compute_pace(&s, 80.0, Some(now + 86400), now);
        assert!(p.sufficient_history);
        approx(p.burn_per_hour.unwrap(), 0.0);
        assert!(p.eta_exhaust_at.is_none());
        // 零消耗：外推剩余不变（80%），不会耗尽
        approx(p.projected_reset_remaining.unwrap(), 80.0);
        assert_eq!(p.exhausted_before_reset, Some(false));
    }

    fn cyc(captured_at: i64, resets_at: Option<i64>, window_minutes: i64) -> CycleSample {
        CycleSample { captured_at, resets_at, window_minutes: Some(window_minutes) }
    }

    #[test]
    fn group_by_cycle_splits_on_reset_and_tolerates_jitter() {
        let w = 7 * 86400;
        let r1 = 1_800_000_000i64;
        let s = vec![
            cyc(r1 - w, Some(r1), w),
            cyc(r1 - w + 180, Some(r1 + 1), w), // ±1 秒抖动：同一周期
            cyc(r1 - 60, Some(r1), w),
            cyc(r1 + 60, Some(r1 + w), w), // 正常重置：进入下一周期
            cyc(r1 + 240, Some(r1 + w), w),
        ];
        let (index, cycles) = group_by_cycle(&s);
        assert_eq!(index, vec![0, 0, 0, 1, 1]);
        assert_eq!(
            cycles,
            vec![
                Cycle { resets_at: Some(r1), window_minutes: Some(w) },
                Cycle { resets_at: Some(r1 + w), window_minutes: Some(w) },
            ]
        );
        assert!(group_by_cycle(&[]).0.is_empty());
    }

    #[test]
    fn group_by_cycle_early_reset_and_window_change_start_new_cycle() {
        let w = 7 * 86400;
        let r1 = 1_800_000_000i64;
        // 重置时间提前（位移为负，不是自然顺延）→ 新周期
        let s = vec![cyc(r1 - w, Some(r1), w), cyc(r1 - w + 180, Some(r1 - 86400), w)];
        let (index, cycles) = group_by_cycle(&s);
        assert_eq!(index, vec![0, 1]);
        assert_eq!(cycles[1].resets_at, Some(r1 - 86400));
        // 窗口时长变化 → 新周期
        let s = vec![cyc(r1 - w, Some(r1), w), cyc(r1 - w + 180, Some(r1), 5 * 86400)];
        assert_eq!(group_by_cycle(&s).0, vec![0, 1]);
    }

    #[test]
    fn group_by_cycle_follows_sliding_window() {
        // Codex 5 小时窗口：每次读取 resetsAt 随读取时间一起顺延
        let r = 1_800_000_000i64;
        let s = vec![
            cyc(r, Some(r + 300 * 60), 300),
            cyc(r + 180, Some(r + 180 + 300 * 60), 300),
            cyc(r + 360, Some(r + 360 + 300 * 60), 300),
        ];
        let (index, cycles) = group_by_cycle(&s);
        assert_eq!(index, vec![0, 0, 0]);
        // 周期采用最新的重置时间
        assert_eq!(cycles.len(), 1);
        assert_eq!(cycles[0].resets_at, Some(r + 360 + 300 * 60));
        // 位移与经过时间不一致（如停用后重新计时）→ 新周期
        let s = vec![cyc(r, Some(r + 300 * 60), 300), cyc(r + 180, Some(r + 7200 + 300 * 60), 300)];
        assert_eq!(group_by_cycle(&s).0, vec![0, 1]);
    }

    #[test]
    fn group_by_cycle_expired_sliding_window_starts_new_cycle() {
        // 滚动 5 小时窗口空闲一个周期后重新使用：上一重置时间已过期，
        // 新重置时间位移恰好约等于经过时间，应归入新周期而不是合并进旧周期
        let r = 1_800_000_000i64;
        let w = 300 * 60;
        let s = vec![
            cyc(r, Some(r + w), 300),
            cyc(r + w + 1800, Some(r + w + 1800 + w), 300),
        ];
        let (index, cycles) = group_by_cycle(&s);
        assert_eq!(index, vec![0, 1]);
        assert_eq!(cycles.len(), 2);
        assert_eq!(cycles[0].resets_at, Some(r + w));
        assert_eq!(cycles[1].resets_at, Some(r + w + 1800 + w));
    }

    #[test]
    fn current_cycle_filter_excludes_previous_cycle_samples() {
        // 固定周窗口：上一周期采样的重置时间等于本周期起点，不算本周期
        let window = 10080;
        let resets = 2_000_000_000i64;
        assert!(sample_in_current_cycle(Some(resets), Some(resets), Some(window)));
        assert!(!sample_in_current_cycle(Some(resets - window * 60), Some(resets), Some(window)));
        // 滚动 5 小时窗口：上一周期采样重置时间约等于本周期起点，应排除；本周期采样保留
        let m = 300;
        let start = resets - m * 60;
        assert!(!sample_in_current_cycle(Some(start), Some(resets), Some(m)));
        assert!(sample_in_current_cycle(Some(resets - 3600), Some(resets), Some(m)));
        // 缺少重置时间信息时不拦截
        assert!(sample_in_current_cycle(None, Some(resets), Some(window)));
        assert!(sample_in_current_cycle(Some(1), None, Some(window)));
    }

    #[test]
    fn group_by_cycle_keeps_missing_reset_time_separate() {
        let w = 7 * 86400;
        let r1 = 1_800_000_000i64;
        let s = vec![
            CycleSample { captured_at: r1 - w, resets_at: None, window_minutes: Some(w) },
            CycleSample { captured_at: r1 - w + 180, resets_at: None, window_minutes: Some(w) },
            cyc(r1 - w + 360, Some(r1), w),
            CycleSample { captured_at: r1 - w + 540, resets_at: None, window_minutes: Some(w) },
        ];
        let (index, cycles) = group_by_cycle(&s);
        assert_eq!(index, vec![0, 0, 1, 2]);
        assert_eq!(cycles.iter().filter(|c| c.resets_at.is_none()).count(), 2);
    }

    #[test]
    fn pace_flags_exhaustion_before_reset() {
        let now = 1_000_000i64;
        // 剩余 10%；3 小时消耗 3pp（1pp/h），距重置 20h → 重置时剩余 -10 → 0，会耗尽
        let s = vec![
            SamplePoint { captured_at: now - 3 * 3600, used_percent: 87.0 },
            SamplePoint { captured_at: now, used_percent: 90.0 },
        ];
        let p = compute_pace(&s, 10.0, Some(now + 20 * 3600), now);
        assert!(p.sufficient_history);
        approx(p.projected_reset_remaining.unwrap(), 0.0);
        assert_eq!(p.exhausted_before_reset, Some(true));
    }

    fn pair(t: i64, s: f64, sr: Option<i64>, w: f64, wr: Option<i64>) -> RatioPair {
        RatioPair { captured_at: t, short_used_percent: s, short_resets_at: sr, weekly_used_percent: w, weekly_resets_at: wr }
    }

    #[test]
    fn ratio_estimate_from_paired_increments() {
        let wr = Some(2_000_000);
        let pairs = vec![
            pair(0, 0.0, Some(1000), 10.0, wr),
            pair(60, 5.0, Some(1000), 11.0, wr),
            pair(120, 10.0, Some(1000), 12.0, wr),
            pair(180, 10.5, Some(1000), 12.2, wr),
            // 5 小时窗口重置：下降与新重置时间都不计入
            pair(200, 0.0, Some(2000), 12.2, wr),
            pair(260, 8.0, Some(2000), 14.0, wr),
            pair(320, 16.0, Some(2000), 16.0, wr),
        ];
        let e = estimate_ratio(&pairs).unwrap();
        approx(e.short_span_pp, 26.5);
        approx(e.weekly_span_pp, 6.0);
        approx(e.ratio, 6.0 / 26.5);
        assert_eq!(e.interval_count, 5);
        assert_eq!(e.first_at, 0);
        assert_eq!(e.last_at, 320);
        // 两个 5 小时周期各累计 ≥5pp：范围按周期分别估算
        approx(e.cycle_min_ratio.unwrap(), 2.2 / 10.5);
        approx(e.cycle_max_ratio.unwrap(), 3.8 / 16.0);
    }

    #[test]
    fn ratio_estimate_skips_resets_recovery_and_missing_reset_time() {
        let wr = Some(2_000_000);
        let pairs = vec![
            pair(0, 10.0, Some(1000), 20.0, wr),
            // 已用下降（额度恢复 / 提前重置）→ 不计入
            pair(60, 8.0, Some(1000), 19.0, wr),
            pair(120, 20.0, Some(1000), 22.0, wr),
            // 周窗口重置时间变化 → 不计入
            pair(180, 30.0, Some(1000), 24.0, Some(3_000_000)),
            pair(240, 40.0, Some(1000), 26.0, Some(3_000_000)),
            // 缺少重置时间 → 不计入
            pair(300, 50.0, None, 28.0, Some(3_000_000)),
            pair(360, 60.0, None, 30.0, Some(3_000_000)),
        ];
        let e = estimate_ratio(&pairs).unwrap();
        // 只计入 60→120 与 180→240 两段（重置变化、缺少重置时间、用量下降的区间都跳过）
        approx(e.short_span_pp, 12.0 + 10.0);
        approx(e.weekly_span_pp, 3.0 + 2.0);
        approx(e.ratio, 5.0 / 22.0);
        assert_eq!(e.interval_count, 2);
        assert!(e.cycle_min_ratio.is_none() && e.cycle_max_ratio.is_none());
    }

    #[test]
    fn ratio_estimate_requires_enough_usage() {
        let wr = Some(2_000_000);
        // 累计 5 小时用量不足 20pp
        let small = vec![
            pair(0, 0.0, Some(1000), 10.0, wr),
            pair(60, 10.0, Some(1000), 12.0, wr),
            pair(120, 19.0, Some(1000), 13.8, wr),
        ];
        assert!(estimate_ratio(&small).is_none());
        // 5 小时用量够但周额度增量不足 2pp
        let flat_weekly = vec![
            pair(0, 0.0, Some(1000), 10.0, wr),
            pair(60, 30.0, Some(1000), 11.0, wr),
        ];
        assert!(estimate_ratio(&flat_weekly).is_none());
        assert!(estimate_ratio(&[]).is_none());
        assert!(estimate_ratio(&[pair(0, 0.0, Some(1000), 0.0, wr)]).is_none());
    }

    #[test]
    fn anchor_rebalances_after_partial_recovery_with_same_deadline() {
        let cfg = default_plan();
        let resets_at = 1_800_000_000;
        let window_minutes = 10080;
        let cycle_start = resets_at - window_minutes * 60;
        let now = cycle_start + 4 * 86400;
        let anchor = PlanAnchor {
            at: now,
            remaining: 100.0,
            deadline: resets_at,
            cycle_resets_at: resets_at,
            reason: "partial_recovery".into(),
        };
        let base = eval_plan(&cfg, window_minutes, resets_at, 100.0, now).unwrap();
        let re = eval_plan_with_anchor(&cfg, window_minutes, resets_at, 100.0, now, Some(&anchor)).unwrap();
        // 旧曲线会把中途恢复 100% 误判为消耗偏慢；重锚后偏差归零且仍有今日预算
        assert_eq!(base.status, PlanStatus::Under);
        assert_eq!(re.status, PlanStatus::OnTrack);
        assert!(re.anchored);
        approx(re.plan_remaining, 100.0);
        assert!(re.today_budget > 0.0);
        assert_eq!(re.plan_deadline, Some(resets_at));

        let later = now + 86400;
        let re2 = eval_plan_with_anchor(&cfg, window_minutes, resets_at, 90.0, later, Some(&anchor)).unwrap();
        assert!(re2.plan_remaining < 100.0 && re2.plan_remaining > 0.0);
        assert!(re2.anchored);
    }

    #[test]
    fn card_anchor_uses_card_expiry_deadline() {
        let cfg = default_plan();
        let now = 1_900_000_000;
        let resets_at = now + 5 * 86400;
        let deadline = now + 2 * 86400;
        let anchor = PlanAnchor {
            at: now,
            remaining: 60.0,
            deadline,
            cycle_resets_at: resets_at,
            reason: "reset_card".into(),
        };
        let e = eval_plan_with_anchor(&cfg, 10080, resets_at, 60.0, now, Some(&anchor)).unwrap();
        approx(e.plan_remaining, 60.0);
        assert_eq!(e.plan_deadline, Some(deadline));
        assert_eq!(e.anchor_reason.as_deref(), Some("reset_card"));
        let budgets = daily_budgets_with_anchor(&cfg, 10080, resets_at, Some(&anchor), now);
        assert_eq!(budgets.len(), 2);
        assert!(budgets.iter().all(|b| b.weight_percent > 0.0));
    }

    #[test]
    fn anchor_ignored_when_cycle_reset_moved() {
        let cfg = default_plan();
        let resets_at = 2_000_000_000;
        let now = 1_900_000_000;
        let anchor = PlanAnchor {
            at: now,
            remaining: 80.0,
            deadline: now + 3 * 86400,
            cycle_resets_at: resets_at,
            reason: "early_reset".into(),
        };
        assert!(!anchor_is_active(&anchor, resets_at + 3600, now));
        let e = eval_plan_with_anchor(&cfg, 10080, resets_at + 3600, 80.0, now, Some(&anchor)).unwrap();
        assert!(!e.anchored);
    }

    #[test]
    fn anchor_stays_active_when_sliding_window_resets_at_shifts() {
        let resets_at = 2_000_000_000;
        let now = 1_900_000_000;
        let anchor = PlanAnchor {
            at: now,
            remaining: 80.0,
            deadline: resets_at,
            cycle_resets_at: resets_at,
            reason: "early_reset".into(),
        };
        // 5 分钟后的下一次采集：滚动窗口 resetsAt 顺延 300 秒，仍属同一周期
        assert!(anchor_is_active(&anchor, resets_at + 300, now + 300));
        // 位移超过经过时间（重置时间被改到更晚）→ 失效
        assert!(!anchor_is_active(&anchor, resets_at + 300 + 3600, now + 300));
    }

    #[test]
    fn daily_budgets_follow_temp_boost() {
        let normal = daily_budgets(&default_plan(), 10080);
        let mut boosted_cfg = default_plan();
        boosted_cfg.temp_boost = true;
        let boosted = daily_budgets(&boosted_cfg, 10080);
        assert_eq!(normal.len(), boosted.len());
        // 加速后前期权重更大（更快消耗），总权重仍约 100
        assert!(boosted[0].weight_percent > normal[0].weight_percent);
        let sum: f64 = boosted.iter().map(|d| d.weight_percent).sum();
        approx(sum, 100.0);
        for (n, b) in normal.iter().zip(&boosted) {
            assert!((n.weight_percent - b.weight_percent).abs() > 1e-6);
        }
    }
}

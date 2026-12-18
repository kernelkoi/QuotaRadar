use crate::models::{Phase, PlanConfig};
use serde::{Deserialize, Serialize};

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
        reserve_percent: 5.0,
        deviation_threshold_percent: 5.0,
        temp_boost: false,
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

/// 计划剩余额度 = 应急储备 + (100% - 应急储备) × 原始理想剩余比例。
/// 启用临时加速时对原始理想剩余比例做幂次压缩（更快消耗），应急储备保持不变。
pub fn plan_remaining_at(cfg: &PlanConfig, progress: f64) -> f64 {
    let reserve = cfg.reserve_percent.clamp(0.0, 50.0);
    let raw_remaining = (1.0 - used_fraction(cfg, progress)).clamp(0.0, 1.0);
    let effective = if cfg.temp_boost { raw_remaining.powf(1.5) } else { raw_remaining };
    reserve + (100.0 - reserve) * effective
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
    pub reserve_percent: f64,
    pub threshold: f64,
    /// 按周期以来平均速度外推的重置时剩余（百分点）
    pub projected_reset_remaining: f64,
    pub window_ended: bool,
    pub temp_boost: bool,
}

pub fn eval_plan(
    cfg: &PlanConfig,
    window_minutes: i64,
    resets_at: i64,
    actual_remaining: f64,
    now: i64,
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
    let raw_ideal_remaining = (1.0 - used_fraction(cfg, progress)) * 100.0;
    let plan_remaining = plan_remaining_at(cfg, progress);
    let deviation = actual_remaining - plan_remaining;
    let reserve = cfg.reserve_percent.clamp(0.0, 50.0);
    let threshold = cfg.deviation_threshold_percent.max(0.0);
    let projected_reset_remaining = if progress >= MIN_PROJECTION_PROGRESS {
        (100.0 - actual_used / progress).clamp(0.0, 100.0)
    } else {
        100.0
    };
    let status = if deviation > threshold {
        PlanStatus::Under
    } else if deviation < -threshold {
        // 与预警阈值分开：应急储备被击穿或预计重置前会击穿储备 → 消耗过快
        if actual_remaining <= reserve || projected_reset_remaining < reserve {
            PlanStatus::Over
        } else {
            PlanStatus::Fast
        }
    } else {
        PlanStatus::OnTrack
    };
    let pos_days = progress * td;
    let day_idx = (pos_days.floor() as u32).min((td.ceil() as u32).saturating_sub(1));
    let day_end_days = ((day_idx as f64) + 1.0).min(td);
    let p_end = if td > 0.0 { day_end_days / td } else { 1.0 };
    let today_budget = (plan_remaining - plan_remaining_at(cfg, p_end)).max(0.0);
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
        reserve_percent: reserve,
        threshold,
        projected_reset_remaining,
        window_ended: now >= resets_at,
        temp_boost: cfg.temp_boost,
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
                weight_percent: (used_fraction(cfg, p1) - used_fraction(cfg, p0)) * 100.0,
                start_offset_days: p0 * td,
                end_offset_days: p1 * td,
            }
        })
        .collect()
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
    /// 预计重置时剩余低于应急储备（或已耗尽）时为 true
    pub exhausted_before_reset: Option<bool>,
}

/// 由历史采样估计近期消耗速度与预计耗尽时间。
/// 仅在采样跨度 >= 1 小时且至少 2 个有效点时才计算（足够历史数据）。
pub fn compute_pace(
    samples: &[SamplePoint],
    actual_remaining: f64,
    resets_at: Option<i64>,
    reserve_percent: f64,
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
            Some(((actual_remaining - reserve_percent).max(0.0)) / h)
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
    // 按近期斜率外推到重置时的剩余，并与应急储备比较；与「预计重置时还剩」展示口径一致
    let projected_reset_remaining = remaining_hours.map(|h| (actual_remaining - slope * h).clamp(0.0, 100.0));
    let exhausted_before_reset = projected_reset_remaining.map(|p| p < reserve_percent);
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
    fn phase_shares_and_reserve() {
        let cfg = default_plan();
        approx(used_fraction(&cfg, 2.0 / 7.0) * 100.0, 45.0);
        approx(used_fraction(&cfg, 5.0 / 7.0) * 100.0, 83.0);
        approx(used_fraction(&cfg, 1.0) * 100.0, 100.0);
        // progress=0 → 计划剩余 100；progress=1 → 应急储备 5
        approx(plan_remaining_at(&cfg, 0.0), 100.0);
        approx(plan_remaining_at(&cfg, 1.0), 5.0);
        // 中途：raw=1-0.45=0.55 → 5 + 95*0.55 = 57.25
        approx(plan_remaining_at(&cfg, 2.0 / 7.0), 57.25);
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
        approx(plan_remaining_at(&cfg, 0.5), 5.0 + 95.0 * 0.5);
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
    fn status_threshold_and_reserve_are_independent() {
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

        // 周期中点：progress=0.5 (3.5 天)，理想消耗 66.5%，plan_remaining = 5+95*0.335 = 36.825
        let now = start + (wmin * 60) / 2;
        let e = eval_plan(&cfg, wmin, resets, 36.0, now).unwrap();
        approx(e.plan_remaining, 36.825);
        approx(e.deviation, -0.825);
        assert_eq!(e.status, PlanStatus::OnTrack);

        // 实际剩余低于储备 5% → 消耗过快
        let e = eval_plan(&cfg, wmin, resets, 4.0, now).unwrap();
        assert_eq!(e.status, PlanStatus::Over);

        // 剩余高于计划 + 阈值 → 消耗偏慢
        let e = eval_plan(&cfg, wmin, resets, 70.0, now).unwrap();
        assert_eq!(e.status, PlanStatus::Under);
    }

    #[test]
    fn over_when_projected_breaks_reserve() {
        let cfg = default_plan();
        let wmin = 10080i64;
        let resets = 2_000_000_000i64;
        let start = resets - wmin * 60;
        // progress=0.25 (1.75 天)：理想消耗 = 25 + 0.75*20 = 40 → plan_rem = 5+95*0.6 = 62
        // 实际剩余 50 → 已用 50%；按进度外推 used_at_reset = 50/0.25 = 200 → projected=0 < reserve → Over
        let now = start + (wmin * 60) / 4;
        let e = eval_plan(&cfg, wmin, resets, 50.0, now).unwrap();
        approx(e.plan_remaining, 62.0);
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
        approx(e.plan_remaining, 5.0);
    }

    #[test]
    fn today_budget_shrinks_over_day() {
        let cfg = default_plan();
        let wmin = 10080i64;
        let resets = 1_800_000_000i64;
        let start = resets - wmin * 60;
        // day 1 起点：今日预算 = 95% × 第 1 天权重 25 = 23.75
        let e = eval_plan(&cfg, wmin, resets, 100.0, start).unwrap();
        approx(e.today_budget, 23.75);
        // day 1 过半：11.875
        let e = eval_plan(&cfg, wmin, resets, 100.0, start + 86400 / 2).unwrap();
        approx(e.today_budget, 11.875);
        // 最后一天：95% × 8 = 7.6
        let e = eval_plan(&cfg, wmin, resets, 10.0, start + 6 * 86400).unwrap();
        approx(e.today_budget, 7.6);
    }

    #[test]
    fn temporary_boost_keeps_reserve() {
        let mut cfg = default_plan();
        cfg.temp_boost = true;
        approx(plan_remaining_at(&cfg, 1.0), 5.0);
        approx(plan_remaining_at(&cfg, 0.0), 100.0);
        let normal = default_plan();
        assert!(plan_remaining_at(&cfg, 0.5) < plan_remaining_at(&normal, 0.5));
    }

    #[test]
    fn pace_requires_enough_history() {
        let now = 1_000_000i64;
        let p = compute_pace(&[], 80.0, Some(now + 86400), 5.0, now);
        assert!(!p.sufficient_history);
        let short = vec![
            SamplePoint { captured_at: now - 1800, used_percent: 10.0 },
            SamplePoint { captured_at: now, used_percent: 12.0 },
        ];
        let p = compute_pace(&short, 80.0, Some(now + 86400), 5.0, now);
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
        let p = compute_pace(&s, 84.0, Some(now + 100 * 3600), 5.0, now);
        assert!(p.sufficient_history);
        approx(p.burn_per_hour.unwrap(), 2.0);
        approx(p.burn_per_day.unwrap(), 48.0);
        // eta = now + 84/2 h = now + 42h < reset(100h)
        approx(p.eta_exhaust_at.unwrap() as f64, (now + 42 * 3600) as f64);
        // 外推到重置时剩余 = 84 - 2*100 → 0 < 储备 5 → 会击穿储备
        approx(p.projected_reset_remaining.unwrap(), 0.0);
        assert_eq!(p.exhausted_before_reset, Some(true));
        // required = (84-5)/100 = 0.79 pp/h → ratio = 2/0.79
        approx(p.required_per_hour.unwrap(), 0.79);
        approx(p.speed_ratio.unwrap(), 2.0 / 0.79);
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
        let p = compute_pace(&s, 80.0, Some(now + 86400), 5.0, now);
        assert!(p.sufficient_history);
        approx(p.burn_per_hour.unwrap(), 0.0);
        assert!(p.eta_exhaust_at.is_none());
        // 零消耗：外推剩余不变（80%），不会跌破储备
        approx(p.projected_reset_remaining.unwrap(), 80.0);
        assert_eq!(p.exhausted_before_reset, Some(false));
    }

    #[test]
    fn pace_flags_reserve_breach_even_when_eta_is_after_reset() {
        let now = 1_000_000i64;
        // 剩余 20%，储备 5%；3 小时消耗 0.48pp（0.16pp/h），距重置 100h → 重置时剩余 4% < 5%
        let s = vec![
            SamplePoint { captured_at: now - 3 * 3600, used_percent: 79.52 },
            SamplePoint { captured_at: now, used_percent: 80.0 },
        ];
        let p = compute_pace(&s, 20.0, Some(now + 100 * 3600), 5.0, now);
        assert!(p.sufficient_history);
        approx(p.projected_reset_remaining.unwrap(), 4.0);
        assert_eq!(p.exhausted_before_reset, Some(true));
        // 名义耗尽时间晚于重置，但已预警会击穿储备
        assert!(p.eta_exhaust_at.unwrap() > now + 100 * 3600);
    }
}

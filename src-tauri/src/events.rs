use crate::models::PoolSnapshot;
use crate::storage::Store;
use serde::{Deserialize, Serialize};

/// 触发二次采样确认的最小恢复幅度（百分点）
pub const PARTIAL_JUMP: f64 = 5.0;
/// 视为“完全恢复/重置”的恢复幅度（百分点）
pub const FULL_JUMP: f64 = 20.0;
/// 重置时间变化判定容差（秒）
pub const RESET_SHIFT_TOLERANCE: i64 = 120;
/// 待确认样本的有效期（秒）
pub const PENDING_TTL: i64 = 600;

#[derive(Clone, Debug, PartialEq)]
pub enum AnomalyKind {
    NormalReset,
    EarlyReset,
    PartialRecovery,
    ResetTimeChanged,
    QuotaRuleChange,
    QuotaDrop,
    AccountSwitch,
}

impl AnomalyKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            AnomalyKind::NormalReset => "normal_reset",
            AnomalyKind::EarlyReset => "early_reset",
            AnomalyKind::PartialRecovery => "partial_recovery",
            AnomalyKind::ResetTimeChanged => "reset_time_changed",
            AnomalyKind::QuotaRuleChange => "quota_rule_change",
            AnomalyKind::QuotaDrop => "quota_drop",
            AnomalyKind::AccountSwitch => "account_switch",
        }
    }
    /// 异常恢复类事件需要二次采样确认，避免接口抖动误报
    pub fn needs_confirmation(&self) -> bool {
        matches!(
            self,
            AnomalyKind::EarlyReset
                | AnomalyKind::PartialRecovery
                | AnomalyKind::ResetTimeChanged
                | AnomalyKind::QuotaDrop
        )
    }
    /// 正常周期重置（含 5 小时短周期重置）也需要提醒用户；是否真正弹出由通知设置里的 reset 开关决定。
    pub fn notify(&self) -> bool {
        true
    }
}

#[derive(Clone, Debug)]
pub struct WindowState {
    pub remaining: f64,
    pub resets_at: Option<i64>,
    pub window_minutes: Option<i64>,
    /// 该状态对应的采样时间，用于区分“滚动窗口自然顺延”与真正的重置时间变化
    pub captured_at: i64,
}

#[derive(Clone, Debug)]
pub struct Anomaly {
    pub kind: AnomalyKind,
    pub title: String,
    pub detail: String,
}

/// 事件详情里的时间按本地时区格式化，与界面其余部分（前端按本地时区渲染）一致。
fn fmt_ts(ts: Option<i64>) -> String {
    ts.map(crate::local_time::fmt_local_minute).unwrap_or_else(|| "未知".into())
}

/// 百分点变化量带符号输出（避免负数再拼 "+" 变成 "+-x.x"）。
fn fmt_gain(gain: f64) -> String {
    if gain >= 0.0 {
        format!("+{gain:.1}")
    } else {
        format!("{gain:.1}")
    }
}

/// 纯函数：对比同平台/额度池/窗口的前后两次状态，判定是否出现重置或异常恢复。
pub fn classify(prev: &WindowState, new: &WindowState, now: i64) -> Option<Anomaly> {
    classify_inner(prev, new, now, false)
}

/// 计量型额度（如机场套餐流量）：剩余额度随用量持续下降，短时间大幅下降 / 上升都是正常消耗，
/// 只保留与重置时间相关的事件（正常重置、提前重置、重置时间变化）。
pub fn classify_metered(prev: &WindowState, new: &WindowState, now: i64) -> Option<Anomaly> {
    classify_inner(prev, new, now, true)
}

fn classify_inner(prev: &WindowState, new: &WindowState, now: i64, metered: bool) -> Option<Anomaly> {
    let gain = new.remaining - prev.remaining;
    let elapsed = (now - prev.captured_at).max(0);
    // 滚动窗口（如 Codex 5 小时窗口）每次读取时 resetsAt 会随墙钟一起顺延；
    // 若重置时间的位移与经过的时间基本一致，视为自然滚动而非异常。
    let sliding = match (prev.resets_at, new.resets_at) {
        // 上一周期已过期时，新重置时间属于下一周期而不是滚动顺延；
        // 否则空闲一个周期后重新使用，正常重置会被误判为自然滚动而漏报。
        (Some(a), Some(b)) => a > now && ((b - a) - elapsed).abs() <= RESET_SHIFT_TOLERANCE,
        _ => false,
    };
    let reset_changed = match (prev.resets_at, new.resets_at) {
        (Some(a), Some(b)) => (b - a).abs() > RESET_SHIFT_TOLERANCE && !sliding,
        _ => false,
    };
    let resets_advanced = match (prev.resets_at, new.resets_at) {
        (Some(a), Some(b)) => b > a + RESET_SHIFT_TOLERANCE && !sliding,
        _ => false,
    };
    let resets_moved_earlier = match (prev.resets_at, new.resets_at) {
        (Some(a), Some(b)) => b < a - RESET_SHIFT_TOLERANCE,
        _ => false,
    };
    let prev_expired = prev.resets_at.map(|r| r <= now).unwrap_or(false);

    // 1. 额度规则变化：窗口时长变化
    if let (Some(a), Some(b)) = (prev.window_minutes, new.window_minutes) {
        if a != b && a > 0 && b > 0 {
            return Some(Anomaly {
                kind: AnomalyKind::QuotaRuleChange,
                title: "额度规则变化".into(),
                detail: format!("窗口时长由 {} 分钟变为 {} 分钟。", a, b),
            });
        }
    }

    // 2. 正常重置：上一个重置时间已过，且新重置时间向后推进
    if prev_expired && resets_advanced {
        return Some(Anomaly {
            kind: AnomalyKind::NormalReset,
            title: "正常重置".into(),
            detail: format!(
                "周期重置：剩余额度 {:.1}% → {:.1}%，重置时间 {} → {}。",
                prev.remaining, new.remaining, fmt_ts(prev.resets_at), fmt_ts(new.resets_at)
            ),
        });
    }

    // 3. 额度大幅回落：用于识别“厂商撤销临时重置 / 临时加额”这类外部调整，
    //    避免把它当作正常消耗、进而误判为消耗过快。只在两次采样间隔较短且重置时间已知时判断
    //    （缺少重置时间时无法区分正常消耗与外部调整）。
    if !metered
        && gain <= -FULL_JUMP
        && !prev_expired
        && prev.resets_at.is_some()
        && new.resets_at.is_some()
        && elapsed <= PENDING_TTL
    {
        return Some(Anomaly {
            kind: AnomalyKind::QuotaDrop,
            title: "额度大幅回落".into(),
            detail: format!(
                "未到重置时间，剩余额度 {:.1}% → {:.1}%（{} 个百分点），疑似临时额度调整撤销。",
                prev.remaining, new.remaining, fmt_gain(gain)
            ),
        });
    }

    // 4. 重置时间提前，或未到重置时间就出现大幅恢复
    if resets_moved_earlier {
        return Some(Anomaly {
            kind: AnomalyKind::EarlyReset,
            title: "疑似提前重置".into(),
            detail: format!(
                "重置时间提前：{} → {}，剩余额度 {:.1}% → {:.1}%（{} 个百分点）。",
                fmt_ts(prev.resets_at), fmt_ts(new.resets_at), prev.remaining, new.remaining, fmt_gain(gain)
            ),
        });
    }
    if !metered && gain >= FULL_JUMP {
        return Some(Anomaly {
            kind: AnomalyKind::EarlyReset,
            title: "疑似提前重置 / 额度完全恢复".into(),
            detail: format!(
                "未到重置时间，剩余额度 {:.1}% → {:.1}%（{} 个百分点），重置时间 {}。",
                prev.remaining, new.remaining, fmt_gain(gain),
                if reset_changed { format!("{} → {}", fmt_ts(prev.resets_at), fmt_ts(new.resets_at)) } else { "未变".into() }
            ),
        });
    }
    if !metered && gain >= PARTIAL_JUMP {
        return Some(Anomaly {
            kind: AnomalyKind::PartialRecovery,
            title: "部分额度恢复".into(),
            detail: format!(
                "剩余额度 {:.1}% → {:.1}%（{} 个百分点），重置时间未变。",
                prev.remaining, new.remaining, fmt_gain(gain)
            ),
        });
    }
    if reset_changed {
        return Some(Anomaly {
            kind: AnomalyKind::ResetTimeChanged,
            title: "重置时间变化".into(),
            detail: format!("重置时间 {} → {}，剩余额度 {:.1}% → {:.1}%。", fmt_ts(prev.resets_at), fmt_ts(new.resets_at), prev.remaining, new.remaining),
        });
    }
    None
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Pending {
    pub platform: String,
    pub pool_id: String,
    pub window_kind: String,
    pub kind: String,
    pub baseline_remaining: f64,
    pub baseline_resets_at: Option<i64>,
    pub baseline_window_minutes: Option<i64>,
    /// 基线采样的时间戳；pending 被拒后用它作为比较基线，避免把抖动采样当基线或吞掉新异常
    #[serde(default)]
    pub baseline_captured_at: Option<i64>,
    pub observed_remaining: f64,
    pub observed_resets_at: Option<i64>,
    pub observed_at: i64,
    pub title: String,
    pub detail: String,
}

#[derive(Clone, Debug)]
pub struct NewEvent {
    pub platform: String,
    pub pool_id: String,
    pub kind: String,
    pub window_kind: Option<String>,
    pub title: String,
    pub detail: String,
    pub notify: bool,
}

pub struct Analysis {
    pub events: Vec<NewEvent>,
    pub needs_recheck: bool,
}

pub fn pending_key(platform: &str, pool_id: &str, window_kind: &str) -> String {
    format!("pending:{platform}:{pool_id}:{window_kind}")
}

/// 对单个池快照做事件检测。调用前该快照尚未写入 samples。
/// 结果事件由调用方写入 store（add_event），pending 状态由本函数维护。
pub fn analyze_snapshot(store: &Store, snap: &PoolSnapshot, prev_account_hint: Option<&str>, now: i64) -> Analysis {
    let mut events = Vec::new();
    let mut needs_recheck = false;

    // 模拟 / 手动数据不是真实采集：不参与异常检测，不产生事件与系统通知（见 AGENTS 红线）。
    if !snap.is_real {
        return Analysis { events, needs_recheck };
    }

    // 账户切换：以池级 account_hint 比较。机场套餐的 account_hint 是「已用 / 总额」用量摘要，
    // 每次用量变化都会变，不代表账户切换，跳过。
    let account_changed = snap.platform != crate::models::PLATFORM_CLASH
        && matches!(
            (prev_account_hint, snap.account_hint.as_deref()),
            (Some(prev), Some(cur)) if !prev.is_empty() && !cur.is_empty() && prev != cur
        );
    if account_changed {
        let prev = prev_account_hint.unwrap_or_default();
        let cur = snap.account_hint.as_deref().unwrap_or_default();
        if !store.has_recent_event(&snap.platform, &snap.pool_id, "account_switch", None, now - 3600) {
            events.push(NewEvent {
                platform: snap.platform.clone(),
                pool_id: snap.pool_id.clone(),
                kind: AnomalyKind::AccountSwitch.as_str().into(),
                window_kind: None,
                title: "账户切换".into(),
                detail: format!("检测到采集账户由 {prev} 变为 {cur}，历史曲线可能不连续。"),
                notify: true,
            });
        }
        // 上一账户的采样与 pending 不能作为新账户的基线：清掉待确认状态，本轮跳过窗口异常比较，
        // 避免账户间剩余额度差异被误报为部分恢复 / 提前重置 / 额度回落。
        for w in &snap.windows {
            store.delete_kv(&pending_key(&snap.platform, &snap.pool_id, &w.kind));
        }
        return Analysis { events, needs_recheck };
    }

    for w in &snap.windows {
        let key = pending_key(&snap.platform, &snap.pool_id, &w.kind);
        let pending: Option<Pending> = store.get_kv(&key).and_then(|s| serde_json::from_str(&s).ok());
        let prev = store.last_sample_before(&snap.platform, &snap.pool_id, &w.kind, now - 60 * 86400, snap.captured_at);

        // pending 被拒（视为接口抖动）时，改用 pending 记录的抖动前基线做本轮比较：
        // 既不拿抖动值当基线（避免反向误报），也不吞掉本次采样上的真实新异常。
        let mut rejected_baseline: Option<(f64, Option<i64>, Option<i64>, i64)> = None;
        if let Some(p) = pending {
            let same_resets = match (p.observed_resets_at, w.resets_at) {
                (Some(a), Some(b)) => (a - b).abs() <= RESET_SHIFT_TOLERANCE,
                (None, None) => true,
                _ => false,
            };
            let confirmed = now - p.observed_at <= PENDING_TTL
                && (w.remaining_percent - p.observed_remaining).abs() <= 8.0
                && same_resets;
            store.delete_kv(&key);
            if confirmed {
                let kind = p.kind.clone();
                let notify = matches!(kind.as_str(), "early_reset" | "partial_recovery" | "reset_time_changed" | "quota_drop");
                events.push(NewEvent {
                    platform: snap.platform.clone(),
                    pool_id: snap.pool_id.clone(),
                    kind,
                    window_kind: Some(w.kind.clone()),
                    title: format!("{}（已二次采样确认）", p.title),
                    detail: p.detail.clone(),
                    notify,
                });
                continue; // 已确认的异常不再与上一采样重复比较
            }
            // 未被确认：视为接口抖动，丢弃 pending；有基线时间戳时继续按基线比较
            match p.baseline_captured_at {
                Some(at) => {
                    rejected_baseline = Some((
                        p.baseline_remaining,
                        p.baseline_resets_at,
                        p.baseline_window_minutes,
                        at,
                    ));
                }
                None => continue, // 旧格式 pending 缺少基线时间，保守跳过本轮
            }
        }

        let prev_state = if let Some((remaining, resets_at, window_minutes, captured_at)) = rejected_baseline {
            WindowState { remaining, resets_at, window_minutes, captured_at }
        } else {
            // 上一次采样严格早于本次（last_sample_before 已保证），无需再防同一秒的重复比较
            let Some(prev) = prev else { continue };
            WindowState {
                remaining: prev.remaining_percent,
                resets_at: prev.resets_at,
                window_minutes: prev.window_minutes,
                captured_at: prev.captured_at,
            }
        };
        let new_state = WindowState {
            remaining: w.remaining_percent,
            resets_at: w.resets_at,
            window_minutes: w.window_minutes,
            captured_at: snap.captured_at,
        };
        let anomaly = if snap.platform == crate::models::PLATFORM_CLASH {
            classify_metered(&prev_state, &new_state, now)
        } else {
            classify(&prev_state, &new_state, now)
        };
        if let Some(a) = anomaly {
            if a.kind.needs_confirmation() {
                let p = Pending {
                    platform: snap.platform.clone(),
                    pool_id: snap.pool_id.clone(),
                    window_kind: w.kind.clone(),
                    kind: a.kind.as_str().to_string(),
                    baseline_remaining: prev_state.remaining,
                    baseline_resets_at: prev_state.resets_at,
                    baseline_window_minutes: prev_state.window_minutes,
                    baseline_captured_at: Some(prev_state.captured_at),
                    observed_remaining: w.remaining_percent,
                    observed_resets_at: w.resets_at,
                    observed_at: now,
                    title: a.title.clone(),
                    detail: a.detail.clone(),
                };
                if let Ok(js) = serde_json::to_string(&p) {
                    store.set_kv(&key, &js);
                    needs_recheck = true;
                }
            } else {
                events.push(NewEvent {
                    platform: snap.platform.clone(),
                    pool_id: snap.pool_id.clone(),
                    kind: a.kind.as_str().into(),
                    window_kind: Some(w.kind.clone()),
                    title: a.title,
                    detail: a.detail,
                    notify: a.kind.notify(),
                });
            }
        }
    }

    Analysis { events, needs_recheck }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::QuotaWindow;

    const NOW: i64 = 1_800_000_000;

    fn st(remaining: f64, resets: Option<i64>, minutes: Option<i64>) -> WindowState {
        WindowState { remaining, resets_at: resets, window_minutes: minutes, captured_at: NOW - 300 }
    }

    #[test]
    fn normal_reset_when_expired_and_advanced() {
        let prev = st(10.0, Some(NOW - 60), Some(10080));
        let new = st(100.0, Some(NOW - 60 + 10080 * 60), Some(10080));
        let a = classify(&prev, &new, NOW).unwrap();
        assert_eq!(a.kind, AnomalyKind::NormalReset);
        assert!(!a.kind.needs_confirmation());
        assert!(a.kind.notify());
    }

    #[test]
    fn early_reset_when_reset_time_moves_earlier() {
        let prev = st(30.0, Some(NOW + 3 * 86400), Some(10080));
        let new = st(100.0, Some(NOW + 7 * 86400), Some(10080));
        // 新重置时间比旧的重置时间晚 → 不是提前；但剩余大幅恢复 → 仍是疑似提前重置
        let a = classify(&prev, &new, NOW).unwrap();
        assert_eq!(a.kind, AnomalyKind::EarlyReset);
        assert!(a.kind.needs_confirmation());
    }

    #[test]
    fn early_reset_moved_earlier() {
        let prev = st(40.0, Some(NOW + 4 * 86400), Some(10080));
        let new = st(25.0, Some(NOW + 2 * 86400), Some(10080));
        let a = classify(&prev, &new, NOW).unwrap();
        assert_eq!(a.kind, AnomalyKind::EarlyReset);
    }

    #[test]
    fn rolling_window_slide_is_not_anomaly() {
        // 滚动 5 小时窗口：6 分钟后 resetsAt 顺延 360 秒，剩余额度正常下降
        let prev = st(50.0, Some(NOW + 5 * 3600), Some(300));
        let new = WindowState { remaining: 48.0, resets_at: Some(NOW + 5 * 3600 + 360), window_minutes: Some(300), captured_at: NOW };
        assert!(classify(&prev, &new, NOW).is_none());
        // 顺延幅度明显超出经过时间 → 仍识别为重置时间变化
        let extended = WindowState { remaining: 48.0, resets_at: Some(NOW + 5 * 3600 + 7200), window_minutes: Some(300), captured_at: NOW };
        let a = classify(&prev, &extended, NOW).unwrap();
        assert_eq!(a.kind, AnomalyKind::ResetTimeChanged);
    }

    #[test]
    fn expired_rolling_window_reset_is_normal_reset() {
        // 滚动 5 小时窗口空闲一个周期后重新使用：上一重置时间已过期，
        // 新重置时间位移恰好约等于经过时间，不能误判为自然滚动而漏掉正常重置
        let prev = WindowState {
            remaining: 5.0,
            resets_at: Some(NOW - 3600),
            window_minutes: Some(300),
            captured_at: NOW - 6 * 3600,
        };
        let new = WindowState {
            remaining: 100.0,
            resets_at: Some(NOW + 5 * 3600),
            window_minutes: Some(300),
            captured_at: NOW,
        };
        let a = classify(&prev, &new, NOW).unwrap();
        assert_eq!(a.kind, AnomalyKind::NormalReset);
        assert!(a.kind.notify());
    }

    #[test]
    fn partial_recovery_small_jump() {
        let prev = st(42.0, Some(NOW + 3 * 86400), Some(10080));
        let new = st(52.0, Some(NOW + 3 * 86400), Some(10080));
        let a = classify(&prev, &new, NOW).unwrap();
        assert_eq!(a.kind, AnomalyKind::PartialRecovery);
        assert!(a.kind.needs_confirmation());
    }

    #[test]
    fn tiny_fluctuation_is_ignored() {
        let prev = st(42.0, Some(NOW + 3 * 86400), Some(10080));
        let new = st(44.0, Some(NOW + 3 * 86400), Some(10080));
        assert!(classify(&prev, &new, NOW).is_none());
        // 正常消耗下降也忽略
        let used = st(40.0, Some(NOW + 3 * 86400), Some(10080));
        assert!(classify(&prev, &used, NOW).is_none());
    }

    #[test]
    fn reset_time_change_without_recovery() {
        let prev = st(42.0, Some(NOW + 3 * 86400), Some(10080));
        let new = st(40.0, Some(NOW + 5 * 86400), Some(10080));
        let a = classify(&prev, &new, NOW).unwrap();
        assert_eq!(a.kind, AnomalyKind::ResetTimeChanged);
        assert!(a.kind.needs_confirmation());
    }

    #[test]
    fn quota_rule_change_when_window_changes() {
        let prev = st(42.0, Some(NOW + 3 * 86400), Some(10080));
        let new = st(42.0, Some(NOW + 3 * 86400), Some(7200));
        let a = classify(&prev, &new, NOW).unwrap();
        assert_eq!(a.kind, AnomalyKind::QuotaRuleChange);
        assert!(!a.kind.needs_confirmation());
    }

    #[test]
    fn metered_quota_ignores_usage_swings() {
        let reset = Some(NOW + 20 * 86400);
        let prev = st(80.0, reset, None);
        // 10 分钟内流量消耗 25 个百分点属于正常使用，不报「额度大幅回落」
        let down = WindowState { remaining: 55.0, resets_at: reset, window_minutes: None, captured_at: NOW };
        assert!(classify_metered(&prev, &down, NOW).is_none());
        // 剩余额度上升也不当作恢复事件
        let up = WindowState { remaining: 95.0, resets_at: reset, window_minutes: None, captured_at: NOW };
        assert!(classify_metered(&prev, &up, NOW).is_none());
        // 重置时间变化仍会报出
        let moved = WindowState { remaining: 70.0, resets_at: Some(NOW + 18 * 86400), window_minutes: None, captured_at: NOW };
        assert_eq!(classify_metered(&prev, &moved, NOW).unwrap().kind, AnomalyKind::EarlyReset);
        // 到期后重置时间后移 → 正常重置
        let expired = st(5.0, Some(NOW - 60), None);
        let renewed = WindowState { remaining: 100.0, resets_at: Some(NOW + 30 * 86400), window_minutes: None, captured_at: NOW };
        assert_eq!(classify_metered(&expired, &renewed, NOW).unwrap().kind, AnomalyKind::NormalReset);
    }

    #[test]
    fn clash_usage_summary_is_not_account_switch() {
        let store = Store::open_memory().unwrap();
        let reset = NOW + 20 * 86400;
        let clash_snap = |captured: i64, remaining: f64, hint: &str| {
            let mut s = snap(captured, remaining, reset, Some(hint));
            s.platform = "clash".into();
            s.pool_id = "clash:uid".into();
            s.source = "clash-profile".into();
            s.windows[0].kind = "billing".into();
            s.windows[0].window_minutes = None;
            s
        };
        store.save_pool_snapshot(&clash_snap(NOW - 60, 80.0, "10.00 / 200 GB")).unwrap();
        let next = clash_snap(NOW, 79.0, "11.00 / 200 GB");
        let a = analyze_snapshot(&store, &next, Some("10.00 / 200 GB"), NOW);
        assert!(a.events.iter().all(|e| e.kind != "account_switch"), "clash 用量摘要变化不应报账户切换");
    }

    #[test]
    fn account_switch_skips_window_classification_and_clears_pending() {
        let store = Store::open_memory().unwrap();
        let reset = NOW + 5 * 86400;
        // 旧账户：基线 40%，且有一条待确认的异常
        store.save_pool_snapshot(&snap(NOW - 300, 40.0, reset, Some("acct-a"))).unwrap();
        store.set_kv(&pending_key("codex", "codex:codex", "weekly"), "{}");
        // 新账户剩余 90%：只应报账户切换，不应再报部分恢复/提前重置，也不应保留旧 pending
        let a = analyze_snapshot(&store, &snap(NOW, 90.0, reset, Some("acct-b")), Some("acct-a"), NOW);
        assert_eq!(a.events.len(), 1);
        assert_eq!(a.events[0].kind, "account_switch");
        assert!(!a.needs_recheck);
        assert!(store.get_kv(&pending_key("codex", "codex:codex", "weekly")).is_none());
    }

    #[test]
    fn non_real_snapshots_never_produce_events() {
        let store = Store::open_memory().unwrap();
        // 模拟数据跨过周期边界：即使额度从 10% 恢复到 100%，也不产生重置事件或通知
        let mut prev = snap(NOW - 300, 10.0, NOW - 60, None);
        prev.source = "mock".into();
        prev.is_real = false;
        store.save_pool_snapshot(&prev).unwrap();
        let mut next = snap(NOW, 100.0, NOW - 60 + 300 * 60, None);
        next.source = "mock".into();
        next.is_real = false;
        let a = analyze_snapshot(&store, &next, None, NOW);
        assert!(a.events.is_empty());
        assert!(!a.needs_recheck);
        // 手动输入同样不参与异常检测
        let mut manual = snap(NOW, 100.0, NOW + 3600, None);
        manual.source = "manual".into();
        manual.is_real = false;
        manual.windows[0].resets_at = Some(NOW + 3600);
        assert!(analyze_snapshot(&store, &manual, None, NOW).events.is_empty());
    }

    fn snap(now: i64, remaining: f64, resets: i64, account: Option<&str>) -> PoolSnapshot {
        PoolSnapshot {
            platform: "codex".into(),
            pool_id: "codex:codex".into(),
            pool_label: "Codex".into(),
            plan_type: Some("plus".into()),
            account_hint: account.map(|s| s.to_string()),
            windows: vec![QuotaWindow {
                kind: "weekly".into(),
                label: "周额度".into(),
                used_percent: 100.0 - remaining,
                remaining_percent: remaining,
                window_minutes: Some(10080),
                resets_at: Some(resets),
            }],
            reset_credits: None,
            captured_at: now,
            source: "codex-app-server".into(),
            is_real: true,
            status: "ok".into(),
            error: None,
            total_bytes: None,
            used_bytes: None,
        }
    }

    #[test]
    fn anomaly_requires_second_sample_confirmation() {
        let store = Store::open_memory().unwrap();
        let reset = NOW + 5 * 86400;
        // 第一次采样：基线 40%
        let a0 = analyze_snapshot(&store, &snap(NOW, 40.0, reset, Some("…a")), None, NOW);
        assert!(a0.events.is_empty());
        store.save_pool_snapshot(&snap(NOW, 40.0, reset, Some("…a"))).unwrap();
        // 第二次：突然恢复到 95%（接口抖动场景）
        let a1 = analyze_snapshot(&store, &snap(NOW + 60, 95.0, reset, Some("…a")), Some("…a"), NOW + 60);
        assert!(a1.events.is_empty(), "首次异常只能进入待确认");
        assert!(a1.needs_recheck);
        store.save_pool_snapshot(&snap(NOW + 60, 95.0, reset, Some("…a"))).unwrap();
        // 二次采样回落到 40% → 判定为抖动，不产生事件
        let a2 = analyze_snapshot(&store, &snap(NOW + 75, 40.0, reset, Some("…a")), Some("…a"), NOW + 75);
        assert!(a2.events.is_empty());
        assert!(!a2.needs_recheck);
        assert!(store.get_kv(&pending_key("codex", "codex:codex", "weekly")).is_none());
        store.save_pool_snapshot(&snap(NOW + 75, 40.0, reset, Some("…a"))).unwrap();

        // 再次出现异常并二次采样确认 → 记录事件
        let a3 = analyze_snapshot(&store, &snap(NOW + 120, 96.0, reset, Some("…a")), Some("…a"), NOW + 120);
        assert!(a3.events.is_empty() && a3.needs_recheck);
        store.save_pool_snapshot(&snap(NOW + 120, 96.0, reset, Some("…a"))).unwrap();
        let a4 = analyze_snapshot(&store, &snap(NOW + 135, 96.0, reset, Some("…a")), Some("…a"), NOW + 135);
        assert_eq!(a4.events.len(), 1);
        assert_eq!(a4.events[0].kind, "early_reset");
        assert!(a4.events[0].notify);
        assert!(a4.events[0].title.contains("已二次采样确认"));
        assert!(!a4.needs_recheck);
    }

    #[test]
    fn event_detail_timestamps_are_local() {
        // 详情文本走统一的本地时间格式化（见 local_time），不再输出 UTC
        assert_eq!(fmt_ts(Some(0)), crate::local_time::fmt_local_minute(0));
        assert_eq!(fmt_ts(Some(1_797_400_000)), crate::local_time::fmt_local_minute(1_797_400_000));
        assert_eq!(fmt_ts(None), "未知");
    }

    #[test]
    fn normal_reset_emits_immediately() {
        let store = Store::open_memory().unwrap();
        let reset = NOW - 60;
        store.save_pool_snapshot(&snap(NOW - 30, 10.0, reset, Some("…a"))).unwrap();
        let a = analyze_snapshot(&store, &snap(NOW, 100.0, reset + 10080 * 60, Some("…a")), Some("…a"), NOW);
        assert_eq!(a.events.len(), 1);
        assert_eq!(a.events[0].kind, "normal_reset");
        assert!(a.events[0].notify);
        assert!(!a.needs_recheck);
    }

    #[test]
    fn account_switch_detected() {
        let store = Store::open_memory().unwrap();
        let reset = NOW + 5 * 86400;
        store.save_pool_snapshot(&snap(NOW - 60, 80.0, reset, Some("…aaa111"))).unwrap();
        let a = analyze_snapshot(&store, &snap(NOW, 80.0, reset, Some("…bbb222")), Some("…aaa111"), NOW);
        assert!(a.events.iter().any(|e| e.kind == "account_switch"));
        // 模拟调用方落库：window_kind 为 NULL（池级事件）
        let ev = a.events.iter().find(|e| e.kind == "account_switch").unwrap();
        store.add_event(&ev.platform, &ev.pool_id, &ev.kind, ev.window_kind.as_deref(), NOW, &ev.title, &ev.detail, "");
        // 下一周期账户提示仍是新账户 → 1 小时内不应重复产生账户切换事件
        store.save_pool_snapshot(&snap(NOW, 80.0, reset, Some("…bbb222"))).unwrap();
        let b = analyze_snapshot(&store, &snap(NOW + 300, 80.0, reset, Some("…bbb222")), Some("…bbb222"), NOW + 300);
        assert!(b.events.iter().all(|e| e.kind != "account_switch"), "同一账户切换不应重复通知");
    }

    #[test]
    fn large_drop_is_quota_adjustment_not_consumption() {
        let reset = NOW + 5 * 86400;
        let prev = st(80.0, Some(reset), Some(10080));
        let new = st(50.0, Some(reset), Some(10080));
        let a = classify(&prev, &new, NOW).unwrap();
        assert_eq!(a.kind, AnomalyKind::QuotaDrop);
        assert!(a.kind.needs_confirmation());
        assert!(a.kind.notify());
        // 重置时间未知时无法区分正常消耗与外部调整，不报额度回落
        let unknown_prev = st(80.0, None, Some(10080));
        let unknown_new = st(50.0, None, Some(10080));
        assert!(classify(&unknown_prev, &unknown_new, NOW).is_none());
    }

    #[test]
    fn early_reset_detail_formats_negative_gain_without_double_sign() {
        let prev = st(40.0, Some(NOW + 4 * 86400), Some(10080));
        let new = st(25.0, Some(NOW + 2 * 86400), Some(10080));
        let a = classify(&prev, &new, NOW).unwrap();
        assert_eq!(a.kind, AnomalyKind::EarlyReset);
        assert!(a.detail.contains("（-15.0 个百分点）"), "{}", a.detail);
        assert!(!a.detail.contains("+-"), "{}", a.detail);
    }

    #[test]
    fn rejected_pending_compares_against_baseline_and_keeps_new_anomaly() {
        let store = Store::open_memory().unwrap();
        let reset = NOW + 5 * 86400;
        // 基线 40%
        store.save_pool_snapshot(&snap(NOW - 300, 40.0, reset, Some("…a"))).unwrap();
        // 抖动到 95% → 进入 pending
        let a1 = analyze_snapshot(&store, &snap(NOW, 95.0, reset, Some("…a")), Some("…a"), NOW);
        assert!(a1.events.is_empty() && a1.needs_recheck);
        store.save_pool_snapshot(&snap(NOW, 95.0, reset, Some("…a"))).unwrap();
        // 下一采样既不是 95%（拒掉 pending），也不是基线 40%，而是 15%：
        // 相对基线的真实回落不能被吞掉，应生成新的 pending
        let a2 = analyze_snapshot(&store, &snap(NOW + 15, 15.0, reset, Some("…a")), Some("…a"), NOW + 15);
        assert!(a2.events.is_empty());
        assert!(a2.needs_recheck, "相对基线的新异常应重新进入待确认");
        let p: Pending = serde_json::from_str(&store.get_kv(&pending_key("codex", "codex:codex", "weekly")).unwrap()).unwrap();
        assert_eq!(p.kind, "quota_drop");
        assert_eq!(p.baseline_remaining, 40.0);
    }
}

use crate::models::{EventItem, IntelItem, PoolSnapshot};
use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;
use std::sync::Mutex;

pub struct Store {
    conn: Mutex<Connection>,
}

fn log_db_err(op: &str, res: rusqlite::Result<usize>) {
    if let Err(e) = res {
        eprintln!("[quotaradar] SQLite {op} 失败：{e}");
    }
}

fn map_intel_row(r: &rusqlite::Row) -> rusqlite::Result<IntelItem> {
    Ok(IntelItem {
        uid: r.get(0)?,
        source: r.get(1)?,
        platform: r.get(2)?,
        post_id: r.get(3)?,
        url: r.get(4)?,
        event_type: r.get(5)?,
        reset_type: r.get(6)?,
        title: r.get(7)?,
        summary: r.get(8)?,
        posted_at: r.get(9)?,
        discovered_at: r.get(10)?,
        credibility: r.get(11)?,
        is_read: r.get::<_, i64>(12)? != 0,
    })
}

fn map_event_row(r: &rusqlite::Row) -> rusqlite::Result<EventItem> {
    Ok(EventItem {
        id: r.get(0)?,
        platform: r.get(1)?,
        pool_id: r.get(2)?,
        kind: r.get(3)?,
        window_kind: r.get(4)?,
        detected_at: r.get(5)?,
        title: r.get(6)?,
        detail: r.get(7)?,
    })
}

#[derive(Clone, Debug)]
pub struct SampleRow {
    pub captured_at: i64,
    pub used_percent: f64,
    pub remaining_percent: f64,
    pub resets_at: Option<i64>,
    pub window_minutes: Option<i64>,
    pub source: String,
    pub is_real: bool,
}

impl Store {
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let conn = Connection::open(path)?;
        let s = Self { conn: Mutex::new(conn) };
        s.init()?;
        Ok(s)
    }

    #[cfg(test)]
    pub fn open_memory() -> rusqlite::Result<Self> {
        let conn = Connection::open_in_memory()?;
        let s = Self { conn: Mutex::new(conn) };
        s.init()?;
        Ok(s)
    }

    fn init(&self) -> rusqlite::Result<()> {
        let c = self.conn.lock().unwrap();
        c.execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE IF NOT EXISTS kv(key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS samples(
               id INTEGER PRIMARY KEY AUTOINCREMENT,
               platform TEXT NOT NULL, pool_id TEXT NOT NULL, window_kind TEXT NOT NULL,
               used_percent REAL NOT NULL, remaining_percent REAL NOT NULL,
               resets_at INTEGER, window_minutes INTEGER,
               captured_at INTEGER NOT NULL, source TEXT NOT NULL, is_real INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_samples ON samples(platform,pool_id,window_kind,captured_at);
             CREATE TABLE IF NOT EXISTS pool_state(
               platform TEXT NOT NULL, pool_id TEXT NOT NULL, data TEXT NOT NULL, updated_at INTEGER NOT NULL,
               PRIMARY KEY(platform,pool_id)
             );
             CREATE TABLE IF NOT EXISTS intel(
               uid TEXT PRIMARY KEY, source TEXT NOT NULL, platform TEXT NOT NULL, post_id TEXT NOT NULL,
               url TEXT NOT NULL, event_type TEXT NOT NULL, reset_type TEXT, title TEXT NOT NULL, summary TEXT NOT NULL,
               posted_at INTEGER NOT NULL, discovered_at INTEGER NOT NULL, credibility TEXT NOT NULL,
               is_read INTEGER NOT NULL DEFAULT 0, raw TEXT
             );
             CREATE INDEX IF NOT EXISTS idx_intel_posted ON intel(posted_at DESC);
             CREATE TABLE IF NOT EXISTS events(
               id INTEGER PRIMARY KEY AUTOINCREMENT, platform TEXT NOT NULL, pool_id TEXT NOT NULL, kind TEXT NOT NULL,
               window_kind TEXT, detected_at INTEGER NOT NULL, title TEXT NOT NULL, detail TEXT NOT NULL, data TEXT
             );
             CREATE INDEX IF NOT EXISTS idx_events_detected ON events(detected_at DESC);",
        )?;
        Ok(())
    }

    pub fn get_kv(&self, key: &str) -> Option<String> {
        let c = self.conn.lock().unwrap();
        c.query_row("SELECT value FROM kv WHERE key=?1", params![key], |r| r.get(0))
            .optional()
            .ok()
            .flatten()
    }

    pub fn set_kv(&self, key: &str, value: &str) {
        let c = self.conn.lock().unwrap();
        log_db_err(
            "set_kv",
            c.execute(
                "INSERT INTO kv(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                params![key, value],
            ),
        );
    }

    pub fn delete_kv(&self, key: &str) {
        let c = self.conn.lock().unwrap();
        log_db_err("delete_kv", c.execute("DELETE FROM kv WHERE key=?1", params![key]));
    }

    /// 保存一次成功采集：更新该池最新状态，并为每个窗口写入历史采样（同一事务，避免部分写入）。
    pub fn save_pool_snapshot(&self, snap: &PoolSnapshot) {
        let c = self.conn.lock().unwrap();
        let json = match serde_json::to_string(snap) {
            Ok(j) => j,
            Err(e) => {
                eprintln!("[quotaradar] 序列化额度快照失败：{e}");
                return;
            }
        };
        let tx = match c.unchecked_transaction() {
            Ok(t) => t,
            Err(e) => {
                eprintln!("[quotaradar] 开启 SQLite 事务失败：{e}");
                return;
            }
        };
        if let Err(e) = tx.execute(
            "INSERT INTO pool_state(platform,pool_id,data,updated_at) VALUES(?1,?2,?3,?4)
             ON CONFLICT(platform,pool_id) DO UPDATE SET data=excluded.data, updated_at=excluded.updated_at",
            params![snap.platform, snap.pool_id, json, snap.captured_at],
        ) {
            eprintln!("[quotaradar] 保存额度快照失败：{e}");
            return;
        }
        if snap.source != "manual" {
            // 手动数据不是持续采集：只保存最新快照，不写入历史采样，避免伪造消耗曲线与速度估算。
            for w in &snap.windows {
                if let Err(e) = tx.execute(
                    "INSERT INTO samples(platform,pool_id,window_kind,used_percent,remaining_percent,resets_at,window_minutes,captured_at,source,is_real)
                     VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                    params![
                        snap.platform, snap.pool_id, w.kind, w.used_percent, w.remaining_percent,
                        w.resets_at, w.window_minutes, snap.captured_at, snap.source, if snap.is_real { 1 } else { 0 }
                    ],
                ) {
                    eprintln!("[quotaradar] 保存采样失败：{e}");
                    return;
                }
            }
        }
        if let Err(e) = tx.commit() {
            eprintln!("[quotaradar] 提交额度快照事务失败：{e}");
        }
    }

    pub fn load_pool_snapshots(&self) -> Vec<PoolSnapshot> {
        let c = self.conn.lock().unwrap();
        let mut out = Vec::new();
        if let Ok(mut stmt) = c.prepare("SELECT data FROM pool_state ORDER BY platform, pool_id") {
            if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) {
                for r in rows.flatten() {
                    if let Ok(s) = serde_json::from_str::<PoolSnapshot>(&r) {
                        out.push(s);
                    }
                }
            }
        }
        out
    }

    /// 删除某平台的缓存快照。keep=None 删除全部；keep=Some(ids) 仅保留列表内的池。
    pub fn delete_pool_state(&self, platform: &str, keep: Option<&[String]>) {
        let c = self.conn.lock().unwrap();
        match keep {
            None => {
                let _ = c.execute("DELETE FROM pool_state WHERE platform=?1", params![platform]);
            }
            Some(ids) => {
                let existing: Vec<String> = c
                    .prepare("SELECT pool_id FROM pool_state WHERE platform=?1")
                    .and_then(|mut s| {
                        s.query_map(params![platform], |r| r.get::<_, String>(0))
                            .map(|rows| rows.flatten().collect())
                    })
                    .unwrap_or_default();
                for pid in existing {
                    if !ids.contains(&pid) {
                        let _ = c.execute("DELETE FROM pool_state WHERE platform=?1 AND pool_id=?2", params![platform, pid]);
                    }
                }
            }
        }
    }

    pub fn samples(&self, platform: &str, pool_id: &str, window_kind: &str, since: i64) -> Vec<SampleRow> {
        let c = self.conn.lock().unwrap();
        let mut out = Vec::new();
        if let Ok(mut stmt) = c.prepare(
            "SELECT captured_at, used_percent, remaining_percent, resets_at, window_minutes, source, is_real
             FROM samples WHERE platform=?1 AND pool_id=?2 AND window_kind=?3 AND captured_at>=?4
             ORDER BY captured_at ASC",
        ) {
            if let Ok(rows) = stmt.query_map(params![platform, pool_id, window_kind, since], |r| {
                Ok(SampleRow {
                    captured_at: r.get(0)?,
                    used_percent: r.get(1)?,
                    remaining_percent: r.get(2)?,
                    resets_at: r.get(3)?,
                    window_minutes: r.get(4)?,
                    source: r.get(5)?,
                    is_real: r.get::<_, i64>(6)? != 0,
                })
            }) {
                out = rows.flatten().collect();
            }
        }
        out
    }

    pub fn prune_samples(&self, before: i64) {
        let c = self.conn.lock().unwrap();
        log_db_err("prune_samples", c.execute("DELETE FROM samples WHERE captured_at<?1", params![before]));
    }

    /// 某平台当前已缓存的额度池 ID 列表。
    pub fn pool_ids(&self, platform: &str) -> Vec<String> {
        let c = self.conn.lock().unwrap();
        c.prepare("SELECT pool_id FROM pool_state WHERE platform=?1 ORDER BY pool_id")
            .and_then(|mut s| {
                s.query_map(params![platform], |r| r.get::<_, String>(0))
                    .map(|rows| rows.flatten().collect())
            })
            .unwrap_or_default()
    }

    /// 删除采样：pool_id=None 删除该平台全部，否则只删指定池。
    #[allow(dead_code)]
    pub fn delete_samples(&self, platform: &str, pool_id: Option<&str>) {
        let c = self.conn.lock().unwrap();
        match pool_id {
            Some(pid) => {
                let _ = c.execute("DELETE FROM samples WHERE platform=?1 AND pool_id=?2", params![platform, pid]);
            }
            None => {
                let _ = c.execute("DELETE FROM samples WHERE platform=?1", params![platform]);
            }
        }
    }

    /// 删除指定前缀的 kv 键（例如 `pending:codex:`）。
    pub fn delete_kv_prefix(&self, prefix: &str) {
        let c = self.conn.lock().unwrap();
        let pattern = format!("{}%", prefix.replace('%', "\\%").replace('_', "\\_"));
        log_db_err(
            "delete_kv_prefix",
            c.execute("DELETE FROM kv WHERE key LIKE ?1 ESCAPE '\\'", params![pattern]),
        );
    }

    /// 插入一条情报；返回 true 表示新插入（首次发现）。
    pub fn upsert_intel(&self, item: &IntelItem) -> bool {
        let c = self.conn.lock().unwrap();
        match c.execute(
            "INSERT OR IGNORE INTO intel(uid,source,platform,post_id,url,event_type,reset_type,title,summary,posted_at,discovered_at,credibility,is_read)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
            params![
                item.uid, item.source, item.platform, item.post_id, item.url, item.event_type,
                item.reset_type, item.title, item.summary, item.posted_at, item.discovered_at,
                item.credibility, if item.is_read { 1 } else { 0 }
            ],
        ) {
            Ok(n) => n > 0,
            Err(e) => {
                eprintln!("[quotaradar] 写入情报失败：{e}");
                false
            }
        }
    }

    pub fn list_intel(&self, platform: Option<&str>, unread_only: bool, limit: i64) -> Vec<IntelItem> {
        let c = self.conn.lock().unwrap();
        let mut sql = String::from(
            "SELECT uid,source,platform,post_id,url,event_type,reset_type,title,summary,posted_at,discovered_at,credibility,is_read FROM intel WHERE 1=1",
        );
        let mut args: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
        if let Some(p) = platform {
            sql.push_str(" AND platform=?");
            args.push(Box::new(p.to_string()));
        }
        if unread_only {
            sql.push_str(" AND is_read=0");
        }
        sql.push_str(" ORDER BY posted_at DESC LIMIT ?");
        args.push(Box::new(limit));
        let mut out = Vec::new();
        if let Ok(mut stmt) = c.prepare(&sql) {
            let refs: Vec<&dyn rusqlite::ToSql> = args.iter().map(|b| b.as_ref()).collect();
            if let Ok(rows) = stmt.query_map(refs.as_slice(), map_intel_row) {
                out = rows.flatten().collect();
            }
        }
        out
    }

    /// 某平台最近 48 小时内的官方重置类公告（用于总览卡片提醒）。
    pub fn latest_reset_alert(&self, platform: &str, since: i64) -> Option<IntelItem> {
        let c = self.conn.lock().unwrap();
        c.query_row(
            "SELECT uid,source,platform,post_id,url,event_type,reset_type,title,summary,posted_at,discovered_at,credibility,is_read
             FROM intel WHERE platform=?1 AND posted_at>=?2 AND event_type IN ('official_reset','official_reset_and_bank')
             ORDER BY posted_at DESC LIMIT 1",
            params![platform, since],
            map_intel_row,
        )
        .optional()
        .ok()
        .flatten()
    }

    /// 标记已读：uid 优先；否则按 platform 过滤（None 表示全部平台）。
    pub fn mark_intel_read(&self, uid: Option<&str>, platform: Option<&str>) {
        let c = self.conn.lock().unwrap();
        match (uid, platform) {
            (Some(u), _) => {
                log_db_err("mark_intel_read", c.execute("UPDATE intel SET is_read=1 WHERE uid=?1", params![u]));
            }
            (None, Some(p)) => {
                log_db_err(
                    "mark_intel_read",
                    c.execute("UPDATE intel SET is_read=1 WHERE platform=?1 AND is_read=0", params![p]),
                );
            }
            (None, None) => {
                log_db_err("mark_intel_read", c.execute("UPDATE intel SET is_read=1 WHERE is_read=0", []));
            }
        }
    }

    pub fn unread_count(&self) -> i64 {
        let c = self.conn.lock().unwrap();
        c.query_row("SELECT COUNT(*) FROM intel WHERE is_read=0", [], |r| r.get(0)).unwrap_or(0)
    }

    #[allow(dead_code)]
    pub fn intel_count(&self) -> i64 {
        let c = self.conn.lock().unwrap();
        c.query_row("SELECT COUNT(*) FROM intel", [], |r| r.get(0)).unwrap_or(0)
    }

    pub fn add_event(&self, platform: &str, pool_id: &str, kind: &str, window_kind: Option<&str>, detected_at: i64, title: &str, detail: &str, data: &str) -> i64 {
        let c = self.conn.lock().unwrap();
        log_db_err(
            "add_event",
            c.execute(
                "INSERT INTO events(platform,pool_id,kind,window_kind,detected_at,title,detail,data) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
                params![platform, pool_id, kind, window_kind, detected_at, title, detail, data],
            ),
        );
        c.last_insert_rowid()
    }

    /// 相同 kind 且 window_kind 相同且发生在窗口内的事件是否已存在（避免重复记录）。
    /// window_kind 为 None 时匹配 NULL（池级事件，如账户切换）。
    pub fn has_recent_event(&self, platform: &str, pool_id: &str, kind: &str, window_kind: Option<&str>, since: i64) -> bool {
        let c = self.conn.lock().unwrap();
        let n: i64 = match window_kind {
            Some(wk) => c
                .query_row(
                    "SELECT COUNT(*) FROM events WHERE platform=?1 AND pool_id=?2 AND kind=?3 AND window_kind=?4 AND detected_at>=?5",
                    params![platform, pool_id, kind, wk, since],
                    |r| r.get(0),
                )
                .unwrap_or(0),
            None => c
                .query_row(
                    "SELECT COUNT(*) FROM events WHERE platform=?1 AND pool_id=?2 AND kind=?3 AND window_kind IS NULL AND detected_at>=?4",
                    params![platform, pool_id, kind, since],
                    |r| r.get(0),
                )
                .unwrap_or(0),
        };
        n > 0
    }

    pub fn list_events(&self, platform: Option<&str>, limit: i64) -> Vec<EventItem> {
        let c = self.conn.lock().unwrap();
        let mut out = Vec::new();
        let sql = match platform {
            Some(_) => "SELECT id,platform,pool_id,kind,window_kind,detected_at,title,detail FROM events WHERE platform=?1 ORDER BY detected_at DESC LIMIT ?2",
            None => "SELECT id,platform,pool_id,kind,window_kind,detected_at,title,detail FROM events ORDER BY detected_at DESC LIMIT ?2",
        };
        if let Ok(mut stmt) = c.prepare(sql) {
            if let Some(p) = platform {
                if let Ok(rows) = stmt.query_map(params![p, limit], map_event_row) {
                    out = rows.flatten().collect();
                }
            } else if let Ok(rows) = stmt.query_map(params![rusqlite::types::Null, limit], map_event_row) {
                out = rows.flatten().collect();
            }
        }
        out
    }

    /// 查询指定池（及窗口类型，含池级事件）的最近事件，在 SQL 层过滤避免被其他池事件挤出。
    pub fn list_pool_events(&self, platform: &str, pool_id: &str, window_kind: Option<&str>, limit: i64) -> Vec<EventItem> {
        let c = self.conn.lock().unwrap();
        let mut out = Vec::new();
        let sql = "SELECT id,platform,pool_id,kind,window_kind,detected_at,title,detail FROM events
                   WHERE platform=?1 AND pool_id=?2 AND (window_kind IS NULL OR window_kind=?3)
                   ORDER BY detected_at DESC LIMIT ?4";
        if let Ok(mut stmt) = c.prepare(sql) {
            if let Ok(rows) = stmt.query_map(params![platform, pool_id, window_kind, limit], map_event_row) {
                out = rows.flatten().collect();
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{IntelItem, QuotaWindow};

    fn snap(now: i64, remaining: f64) -> PoolSnapshot {
        PoolSnapshot {
            platform: "codex".into(),
            pool_id: "codex:codex".into(),
            pool_label: "Codex".into(),
            plan_type: Some("plus".into()),
            account_hint: None,
            windows: vec![QuotaWindow {
                kind: "weekly".into(),
                label: "周额度".into(),
                used_percent: 100.0 - remaining,
                remaining_percent: remaining,
                window_minutes: Some(10080),
                resets_at: Some(now + 3600),
            }],
            reset_credits: None,
            captured_at: now,
            source: "codex-app-server".into(),
            is_real: true,
            status: "ok".into(),
            error: None,
        }
    }

    #[test]
    fn snapshots_and_samples_roundtrip() {
        let s = Store::open_memory().unwrap();
        s.save_pool_snapshot(&snap(1000, 80.0));
        s.save_pool_snapshot(&snap(2000, 70.0));
        let snaps = s.load_pool_snapshots();
        assert_eq!(snaps.len(), 1);
        assert_eq!(snaps[0].captured_at, 2000);
        let rows = s.samples("codex", "codex:codex", "weekly", 0);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].remaining_percent, 70.0);
        assert!(rows[1].resets_at.is_some());
    }

    #[test]
    fn pool_events_are_filtered_in_sql() {
        let s = Store::open_memory().unwrap();
        for i in 0..60 {
            s.add_event("codex", "other", "normal_reset", Some("weekly"), 1000 + i, "t", "d", "");
        }
        s.add_event("codex", "codex:codex", "normal_reset", Some("weekly"), 900, "target", "d", "");
        s.add_event("codex", "codex:codex", "account_switch", None, 800, "pool", "d", "");
        s.add_event("codex", "codex:codex", "normal_reset", Some("short"), 700, "short", "d", "");
        let evs = s.list_pool_events("codex", "codex:codex", Some("weekly"), 10);
        assert_eq!(evs.len(), 2);
        assert!(evs.iter().any(|e| e.title == "target"));
        assert!(evs.iter().any(|e| e.title == "pool"));
    }

    #[test]
    fn latest_reset_alert_filters_type_and_time() {
        let s = Store::open_memory().unwrap();
        let mut base = IntelItem {
            uid: "u1".into(),
            source: "tokenusage.dev".into(),
            platform: "codex".into(),
            post_id: "1".into(),
            url: "https://x.com/i/status/1".into(),
            event_type: "official_reset".into(),
            reset_type: Some("automatic".into()),
            title: "t".into(),
            summary: "s".into(),
            posted_at: 1000,
            discovered_at: 1000,
            credibility: "official_relayed".into(),
            is_read: false,
        };
        s.upsert_intel(&base);
        let mut banked = base.clone();
        banked.uid = "u2".into();
        banked.post_id = "2".into();
        banked.event_type = "banked_reset_grant".into();
        banked.posted_at = 2000;
        s.upsert_intel(&banked);
        let mut older = base.clone();
        older.uid = "u3".into();
        older.post_id = "3".into();
        older.posted_at = 500;
        s.upsert_intel(&older);
        // 只认 official_reset / official_reset_and_bank，且受 since 限制
        let alert = s.latest_reset_alert("codex", 100).unwrap();
        assert_eq!(alert.uid, "u1");
        assert!(s.latest_reset_alert("codex", 1500).is_none());
        assert!(s.latest_reset_alert("agy", 0).is_none());
        // 同为重置类时取发布时间最新的
        base.uid = "u4".into();
        base.post_id = "4".into();
        base.event_type = "official_reset_and_bank".into();
        base.posted_at = 3000;
        s.upsert_intel(&base);
        assert_eq!(s.latest_reset_alert("codex", 0).unwrap().uid, "u4");
    }

    #[test]
    fn manual_snapshot_does_not_write_samples() {
        let s = Store::open_memory().unwrap();
        let mut m = snap(1000, 80.0);
        m.source = "manual".into();
        m.is_real = false;
        s.save_pool_snapshot(&m);
        assert_eq!(s.load_pool_snapshots().len(), 1);
        assert!(s.samples("codex", "codex:codex", "weekly", 0).is_empty());
    }

    #[test]
    fn intel_dedup_and_read_state() {
        let s = Store::open_memory().unwrap();
        let item = IntelItem {
            uid: "tokenusage:codex:1".into(),
            source: "tokenusage.dev".into(),
            platform: "codex".into(),
            post_id: "1".into(),
            url: "https://x.com/i/status/1".into(),
            event_type: "official_reset".into(),
            reset_type: Some("automatic".into()),
            title: "t".into(),
            summary: "s".into(),
            posted_at: 100,
            discovered_at: 200,
            credibility: "official_relayed".into(),
            is_read: true,
        };
        assert!(s.upsert_intel(&item));
        assert!(!s.upsert_intel(&item));
        assert_eq!(s.intel_count(), 1);
        assert_eq!(s.unread_count(), 0);
        let mut item2 = item.clone();
        item2.uid = "u2".into();
        item2.is_read = false;
        item2.posted_at = 50;
        assert!(s.upsert_intel(&item2));
        assert_eq!(s.unread_count(), 1);
        // 按发布时间倒序
        let list = s.list_intel(Some("codex"), false, 10);
        assert_eq!(list[0].uid, "tokenusage:codex:1");
        s.mark_intel_read(None, None);
        assert_eq!(s.unread_count(), 0);

        // 按平台标记已读：只影响指定平台
        let mut agy = item2.clone();
        agy.uid = "u3".into();
        agy.platform = "agy".into();
        agy.is_read = false;
        assert!(s.upsert_intel(&agy));
        let mut codex = item2.clone();
        codex.uid = "u4".into();
        codex.platform = "codex".into();
        codex.is_read = false;
        assert!(s.upsert_intel(&codex));
        s.mark_intel_read(None, Some("agy"));
        assert_eq!(s.list_intel(Some("agy"), true, 10).len(), 0);
        assert_eq!(s.list_intel(Some("codex"), true, 10).len(), 1);
    }

    #[test]
    fn delete_samples_and_kv_prefix() {
        let s = Store::open_memory().unwrap();
        s.save_pool_snapshot(&snap(1000, 80.0));
        s.save_pool_snapshot(&snap(2000, 70.0));
        assert_eq!(s.pool_ids("codex"), vec!["codex:codex".to_string()]);
        s.set_kv("pending:codex:codex:weekly", "{}");
        s.set_kv("pending:agy:default:weekly", "{}");
        s.delete_kv_prefix("pending:codex:");
        assert!(s.get_kv("pending:codex:codex:weekly").is_none());
        assert!(s.get_kv("pending:agy:default:weekly").is_some());
        s.delete_samples("codex", Some("codex:codex"));
        assert!(s.samples("codex", "codex:codex", "weekly", 0).is_empty());
    }
}

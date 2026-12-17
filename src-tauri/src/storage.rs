use crate::models::{EventItem, IntelItem, PoolSnapshot};
use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;
use std::sync::Mutex;

pub struct Store {
    conn: Mutex<Connection>,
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
        let _ = c.execute(
            "INSERT INTO kv(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![key, value],
        );
    }

    pub fn delete_kv(&self, key: &str) {
        let c = self.conn.lock().unwrap();
        let _ = c.execute("DELETE FROM kv WHERE key=?1", params![key]);
    }

    /// 保存一次成功采集：更新该池最新状态，并为每个窗口写入历史采样。
    pub fn save_pool_snapshot(&self, snap: &PoolSnapshot) {
        let c = self.conn.lock().unwrap();
        if let Ok(json) = serde_json::to_string(snap) {
            let _ = c.execute(
                "INSERT INTO pool_state(platform,pool_id,data,updated_at) VALUES(?1,?2,?3,?4)
                 ON CONFLICT(platform,pool_id) DO UPDATE SET data=excluded.data, updated_at=excluded.updated_at",
                params![snap.platform, snap.pool_id, json, snap.captured_at],
            );
        }
        for w in &snap.windows {
            let _ = c.execute(
                "INSERT INTO samples(platform,pool_id,window_kind,used_percent,remaining_percent,resets_at,window_minutes,captured_at,source,is_real)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                params![
                    snap.platform, snap.pool_id, w.kind, w.used_percent, w.remaining_percent,
                    w.resets_at, w.window_minutes, snap.captured_at, snap.source, if snap.is_real { 1 } else { 0 }
                ],
            );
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
        let _ = c.execute("DELETE FROM samples WHERE captured_at<?1", params![before]);
    }

    /// 插入或更新一条情报；返回 true 表示新插入（首次发现）。
    pub fn upsert_intel(&self, item: &IntelItem) -> bool {
        let c = self.conn.lock().unwrap();
        let exists: Option<String> = c
            .query_row("SELECT uid FROM intel WHERE uid=?1", params![item.uid], |r| r.get(0))
            .optional()
            .ok()
            .flatten();
        if exists.is_some() {
            return false;
        }
        let _ = c.execute(
            "INSERT OR IGNORE INTO intel(uid,source,platform,post_id,url,event_type,reset_type,title,summary,posted_at,discovered_at,credibility,is_read)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
            params![
                item.uid, item.source, item.platform, item.post_id, item.url, item.event_type,
                item.reset_type, item.title, item.summary, item.posted_at, item.discovered_at,
                item.credibility, if item.is_read { 1 } else { 0 }
            ],
        );
        true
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
            if let Ok(rows) = stmt.query_map(refs.as_slice(), |r| {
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
            }) {
                out = rows.flatten().collect();
            }
        }
        out
    }

    pub fn mark_intel_read(&self, uid: Option<&str>) {
        let c = self.conn.lock().unwrap();
        match uid {
            Some(u) => {
                let _ = c.execute("UPDATE intel SET is_read=1 WHERE uid=?1", params![u]);
            }
            None => {
                let _ = c.execute("UPDATE intel SET is_read=1 WHERE is_read=0", []);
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
        let _ = c.execute(
            "INSERT INTO events(platform,pool_id,kind,window_kind,detected_at,title,detail,data) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
            params![platform, pool_id, kind, window_kind, detected_at, title, detail, data],
        );
        c.last_insert_rowid()
    }

    /// 相同 kind 且 detail 相同且发生在窗口内的事件是否已存在（避免重复记录）。
    pub fn has_recent_event(&self, platform: &str, pool_id: &str, kind: &str, window_kind: &str, since: i64) -> bool {
        let c = self.conn.lock().unwrap();
        c.query_row(
            "SELECT COUNT(*) FROM events WHERE platform=?1 AND pool_id=?2 AND kind=?3 AND window_kind=?4 AND detected_at>=?5",
            params![platform, pool_id, kind, window_kind, since],
            |r| r.get::<_, i64>(0),
        )
        .map(|n| n > 0)
        .unwrap_or(false)
    }

    pub fn list_events(&self, platform: Option<&str>, limit: i64) -> Vec<EventItem> {
        let c = self.conn.lock().unwrap();
        let mut out = Vec::new();
        let sql = match platform {
            Some(_) => "SELECT id,platform,pool_id,kind,window_kind,detected_at,title,detail FROM events WHERE platform=?1 ORDER BY detected_at DESC LIMIT ?2",
            None => "SELECT id,platform,pool_id,kind,window_kind,detected_at,title,detail FROM events ORDER BY detected_at DESC LIMIT ?2",
        };
        if let Ok(mut stmt) = c.prepare(sql) {
            let map = |r: &rusqlite::Row| -> rusqlite::Result<EventItem> {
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
            };
            if let Some(p) = platform {
                if let Ok(rows) = stmt.query_map(params![p, limit], map) {
                    out = rows.flatten().collect();
                }
            } else if let Ok(rows) = stmt.query_map(params![rusqlite::types::Null, limit], map) {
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
        s.mark_intel_read(None);
        assert_eq!(s.unread_count(), 0);
    }
}

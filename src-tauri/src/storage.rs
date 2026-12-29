use crate::models::{EventItem, IntelItem, PoolSnapshot};
use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;
use std::sync::Mutex;

pub struct Store {
    conn: Mutex<Connection>,
}

fn log_db_err(op: &str, res: rusqlite::Result<usize>) {
    if let Err(e) = res {
        crate::log::warning!("SQLite {op} 失败：{e}");
    }
}

/// 把 quick_check 的输出归纳为结论：唯一一行 "ok" 才算通过，否则把各条问题拼成一段描述。
/// 一行结果可能含多行文本（如 "*** in database main ***" 标题后的若干条问题），标题行跳过。
pub fn integrity_verdict(rows: Vec<String>) -> Result<(), String> {
    if rows.len() == 1 && rows[0] == "ok" {
        return Ok(());
    }
    let problems: Vec<&str> = rows
        .iter()
        .flat_map(|row| row.lines())
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("***"))
        .collect();
    let msg = if problems.is_empty() { "检查没有返回结果".to_string() } else { problems.join("；") };
    Err(msg.chars().take(600).collect())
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

fn map_sample_row(r: &rusqlite::Row) -> rusqlite::Result<SampleRow> {
    Ok(SampleRow {
        captured_at: r.get(0)?,
        used_percent: r.get(1)?,
        remaining_percent: r.get(2)?,
        resets_at: r.get(3)?,
        window_minutes: r.get(4)?,
        source: r.get(5)?,
        is_real: r.get::<_, i64>(6)? != 0,
    })
}

/// samples 表各查询共用的列顺序。
const SAMPLE_COLUMNS: &str = "captured_at, used_percent, remaining_percent, resets_at, window_minutes, source, is_real";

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

/// 删除数据库旁边的 WAL 共享索引（`<db>-shm`）。
/// -shm 只是 -wal 的页索引缓存，SQLite 可随时从 -wal 重新扫描重建。
/// 只在「打开数据库失败」时作为兜底调用（见 `Store::open`）——不要每次启动都无条件删除：
/// 若上一个进程被强杀后仍在收尾、还映射着旧的 -shm，删掉重建会让新旧两个映射指向不同的
/// -shm，产生 WAL 索引分叉，反而把索引写坏。返回是否确实删除了文件。
pub fn remove_stale_shm(db_path: &Path) -> bool {
    let mut shm = db_path.as_os_str().to_os_string();
    shm.push("-shm");
    let shm = std::path::PathBuf::from(shm);
    if !shm.exists() {
        return false;
    }
    match std::fs::remove_file(&shm) {
        Ok(()) => {
            crate::log::info!("已删除上次残留的共享索引 {}，将由 WAL 重新构建", shm.display());
            true
        }
        Err(e) => {
            crate::log::warning!("删除残留的共享索引 {} 失败：{e}", shm.display());
            false
        }
    }
}

/// 给路径追加后缀（如 `-wal`、`.migrating`）。
fn with_suffix(path: &Path, suffix: &str) -> std::path::PathBuf {
    let mut p = path.as_os_str().to_os_string();
    p.push(suffix);
    std::path::PathBuf::from(p)
}

/// 选择数据库最终存放路径：优先 `local_dir`（LocalAppData，不属于漫游/同步目录），
/// 首次运行时从旧的 `legacy_dir`（Roaming）迁移既有库及其 -wal。
/// 迁移失败时清理半成品并继续使用旧位置，避免残缺的新库被当成迁移完成。
pub fn prepare_db_path(local_dir: &Path, legacy_dir: &Path) -> std::path::PathBuf {
    let _ = std::fs::create_dir_all(local_dir);
    let db = local_dir.join("quotaradar.db");
    let legacy = legacy_dir.join("quotaradar.db");
    if !db.exists() && legacy.exists() && local_dir != legacy_dir {
        match migrate_legacy_db(&legacy, &db) {
            Ok(()) => crate::log::info!("数据库已从 {} 迁移到 {}", legacy.display(), db.display()),
            Err(e) => {
                crate::log::warning!("数据库迁移失败（{e}），本次继续使用旧位置 {}", legacy.display());
                return legacy;
            }
        }
    }
    db
}

/// 把旧库与 -wal 复制到同目录临时文件，全部成功后再改名到最终位置。
/// 不复制 -shm：它只是 -wal 的页索引缓存，SQLite 打开时会按 -wal 重建；源库还在写时复制出来的
/// 索引可能与 -wal 不一致。任一步失败都会清理临时文件，不留下半成品。
fn migrate_legacy_db(legacy: &Path, db: &Path) -> std::io::Result<()> {
    let tmp_db = with_suffix(db, ".migrating");
    let tmp_wal = with_suffix(db, ".migrating-wal");
    let legacy_wal = with_suffix(legacy, "-wal");
    let wal = with_suffix(db, "-wal");
    let cleanup = || {
        let _ = std::fs::remove_file(&tmp_db);
        let _ = std::fs::remove_file(&tmp_wal);
    };
    let res = (|| -> std::io::Result<()> {
        let _ = std::fs::remove_file(&tmp_db);
        let _ = std::fs::remove_file(&tmp_wal);
        std::fs::copy(legacy, &tmp_db)?;
        let has_wal = legacy_wal.exists();
        if has_wal {
            std::fs::copy(&legacy_wal, &tmp_wal)?;
        }
        // 目标位置若有孤立的旧 -wal，会与新迁移的主库不配套，先清掉
        if wal.exists() {
            std::fs::remove_file(&wal)?;
        }
        // 先就位 -wal，再改名主库：若在两次改名之间中断，目标目录只有孤立的 -wal 而没有主库，
        // 下次启动会重新执行完整迁移（清掉孤立 -wal 后重来），不会出现「有主库缺 -wal」的丢数据窗口。
        if has_wal {
            std::fs::rename(&tmp_wal, &wal)?;
        }
        if let Err(e) = std::fs::rename(&tmp_db, db) {
            if has_wal {
                let _ = std::fs::remove_file(&wal);
            }
            return Err(e);
        }
        Ok(())
    })();
    if res.is_err() {
        cleanup();
    }
    res
}

/// 打开失败是否可能是 -shm 残留 / 损坏导致：只有数据库损坏、不是数据库文件或 IO 错误时
/// 才删除 -shm 重试；BUSY（锁冲突）、无法打开、迁移 SQL 出错等不能删（可能有其他连接仍映射着 -shm）。
fn is_shm_repair_candidate(e: &rusqlite::Error) -> bool {
    matches!(
        e,
        rusqlite::Error::SqliteFailure(err, _)
            if matches!(
                err.code,
                rusqlite::ErrorCode::DatabaseCorrupt
                    | rusqlite::ErrorCode::NotADatabase
                    | rusqlite::ErrorCode::SystemIoFailure
            )
    )
}

impl Store {
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let open_once = || -> rusqlite::Result<Self> {
            let conn = Connection::open(path)?;
            let s = Self { conn: Mutex::new(conn) };
            s.init()?;
            Ok(s)
        };
        match open_once() {
            Ok(s) => Ok(s),
            Err(e) => {
                // 仅在疑似 -shm 残留 / 损坏时，才删掉可能不一致的 -shm 重试一次（见 remove_stale_shm 注释）。
                if is_shm_repair_candidate(&e) && remove_stale_shm(path) {
                    crate::log::warning!("打开数据库失败（{e}），已删除残留 -shm 后重试");
                    open_once()
                } else {
                    Err(e)
                }
            }
        }
    }

    /// 退出前把 WAL 内容合并回主文件并截断，避免遗留过大的 -wal，降低下次异常启动时的恢复风险。
    pub fn checkpoint(&self) {
        let c = self.conn.lock().unwrap();
        // PRAGMA wal_checkpoint 返回 (busy, log, checkpointed)：busy=1 表示被其他连接阻塞、未完全合并
        match c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?))
        }) {
            Ok((busy, log, done)) if busy != 0 => {
                crate::log::warning!("退出前 WAL checkpoint 被占用：log={log}, checkpointed={done}");
            }
            Ok(_) => {}
            Err(e) => crate::log::warning!("退出前 WAL checkpoint 失败：{e}"),
        }
    }

    /// 流量表只是展示用的本机采样数据，损坏时可直接丢弃重建，不影响额度历史 / 情报 / 设置。
    /// 顺带 REINDEX 重建全部索引，可修复「wrong # of entries in index」一类索引损坏。
    pub fn repair_traffic_tables(&self) -> rusqlite::Result<()> {
        let c = self.conn.lock().unwrap();
        c.execute_batch(
            "DROP TABLE IF EXISTS traffic_minute;
             DROP TABLE IF EXISTS traffic_host_hour;
             CREATE TABLE traffic_minute(minute INTEGER PRIMARY KEY, up INTEGER NOT NULL, down INTEGER NOT NULL);
             CREATE TABLE traffic_host_hour(
               hour INTEGER NOT NULL, host TEXT NOT NULL, up INTEGER NOT NULL, down INTEGER NOT NULL,
               PRIMARY KEY(hour,host));
             CREATE INDEX IF NOT EXISTS idx_traffic_host_hour ON traffic_host_hour(hour);
             REINDEX;",
        )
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
        // busy_timeout：偶发的库文件被占用时等待而不是立即失败；
        // WAL 下 synchronous=NORMAL 是 SQLite 文档推荐的折中——崩溃时不损坏库，仅断电可能回滚最后几次提交，
        // 换来每次采集写入不再触发 fsync。
        c.execute_batch(
            "PRAGMA busy_timeout=5000;
             PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;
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
             CREATE INDEX IF NOT EXISTS idx_events_detected ON events(detected_at DESC);
             CREATE TABLE IF NOT EXISTS traffic_minute(
               minute INTEGER PRIMARY KEY,
               up INTEGER NOT NULL,
               down INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS traffic_host_hour(
               hour INTEGER NOT NULL,
               host TEXT NOT NULL,
               up INTEGER NOT NULL,
               down INTEGER NOT NULL,
               PRIMARY KEY(hour, host)
             );
             CREATE INDEX IF NOT EXISTS idx_traffic_host_hour ON traffic_host_hour(hour);
             CREATE TABLE IF NOT EXISTS quota_daily(
               stat_date TEXT PRIMARY KEY,
               up INTEGER NOT NULL,
               down INTEGER NOT NULL,
               source TEXT NOT NULL,
               updated_at INTEGER NOT NULL
             );",
        )?;
        drop(c);
        self.migrate_traffic_tables()?;
        Ok(())
    }

    /// 旧库迁移：
    /// - 域名流量由「分钟 × 域名」合并为「小时 × 域名」（域名排行只需今日 / 近 7 天）；
    /// - traffic_minute 去掉未使用的 samples 列。
    fn migrate_traffic_tables(&self) -> rusqlite::Result<()> {
        let mut c = self.conn.lock().unwrap();
        let has_table = |c: &Connection, name: &str| -> rusqlite::Result<bool> {
            c.query_row(
                "SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1",
                params![name],
                |_| Ok(()),
            )
            .optional()
            .map(|o| o.is_some())
        };
        if has_table(&c, "traffic_host_minute")? {
            let tx = c.transaction()?;
            tx.execute_batch(
                "INSERT INTO traffic_host_hour(hour,host,up,down)
                   SELECT (minute/3600)*3600, host, SUM(up), SUM(down)
                   FROM traffic_host_minute WHERE 1 GROUP BY 1, 2
                   ON CONFLICT(hour,host) DO UPDATE SET up=up+excluded.up, down=down+excluded.down;
                 DROP TABLE traffic_host_minute;",
            )?;
            tx.commit()?;
        }
        let has_samples = c
            .prepare("PRAGMA table_info(traffic_minute)")?
            .query_map([], |r| r.get::<_, String>(1))?
            .flatten()
            .any(|col| col == "samples");
        if has_samples {
            let tx = c.transaction()?;
            tx.execute_batch(
                "CREATE TABLE traffic_minute_new(minute INTEGER PRIMARY KEY, up INTEGER NOT NULL, down INTEGER NOT NULL);
                 INSERT INTO traffic_minute_new(minute,up,down) SELECT minute,up,down FROM traffic_minute;
                 DROP TABLE traffic_minute;
                 ALTER TABLE traffic_minute_new RENAME TO traffic_minute;",
            )?;
            tx.commit()?;
        }
        Ok(())
    }

    /// 读取 kv；数据库错误时返回 Err（调用方据此区分「没有这个键」与「读库失败」）。
    pub fn get_kv_checked(&self, key: &str) -> rusqlite::Result<Option<String>> {
        let c = self.conn.lock().unwrap();
        c.query_row("SELECT value FROM kv WHERE key=?1", params![key], |r| r.get(0))
            .optional()
    }

    pub fn get_kv(&self, key: &str) -> Option<String> {
        match self.get_kv_checked(key) {
            Ok(v) => v,
            Err(e) => {
                crate::log::warning!("SQLite get_kv({key}) 失败：{e}");
                None
            }
        }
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
                crate::log::warning!("序列化额度快照失败：{e}");
                return;
            }
        };
        let tx = match c.unchecked_transaction() {
            Ok(t) => t,
            Err(e) => {
                crate::log::warning!("开启 SQLite 事务失败：{e}");
                return;
            }
        };
        if let Err(e) = tx.execute(
            "INSERT INTO pool_state(platform,pool_id,data,updated_at) VALUES(?1,?2,?3,?4)
             ON CONFLICT(platform,pool_id) DO UPDATE SET data=excluded.data, updated_at=excluded.updated_at",
            params![snap.platform, snap.pool_id, json, snap.captured_at],
        ) {
            crate::log::warning!("保存额度快照失败：{e}");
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
                    crate::log::warning!("保存采样失败：{e}");
                    return;
                }
            }
        }
        if let Err(e) = tx.commit() {
            crate::log::warning!("提交额度快照事务失败：{e}");
        }
    }

    pub fn load_pool_snapshots(&self) -> Vec<PoolSnapshot> {
        let c = self.conn.lock().unwrap();
        let mut out = Vec::new();
        match c.prepare("SELECT data FROM pool_state ORDER BY platform, pool_id") {
            Ok(mut stmt) => match stmt.query_map([], |r| r.get::<_, String>(0)) {
                Ok(rows) => {
                    for r in rows {
                        match r {
                            Ok(raw) => match serde_json::from_str::<PoolSnapshot>(&raw) {
                                Ok(s) => out.push(s),
                                Err(e) => crate::log::warning!("解析额度快照失败（已跳过）：{e}"),
                            },
                            Err(e) => crate::log::warning!("读取额度快照失败：{e}"),
                        }
                    }
                }
                Err(e) => crate::log::warning!("查询额度快照失败：{e}"),
            },
            Err(e) => crate::log::warning!("准备额度快照查询失败：{e}"),
        }
        out
    }

    /// 删除某平台的单个池缓存快照。
    pub fn delete_pool_state_one(&self, platform: &str, pool_id: &str) {
        let c = self.conn.lock().unwrap();
        log_db_err(
            "delete_pool_state_one",
            c.execute(
                "DELETE FROM pool_state WHERE platform=?1 AND pool_id=?2",
                params![platform, pool_id],
            ),
        );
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
        if let Ok(mut stmt) = c.prepare_cached(&format!(
            "SELECT {SAMPLE_COLUMNS}
             FROM samples WHERE platform=?1 AND pool_id=?2 AND window_kind=?3 AND captured_at>=?4
             ORDER BY captured_at ASC"
        )) {
            if let Ok(rows) = stmt.query_map(params![platform, pool_id, window_kind, since], map_sample_row) {
                out = rows.flatten().collect();
            }
        }
        out
    }

    /// 早于 `before`（严格）且不早于 `since` 的最近一条采样。
    /// 异常检测用它取「上一次采样」：走 idx_samples 索引只读一行，不必把整段历史读进内存。
    pub fn last_sample_before(&self, platform: &str, pool_id: &str, window_kind: &str, since: i64, before: i64) -> Option<SampleRow> {
        let c = self.conn.lock().unwrap();
        c.query_row(
            &format!(
                "SELECT {SAMPLE_COLUMNS}
                 FROM samples WHERE platform=?1 AND pool_id=?2 AND window_kind=?3 AND captured_at>=?4 AND captured_at<?5
                 ORDER BY captured_at DESC LIMIT 1"
            ),
            params![platform, pool_id, window_kind, since, before],
            map_sample_row,
        )
        .optional()
        .ok()
        .flatten()
    }

    pub fn prune_samples(&self, before: i64) {
        let c = self.conn.lock().unwrap();
        log_db_err("prune_samples", c.execute("DELETE FROM samples WHERE captured_at<?1", params![before]));
    }

    pub fn prune_events(&self, before: i64) {
        let c = self.conn.lock().unwrap();
        log_db_err("prune_events", c.execute("DELETE FROM events WHERE detected_at<?1", params![before]));
    }

    /// 一次采样写入：分钟总量（traffic_minute）+ 按小时聚合的域名增量（traffic_host_hour），
    /// 全部放在同一事务里，避免每 2 秒多次独立提交。
    pub fn add_traffic_batch(&self, minute: i64, up: i64, down: i64, hosts: &[(String, i64, i64)]) {
        let has_total = up > 0 || down > 0;
        let host_rows: Vec<&(String, i64, i64)> =
            hosts.iter().filter(|(_, u, d)| *u > 0 || *d > 0).collect();
        if !has_total && host_rows.is_empty() {
            return;
        }
        let mut c = self.conn.lock().unwrap();
        let tx = match c.transaction() {
            Ok(tx) => tx,
            Err(e) => {
                crate::log::warning!("SQLite add_traffic_batch 事务失败：{e}");
                return;
            }
        };
        if has_total {
            log_db_err(
                "add_traffic_minute",
                tx.execute(
                    "INSERT INTO traffic_minute(minute,up,down) VALUES(?1,?2,?3)
                     ON CONFLICT(minute) DO UPDATE SET up=up+excluded.up, down=down+excluded.down",
                    params![minute, up, down],
                ),
            );
        }
        let hour = minute - minute.rem_euclid(3600);
        for (host, u, d) in host_rows {
            log_db_err(
                "add_traffic_host_hour",
                tx.execute(
                    "INSERT INTO traffic_host_hour(hour,host,up,down) VALUES(?1,?2,?3,?4)
                     ON CONFLICT(hour,host) DO UPDATE SET up=up+excluded.up, down=down+excluded.down",
                    params![hour, host, u, d],
                ),
            );
        }
        if let Err(e) = tx.commit() {
            crate::log::warning!("SQLite add_traffic_batch 提交失败：{e}");
        }
    }

    /// 某时间点之后的每分钟总量，按分钟升序。
    pub fn traffic_minutes(&self, since: i64) -> Vec<(i64, i64, i64)> {
        let c = self.conn.lock().unwrap();
        let mut out = Vec::new();
        if let Ok(mut stmt) = c.prepare("SELECT minute,up,down FROM traffic_minute WHERE minute>=?1 ORDER BY minute ASC") {
            if let Ok(rows) = stmt.query_map(params![since], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))) {
                out = rows.flatten().collect();
            }
        }
        out
    }

    /// 某时间点之后的 (上行,下行) 合计。
    pub fn traffic_sums(&self, since: i64) -> (i64, i64) {
        let c = self.conn.lock().unwrap();
        c.query_row(
            "SELECT COALESCE(SUM(up),0), COALESCE(SUM(down),0) FROM traffic_minute WHERE minute>=?1",
            params![since],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap_or((0, 0))
    }

    /// 向上取整到整点：小时桶无法按分钟裁剪，从 ceil(since) 起算可避免把窗口开始前
    /// 最多 59 分钟的流量算进来（整点窗口如本地零点不受影响）。
    fn hour_ceil(ts: i64) -> i64 {
        let rem = ts.rem_euclid(3600);
        if rem == 0 { ts } else { ts + (3600 - rem) }
    }

    /// 某时间点之后按域名汇总，按总字节倒序（小时桶：从 ceil(since) 所在的整点起算）。
    pub fn traffic_host_sums(&self, since: i64, limit: i64) -> Vec<(String, i64, i64)> {
        let from = Self::hour_ceil(since);
        let c = self.conn.lock().unwrap();
        let mut out = Vec::new();
        if let Ok(mut stmt) = c.prepare(
            "SELECT host, COALESCE(SUM(up),0), COALESCE(SUM(down),0)
             FROM traffic_host_hour WHERE hour>=?1
             GROUP BY host ORDER BY (SUM(up)+SUM(down)) DESC LIMIT ?2",
        ) {
            if let Ok(rows) = stmt.query_map(params![from, limit], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))) {
                out = rows.flatten().collect();
            }
        }
        out
    }

    /// 某时间点之后所有已归属域名的 (上行, 下行) 合计，用于计算归属覆盖率。
    pub fn traffic_host_totals(&self, since: i64) -> (i64, i64) {
        let from = Self::hour_ceil(since);
        let c = self.conn.lock().unwrap();
        c.query_row(
            "SELECT COALESCE(SUM(up),0), COALESCE(SUM(down),0) FROM traffic_host_hour WHERE hour>=?1",
            params![from],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap_or((0, 0))
    }

    /// 写入机场面板的每日明细（按 stat_date 覆盖），返回写入行数。
    pub fn upsert_quota_daily(&self, rows: &[(String, i64, i64)], source: &str, now: i64) -> usize {
        let mut c = self.conn.lock().unwrap();
        let tx = match c.transaction() {
            Ok(tx) => tx,
            Err(e) => {
                crate::log::warning!("SQLite upsert_quota_daily 事务失败：{e}");
                return 0;
            }
        };
        let mut n = 0usize;
        for (date, up, down) in rows {
            // 任意一行失败即整体回滚（tx 随函数返回被 drop），避免留下半份明细
            if let Err(e) = tx.execute(
                "INSERT INTO quota_daily(stat_date,up,down,source,updated_at) VALUES(?1,?2,?3,?4,?5)
                 ON CONFLICT(stat_date) DO UPDATE SET
                   up=excluded.up, down=excluded.down, source=excluded.source, updated_at=excluded.updated_at",
                params![date, up, down, source, now],
            ) {
                crate::log::warning!("SQLite upsert_quota_daily 写入失败（已回滚）：{e}");
                return 0;
            }
            n += 1;
        }
        if let Err(e) = tx.commit() {
            crate::log::warning!("SQLite upsert_quota_daily 提交失败：{e}");
            return 0;
        }
        n
    }

    /// 全部每日明细，按日期升序。
    pub fn quota_daily_all(&self) -> Vec<(String, i64, i64)> {
        let c = self.conn.lock().unwrap();
        let mut out = Vec::new();
        if let Ok(mut stmt) = c.prepare("SELECT stat_date,up,down FROM quota_daily ORDER BY stat_date ASC") {
            if let Ok(rows) = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))) {
                out = rows.flatten().collect();
            }
        }
        out
    }

    pub fn prune_traffic(&self, before_minute: i64) {
        let before_hour = before_minute - before_minute.rem_euclid(3600);
        let c = self.conn.lock().unwrap();
        log_db_err("prune_traffic", c.execute("DELETE FROM traffic_minute WHERE minute<?1", params![before_minute]));
        log_db_err(
            "prune_traffic_host",
            c.execute("DELETE FROM traffic_host_hour WHERE hour<?1", params![before_hour]),
        );
    }

    /// 两张可丢弃的流量表（含其索引）是否完好：用于判断完整性检查失败是否可自动重建自愈。
    pub fn traffic_tables_healthy(&self) -> bool {
        let c = self.conn.lock().unwrap();
        ["traffic_minute", "traffic_host_hour"].iter().all(|table| {
            let sql = format!("PRAGMA integrity_check({table})");
            match c.prepare(&sql).and_then(|mut s| {
                s.query_map([], |r| r.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()
            }) {
                Ok(rows) => rows.len() == 1 && rows[0] == "ok",
                Err(_) => false,
            }
        })
    }

    /// 完整性检查：校验页级结构（无效页号、游离页等），不比对索引与表内容。
    /// Err 内容为 SQLite 给出的问题描述；检查本身无法执行时是错误信息。
    pub fn quick_check(&self) -> Result<(), String> {
        let c = self.conn.lock().unwrap();
        let rows = c
            .prepare("PRAGMA quick_check(8)")
            .and_then(|mut s| {
                s.query_map([], |r| r.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .map_err(|e| e.to_string())?;
        integrity_verdict(rows)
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
    #[cfg(test)]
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
                crate::log::warning!("写入情报失败：{e}");
                false
            }
        }
    }

    /// 查询情报；SQL 出错时返回 Err（命令层据此把「无数据」与「读库失败」区分开返回前端）。
    pub fn list_intel(&self, platform: Option<&str>, unread_only: bool, limit: i64) -> rusqlite::Result<Vec<IntelItem>> {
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
        let mut stmt = c.prepare(&sql)?;
        let refs: Vec<&dyn rusqlite::ToSql> = args.iter().map(|b| b.as_ref()).collect();
        let rows = stmt.query_map(refs.as_slice(), map_intel_row)?;
        Ok(rows.flatten().collect())
    }

    /// 某平台最近 48 小时内的未读官方重置类公告（用于总览卡片提醒）。
    /// 已读后不再展示，与情报页的「标为已读」语义一致。
    pub fn latest_reset_alert(&self, platform: &str, since: i64) -> Option<IntelItem> {
        let c = self.conn.lock().unwrap();
        c.query_row(
            "SELECT uid,source,platform,post_id,url,event_type,reset_type,title,summary,posted_at,discovered_at,credibility,is_read
             FROM intel WHERE platform=?1 AND posted_at>=?2 AND is_read=0 AND event_type IN ('official_reset','official_reset_and_bank')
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

    #[cfg(test)]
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
            total_bytes: None,
            used_bytes: None,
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
        // 标为已读后不再作为总览提醒，回落到更早的未读重置公告
        s.mark_intel_read(Some("u4"), None);
        assert_eq!(s.latest_reset_alert("codex", 0).unwrap().uid, "u1");
        s.mark_intel_read(Some("u1"), None);
        assert_eq!(s.latest_reset_alert("codex", 0).unwrap().uid, "u3");
        s.mark_intel_read(Some("u3"), None);
        assert!(s.latest_reset_alert("codex", 0).is_none());
    }

    #[test]
    fn last_sample_before_returns_nearest_earlier_row() {
        let s = Store::open_memory().unwrap();
        s.save_pool_snapshot(&snap(1000, 80.0));
        s.save_pool_snapshot(&snap(2000, 70.0));
        s.save_pool_snapshot(&snap(3000, 60.0));
        // 早于 2500 的最近一条是 2000
        let row = s.last_sample_before("codex", "codex:codex", "weekly", 0, 2500).unwrap();
        assert_eq!(row.captured_at, 2000);
        assert_eq!(row.remaining_percent, 70.0);
        // 与 before 同一秒的采样不算「之前」
        assert_eq!(s.last_sample_before("codex", "codex:codex", "weekly", 0, 3000).unwrap().captured_at, 2000);
        assert!(s.last_sample_before("codex", "codex:codex", "weekly", 0, 1000).is_none());
        // since 下限与其他池 / 窗口过滤生效
        assert!(s.last_sample_before("codex", "codex:codex", "weekly", 2500, 3000).is_none());
        assert!(s.last_sample_before("codex", "codex:codex", "short", 0, 9999).is_none());
        assert!(s.last_sample_before("codex", "other", "weekly", 0, 9999).is_none());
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
        let list = s.list_intel(Some("codex"), false, 10).unwrap();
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
        assert_eq!(s.list_intel(Some("agy"), true, 10).unwrap().len(), 0);
        assert_eq!(s.list_intel(Some("codex"), true, 10).unwrap().len(), 1);
    }

    #[test]
    fn intel_list_empty_is_ok_not_error() {
        // 空库查询返回 Ok(空列表)：与读库失败（Err）可区分
        let s = Store::open_memory().unwrap();
        assert!(s.list_intel(None, false, 10).is_ok());
        assert!(s.list_intel(None, false, 10).unwrap().is_empty());
    }

    #[test]
    fn pruning_removes_only_old_rows() {
        let s = Store::open_memory().unwrap();
        s.save_pool_snapshot(&snap(1000, 80.0));
        s.save_pool_snapshot(&snap(2000, 70.0));
        s.add_event("codex", "codex:codex", "normal_reset", Some("weekly"), 1000, "old", "d", "");
        s.add_event("codex", "codex:codex", "normal_reset", Some("weekly"), 2000, "new", "d", "");
        s.prune_samples(1500);
        s.prune_events(1500);
        assert_eq!(s.samples("codex", "codex:codex", "weekly", 0).len(), 1);
        let evs = s.list_events(None, 10);
        assert_eq!(evs.len(), 1);
        assert_eq!(evs[0].title, "new");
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

    #[test]
    fn integrity_verdict_only_accepts_a_single_ok() {
        assert_eq!(integrity_verdict(vec!["ok".into()]), Ok(()));
        assert!(integrity_verdict(vec![]).is_err());
        // 一行结果里带多行文本：标题行跳过，各条问题用「；」分隔
        let verdict = integrity_verdict(vec![
            "*** in database main ***\nTree 6 page 6 cell 0: invalid page number 36\nTree 6 page 6 cell 5: invalid page number 33".into(),
            "wrong # of entries in index idx_samples".into(),
        ]);
        assert_eq!(
            verdict.unwrap_err(),
            "Tree 6 page 6 cell 0: invalid page number 36；Tree 6 page 6 cell 5: invalid page number 33；wrong # of entries in index idx_samples"
        );
    }

    #[test]
    fn stale_shm_is_removed_before_opening() {
        let path = std::env::temp_dir().join(format!("quotaradar-shm-{}.db", std::process::id()));
        let shm = std::path::PathBuf::from(format!("{}-shm", path.display()));
        let _ = std::fs::remove_file(&shm);
        std::fs::write(&shm, b"stale").unwrap();
        assert!(remove_stale_shm(&path), "残留的 -shm 应被删除");
        assert!(!shm.exists());
        assert!(!remove_stale_shm(&path), "没有 -shm 时不应报错");
    }

    #[test]
    fn quick_check_reports_a_corrupted_page() {
        use std::io::{Seek, SeekFrom, Write};
        let path = std::env::temp_dir().join(format!("quotaradar-corrupt-{}.db", std::process::id()));
        let cleanup = || {
            for suffix in ["", "-wal", "-shm"] {
                let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
            }
        };
        cleanup();
        {
            let s = Store::open(&path).unwrap();
            for i in 0..300 {
                s.set_kv(&format!("k{i}"), &"v".repeat(400));
            }
            assert_eq!(s.quick_check(), Ok(()));
        }
        let size = std::fs::metadata(&path).unwrap().len();
        assert!(size > 3 * 4096, "测试需要多页数据库，实际 {size} 字节");

        // 把第 2 页（kv 表根页）的页头改坏，模拟「检查点没有写进主文件」留下的坏页
        let mut f = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        f.seek(SeekFrom::Start(4096)).unwrap();
        f.write_all(&[0xFF; 64]).unwrap();
        drop(f);

        let s = Store::open(&path).unwrap();
        let problem = s.quick_check().unwrap_err();
        assert!(problem.contains("Page 2"), "unexpected verdict: {problem}");
        drop(s);
        cleanup();
    }

    #[test]
    fn traffic_batch_aggregates_hosts_by_hour() {
        let s = Store::open_memory().unwrap();
        let base = 3_600 * 100; // 整点
        s.add_traffic_batch(base + 60, 10, 100, &[("a.com".into(), 1, 50), ("b.com".into(), 2, 20)]);
        s.add_traffic_batch(base + 120, 5, 50, &[("a.com".into(), 1, 25)]);
        s.add_traffic_batch(base + 3660, 7, 70, &[("a.com".into(), 1, 10)]);
        assert_eq!(s.traffic_sums(base), (22, 220));
        assert_eq!(s.traffic_host_totals(base), (5, 105));
        let rows = s.traffic_host_sums(base, 10);
        assert_eq!(rows[0], ("a.com".into(), 3, 85));
        assert_eq!(rows[1], ("b.com".into(), 2, 20));
        // 清理：保留区间从第二个整点开始，前一小时的桶被删掉
        s.prune_traffic(base + 3600);
        assert_eq!(s.traffic_sums(base), (7, 70));
        assert_eq!(s.traffic_host_sums(base, 10), vec![("a.com".into(), 1, 10)]);
    }

    #[test]
    fn host_stats_round_window_start_up_to_hour_and_traffic_tables_report_healthy() {
        let s = Store::open_memory().unwrap();
        let base = 3_600 * 100;
        s.add_traffic_batch(base + 60, 10, 100, &[("a.com".into(), 1, 50)]);
        // 窗口从 01:02 开始：所在小时桶含窗口前数据，向上取整到 02:00 避免算进来
        assert_eq!(s.traffic_host_totals(base + 120), (0, 0));
        assert!(s.traffic_host_sums(base + 120, 10).is_empty());
        // 整点起点（如本地零点）照常包含该小时桶
        assert_eq!(s.traffic_host_totals(base), (1, 50));
        assert!(s.traffic_tables_healthy());
    }

    #[test]
    fn migrates_old_traffic_tables() {
        let path = std::env::temp_dir().join(format!("quotaradar-migrate-{}.db", std::process::id()));
        let cleanup = || {
            for suffix in ["", "-wal", "-shm"] {
                let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
            }
        };
        cleanup();
        {
            let c = Connection::open(&path).unwrap();
            c.execute_batch(
                "CREATE TABLE traffic_minute(minute INTEGER PRIMARY KEY, up INTEGER NOT NULL, down INTEGER NOT NULL, samples INTEGER NOT NULL);
                 INSERT INTO traffic_minute VALUES(3600+60, 1, 2, 3);
                 CREATE TABLE traffic_host_minute(minute INTEGER NOT NULL, host TEXT NOT NULL, up INTEGER NOT NULL, down INTEGER NOT NULL, PRIMARY KEY(minute, host));
                 INSERT INTO traffic_host_minute VALUES(3600+60, 'a.com', 1, 10);
                 INSERT INTO traffic_host_minute VALUES(3600+120, 'a.com', 2, 20);",
            )
            .unwrap();
        }
        {
            let s = Store::open(&path).unwrap();
            assert_eq!(s.traffic_sums(0), (1, 2));
            assert_eq!(s.traffic_host_sums(0, 10), vec![("a.com".into(), 3, 30)]);
            // 新写入不再要求 samples 列
            s.add_traffic_batch(3600 + 180, 4, 5, &[("a.com".into(), 1, 1)]);
            assert_eq!(s.traffic_sums(0), (5, 7));
            assert_eq!(s.traffic_host_sums(0, 10), vec![("a.com".into(), 4, 31)]);
        }
        cleanup();
    }

    #[test]
    fn repair_traffic_tables_recreates_empty_tables() {
        let s = Store::open_memory().unwrap();
        let base = 3_600 * 100;
        s.add_traffic_batch(base + 60, 10, 100, &[("a.com".into(), 1, 50)]);
        assert!(s.traffic_sums(base).0 > 0);
        s.repair_traffic_tables().unwrap();
        assert_eq!(s.traffic_sums(0), (0, 0));
        assert!(s.traffic_host_sums(0, 10).is_empty());
        // 重建后可继续写入
        s.add_traffic_batch(base + 120, 3, 4, &[("b.com".into(), 1, 1)]);
        assert_eq!(s.traffic_sums(0), (3, 4));
    }

    #[test]
    fn prepare_db_path_migrates_legacy_roaming_db() {
        let base = std::env::temp_dir().join(format!("qr-migrate-{}", std::process::id()));
        let legacy = base.join("legacy");
        let local = base.join("local");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::create_dir_all(&local).unwrap();
        {
            let s = Store::open(&legacy.join("quotaradar.db")).unwrap();
            s.set_kv("hello", "world");
        }
        let chosen = prepare_db_path(&local, &legacy);
        assert_eq!(chosen, local.join("quotaradar.db"));
        assert!(chosen.exists(), "应从旧位置迁移出库文件");
        let s = Store::open(&chosen).unwrap();
        assert_eq!(s.get_kv("hello").as_deref(), Some("world"));
        // 已存在 local 库时再次调用不应覆盖
        let _ = std::fs::remove_file(legacy.join("quotaradar.db"));
        let again = prepare_db_path(&local, &legacy);
        assert_eq!(again, chosen);
        assert!(again.exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn prepare_db_path_copies_wal_but_not_shm_and_is_atomic() {
        let base = std::env::temp_dir().join(format!("qr-migrate-wal-{}", std::process::id()));
        let legacy = base.join("legacy");
        let local = base.join("local");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::create_dir_all(&local).unwrap();
        let legacy_db = legacy.join("quotaradar.db");
        std::fs::write(&legacy_db, b"main-db").unwrap();
        std::fs::write(legacy.join("quotaradar.db-wal"), b"wal-data").unwrap();
        std::fs::write(legacy.join("quotaradar.db-shm"), b"shm-data").unwrap();

        let chosen = prepare_db_path(&local, &legacy);
        assert_eq!(chosen, local.join("quotaradar.db"));
        assert_eq!(std::fs::read(&chosen).unwrap(), b"main-db");
        assert_eq!(std::fs::read(local.join("quotaradar.db-wal")).unwrap(), b"wal-data");
        // -shm 只是 WAL 索引缓存，不迁移
        assert!(!local.join("quotaradar.db-shm").exists());
        // 不留下临时文件
        assert!(!local.join("quotaradar.db.migrating").exists());
        assert!(!local.join("quotaradar.db.migrating-wal").exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn prepare_db_path_falls_back_to_legacy_when_migration_fails() {
        let base = std::env::temp_dir().join(format!("qr-migrate-fail-{}", std::process::id()));
        let legacy = base.join("legacy");
        let local = base.join("local");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::create_dir_all(&local).unwrap();
        // 旧库路径被目录占用：复制必然失败，应清理半成品并回退到旧位置
        std::fs::create_dir_all(legacy.join("quotaradar.db")).unwrap();

        let chosen = prepare_db_path(&local, &legacy);
        assert_eq!(chosen, legacy.join("quotaradar.db"));
        assert!(!local.join("quotaradar.db").exists());
        assert!(!local.join("quotaradar.db.migrating").exists());
        assert!(!local.join("quotaradar.db.migrating-wal").exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn only_corruption_like_errors_trigger_shm_repair() {
        use rusqlite::ffi::Error as FfiError;
        use std::num::NonZeroI32;
        let mk = |code: rusqlite::ErrorCode, ext: i32| {
            rusqlite::Error::SqliteFailure(
                FfiError { code, extended_code: NonZeroI32::new(ext).unwrap() },
                None,
            )
        };
        assert!(is_shm_repair_candidate(&mk(rusqlite::ErrorCode::DatabaseCorrupt, 11)));
        assert!(is_shm_repair_candidate(&mk(rusqlite::ErrorCode::NotADatabase, 26)));
        assert!(is_shm_repair_candidate(&mk(rusqlite::ErrorCode::SystemIoFailure, 10)));
        assert!(!is_shm_repair_candidate(&mk(rusqlite::ErrorCode::DatabaseBusy, 5)));
        assert!(!is_shm_repair_candidate(&mk(rusqlite::ErrorCode::Unknown, 1)));
        assert!(!is_shm_repair_candidate(&rusqlite::Error::InvalidQuery));
    }
}

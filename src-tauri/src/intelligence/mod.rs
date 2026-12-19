use crate::models::IntelItem;

pub mod tokenusage;

/// 单个情报源（按平台）一次抓取的结果：成功时带条目，失败时带错误信息。
#[derive(Debug)]
pub struct SourceResult {
    pub platform: String,
    pub items: Vec<IntelItem>,
    pub error: Option<String>,
}

/// 汇总所有启用的情报源，按平台逐个返回结果；部分平台失败不影响其余平台的条目。
pub async fn fetch_all(client: &reqwest::Client, tokenusage_enabled: bool, now: i64) -> Vec<SourceResult> {
    let mut out = Vec::new();
    if tokenusage_enabled {
        out.extend(tokenusage::fetch(client, now).await);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_iso_timestamps() {
        assert_eq!(tokenusage::parse_rfc3339("1970-01-01T00:00:00.000Z"), Some(0));
        assert_eq!(tokenusage::parse_rfc3339("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(tokenusage::parse_rfc3339("2026-12-17T01:06:42.777Z"), Some(1_797_469_602));
        assert_eq!(tokenusage::parse_rfc3339("1970-01-02T00:00:00+08:00"), Some(86400 - 8 * 3600));
        assert_eq!(tokenusage::parse_rfc3339("bad"), None);
        // 非 ASCII 输入不得 panic，直接返回 None
        assert_eq!(tokenusage::parse_rfc3339("2026-12-17T01:06:4é"), None);
        assert_eq!(tokenusage::parse_rfc3339("2026-12-17T01:06:42.é"), None);
        assert_eq!(tokenusage::parse_rfc3339("２０２６-12-17T01:06:42Z"), None);
    }
}

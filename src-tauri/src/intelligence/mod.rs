use crate::models::IntelItem;

pub mod tokenusage;

/// 汇总所有启用的情报源。返回 (items, errors)；部分失败时仍返回成功条目。
pub async fn fetch_all(client: &reqwest::Client, tokenusage_enabled: bool, now: i64) -> (Vec<IntelItem>, Vec<String>) {
    let mut items = Vec::new();
    let mut errors = Vec::new();
    if tokenusage_enabled {
        let (mut v, mut e) = tokenusage::fetch(client, now).await;
        items.append(&mut v);
        errors.append(&mut e);
    }
    (items, errors)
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

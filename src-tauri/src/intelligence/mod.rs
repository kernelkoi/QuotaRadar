use crate::models::IntelItem;

pub mod tokenusage;

/// 汇总所有启用的情报源。返回 (items, errors)。
pub async fn fetch_all(client: &reqwest::Client, tokenusage_enabled: bool, now: i64) -> (Vec<IntelItem>, Vec<String>) {
    let mut items = Vec::new();
    let mut errors = Vec::new();
    if tokenusage_enabled {
        match tokenusage::fetch(client, now).await {
            Ok(mut v) => items.append(&mut v),
            Err(e) => errors.push(e),
        }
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
    }
}

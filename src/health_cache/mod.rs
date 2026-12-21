use anyhow::Result;
use dashmap::DashMap;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::fs;

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Score {
    pub checks: u8,
    pub successes: u8,
    pub latency: u32,
}

impl Score {
    pub fn percent(self) -> u8 {
        (100 * self.successes as u16 / self.checks.max(1) as u16) as u8
    }

    pub(crate) fn rank(self) -> i8 {
        match (self.checks, self.percent()) {
            (0..=2, _) => 0,
            (_, 90..) => 1,
            (_, ..=65) => -1,
            _ => 0,
        }
    }
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct HealthRecord {
    fails: u32,
    ts: u64,
    // One bit per completed probe; a fixed sliding window lets a recovered URL
    // regain its rank and keeps the cache small on long-running installations.
    history: u64,
    checks: u8,
    latency: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct HealthCacheData {
    data: BTreeMap<String, HealthRecord>,
}

pub struct HealthCache {
    path: PathBuf,
    data: Arc<DashMap<String, HealthRecord>>,
    now: u64,
}

impl HealthCache {
    pub async fn new(path: impl Into<PathBuf>) -> Result<Self> {
        let path = path.into();
        let data = Arc::new(DashMap::new());
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();

        // Load existing cache
        if let Ok(content) = fs::read_to_string(&path).await
            && let Ok(cache_data) = serde_json::from_str::<HealthCacheData>(&content)
        {
            let cutoff = now.saturating_sub(14 * 86400); // 14 days
            for (url, record) in cache_data.data {
                if record.ts >= cutoff {
                    let key = if url.contains("://") {
                        crate::fingerprint(url.as_bytes())
                    } else {
                        url
                    };
                    data.insert(key, record);
                }
            }
        }

        Ok(Self { path, data, now })
    }

    pub fn should_skip(&self, url: &str) -> bool {
        if let Some(record) = self.data.get(&crate::fingerprint(url.as_bytes())) {
            record.fails >= 3 && (self.now.saturating_sub(record.ts)) < (72 * 3600)
        } else {
            false
        }
    }

    pub(crate) fn recently_live(&self, url: &str) -> bool {
        self.data
            .get(&crate::fingerprint(url.as_bytes()))
            .is_some_and(|r| r.history & 0b111 != 0)
    }

    pub(crate) fn was_offline(&self, url: &str) -> bool {
        self.data
            .get(&crate::fingerprint(url.as_bytes()))
            .is_some_and(|r| r.history != 0 && r.history & 1 == 0)
    }

    pub fn mark_alive(&self, url: &str) {
        self.observe(url, Some(0));
    }

    pub(crate) fn observe(&self, url: &str, latency: Option<u64>) -> Score {
        let mut r = self
            .data
            .entry(crate::fingerprint(url.as_bytes()))
            .or_default();
        r.ts = self.now;
        r.history = ((r.history << 1) | u64::from(latency.is_some())) & ((1 << 50) - 1);
        r.checks = (r.checks + 1).min(50);
        if let Some(ms) = latency {
            r.fails = 0;
            let ms = ms.min(60_000) as u32;
            r.latency = if r.latency == 0 {
                ms
            } else {
                (r.latency * 3 + ms) / 4
            };
        }
        Score {
            checks: r.checks,
            successes: r.history.count_ones() as u8,
            latency: r.latency,
        }
    }

    pub fn mark_dead(&self, url: &str) {
        self.data
            .entry(crate::fingerprint(url.as_bytes()))
            .and_modify(|r| {
                r.fails = r.fails.saturating_add(1).min(10);
                r.ts = self.now;
            })
            .or_insert(HealthRecord {
                fails: 1,
                ts: self.now,
                ..Default::default()
            });
    }

    pub fn mark_geo_blocked(&self, url: &str) {
        if let Some(mut r) = self.data.get_mut(&crate::fingerprint(url.as_bytes())) {
            r.fails = 0;
        }
    }

    pub async fn save(&self) -> Result<()> {
        let mut map = BTreeMap::new();
        for entry in self.data.iter() {
            map.insert(entry.key().clone(), entry.value().clone());
        }
        let cache_data = HealthCacheData { data: map };
        let content = serde_json::to_string(&cache_data)?;
        crate::atomic_write(&self.path, content).await
    }

    pub fn len(&self) -> usize {
        self.data.len()
    }

    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn cooldown_is_distinct_from_rolling_playability() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history");
        let h = HealthCache::new(&path).await.unwrap();
        let url = "https://station.test/index?temporary=token";
        for _ in 0..5 {
            h.observe(url, None);
        }
        assert!(!h.should_skip(url));
        for _ in 0..3 {
            h.mark_dead(url);
        }
        h.save().await.unwrap();
        assert!(!fs::read_to_string(&path).await.unwrap().contains("token"));
        let h = HealthCache::new(path).await.unwrap();
        assert!(h.should_skip(url));
        assert_eq!(h.observe(url, Some(100)).percent(), 16);
        assert!(!h.should_skip(url));
        for _ in 0..49 {
            h.mark_alive(url);
        }
        assert_eq!(h.observe(url, Some(60)).percent(), 100);
    }
}

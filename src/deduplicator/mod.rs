use crate::models::{Channel, name_quality_score};
use std::collections::{BTreeMap, HashSet};

pub struct Deduplicator {
    enabled: bool,
    max_mirrors: usize,
}

impl Deduplicator {
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            max_mirrors: 3,
        }
    }

    pub fn deduplicate(&self, channels: Vec<Channel>) -> Vec<Channel> {
        self.group(channels).0
    }

    /// Preserve extra working mirrors for the backup playlists without flooding all.m3u.
    pub(crate) fn group(&self, mut channels: Vec<Channel>) -> (Vec<Channel>, Vec<Channel>) {
        if !self.enabled {
            return (channels, Vec::new());
        }

        if channels.iter().any(|ch| ch.station.id.is_empty()) {
            crate::identity::prepare(&mut channels, &Default::default(), true);
        }
        let mut grouped = BTreeMap::<_, Vec<Channel>>::new();
        for ch in channels {
            grouped.entry(ch.station.id.clone()).or_default().push(ch);
        }

        let mut output = Vec::new();
        let mut backups = Vec::new();

        for (_, mut mirrors) in grouped {
            if mirrors.is_empty() {
                continue;
            }

            // Sort mirrors by quality criteria
            mirrors.sort_by(|a, b| {
                // Avoid choosing a frequently failing 4K mirror over a stable HD one.
                let rank = |ch: &Channel| ch.health.map_or(0, |s| s.rank());
                if rank(a) != rank(b) {
                    return rank(b).cmp(&rank(a));
                }
                // 1. Higher resolution first
                if a.height != b.height {
                    return b.height.cmp(&a.height);
                }
                // 2. HTTPS preferred
                let a_https = a.stream_url.starts_with("https://");
                let b_https = b.stream_url.starts_with("https://");
                if a_https != b_https {
                    return b_https.cmp(&a_https);
                }
                // 3. Has tvg-id preferred
                let a_has_id = !a.tvg_id.is_empty();
                let b_has_id = !b.tvg_id.is_empty();
                if a_has_id != b_has_id {
                    return b_has_id.cmp(&a_has_id);
                }
                // 4. Better name quality
                let a_score = name_quality_score(&a.name);
                let b_score = name_quality_score(&b.name);
                if a_score != b_score {
                    return b_score.cmp(&a_score);
                }
                // 5. Lower latency
                a.latency_ms
                    .cmp(&b.latency_ms)
                    .then_with(|| a.stream_url.cmp(&b.stream_url))
            });

            // Prefer an independent host for the first failover. URL count
            // alone overstates resilience when every variant shares an origin.
            let mut hosts = HashSet::new();
            let mut repeats = Vec::new();
            let mut independent = Vec::new();
            for mirror in mirrors {
                let host = url::Url::parse(&mirror.stream_url)
                    .ok()
                    .and_then(|u| u.host_str().map(str::to_owned));
                if hosts.insert(host) {
                    independent.push(mirror);
                } else {
                    repeats.push(mirror);
                }
            }
            let mut mirrors = independent;
            mirrors.append(&mut repeats);

            // Pick best title
            let best_title = mirrors
                .iter()
                .max_by_key(|m| (m.station.corrected_title, name_quality_score(&m.name)))
                .map(|m| m.name.clone())
                .unwrap_or_else(|| mirrors[0].name.clone());

            // Merge metadata from all mirrors into the best one
            let mut best = mirrors[0].clone();
            for ch in &mirrors {
                if ch.name != best_title {
                    best.station.aliases.push(ch.name.clone());
                }
            }
            best.name = best_title.clone();

            for mirror in &mirrors[1..] {
                if best.tvg_id.is_empty() && !mirror.tvg_id.is_empty() {
                    best.tvg_id = mirror.tvg_id.clone();
                }
                if best.logo.is_empty() && !mirror.logo.is_empty() {
                    best.logo = mirror.logo.clone();
                }
                if best.country.is_empty() && !mirror.country.is_empty() {
                    best.country = mirror.country.clone();
                }
                if best.language.is_empty() && !mirror.language.is_empty() {
                    best.language = mirror.language.clone();
                }
                if (best.category.is_empty() || best.category == "Unclassified")
                    && !mirror.category.is_empty()
                {
                    best.category = mirror.category.clone();
                }
            }

            // Add primary
            output.push(best);

            // Add backup mirrors (unique URLs only)
            let mut seen_urls = HashSet::from([mirrors[0].stream_url.clone()]);

            for mut mirror in mirrors.into_iter().skip(1) {
                if !seen_urls.insert(mirror.stream_url.clone()) {
                    continue;
                }
                let rank = seen_urls.len();
                mirror.name = format!("{best_title} [Mirror {rank}]");
                if rank <= self.max_mirrors {
                    output.push(mirror);
                } else {
                    backups.push(mirror);
                }
            }
        }

        (output, backups)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn independent_backup_precedes_a_second_copy_from_the_same_host() {
        let rows = [("a", 1080), ("a", 720), ("b", 480), ("a", 360)].map(|(host, height)| {
            let mut row = Channel::new(
                format!("https://{host}.test/{height}"),
                "News".into(),
                String::new(),
            );
            row.height = height;
            row
        });
        let (main, extra) = Deduplicator::new(true).group(rows.into());
        assert_eq!(
            main.iter().map(|row| row.height).collect::<Vec<_>>(),
            [1080, 480, 720]
        );
        assert_eq!(extra[0].height, 360);
    }
}

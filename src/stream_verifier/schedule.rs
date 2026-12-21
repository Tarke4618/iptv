use std::collections::{HashMap, HashSet, VecDeque};

use crate::models::Channel;
use tracing::info;
use url::Url;

const PER_HOST: usize = 4;
const MAX_PER_HOST: usize = 16;
const DISCOVERY_INTERVAL: usize = 4;

struct HostQueue {
    host: usize,
    channels: VecDeque<Channel>,
}

#[derive(Default)]
struct Lane {
    bulk: VecDeque<HostQueue>,
    regular: VecDeque<HostQueue>,
}

impl Lane {
    fn push(&mut self, queue: HostQueue) {
        if queue.channels.len() > 256 {
            self.bulk.push_back(queue);
        } else {
            self.regular.push_back(queue);
        }
    }

    fn next(
        &mut self,
        active: &mut [usize],
        limits: &[usize],
        prefer_bulk: bool,
    ) -> Option<(usize, Channel)> {
        let (first, second) = if prefer_bulk {
            (&mut self.bulk, &mut self.regular)
        } else {
            (&mut self.regular, &mut self.bulk)
        };
        take_available(first, active, limits).or_else(|| take_available(second, active, limits))
    }
}

pub(super) struct Schedule {
    telugu: Lane,
    returning: Lane,
    discovery: Lane,
    repair: Lane,
    pub(super) backup_candidates: usize,
    active: Vec<usize>,
    limits: Vec<usize>,
    streak: Vec<usize>,
    started: usize,
}

impl Schedule {
    pub(super) fn new(channels: Vec<Channel>, previous: &HashSet<String>) -> Self {
        let mut hosts = HashMap::<String, [VecDeque<Channel>; 4]>::new();
        let total = channels.len();
        let mut returning_count = 0;
        let mut backup_candidates = 0;
        let mut coverage = HashMap::<String, HashSet<String>>::new();
        for ch in &channels {
            if !ch.station.id.is_empty()
                && previous.contains(&ch.stream_url)
                && let Ok(url) = Url::parse(&ch.stream_url)
                && let Some(host) = url.host_str()
            {
                coverage
                    .entry(ch.station.id.clone())
                    .or_default()
                    .insert(host.into());
            }
        }
        let mut targeted = HashSet::new();
        for ch in channels {
            let host = Url::parse(&ch.stream_url)
                .ok()
                .and_then(|u| u.host_str().map(str::to_owned))
                .unwrap_or_default();
            let needs_backup = coverage
                .get(&ch.station.id)
                .is_some_and(|known| known.len() == 1 && !known.contains(&host));
            let [returning, discovery, repair, telugu] = hosts.entry(host).or_default();
            let lane = if previous.contains(&ch.stream_url) {
                returning_count += 1;
                returning
            } else if needs_backup && targeted.insert(ch.station.id.clone()) {
                backup_candidates += 1;
                repair
            } else {
                discovery
            };
            if ch.language == "Telugu" || ch.explicit_telugu || ch.probe_telugu {
                telugu.push_back(ch);
            } else {
                lane.push_back(ch);
            }
        }

        info!(
            "Scheduled {returning_count} returning and {} discovery candidates across {} hosts",
            total - returning_count,
            hosts.len()
        );
        let mut schedule = Self {
            telugu: Lane::default(),
            returning: Lane::default(),
            discovery: Lane::default(),
            repair: Lane::default(),
            backup_candidates,
            active: vec![0; hosts.len()],
            limits: vec![PER_HOST; hosts.len()],
            streak: vec![0; hosts.len()],
            started: 0,
        };
        let mut queues: Vec<_> = hosts.into_values().collect();
        queues.sort_unstable_by_key(|q| {
            std::cmp::Reverse(q.iter().map(VecDeque::len).sum::<usize>())
        });
        for (host, [returning, discovery, repair, telugu]) in queues.into_iter().enumerate() {
            if !telugu.is_empty() {
                schedule.telugu.push(HostQueue {
                    host,
                    channels: telugu,
                });
            }
            if !returning.is_empty() {
                schedule.returning.push(HostQueue {
                    host,
                    channels: returning,
                });
            }
            if !discovery.is_empty() {
                schedule.discovery.push(HostQueue {
                    host,
                    channels: discovery,
                });
            }
            if !repair.is_empty() {
                schedule.repair.push(HostQueue {
                    host,
                    channels: repair,
                });
            }
        }
        schedule
    }

    pub(super) fn next(&mut self) -> Option<(usize, Channel)> {
        // Give Telugu routes an early turn even on a short on-device build.
        // The host budget is shared with the other lanes, including retries.
        if self.started.is_multiple_of(5)
            && let Some(job) = self.telugu.next(&mut self.active, &self.limits, false)
        {
            self.started += 1;
            return Some(job);
        }
        // Give every fourth start to discovery. Either queue can use an idle slot
        // if the other is exhausted or its remaining hosts are at capacity.
        let (first, second, third) = if self.started % DISCOVERY_INTERVAL == DISCOVERY_INTERVAL - 1
        {
            if (self.started / DISCOVERY_INTERVAL).is_multiple_of(2) {
                (&mut self.repair, &mut self.discovery, &mut self.returning)
            } else {
                (&mut self.discovery, &mut self.repair, &mut self.returning)
            }
        } else {
            (&mut self.returning, &mut self.repair, &mut self.discovery)
        };
        // Keep high-volume CDNs busy without having to cycle through thousands
        // of smaller hosts first. Use an interval coprime with discovery.
        let bulk = self.started.is_multiple_of(3);
        let job = first
            .next(&mut self.active, &self.limits, bulk)
            .or_else(|| second.next(&mut self.active, &self.limits, bulk))
            .or_else(|| third.next(&mut self.active, &self.limits, bulk))
            .or_else(|| self.telugu.next(&mut self.active, &self.limits, bulk))?;
        self.started += 1;
        Some(job)
    }

    pub(super) fn finished(&mut self, host: usize, fast: bool, throttled: bool) {
        self.active[host] -= 1;
        let limit = &mut self.limits[host];
        if throttled {
            *limit = (*limit / 2).max(1);
            self.streak[host] = 0;
        } else if fast {
            self.streak[host] += 1;
            if self.streak[host] >= *limit {
                *limit = (*limit + 1).min(MAX_PER_HOST);
                self.streak[host] = 0;
            }
        } else {
            if self.streak[host] > 0 {
                self.streak[host] -= 1;
            } else if *limit > PER_HOST {
                *limit -= 1;
            }
        }
    }
}

fn take_available(
    queue: &mut VecDeque<HostQueue>,
    active: &mut [usize],
    limits: &[usize],
) -> Option<(usize, Channel)> {
    for _ in 0..queue.len() {
        let mut entry = queue.pop_front()?;
        let host = entry.host;
        if active[host] >= limits[host] {
            queue.push_back(entry);
            continue;
        }
        let channel = entry.channels.pop_front().expect("queued host has work");
        if !entry.channels.is_empty() {
            queue.push_back(entry);
        }
        active[host] += 1;
        return Some((host, channel));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn channel(host: &str, path: usize) -> Channel {
        Channel::new(
            format!("https://{host}/{path}"),
            String::new(),
            String::new(),
        )
    }

    #[test]
    fn telugu_starts_early_but_shares_host_backpressure() {
        let mut channels: Vec<_> = (0..16).map(|i| channel("busy.test", i)).collect();
        let past = channels.iter().map(|c| c.stream_url.clone()).collect();
        for row in &mut channels[10..] {
            row.language = "Telugu".into();
        }
        let mut schedule = Schedule::new(channels, &past);
        assert_eq!(schedule.next().unwrap().1.language, "Telugu");
        assert_eq!(schedule.next().unwrap().1.language, "");
        assert_eq!(std::iter::from_fn(|| schedule.next()).count(), PER_HOST - 2);
    }

    #[test]
    fn targets_one_missing_host_without_starving_new_stations() {
        let mut channels: Vec<_> = (0..7).map(|n| channel("cdn.test", n)).collect();
        channels[0].station.id = "news".into();
        let past = channels.iter().map(|ch| ch.stream_url.clone()).collect();
        channels.push(channel("new.test", 1));
        for n in 2..4 {
            let mut ch = channel("new.test", n);
            ch.station.id = "news".into();
            channels.push(ch);
        }
        let mut schedule = Schedule::new(channels, &past);
        assert_eq!(schedule.backup_candidates, 1);
        let mut order = Vec::new();
        while let Some((host, ch)) = schedule.next() {
            order.push(ch.stream_url);
            schedule.finished(host, true, false);
        }
        assert_eq!(order[3], "https://new.test/2");
        assert_eq!(order[7], "https://new.test/1");
    }

    #[test]
    fn reserves_discovery_starts_and_lends_unused_slots() {
        let channels: Vec<_> = (0..12).map(|n| channel("example.org", n)).collect();
        let past: HashSet<_> = channels[..6].iter().map(|c| c.stream_url.clone()).collect();
        let mut schedule = Schedule::new(channels, &past);
        let mut order = Vec::new();
        while let Some((host, ch)) = schedule.next() {
            order.push(ch.stream_url);
            schedule.finished(host, false, false);
        }
        let paths: Vec<_> = order
            .iter()
            .map(|u| u.rsplit('/').next().unwrap())
            .collect();
        assert_eq!(
            paths,
            ["0", "1", "2", "6", "3", "4", "5", "7", "8", "9", "10", "11"]
        );
    }

    #[test]
    fn both_queues_share_the_host_limit_without_blocking_other_hosts() {
        let mut channels: Vec<_> = (0..7).map(|n| channel("busy.test", n)).collect();
        let past: HashSet<_> = channels[..5].iter().map(|c| c.stream_url.clone()).collect();
        channels.push(channel("other.test", 0));
        let mut schedule = Schedule::new(channels, &past);
        let mut busy = Vec::new();
        let mut other = 0;
        while let Some((host, ch)) = schedule.next() {
            if ch.stream_url.contains("busy.test") {
                busy.push(host);
            } else {
                other += 1;
            }
        }
        assert_eq!((busy.len(), other), (PER_HOST, 1));
        for host in busy {
            schedule.finished(host, false, false);
        }
        assert_eq!(std::iter::from_fn(|| schedule.next()).count(), 3);
    }

    #[test]
    fn grows_only_on_fast_successes_and_backs_off_on_rate_limits() {
        let mut s = Schedule::new(
            (0..32).map(|i| channel("cdn.test", i)).collect(),
            &HashSet::new(),
        );
        for _ in 0..4 {
            let (host, _) = s.next().unwrap();
            s.finished(host, true, false);
        }
        let active: Vec<_> = std::iter::from_fn(|| s.next()).collect();
        assert_eq!(active.len(), 5);
        for (host, _) in active {
            s.finished(host, false, true);
        }
        assert_eq!(std::iter::from_fn(|| s.next()).count(), 1);
    }
}

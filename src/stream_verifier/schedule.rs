use std::collections::{HashMap, HashSet, VecDeque};

use crate::models::Channel;
use tracing::info;
use url::Url;

const PER_HOST: usize = 4;
const DISCOVERY_INTERVAL: usize = 4;

struct HostQueue {
    host: usize,
    channels: VecDeque<Channel>,
}

pub(super) struct Schedule {
    returning: VecDeque<HostQueue>,
    discovery: VecDeque<HostQueue>,
    active: Vec<usize>,
    started: usize,
}

impl Schedule {
    pub(super) fn new(channels: Vec<Channel>, previous: &HashSet<String>) -> Self {
        let mut hosts = HashMap::<String, (VecDeque<Channel>, VecDeque<Channel>)>::new();
        let total = channels.len();
        let mut returning_count = 0;
        for ch in channels {
            let host = Url::parse(&ch.stream_url)
                .ok()
                .and_then(|u| u.host_str().map(str::to_owned))
                .unwrap_or_default();
            let (returning, discovery) = hosts.entry(host).or_default();
            if previous.contains(&ch.stream_url) {
                returning_count += 1;
                returning.push_back(ch);
            } else {
                discovery.push_back(ch);
            }
        }

        info!(
            "Scheduled {returning_count} returning and {} discovery candidates across {} hosts",
            total - returning_count,
            hosts.len()
        );
        let mut schedule = Self {
            returning: VecDeque::new(),
            discovery: VecDeque::new(),
            active: vec![0; hosts.len()],
            started: 0,
        };
        for (host, (returning, discovery)) in hosts.into_values().enumerate() {
            if !returning.is_empty() {
                schedule.returning.push_back(HostQueue {
                    host,
                    channels: returning,
                });
            }
            if !discovery.is_empty() {
                schedule.discovery.push_back(HostQueue {
                    host,
                    channels: discovery,
                });
            }
        }
        schedule
    }

    pub(super) fn next(&mut self) -> Option<(usize, Channel)> {
        // Give every fourth start to discovery. Either queue can use an idle slot
        // if the other is exhausted or its remaining hosts are at capacity.
        let (first, second) = if self.started % DISCOVERY_INTERVAL == DISCOVERY_INTERVAL - 1 {
            (&mut self.discovery, &mut self.returning)
        } else {
            (&mut self.returning, &mut self.discovery)
        };
        let job = take_available(first, &mut self.active)
            .or_else(|| take_available(second, &mut self.active))?;
        self.started += 1;
        Some(job)
    }

    pub(super) fn finished(&mut self, host: usize) {
        self.active[host] -= 1;
    }
}

fn take_available(
    queue: &mut VecDeque<HostQueue>,
    active: &mut [usize],
) -> Option<(usize, Channel)> {
    for _ in 0..queue.len() {
        let mut entry = queue.pop_front()?;
        let host = entry.host;
        if active[host] >= PER_HOST {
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
    fn reserves_discovery_starts_and_lends_unused_slots() {
        let channels: Vec<_> = (0..12).map(|n| channel("example.org", n)).collect();
        let past: HashSet<_> = channels[..6].iter().map(|c| c.stream_url.clone()).collect();
        let mut schedule = Schedule::new(channels, &past);
        let mut order = Vec::new();
        while let Some((host, ch)) = schedule.next() {
            order.push(ch.stream_url);
            schedule.finished(host);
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
            schedule.finished(host);
        }
        assert_eq!(std::iter::from_fn(|| schedule.next()).count(), 3);
    }
}

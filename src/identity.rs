//! Resolve station identity before scheduling. A publisher URL is a route to
//! a station, not its identity. Regional editions and languages stay separate.
use crate::{Channel, fingerprint, models::normalize_channel_key};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::sync::LazyLock;

#[derive(Default, Clone, Debug)]
pub struct StationKey {
    pub id: String,
    pub legacy: String,
    pub aliases: Vec<String>,
    pub prefer_low: bool,
    pub country_label: String,
    pub category_label: String,
    pub corrected_title: bool,
}

#[derive(Default, Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Correction {
    pub name: String,
    pub country: String,
    pub language: String,
    pub category: String,
    pub logo: String,
    pub aliases: Vec<String>,
}

pub fn country(value: &str) -> String {
    static REGIONS: LazyLock<HashMap<String, &'static str>> = LazyLock::new(|| {
        let mut regions = HashMap::new();
        for c in rust_iso3166::ALL {
            for label in [c.name, c.alpha2, c.alpha3] {
                regions.insert(label.to_lowercase(), c.alpha2);
            }
        }
        for (name, code) in [
            ("uk", "GB"),
            ("united kingdom", "GB"),
            ("great britain", "GB"),
            ("united states", "US"),
            ("u.s.a.", "US"),
            ("south korea", "KR"),
            ("north korea", "KP"),
            ("russia", "RU"),
            ("uae", "AE"),
            ("vietnam", "VN"),
            ("iran", "IR"),
            ("taiwan", "TW"),
            ("turkey", "TR"),
            ("bolivia", "BO"),
            ("czech republic", "CZ"),
            ("syria", "SY"),
            ("kosovo", "XK"),
        ] {
            regions.insert(name.into(), code);
        }
        regions
    });
    let value = value.trim();
    REGIONS
        .get(&value.to_lowercase())
        .copied()
        .unwrap_or(value)
        .into()
}

pub fn category(name: &str, value: &str) -> String {
    static GENRES: LazyLock<Vec<(&str, Regex)>> = LazyLock::new(|| {
        [
            ("News", "news|noticias|notícias|nachrichten|actualités|वर्तमान|వార్తలు"),
            ("Sports", "sports?|deportes|cricket|football|soccer|tennis|racing|basketball|golf|boxing|espn"),
            ("Movies", "movies?|cinema|films?|cine|películas"),
            ("Music", "music|musica|música|musik|hits|concerts"),
            ("Kids", "kids|children|cartoons?|infantil"),
            ("Documentary", "docs|documentary|documentaries|documentales|wildlife|nature|history|infotainment|bbc earth|nat(ional)? ?geo(graphic)?|discovery|animal planet"),
            ("Travel", "travel|adventure|viajes"),
            ("Cooking", "food|cooking|kitchen"),
            ("Religious", "religious|faith|church|gospel|bhakti|islamic"),
            ("Business", "business|finance|markets"),
            ("Weather", "weather|meteo"),
            ("Entertainment", "entertainment"),
            ("Comedy", "comedy"),
            ("Drama", "drama"),
            ("Series", "series"),
        ].into_iter().map(|(label, pattern)| (label, Regex::new(&format!(r"(?i)\b({pattern})\b")).unwrap())).collect()
    });
    let value = value.trim();
    if value.contains([',', ';']) && !value.contains("&amp;") {
        return value.to_owned();
    }
    let empty = matches!(
        value.to_lowercase().as_str(),
        "" | "undefined" | "uncategorized" | "unknown" | "other" | "vidaa" | "usa pluto"
    );
    if !empty {
        if let Some((genre, _)) = GENRES.iter().find(|(_, re)| re.is_match(value)) {
            return (*genre).into();
        }
        return value.replace("&amp;", "&");
    }
    GENRES
        .iter()
        .find(|(_, re)| re.is_match(name))
        .map_or("Unclassified", |(genre, _)| genre)
        .to_string()
}

pub fn latin(value: &str) -> String {
    if value.is_ascii() {
        String::new()
    } else {
        deunicode::deunicode(value)
    }
}

pub(crate) fn guide_key(id: &str) -> Option<String> {
    // Numeric IDs and generic slugs are routinely reused by unrelated providers.
    static ID: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^[\w.+-]+\.[a-z]{2}(?:@[\w.+-]+)?$").unwrap());
    let id = id.trim().to_lowercase();
    if !ID.is_match(&id) {
        return None;
    }
    match id.split_once('@') {
        Some((key, "hd" | "sd" | "fhd" | "uhd" | "4k")) => Some(key.into()),
        _ => Some(id),
    }
}

pub(crate) fn title_key(name: &str) -> String {
    normalize_channel_key(&name.replace('+', " plus "))
}

fn name_key(ch: &Channel) -> String {
    let key = title_key(&ch.name);
    if key.is_empty() {
        ch.stream_url.clone()
    } else {
        key
    }
}

fn scoped(key: &str, ch: &Channel) -> String {
    fingerprint(format!("{key}\0{}\0{}", ch.language, ch.country).as_bytes())
}

pub(crate) fn prepare(
    channels: &mut [Channel],
    corrections: &BTreeMap<String, Correction>,
    grouped: bool,
) {
    let mut known = HashMap::<String, Option<String>>::new();
    for ch in &mut *channels {
        let old_key = ch.dedup_key();
        ch.station.legacy = scoped(
            if !grouped || old_key.is_empty() {
                &ch.stream_url
            } else {
                &old_key
            },
            ch,
        );
        if let Some(fix) = corrections
            .get(&ch.tvg_id)
            .filter(|_| !ch.tvg_id.is_empty())
        {
            if !fix.name.is_empty() {
                ch.station.aliases.push(ch.name.clone());
                ch.name.clone_from(&fix.name);
                ch.station.corrected_title = true;
            }
            for (field, replacement) in [
                (&mut ch.language, &fix.language),
                (&mut ch.country, &fix.country),
                (&mut ch.category, &fix.category),
                (&mut ch.logo, &fix.logo),
            ] {
                if !replacement.is_empty() {
                    field.clone_from(replacement);
                }
            }
            ch.station.aliases.extend(fix.aliases.iter().cloned());
        }
        let region = country(&ch.country);
        if region != ch.country {
            ch.station.country_label = std::mem::replace(&mut ch.country, region);
        }
        let genre = category(&ch.name, &ch.category);
        if genre != ch.category {
            ch.station.category_label = std::mem::replace(&mut ch.category, genre);
        }
        ch.station.id = if grouped {
            scoped(&name_key(ch), ch)
        } else {
            scoped(&ch.stream_url, ch)
        };
        if grouped && let Some(key) = guide_key(&ch.tvg_id) {
            known
                .entry(ch.station.id.clone())
                .and_modify(|s| {
                    if s.as_ref() != Some(&key) {
                        *s = None
                    }
                })
                .or_insert(Some(key));
        }
    }
    if grouped {
        for ch in channels {
            // An unlabelled mirror can join an unambiguous name only.
            if let Some(key) =
                guide_key(&ch.tvg_id).or_else(|| known.get(&ch.station.id).cloned().flatten())
            {
                ch.station.id = scoped(&format!("tvg:{key}"), ch);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn channel(name: &str, id: &str, region: &str) -> Channel {
        let mut ch = Channel::new(
            format!("https://example.test/{id}"),
            name.into(),
            String::new(),
        );
        ch.tvg_id = id.into();
        ch.country = region.into();
        ch.language = "English".into();
        ch
    }
    #[test]
    fn editions_are_distinct_and_ambiguous_names_never_bridge_them() {
        let mut rows = [
            channel("One News HD", "One.gb@HD", "UK"),
            channel("One News", "One.gb@SD", "United Kingdom"),
            channel("New name", "One.gb", "GBR"),
            channel("One News", "One.gb@London", "GB"),
            channel("One News", "", "GB"),
            channel("One News", "One.gb", "Ireland"),
        ];
        prepare(&mut rows, &Default::default(), true);
        assert_eq!(rows[0].category, "News");
        assert_eq!(rows[0].station.id, rows[1].station.id);
        assert_eq!(rows[0].station.id, rows[2].station.id);
        for row in &rows[3..] {
            assert_ne!(row.station.id, rows[0].station.id);
        }
        assert_eq!(country("United States"), "US");
        assert_eq!(country("India"), "IN");
        assert_ne!(
            name_key(&channel("TV 1+1", "", "")),
            name_key(&channel("TV 11", "", ""))
        );
    }
}

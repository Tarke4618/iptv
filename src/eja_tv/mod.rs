use anyhow::Result;
use base64::Engine;
use futures_util::{StreamExt, stream};
use reqwest::Client;
use scraper::{Html, Selector};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock};
use std::time::Duration;
use tracing::{info, warn};
use url::Url;

use crate::config::Config;
use crate::language_classifier::LanguageClassifier;
use crate::m3u_parser::read_text;
use crate::models::Channel;

const BASE_URL: &str = "https://eja.tv/";
const DEFAULT_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

pub struct EjaTvCrawler {
    config: Config,
    client: Client,
    lang_classifier: Arc<LanguageClassifier>,
}

impl EjaTvCrawler {
    pub fn new(config: Config, lang_classifier: Arc<LanguageClassifier>) -> Self {
        let client = Client::builder()
            .user_agent(DEFAULT_UA)
            .timeout(Duration::from_secs(25))
            .build()
            .expect("Failed to create HTTP client");

        Self {
            config,
            client,
            lang_classifier,
        }
    }

    pub async fn crawl_all(&self) -> Result<Vec<Channel>> {
        // Every search uses this same endpoint. Reuse its first page for the global
        // feed and avoid hundreds of requests to an unavailable directory.
        let mut first_page = match fetch_page(&self.client, BASE_URL).await {
            Ok(page) => Some(page),
            Err(e) => {
                warn!("Skipping EJA.tv this refresh: {e}");
                return Ok(Vec::new());
            }
        };
        let mut all_channels: HashMap<String, Channel> = HashMap::new();
        let noise = self.build_noise_set();

        // Build crawl tasks
        let mut tasks = Vec::new();

        // Global feed
        tasks.push(CrawlTask {
            bucket: "general",
            label: "Global Feed".to_string(),
            max_pages: self.config.max_pages_per_query,
            country: None,
            language: None,
            category: None,
            query: None,
        });

        // Countries
        for c in &self.config.countries {
            let (code, label) = self.resolve_country(c);
            tasks.push(CrawlTask {
                bucket: "countries",
                label,
                max_pages: self.config.max_pages_per_query,
                country: Some(code),
                language: None,
                category: None,
                query: None,
            });
        }

        // Languages
        for l in &self.config.languages {
            let (code, label) = self.resolve_language(l);
            tasks.push(CrawlTask {
                bucket: "languages",
                label,
                max_pages: self.config.max_pages_per_query,
                country: None,
                language: Some(code),
                category: None,
                query: None,
            });
        }

        // Categories
        for cat in &self.config.categories {
            tasks.push(CrawlTask {
                bucket: "categories",
                label: cat.clone(),
                max_pages: self.config.max_pages_per_query,
                country: None,
                language: None,
                category: Some(cat.clone()),
                query: None,
            });
        }

        // Telugu hub searches
        for term in &self.config.telugu_hub_searches {
            tasks.push(CrawlTask {
                bucket: "telugu_search",
                label: title_case(term),
                max_pages: 5,
                country: None,
                language: None,
                category: None,
                query: Some(term.clone()),
            });
        }

        // Custom searches
        for term in &self.config.custom_searches {
            tasks.push(CrawlTask {
                bucket: "searches",
                label: title_case(term),
                max_pages: 6,
                country: None,
                language: None,
                category: None,
                query: Some(term.clone()),
            });
        }

        let mut queries = HashSet::new();
        tasks.retain(|task| {
            queries.insert((
                task.country.clone(),
                task.language.clone(),
                task.category.clone(),
                task.query.clone(),
            ))
        });
        info!("Crawling {} EJA.tv tasks...", tasks.len());

        // Execute with semaphore for concurrency control
        let semaphore = Arc::new(tokio::sync::Semaphore::new(20));
        let mut handles = Vec::new();

        for task in tasks {
            let sem = semaphore.clone();
            let client = self.client.clone();
            let noise = noise.clone();
            let lang_classifier = self.lang_classifier.clone();
            let initial = if task.bucket == "general" {
                first_page.take()
            } else {
                None
            };

            let handle = tokio::spawn(async move {
                let _permit = sem.acquire().await.unwrap();
                let channels = crawl_task(&client, &task, &noise, &lang_classifier, initial).await;
                (task.bucket, task.label, channels)
            });
            handles.push(handle);
        }

        for handle in handles {
            let (_bucket, _label, channels) = handle.await?;
            for ch in channels {
                all_channels
                    .entry(ch.stream_url.clone())
                    .and_modify(|existing| existing.merge(&ch))
                    .or_insert(ch);
            }
        }

        let (mut pages, streams): (Vec<_>, Vec<_>) = all_channels
            .into_values()
            .partition(|ch| !ch.watch_url.is_empty());
        let mut streams: HashMap<_, _> = streams
            .into_iter()
            .map(|ch| (ch.stream_url.clone(), ch))
            .collect();
        // Watch pages recur across searches. Resolve distinct pages once, within a
        // bounded budget, and only hand playable URLs to the stream verifier.
        pages.sort_unstable_by(|a, b| {
            a.logo
                .is_empty()
                .cmp(&b.logo.is_empty())
                .then_with(|| a.watch_url.cmp(&b.watch_url))
        });
        let mut resolved = stream::iter(pages.into_iter().take(160))
            .map(|page| resolve_watch_page(&self.client, page))
            .buffered(6);
        while let Some(channels) = resolved.next().await {
            for ch in channels {
                streams
                    .entry(ch.stream_url.clone())
                    .and_modify(|old| {
                        if !ch.name.is_empty() {
                            old.name.clone_from(&ch.name);
                        }
                        old.merge(&ch);
                    })
                    .or_insert(ch);
            }
        }
        Ok(streams.into_values().collect())
    }

    fn build_noise_set(&self) -> HashSet<String> {
        let mut noise = HashSet::new();

        // Base noise words
        for w in [
            "eja",
            "eja.tv",
            "home",
            "tv",
            "live",
            "live tv",
            "channel",
            "channels",
            "stream",
            "streams",
            "watch",
            "play",
            "player",
            "video",
            "hd",
            "sd",
            "fhd",
            "next",
            "previous",
            "prev",
            "more",
            "all",
            "search",
            "filter",
            "menu",
            "sign languages",
            "sign language",
            "unknown",
            "untitled",
            "index",
            "playlist",
            "master",
            "chunklist",
            "manifest",
        ] {
            noise.insert(w.to_string());
        }

        // Country aliases
        let country_aliases = [
            ("gb", vec!["uk", "united kingdom"]),
            ("in", vec!["india"]),
            ("us", vec!["usa", "united states"]),
            ("ca", vec!["canada"]),
            ("au", vec!["australia"]),
        ];
        for (code, aliases) in country_aliases {
            noise.insert(code.to_string());
            for a in aliases {
                noise.insert(a.to_string());
            }
        }

        // Language aliases
        let lang_aliases = [
            ("english", ["eng"]),
            ("hindi", ["hin"]),
            ("telugu", ["tel"]),
            ("tamil", ["tam"]),
            ("spanish", ["spa"]),
            ("french", ["fra"]),
            ("german", ["deu"]),
            ("arabic", ["ara"]),
            ("russian", ["rus"]),
            ("portuguese", ["por"]),
            ("italian", ["ita"]),
            ("japanese", ["jpn"]),
            ("korean", ["kor"]),
            ("chinese", ["zho"]),
            ("bengali", ["ben"]),
            ("marathi", ["mar"]),
            ("gujarati", ["guj"]),
            ("punjabi", ["pan"]),
            ("malayalam", ["mal"]),
            ("kannada", ["kan"]),
            ("urdu", ["urd"]),
        ];
        for (lang, aliases) in lang_aliases {
            noise.insert(lang.to_string());
            for a in aliases {
                noise.insert(a.to_string());
            }
        }

        noise
    }

    fn resolve_country(&self, input: &str) -> (String, String) {
        let lower = input.to_lowercase().trim().to_string();
        match lower.as_str() {
            "gb" | "uk" | "united kingdom" => ("gb".to_string(), "United Kingdom".to_string()),
            "in" | "india" => ("in".to_string(), "India".to_string()),
            "us" | "usa" | "united states" => ("us".to_string(), "United States".to_string()),
            "ca" | "canada" => ("ca".to_string(), "Canada".to_string()),
            "au" | "australia" => ("au".to_string(), "Australia".to_string()),
            _ => (lower.clone(), title_case(&lower)),
        }
    }

    fn resolve_language(&self, input: &str) -> (String, String) {
        let lower = input.to_lowercase().trim().to_string();
        match lower.as_str() {
            "english" | "eng" => ("eng".to_string(), "English".to_string()),
            "hindi" | "hin" => ("hin".to_string(), "Hindi".to_string()),
            "telugu" | "tel" => ("tel".to_string(), "Telugu".to_string()),
            "tamil" | "tam" => ("tam".to_string(), "Tamil".to_string()),
            "spanish" | "spa" => ("spa".to_string(), "Spanish".to_string()),
            "french" | "fra" => ("fra".to_string(), "French".to_string()),
            "german" | "deu" => ("deu".to_string(), "German".to_string()),
            "arabic" | "ara" => ("ara".to_string(), "Arabic".to_string()),
            "russian" | "rus" => ("rus".to_string(), "Russian".to_string()),
            "portuguese" | "por" => ("por".to_string(), "Portuguese".to_string()),
            "italian" | "ita" => ("ita".to_string(), "Italian".to_string()),
            "japanese" | "jpn" => ("jpn".to_string(), "Japanese".to_string()),
            "korean" | "kor" => ("kor".to_string(), "Korean".to_string()),
            "chinese" | "zho" => ("zho".to_string(), "Chinese".to_string()),
            "bengali" | "ben" | "bangla" => ("ben".to_string(), "Bengali".to_string()),
            "marathi" | "mar" => ("mar".to_string(), "Marathi".to_string()),
            "gujarati" | "guj" => ("guj".to_string(), "Gujarati".to_string()),
            "punjabi" | "pan" => ("pan".to_string(), "Punjabi".to_string()),
            "malayalam" | "mal" => ("mal".to_string(), "Malayalam".to_string()),
            "kannada" | "kan" => ("kan".to_string(), "Kannada".to_string()),
            "urdu" | "urd" => ("urd".to_string(), "Urdu".to_string()),
            _ => (lower.clone(), title_case(&lower)),
        }
    }
}

struct CrawlTask {
    bucket: &'static str,
    label: String,
    max_pages: usize,
    country: Option<String>,
    language: Option<String>,
    category: Option<String>,
    query: Option<String>,
}

async fn fetch_page(client: &Client, url: &str) -> Result<(Url, String)> {
    let resp = client
        .get(url)
        .timeout(Duration::from_secs(10))
        .send()
        .await?
        .error_for_status()?;
    let base = resp.url().clone();
    Ok((base, read_text(resp, 2 * 1024 * 1024).await?))
}

async fn resolve_watch_page(client: &Client, page: Channel) -> Vec<Channel> {
    let Ok((base, body)) = fetch_page(client, &page.watch_url).await else {
        return Vec::new();
    };
    if body
        .trim_start_matches('\u{feff}')
        .trim_start()
        .starts_with("#EXTM3U")
    {
        // This watch URL itself redirects to HLS; keep the stable entry point.
        return vec![page];
    }
    if !is_eja_url(&base) {
        return Vec::new();
    }
    let html = Html::parse_document(&body);
    extract_m3u8_from_text(&body, &html, &base)
        .into_iter()
        .map(|stream_url| Channel {
            stream_url,
            ..page.clone()
        })
        .collect()
}

fn is_eja_url(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && url
            .host_str()
            .is_some_and(|h| h == "eja.tv" || h.ends_with(".eja.tv"))
}

async fn crawl_task(
    client: &Client,
    task: &CrawlTask,
    noise: &HashSet<String>,
    lang_classifier: &LanguageClassifier,
    mut initial: Option<(Url, String)>,
) -> Vec<Channel> {
    let mut items: HashMap<String, Channel> = HashMap::new();
    let mut offset = 0;
    let mut page = 1;
    let mut use_page = false;

    let link_selector = Selector::parse("a[href]").unwrap();
    let img_selector = Selector::parse("img[src]").unwrap();

    for _ in 0..task.max_pages {
        let mut query_params: Vec<(String, String)> = Vec::new();
        if let Some(c) = &task.country {
            query_params.push(("country".to_string(), c.clone()));
        }
        if let Some(l) = &task.language {
            query_params.push(("language".to_string(), l.clone()));
        }
        if let Some(cat) = &task.category {
            query_params.push(("category".to_string(), cat.clone()));
        }
        if let Some(q) = &task.query {
            query_params.push(("search".to_string(), q.clone()));
        }
        if use_page && page > 1 {
            query_params.push(("page".to_string(), page.to_string()));
        } else if !use_page && offset > 0 {
            query_params.push(("offset".to_string(), offset.to_string()));
        }

        let url = Url::parse_with_params(BASE_URL, &query_params).unwrap();

        let fetched = match initial.take() {
            Some(first) => Ok(first),
            None => fetch_page(client, url.as_str()).await,
        };
        let (final_url, html_text) = match fetched {
            Ok(page) => page,
            Err(e) => {
                warn!("EJA.tv {} read failed: {}", task.label, e);
                break;
            }
        };

        let document = Html::parse_document(&html_text);
        let previous_count = items.len();

        // Extract M3U8 URLs from page
        let m3u8_urls = extract_m3u8_from_text(&html_text, &document, &final_url);
        for m3u8 in &m3u8_urls {
            if items.contains_key(m3u8) {
                continue;
            }
            let name = humanize_url(m3u8);
            let (language, country) = lang_classifier.classify(&name, "", "", "");
            items.insert(
                m3u8.clone(),
                Channel {
                    stream_url: m3u8.clone(),
                    name,
                    tvg_id: String::new(),
                    logo: String::new(),
                    country,
                    language,
                    category: task.category.clone().unwrap_or_default(),
                    extra_headers: Default::default(),
                    source_name: "eja.tv".to_string(),
                    is_external: false,
                    is_fast: false,
                    explicit_telugu: false,
                    height: 0,
                    quality_tag: String::new(),
                    latency_ms: 0,
                    watch_url: String::new(),
                    is_master_m3u8: true,
                    audio_tracks: Vec::new(),
                    logo_url: None,
                    group: None,
                    is_drm: None,
                    channel_number: None,
                    epg_id: None,
                    categories: None,
                    quality: None,
                    last_updated: None,
                    verified_at: None,
                    verification_error: None,
                },
            );
        }

        // Extract links to channel pages
        let mut next_offset = None;
        let mut next_page = None;
        for link in document.select(&link_selector) {
            let href = link.value().attr("href").unwrap_or("");
            if href.is_empty() || href.starts_with('#') || href.starts_with("javascript:") {
                continue;
            }

            let Ok(mut full_url) = final_url.join(href) else {
                continue;
            };
            full_url.set_fragment(None);
            // An anchor can supply a real station name for a CDN URL like /master.m3u8.
            if full_url.path().to_ascii_lowercase().ends_with(".m3u8") {
                if let Some(ch) = items.get_mut(full_url.as_str()) {
                    let name = clean_text(&link.text().collect::<Vec<_>>().join(" "));
                    if valid_name(&name, noise) {
                        ch.name = name;
                        (ch.language, ch.country) = lang_classifier.classify(
                            &ch.name,
                            task.language.as_deref().unwrap_or(""),
                            &ch.category,
                            task.country.as_deref().unwrap_or(""),
                        );
                    }
                }
                continue;
            }
            if !is_eja_url(&full_url) {
                continue;
            }

            // Check for pagination
            if let Some(off) = full_url
                .query_pairs()
                .find(|(k, _)| k == "offset")
                .and_then(|(_, v)| v.parse().ok())
                && off > offset
            {
                next_offset = Some(next_offset.map_or(off, |n: usize| n.min(off)));
            }
            if let Some(pg) = full_url
                .query_pairs()
                .find(|(k, _)| k == "page")
                .and_then(|(_, v)| v.parse().ok())
                && pg > page
            {
                next_page = Some(next_page.map_or(pg, |n: usize| n.min(pg)));
            }

            // Only follow eja.tv links that aren't filter URLs
            if is_filter_url(full_url.as_str()) {
                continue;
            }

            if items.contains_key(full_url.as_str()) {
                continue;
            }

            let mut name = clean_text(&link.text().collect::<Vec<_>>().join(" "));
            if !valid_name(&name, noise) {
                // Try to get from title/alt attributes
                for attr in ["title", "alt", "aria-label", "data-title", "data-name"] {
                    if let Some(val) = link.value().attr(attr) {
                        let cand = clean_text(val);
                        if valid_name(&cand, noise) {
                            name = cand;
                            break;
                        }
                    }
                }
            }

            if !valid_name(&name, noise) {
                continue;
            }

            // Extract logo from img inside link
            let mut logo = String::new();
            for img in link.select(&img_selector) {
                if let Some(src) = img.value().attr("src") {
                    logo = final_url
                        .join(src)
                        .unwrap_or_else(|_| final_url.clone())
                        .to_string();
                    break;
                }
            }

            let (language, country) = lang_classifier.classify(
                &name,
                task.language.as_deref().unwrap_or(""),
                task.category.as_deref().unwrap_or(""),
                task.country.as_deref().unwrap_or(""),
            );

            items.insert(
                full_url.to_string(),
                Channel {
                    stream_url: full_url.to_string(),
                    name,
                    tvg_id: String::new(),
                    logo,
                    country,
                    language,
                    category: task.category.clone().unwrap_or_default(),
                    extra_headers: Default::default(),
                    source_name: "eja.tv".to_string(),
                    is_external: false,
                    is_fast: false,
                    explicit_telugu: false,
                    height: 0,
                    quality_tag: String::new(),
                    latency_ms: 0,
                    watch_url: full_url.to_string(),
                    is_master_m3u8: true,
                    audio_tracks: Vec::new(),
                    logo_url: None,
                    group: None,
                    is_drm: None,
                    channel_number: None,
                    epg_id: None,
                    categories: None,
                    quality: None,
                    last_updated: None,
                    verified_at: None,
                    verification_error: None,
                },
            );
        }

        let added = items.len() - previous_count;
        if added == 0 {
            break;
        }
        if let Some(next) = next_page {
            page = next;
            use_page = true;
        } else if let Some(next) = next_offset {
            offset = next;
            use_page = false;
        } else if use_page {
            page += 1;
        } else {
            offset += added.max(18);
        }
    }

    items.into_values().collect()
}

fn extract_m3u8_from_text(text: &str, document: &Html, base: &Url) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();

    let mut add = |u: &str| {
        if let Ok(mut url) = base.join(u.trim())
            && matches!(url.scheme(), "http" | "https")
            && url.path().to_ascii_lowercase().ends_with(".m3u8")
        {
            url.set_fragment(None);
            if seen.insert(url.clone()) {
                out.push(url.into());
            }
        }
    };

    let media = Selector::parse("[src], [href], [data-src]").unwrap();
    for element in document.select(&media) {
        for attr in ["src", "href", "data-src"] {
            if let Some(url) = element.attr(attr) {
                add(url);
            }
        }
    }
    let text = text.replace("\\/", "/");
    // Absolute m3u8 URLs
    static ABSOLUTE: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r#"(?i)https?://[^\s"'<>\\()]+?\.m3u8[^\s"'<>\\()]*"#).unwrap()
    });
    for m in ABSOLUTE.find_iter(&text) {
        add(&m.as_str().replace("&amp;", "&"));
    }

    // Protocol-relative m3u8 URLs
    static RELATIVE: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
            r#"(?i)(?:^|[\s"'=(])(//[a-zA-Z0-9.-]+/[^\s"'<>\\()]+?\.m3u8[^\s"'<>\\()]*)"#,
        )
        .unwrap()
    });
    for caps in RELATIVE.captures_iter(&text) {
        if let Some(m) = caps.get(1) {
            add(&m.as_str().replace("&amp;", "&"));
        }
    }

    // Base64 encoded (atob)
    static ATOB: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r#"atob\(\s*["']([A-Za-z0-9+/=]{16,})["']\s*\)"#).unwrap()
    });
    for caps in ATOB.captures_iter(&text) {
        if let Some(m) = caps.get(1)
            && let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(m.as_str())
            && let s = String::from_utf8_lossy(&decoded)
            && s.starts_with("http")
            && s.to_lowercase().contains(".m3u8")
        {
            add(s.trim());
        }
    }

    out
}

fn is_filter_url(raw_url: &str) -> bool {
    let Ok(u) = Url::parse(raw_url) else {
        return true;
    };
    let path = u.path().trim_matches('/').to_lowercase();

    let static_slugs = [
        "about", "help", "privacy", "terms", "contact", "faq", "login", "register", "dmca",
    ];
    if static_slugs.contains(&path.as_str()) {
        return true;
    }

    let static_exts = [
        ".css", ".js", ".png", ".jpg", ".jpeg", ".gif", ".svg", ".ico", ".webp",
    ];
    if static_exts.iter().any(|ext| path.ends_with(ext)) {
        return true;
    }

    if path.is_empty() && u.query().is_none() {
        return true;
    }

    if path.is_empty() {
        let query_keys: Vec<_> = u.query_pairs().map(|(k, _)| k.to_string()).collect();
        let filter_keys = [
            "country", "language", "category", "search", "offset", "limit", "page", "sort",
            "order", "level",
        ];
        if query_keys.iter().all(|k| filter_keys.contains(&k.as_str())) {
            return true;
        }
    }

    false
}

fn clean_text(text: &str) -> String {
    let re_html = regex::Regex::new(r"<[^>]*>").unwrap();
    let re_multi = regex::Regex::new(r"\s+").unwrap();
    let re_eja = regex::Regex::new(r"(?i)^eja\.tv\s*[-|:–—]+\s*|\s*[-|:–—]+\s*eja\.tv$").unwrap();

    let mut t = re_html.replace_all(text, " ").to_string();
    t = re_multi.replace_all(&t, " ").to_string();
    t = re_eja.replace_all(&t, "").to_string();
    t.trim()
        .trim_matches(|c: char| " -|:–—/".contains(c))
        .to_string()
}

#[allow(clippy::regex_creation_in_loops)]
fn valid_name(name: &str, noise: &HashSet<String>) -> bool {
    if name.is_empty() {
        return false;
    }
    let low = name.to_lowercase().trim().to_string();
    if low.len() < 2 || low.len() > 80 {
        return false;
    }
    if noise.contains(&low) {
        return false;
    }
    if low.contains(['<', '>', '{', '}', '\\']) || low.contains("//") {
        return false;
    }
    if low.starts_with("http:") || low.starts_with("https:") || low.starts_with("www.") {
        return false;
    }
    if low.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    let re_hex = regex::Regex::new(r"^[a-f0-9]{12,}$").unwrap();
    let re_generic =
        regex::Regex::new(r"^(channel|stream|live|index|master|playlist|tracks)\s*\d*$").unwrap();
    !(re_hex.is_match(&low) || re_generic.is_match(&low))
}

fn humanize_url(url: &str) -> String {
    let Ok(parsed) = Url::parse(url) else {
        return String::new();
    };
    let parts: Vec<&str> = parsed.path().split('/').collect();

    let generic_parts = [
        "hls",
        "live",
        "stream",
        "streams",
        "index",
        "playlist",
        "master",
        "chunklist",
        "manifest",
        "tv",
        "iptv",
        "out",
        "v1",
        "v2",
        "v3",
        "cdn",
        "edge",
        "pub",
        "app",
        "smil",
        "ngrp",
        "amlst",
        "disk1",
        "liveevent",
        "bpk-tv",
        "tracks-v1a1",
    ];

    #[allow(clippy::regex_creation_in_loops)]
    let re_hex = regex::Regex::new(r"^[a-f0-9]{12,}$").unwrap();

    for part in parts.iter().rev() {
        if part.is_empty() {
            continue;
        }
        let mut stem = *part;
        for ext in [".m3u8", ".m3u", ".mpd", ".ts", ".smil", ".sdp"] {
            if let Some(stripped) = stem.strip_suffix(ext) {
                stem = stripped;
                break;
            }
        }
        let low = stem.to_lowercase();
        if generic_parts.contains(&low.as_str()) || stem.len() < 2 || re_hex.is_match(&low) {
            continue;
        }
        let word = stem.replace(['_', '-'], " ").trim().to_string();
        if word.len() >= 2 {
            if word.len() <= 4 {
                return word.to_uppercase();
            }
            return title_case(&word);
        }
    }
    String::new()
}

fn title_case(s: &str) -> String {
    s.split_whitespace()
        .map(|w| {
            let mut chars = w.chars();
            match chars.next() {
                Some(first) => {
                    first.to_uppercase().collect::<String>() + &chars.as_str().to_lowercase()
                }
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_published_manifests_once_and_preserves_the_query() {
        let base = Url::parse("https://eja.tv/watch/news").unwrap();
        let body = r#"<video><source src="../live/news.m3u8?k=X&amp;v=Y"></video>
            <script>const stream = "https:\/\/cdn.example\/world.m3u8?key=AbC";</script>
            <a href="//cdn.example/world.m3u8?key=AbC">World News</a>
            <a href="/privacy">Privacy</a>"#;
        let urls = extract_m3u8_from_text(body, &Html::parse_document(body), &base);
        assert_eq!(
            urls,
            [
                "https://eja.tv/live/news.m3u8?k=X&v=Y",
                "https://cdn.example/world.m3u8?key=AbC"
            ]
        );
        assert!(!is_eja_url(
            &Url::parse("https://eja.tv.example.org/watch").unwrap()
        ));
    }
}

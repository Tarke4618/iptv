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
use crate::m3u_parser::{humanize_url, read_text};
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
        let client = crate::http_client()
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
        let first_page = match fetch_page(&self.client, BASE_URL).await {
            Ok(page) => page,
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

        // Match the publisher's exact option values (most are lower case, "Kids" is not).
        // Unrecognized filters can silently return the global feed.
        let categories = category_options(&first_page.1);
        for cat in &self.config.categories {
            let value = match categories.get(&cat.to_lowercase()) {
                Some(value) => value,
                None if categories.is_empty() => cat,
                None => continue,
            };
            tasks.push(CrawlTask {
                bucket: "categories",
                label: cat.clone(),
                max_pages: self.config.max_pages_per_query,
                country: None,
                language: None,
                category: Some(value.clone()),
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
        let mut first_page = Some(first_page);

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
        let mut resolved = stream::iter(pages.into_iter().take(160).enumerate())
            .map(|(i, page)| async move { (i, resolve_watch_page(&self.client, page).await) })
            .buffer_unordered(if cfg!(target_os = "android") { 5 } else { 10 })
            .collect::<Vec<_>>()
            .await;
        resolved.sort_unstable_by_key(|(i, _)| *i);
        for (_, channels) in resolved {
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
        let label = self.lang_classifier.normalize_language(input);
        let code = self.lang_classifier.get_iso_code(&label);
        let code = if code == "und" {
            input.trim().to_lowercase()
        } else {
            code
        };
        (code, label)
    }
}

fn category_options(body: &str) -> HashMap<String, String> {
    let html = Html::parse_document(body);
    let selector = Selector::parse("select[name=category] option[value]").unwrap();
    html.select(&selector)
        .filter_map(|opt| opt.attr("value"))
        .filter(|v| !v.is_empty())
        .map(|v| (v.to_lowercase(), v.to_owned()))
        .collect()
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

        let category = task
            .category
            .as_ref()
            .map(|_| task.label.as_str())
            .unwrap_or_default();
        for ch in station_cards(&document, &final_url, category, lang_classifier) {
            items.insert(ch.stream_url.clone(), ch);
        }
        // Also keep standalone playlist links and script-embedded manifests.
        for m3u8 in extract_m3u8_from_text(&html_text, &document, &final_url) {
            items.entry(m3u8).or_insert_with_key(|url| {
                let mut ch = Channel::new(url.clone(), humanize_url(url), "eja.tv".into());
                ch.category = category.to_owned();
                (ch.language, ch.country) = lang_classifier.classify(
                    &ch.name,
                    task.language.as_deref().unwrap_or(""),
                    category,
                    task.country.as_deref().unwrap_or(""),
                );
                ch
            });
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
                category,
                task.country.as_deref().unwrap_or(""),
            );

            items.insert(
                full_url.to_string(),
                Channel {
                    station: Default::default(),
                    stream_url: full_url.to_string(),
                    name,
                    tvg_id: String::new(),
                    logo,
                    country,
                    language,
                    category: category.to_owned(),
                    extra_headers: Default::default(),
                    source_name: "eja.tv".to_string(),
                    is_external: false,
                    is_fast: false,
                    explicit_telugu: false,
                    probe_telugu: false,
                    height: 0,
                    quality_tag: String::new(),
                    latency_ms: 0,
                    health: None,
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

fn manifest_url(base: &Url, raw: &str) -> Option<Url> {
    let mut url = base.join(raw.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.path().to_ascii_lowercase().ends_with(".m3u8")
    {
        return None;
    }
    url.set_fragment(None);
    Some(url)
}

// EJA publishes station metadata on each card, alongside the video element.
// The same signed CDN URL may turn up in several country and language searches.
fn station_cards(
    document: &Html,
    base: &Url,
    category: &str,
    classifier: &LanguageClassifier,
) -> Vec<Channel> {
    static CARDS: LazyLock<Selector> = LazyLock::new(|| Selector::parse(".card").unwrap());
    static TITLE: LazyLock<Selector> = LazyLock::new(|| Selector::parse(".card-title").unwrap());
    static FILTERS: LazyLock<Selector> = LazyLock::new(|| Selector::parse("a[href^='?']").unwrap());
    static MEDIA: LazyLock<Selector> =
        LazyLock::new(|| Selector::parse("video[src], video source[src]").unwrap());
    let mut stations = Vec::new();
    for card in document.select(&CARDS) {
        let Some(title) = card.select(&TITLE).next() else {
            continue;
        };
        let name = clean_text(&title.text().collect::<Vec<_>>().join(" "));
        if !crate::m3u_parser::valid_name(&name) {
            continue;
        }
        let mut country = String::new();
        let mut languages = Vec::new();
        for link in card.select(&FILTERS) {
            let Some(query) = link.attr("href").and_then(|href| href.strip_prefix('?')) else {
                continue;
            };
            for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
                match key.as_ref() {
                    "country" if value.len() == 2 => country = value.to_ascii_uppercase(),
                    "language" if value.len() == 3 => languages.push(value.into_owned()),
                    _ => {}
                }
            }
        }
        let (language, country) =
            classifier.classify(&name, &languages.join(";"), category, &country);
        for url in card
            .select(&MEDIA)
            .filter_map(|el| manifest_url(base, el.attr("src")?))
        {
            let mut ch = Channel::new(url.into(), name.clone(), "eja.tv".into());
            ch.language.clone_from(&language);
            ch.country.clone_from(&country);
            ch.category = category.to_owned();
            stations.push(ch);
        }
    }
    stations
}

fn extract_m3u8_from_text(text: &str, document: &Html, base: &Url) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();

    let mut add = |u: &str| {
        if let Some(url) = manifest_url(base, u)
            && seen.insert(url.clone())
        {
            out.push(url.into());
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
    static HTML: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"<[^>]*>").unwrap());
    static SPACE: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"\s+").unwrap());
    static EJA: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?i)^eja\.tv\s*[-|:–—]+\s*|\s*[-|:–—]+\s*eja\.tv$").unwrap()
    });

    let t = HTML.replace_all(text, " ");
    let t = SPACE.replace_all(&t, " ");
    let t = EJA.replace_all(&t, "");
    t.trim()
        .trim_matches(|c: char| " -|:–—/".contains(c))
        .to_string()
}

fn valid_name(name: &str, noise: &HashSet<String>) -> bool {
    crate::m3u_parser::valid_name(name) && !noise.contains(&name.trim().to_lowercase())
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
    fn station_cards_keep_the_publishers_title_and_one_language_per_stream() {
        let page = Html::parse_document(
            r#"
            <div class="card">
                <h5 class="card-title"><span>World Sports</span></h5>
                <a href="?country=it">Italy</a>
                <a href="?language=ita">Italian</a>
                <a href="?language=slv">Slovenian</a>
                <video><source src="https://cdn.test/live/playlist.m3u8?key=a&amp;b=c#poster"></video>
            </div>
            <div class="card">
                <h5 class="card-title">తెలుగు వార్తలు</h5>
                <a href="?country=in">India</a>
                <a href="?language=tel">Telugu</a>
                <video src="/live.m3u8"></video>
            </div>"#,
        );
        let classifier = LanguageClassifier::from_catalog(Default::default());
        let cards = station_cards(&page, &Url::parse(BASE_URL).unwrap(), "News", &classifier);
        assert_eq!(cards.len(), 2);
        assert_eq!(cards[0].name, "World Sports");
        assert_eq!(
            cards[0].stream_url,
            "https://cdn.test/live/playlist.m3u8?key=a&b=c"
        );
        assert_eq!(cards[0].language, "Italian");
        assert_eq!(cards[0].country, "IT");
        assert_eq!(cards[1].name, "తెలుగు వార్తలు");
        assert_eq!(cards[1].language, "Telugu");
        assert_eq!(cards[1].country, "IN");
        assert_eq!(cards[1].category, "News");
    }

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

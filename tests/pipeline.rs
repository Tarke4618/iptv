use iptv_aggregator::{Config, config::ExternalSource};
use serde_json::Value;
use std::{
    fs,
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};

/// Exercise the shipped CLI against an isolated publisher. No Internet or working-tree writes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn published_files_follow_the_flags_and_the_index() {
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", server.local_addr().unwrap());
    let checks = Arc::new(AtomicUsize::new(0));
    let count = checks.clone();
    let publisher = tokio::spawn(async move {
        let packet = "G".repeat(188);
        loop {
            let (mut socket, _) = server.accept().await.unwrap();
            let mut request = String::new();
            BufReader::new(&mut socket)
                .read_line(&mut request)
                .await
                .unwrap();
            let path = request.split_whitespace().nth(1).unwrap();
            let (status, body) = match path {
                "/list" => (
                    "200 OK",
                    concat!(
                        "#EXTM3U\n#EXTINF:-1 tvg-language=\"te\" group-title=\"NEWS\",తెలుగు వార్తలు\n/a\n",
                        "#EXTINF:-1 tvg-language=\"tel\" group-title=\"News\",తెలుగు వార్తలు\n/b\n",
                        "#EXTINF:-1 tvg-language=\"Telugu\" group-title=\"News\",తెలుగు వార్తలు\n/c\n",
                        "#EXTINF:-1 tvg-language=\"tel\" group-title=\"News\",తెలుగు వార్తలు\n/d\n",
                        "#EXTINF:-1 tvg-id=\"News.in\" tvg-country=\"India\" tvg-language=\"eng\" group-title=\"News;Sports\",News Network\n/e\n",
                        "#EXTINF:-1 tvg-language=\"eng\",Not available\n/missing\n"
                    ),
                ),
                "/missing" => ("404 Not Found", ""),
                "/e" => {
                    count.fetch_add(1, Ordering::Relaxed);
                    (
                        "200 OK",
                        concat!(
                            "#EXTM3U\n#EXT-X-MEDIA:GROUP-ID=\"a\",TYPE=AUDIO,NAME=\"Spanish\",LANGUAGE=\"es-MX\",DEFAULT=YES\n",
                            "#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a\",NAME=\"తెలుగు\",LANGUAGE=\"te-IN\",URI=\"telugu.m3u8\"\n",
                            "#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"unused\",NAME=\"Hindi\",LANGUAGE=\"hin\"\n",
                            "#EXT-X-STREAM-INF:BANDWIDTH=100,AUDIO=\"a\"\nvideo.m3u8\n"
                        ),
                    )
                }
                "/video.m3u8" | "/telugu.m3u8" => ("200 OK", "#EXTM3U\n#EXTINF:2,\nmedia.ts\n"),
                "/media.ts" => ("200 OK", packet.as_str()),
                _ => {
                    count.fetch_add(1, Ordering::Relaxed);
                    ("200 OK", "#EXTM3U\n#EXTINF:2,\nmedia.ts\n")
                }
            };
            socket.write_all(format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
        }
    });
    let tmp = tempfile::tempdir().unwrap();
    let mut config = Config::bundled().unwrap();
    config.external_m3u_sources = vec![ExternalSource {
        name: "Test".into(),
        url: format!("{base}/list"),
        always_keep: true,
        ..Default::default()
    }];
    config.playlist_directories.clear();
    config.station_overrides.insert(
        "News.in".into(),
        iptv_aggregator::identity::Correction {
            name: "News World".into(),
            aliases: vec!["Noticias".into()],
            ..Default::default()
        },
    );
    let config_path = tmp.path().join("config.json");
    fs::write(&config_path, serde_json::to_vec(&config).unwrap()).unwrap();
    let run = |flags: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_iptv-aggregator"))
            .current_dir(tmp.path())
            .args(["--feeds-only", "--output-dir", "result"])
            .args(flags)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    let root = tmp.path().join("result");
    let read = |name: &str| fs::read_to_string(root.join("playlists").join(name)).unwrap();
    let index = || serde_json::from_str::<Value>(&read("index.json")).unwrap();
    run(&["--dry-run", "--no-verify"]);
    assert!(!root.exists());
    run(&["--no-verify"]);
    assert_eq!(checks.load(Ordering::Relaxed), 0);
    assert_eq!(index()["verified"], false);
    assert!(index()["sources"]["Test"]["verified_percent"].is_null());
    assert!(read("all.m3u").contains("/missing"));
    assert!(!root.join("README.md").exists());

    run(&["--write-readme"]);
    assert_eq!(checks.load(Ordering::Relaxed), 5);
    let idx = index();
    assert_eq!(idx["total_channels"], 4);
    assert_eq!(idx["sources"]["Test"]["alive"], 5);
    assert_eq!(idx["languages"]["Telugu"]["count"], 3);
    assert_eq!(idx["languages"]["Telugu"]["backups_count"], 4);
    assert_eq!(idx["categories"]["News"]["count"], 4);
    assert_eq!(idx["special"]["with_backups"]["count"], 5);
    assert_eq!(idx["metrics"]["checked"], 6);
    assert_eq!(idx["metrics"]["live"], 5);
    assert_eq!(idx["stations"]["count"], 2);
    assert_eq!(idx["stations"]["with_backups"], 1);
    assert_eq!(idx["stations"]["multiple_hosts"], 0);
    assert_eq!(idx["country_aliases"]["India"], "IN");
    assert_eq!(read("countries/india.m3u"), read("countries/in.m3u"));
    let compressed = fs::read(root.join("playlists/channels.json.gz")).unwrap();
    let stations: Vec<Value> =
        serde_json::from_reader(flate2::read::GzDecoder::new(&compressed[..])).unwrap();
    let tel = stations.iter().find(|s| s["language"] == "Telugu").unwrap();
    assert_eq!(tel["streams"].as_array().unwrap().len(), 4);
    assert_eq!(tel["streams"][0]["checks"], 1);
    assert_eq!(tel["streams"][0]["score"], 100);
    let news = stations.iter().find(|s| s["name"] == "News World").unwrap();
    assert_eq!(news["language"], "English");
    assert_eq!(
        news["streams"][0]["audio"],
        serde_json::json!(["Spanish", "Telugu"])
    );
    assert_eq!(idx["special"]["telugu_hub"]["count"], 4);
    assert_eq!(idx["special"]["telugu_multi_audio"]["count"], 1);
    assert!(
        read("special/telugu_multi_audio.m3u")
            .contains("#EXTVLCOPT:audio-language=tel,te,Telugu\n")
    );
    assert!(
        news["aliases"]
            .as_array()
            .unwrap()
            .contains(&Value::from("Noticias"))
    );
    assert_eq!(news["previous"].as_array().unwrap().len(), 1);
    for (name, expected) in [
        ("all.m3u", 4),
        ("categories/news.m3u", 4),
        ("languages/telugu_backups.m3u", 4),
        ("special/with_backups.m3u", 5),
    ] {
        let text = read(name);
        assert_eq!(text.matches("#EXTM3U").count(), 1);
        assert_eq!(text.matches("#EXTINF:").count(), expected);
        assert!(!text.contains("/missing"));
    }
    assert!(!tmp.path().join("cache").exists());
    assert!(root.join("cache/health_cache.json").is_file());
    config
        .station_overrides
        .get_mut("News.in")
        .unwrap()
        .language = "Spanish".into();
    fs::write(&config_path, serde_json::to_vec(&config).unwrap()).unwrap();
    run(&[]);
    assert_eq!(
        index()["source_history"]["Test"][0],
        serde_json::json!([5, 6])
    );
    let next: Vec<Value> = serde_json::from_reader(flate2::read::GzDecoder::new(
        fs::File::open(root.join("playlists/channels.json.gz")).unwrap(),
    ))
    .unwrap();
    let corrected = next.iter().find(|s| s["name"] == "News World").unwrap();
    assert_eq!(corrected["language"], "Spanish");
    assert_ne!(news["id"], corrected["id"]);
    let previous = corrected["previous"].as_array().unwrap();
    assert!(previous.contains(&news["id"]) && previous.contains(&news["previous"][0]));
    config.verify_streams = false;
    fs::write(config_path, serde_json::to_vec(&config).unwrap()).unwrap();
    run(&[]);
    assert_eq!(checks.load(Ordering::Relaxed), 10);
    assert_eq!(index()["verified"], false);
    publisher.abort();
}

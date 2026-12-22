//! Load the stable libmpv client ABI only when the user starts watching.
//! One worker owns the handle and consumes its events until the window closes.
mod audio;

use crate::catalog::Stream;
use anyhow::{Context, Result, bail, ensure};
use libloading::Library;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::time::{Duration, Instant};

#[repr(C)]
struct Event {
    id: c_int,
    error: c_int,
    reply: u64,
    data: *const c_void,
}

type Handle = *mut c_void;

#[derive(Clone, Copy, Default)]
enum Fit {
    #[default]
    Smart,
    Contain,
    Fill,
}

impl Fit {
    fn next(self) -> (Self, &'static str) {
        match self {
            Self::Smart => (Self::Contain, "Fit · Entire picture"),
            Self::Contain => (Self::Fill, "Fill · Crop to screen"),
            Self::Fill => (Self::Smart, "Smart fit"),
        }
    }

    fn crop(self, image: f64, window: f64) -> bool {
        match self {
            Self::Smart => {
                image > 0. && window > 0. && image.min(window) / image.max(window) >= 0.92
            }
            Self::Contain => false,
            Self::Fill => true,
        }
    }
}

struct Mpv {
    handle: Handle,
    set: unsafe extern "C" fn(Handle, *const c_char, *const c_char) -> c_int,
    command: unsafe extern "C" fn(Handle, *const *const c_char) -> c_int,
    wait: unsafe extern "C" fn(Handle, f64) -> *const Event,
    get: unsafe extern "C" fn(Handle, *const c_char) -> *mut c_char,
    free: unsafe extern "C" fn(*mut c_void),
    destroy: unsafe extern "C" fn(Handle),
    _library: Library,
}

impl Mpv {
    fn new() -> Result<Self> {
        #[cfg(windows)]
        let file = std::env::current_exe()?.with_file_name("libmpv-2.dll");
        #[cfg(not(windows))]
        let file = "libmpv.so.2";
        // SAFETY: all symbols use the libmpv v2 C client ABI. The library outlives
        // the pointers and handle, which never cross a thread boundary.
        unsafe {
            let lib = Library::new(file).context(
                "Install libmpv2 on Linux or extract the Windows player ZIP beside the app",
            )?;
            let create = *lib.get::<unsafe extern "C" fn() -> Handle>(b"mpv_create")?;
            let init = *lib.get::<unsafe extern "C" fn(Handle) -> c_int>(b"mpv_initialize")?;
            let mut player = Self {
                set: *lib.get(b"mpv_set_option_string")?,
                command: *lib.get(b"mpv_command")?,
                wait: *lib.get(b"mpv_wait_event")?,
                get: *lib.get(b"mpv_get_property_string")?,
                free: *lib.get(b"mpv_free")?,
                destroy: *lib.get(b"mpv_terminate_destroy")?,
                handle: std::ptr::null_mut(),
                _library: lib,
            };
            player.handle = create();
            ensure!(!player.handle.is_null(), "Could not create player");
            for (key, val) in [
                ("config", "no"),
                ("load-scripts", "no"),
                ("ytdl", "no"),
                ("osc", "yes"),
                ("input-default-bindings", "yes"),
                ("input-vo-keyboard", "yes"),
                ("idle", "yes"),
                ("force-window", "immediate"),
                ("network-timeout", "5"),
                ("cache-pause-wait", "0.5"),
                ("cache-secs", "8"),
                ("demuxer-max-bytes", "24MiB"),
                ("demuxer-max-back-bytes", "4MiB"),
                ("hwdec", "auto-safe"),
                ("window-scale", "0.75"),
                ("autofit-larger", "95%x95%"),
                ("keepaspect", "yes"),
                ("keep-open", "no"),
                ("tls-verify", "yes"),
                ("title", "IPTV Aggregator • Live"),
            ] {
                player.option(key, val)?;
            }
            ensure!(
                init(player.handle) >= 0,
                "Could not initialize video output"
            );
            for (key, command) in [
                (
                    "p",
                    "cycle ontop; cycle border; cycle-values window-scale 0.3 0.75",
                ),
                ("a", "script-message iptv-audio"),
                ("s", "cycle sub"),
                ("z", "script-message iptv-fit"),
                ("ENTER", "cycle fullscreen"),
                ("ESC", "quit"),
                ("NEXT", "stop"),
            ] {
                let _ = player.cmd(&["keybind", key, command]);
            }
            Ok(player)
        }
    }

    fn option(&self, name: &str, value: &str) -> Result<()> {
        let (k, v) = (CString::new(name)?, CString::new(value)?);
        // SAFETY: mpv copies option strings before returning.
        ensure!(
            unsafe { (self.set)(self.handle, k.as_ptr(), v.as_ptr()) } >= 0,
            "Player rejected {name}"
        );
        Ok(())
    }

    fn cmd(&self, args: &[&str]) -> Result<()> {
        let args = args
            .iter()
            .map(|s| CString::new(*s))
            .collect::<Result<Vec<_>, _>>()?;
        let mut pointers: Vec<_> = args.iter().map(|s| s.as_ptr()).collect();
        pointers.push(std::ptr::null());
        // SAFETY: null-terminated vector, valid for this synchronous call.
        ensure!(
            unsafe { (self.command)(self.handle, pointers.as_ptr()) } >= 0,
            "Player command failed"
        );
        Ok(())
    }

    fn property(&self, name: &CStr) -> Option<String> {
        // SAFETY: non-null returned strings are allocated by mpv and freed once.
        unsafe {
            let p = (self.get)(self.handle, name.as_ptr());
            if p.is_null() {
                return None;
            }
            let s = CStr::from_ptr(p).to_string_lossy().into_owned();
            (self.free)(p.cast());
            Some(s)
        }
    }

    fn load(&self, stream: &Stream, low: bool, program: Option<&audio::Program>) -> Result<()> {
        self.option("hls-bitrate", if low { "min" } else { "max" })?;
        self.option(
            "user-agent",
            stream
                .headers
                .get("User-Agent")
                .map_or("Mozilla/5.0", String::as_str),
        )?;
        self.option(
            "referrer",
            stream.headers.get("Referer").map_or("", String::as_str),
        )?;
        let fields = stream
            .headers
            .iter()
            .filter(|(k, _)| matches!(k.as_str(), "Origin" | "Cookie"))
            .map(|(k, v)| format!("{k}: {}", v.replace(',', "\\,")))
            .collect::<Vec<_>>()
            .join(",");
        self.option("http-header-fields", &fields)?;
        // Use libmpv's memory stream for a paired HLS manifest. Restrict
        // nested resources to HTTPS and restore normal probing on failover.
        let split = program.is_some();
        self.option("demuxer-lavf-hacks", if split { "no" } else { "yes" })?;
        self.option("demuxer-lavf-format", if split { "hls" } else { "" })?;
        self.option(
            "demuxer-lavf-o",
            if split {
                "protocol_whitelist=[https,tls,tcp],http_multiple=0"
            } else {
                ""
            },
        )?;
        let manifest = program.map(audio::Program::manifest);
        self.cmd(&[
            "loadfile",
            manifest.as_deref().unwrap_or(&stream.url),
            "replace",
        ])
    }

    fn fit(&self, mode: Fit, previous: &mut Option<bool>) -> Result<()> {
        let number = |key: &CStr| {
            self.property(key)
                .and_then(|s| s.parse::<f64>().ok())
                .unwrap_or_default()
        };
        let image = number(c"dwidth") / number(c"dheight");
        let window = number(c"osd-width") / number(c"osd-height");
        let crop = mode.crop(image, window);
        if *previous != Some(crop) {
            self.cmd(&["set", "panscan", if crop { "1" } else { "0" }])?;
            *previous = Some(crop);
        }
        Ok(())
    }
}

impl Drop for Mpv {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            // SAFETY: the sole owner destroys the handle before unloading libmpv.
            unsafe { (self.destroy)(self.handle) }
        }
    }
}

#[derive(Default, Clone)]
pub(super) struct Player(Arc<AtomicUsize>);

impl Player {
    #[cfg(test)]
    pub(super) fn cancel(&self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }

    pub(super) fn run(
        &self,
        name: &str,
        streams: &[Stream],
        low: bool,
        codes: &[String],
        picture: &str,
        mut notify: impl FnMut(usize, &str, &str),
    ) -> Result<()> {
        let session = self.0.fetch_add(1, Ordering::SeqCst) + 1;
        let mpv = Mpv::new()?;
        let mut fit = match picture {
            "Fit" => Fit::Contain,
            "Fill" => Fit::Fill,
            _ => Fit::Smart,
        };
        let mut switched = None;
        if !codes.is_empty() {
            mpv.option("alang", &codes.join(","))?;
        }
        for reduced in [low, true].into_iter().take(if low { 1 } else { 2 }) {
            for (index, stream) in streams.iter().enumerate() {
                if self.0.load(Ordering::Relaxed) != session {
                    return Ok(());
                }
                if reduced && stream.prefer_low && !low {
                    continue;
                }
                let reduced = reduced || stream.prefer_low;
                let preferred = switched.as_deref().unwrap_or(codes);
                let mut program = audio::Program::open(stream, reduced, preferred);
                // After an explicit track change, skip mirrors without that
                // language and retry the matching program at a lower bitrate.
                if switched.is_some() && program.is_none() {
                    continue;
                }
                let mode = if reduced { " · Low bandwidth" } else { "" };
                let message = format!("{name} · Stream {}/{}{mode}", index + 1, streams.len());
                notify(index, "opening", &message);
                mpv.cmd(&["show-text", &message, "1800"])?;
                mpv.load(stream, reduced, program.as_ref())?;
                let mut changed = Instant::now();
                let mut poll = Instant::now();
                let mut position = None;
                let mut started = false;
                let mut ready = false;
                let mut playing = false;
                let mut skipped = false;
                let mut cropped = None;
                loop {
                    if self.0.load(Ordering::Relaxed) != session {
                        return Ok(());
                    }
                    // SAFETY: the event (and END_FILE data) lives until the next wait.
                    // The first field in mpv_event_end_file is the C enum reason.
                    let event = unsafe { &*(mpv.wait)(mpv.handle, 0.2) };
                    match event.id {
                        1 => return Ok(()),  // SHUTDOWN
                        6 => started = true, // START_FILE
                        7 if started && !event.data.is_null() => {
                            match unsafe { *event.data.cast::<c_int>() } {
                                2 => {
                                    skipped = true;
                                    break;
                                } // user requested Next
                                3 => return Ok(()), // user quit
                                5 => continue,      // redirect
                                _ => break,         // EOF or load error
                            }
                        }
                        16 if !event.data.is_null() => {
                            // MPV_EVENT_CLIENT_MESSAGE (mpv_event_client_message).
                            #[repr(C)]
                            struct Message {
                                count: c_int,
                                args: *const *const c_char,
                            }
                            // SAFETY: event.data and its count string pointers are
                            // owned by mpv until the next mpv_wait_event call.
                            let msg = unsafe { &*event.data.cast::<Message>() };
                            if msg.count != 1 {
                                continue;
                            }
                            match unsafe { CStr::from_ptr(*msg.args) }.to_bytes() {
                                b"iptv-fit" => {
                                    let (next, label) = fit.next();
                                    fit = next;
                                    mpv.fit(fit, &mut cropped)?;
                                    mpv.cmd(&["show-text", label, "1400"])?;
                                }
                                b"iptv-audio" if started => {
                                    if let Some(active) = program.as_mut() {
                                        active.next();
                                        let track = active.track();
                                        switched =
                                            Some(vec![track.language.clone(), track.name.clone()]);
                                        let label =
                                            format!("Audio: {} ({})", track.name, track.language);
                                        mpv.cmd(&["show-text", &label, "2400"])?;
                                        mpv.option("alang", active.language())?;
                                        mpv.cmd(&["loadfile", &active.manifest(), "replace"])?;
                                        // Ignore END_FILE from the previous language until
                                        // START_FILE arrives for this one.
                                        (started, ready, playing) = (false, false, false);
                                        position = None;
                                        changed = Instant::now();
                                    } else {
                                        mpv.cmd(&["cycle", "audio"])?;
                                    }
                                }
                                _ => {}
                            }
                        }
                        21 if started => {
                            ready = true;
                        }
                        _ => {}
                    }
                    if poll.elapsed() >= Duration::from_millis(350) {
                        poll = Instant::now();
                        if ready {
                            mpv.fit(fit, &mut cropped)?;
                        }
                        let next = mpv.property(c"time-pos");
                        // PLAYBACK_RESTART and a running clock can also mean
                        // audio-only playback after the video decoder failed.
                        if ready
                            && !playing
                            && next.is_some()
                            && (program.is_none()
                                || mpv.property(c"audio-params/samplerate").is_some())
                            && (stream.height == 0
                                || mpv
                                    .property(c"video-params/w")
                                    .is_some_and(|width| width.parse::<u32>().is_ok_and(|w| w > 0)))
                        {
                            playing = true;
                            notify(index, "playing", "");
                        }
                        if (playing && next != position)
                            || mpv.property(c"pause").as_deref() == Some("yes")
                        {
                            changed = poll;
                            position = next;
                        }
                        // A paused player is intentional. A frozen clock while
                        // playing has a much smaller budget with a spare route.
                        let budget = if !playing && program.is_some() {
                            16
                        } else if streams.len() == 1 {
                            10
                        } else if playing {
                            3
                        } else {
                            6
                        };
                        if changed.elapsed() > Duration::from_secs(budget) {
                            break;
                        }
                    }
                }
                if !skipped {
                    notify(index, "failed", "");
                }
            }
        }
        bail!("No working stream for {name} on this network")
    }
}

#[test]
fn smart_fit_preserves_large_aspect_differences() {
    assert!(Fit::Smart.crop(16.0 / 9.0, 1.85));
    assert!(!Fit::Smart.crop(4.0 / 3.0, 16.0 / 9.0));
    assert!(!Fit::Smart.crop(16.0 / 9.0, 20.0 / 9.0));
    assert!(!Fit::Smart.crop(0., 0.));
    assert!(!Fit::Contain.crop(1.8, 1.81));
    assert!(Fit::Fill.crop(1.33, 1.8));
}

#[test]
#[ignore = "requires libmpv, a display, IPTV_TEST_SPLIT_HLS and IPTV_TEST_LANGUAGE"]
fn mpv_plays_two_languages_from_one_group() -> Result<()> {
    let url = std::env::var("IPTV_TEST_SPLIT_HLS")?;
    let code = std::env::var("IPTV_TEST_LANGUAGE")?;
    let stream: Stream = serde_json::from_value(serde_json::json!({
        "url":url, "audio":[code,"other"], "height":720, "score":100,
        "checks":1, "successes":1, "latency":0
    }))?;
    let mut program = audio::Program::open(&stream, true, std::slice::from_ref(&code))
        .context("No matching split audio group")?;
    let player = Mpv::new()?;
    player.option("mute", "yes")?;
    for _ in 0..2 {
        let expected = program.language();
        player.option("alang", expected)?;
        let start = Instant::now();
        player.load(&stream, true, Some(&program))?;
        loop {
            ensure!(
                start.elapsed() < Duration::from_secs(16),
                "No playback for {expected}"
            );
            // SAFETY: Read only the event ID before calling wait again.
            if unsafe { (*(player.wait)(player.handle, 0.2)).id } == 21 {
                break;
            }
        }
        let lang = player.property(c"current-tracks/audio/lang");
        assert_eq!(lang.as_deref(), Some(expected));
        assert!(player.property(c"audio-params/samplerate").is_some());
        assert!(player.property(c"video-params/w").is_some());
        println!("Decoded {expected} with video in {:?}", start.elapsed());
        program.next();
    }
    Ok(())
}

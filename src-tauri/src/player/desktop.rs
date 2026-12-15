//! Load the stable libmpv client ABI only when the user starts watching.
//! One worker owns the handle and consumes its events until the window closes.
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
                ("network-timeout", "6"),
                ("cache-secs", "8"),
                ("demuxer-max-bytes", "24MiB"),
                ("demuxer-max-back-bytes", "4MiB"),
                ("hwdec", "auto-safe"),
                ("window-scale", "0.75"),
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
                ("a", "cycle audio"),
                ("s", "cycle sub"),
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

    fn load(&self, stream: &Stream, low: bool) -> Result<()> {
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
        self.cmd(&["loadfile", &stream.url, "replace"])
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
    pub(super) fn run(
        &self,
        name: &str,
        streams: &[Stream],
        low: bool,
        notify: impl Fn(String),
    ) -> Result<()> {
        let session = self.0.fetch_add(1, Ordering::SeqCst) + 1;
        let mpv = Mpv::new()?;
        for reduced in [low, true].into_iter().take(if low { 1 } else { 2 }) {
            for (index, stream) in streams.iter().enumerate() {
                if self.0.load(Ordering::Relaxed) != session {
                    return Ok(());
                }
                let mode = if reduced { " · Low bandwidth" } else { "" };
                let message = format!("{name} · Stream {}/{}{mode}", index + 1, streams.len());
                notify(message.clone());
                mpv.cmd(&["show-text", &message, "3000"])?;
                mpv.load(stream, reduced)?;
                let mut changed = Instant::now();
                let mut poll = Instant::now();
                let mut position = None;
                let mut started = false;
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
                                3 => return Ok(()), // user quit
                                5 => continue,      // redirect
                                _ => break,         // EOF or load error
                            }
                        }
                        21 => changed = Instant::now(), // PLAYBACK_RESTART
                        _ => {}
                    }
                    if poll.elapsed() >= Duration::from_millis(600) {
                        poll = Instant::now();
                        let next = mpv.property(c"time-pos");
                        if next != position || mpv.property(c"pause").as_deref() == Some("yes") {
                            changed = poll;
                            position = next;
                        }
                        if changed.elapsed() > Duration::from_secs(12) {
                            break;
                        }
                    }
                }
            }
        }
        bail!("No working stream for {name} on this network")
    }
}

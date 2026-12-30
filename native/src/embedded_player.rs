//! In-process embedded libmpv player rendered into a native Win32 child HWND (`wid`).
//!
//! Using a native child window keeps zero-copy D3D11VA hardware decoding (~2–4% CPU at 1080p60)
//! and works identically whether Xlite Player's own UI uses DirectX 12 (`wgpu`) or OpenGL (`glow`).

use crate::{store::Settings, tools, youtube};
use std::{
    ffi::{c_char, c_double, c_int, c_void, CStr, CString},
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Clone, Debug, Default)]
pub struct PlaybackState {
    pub active: bool,
    pub loading: bool,
    pub paused: bool,
    pub muted: bool,
    pub time_pos: f64,
    pub duration: f64,
    pub cached_time: f64,
    pub volume: f64,
    pub speed: f64,
    pub is_live: bool,
    pub audio_only: bool,
    pub error: Option<String>,
    pub ended: bool,
    /// Extra raw technical detail for errors (shown in a smaller/collapsible area).
    pub error_detail: Option<String>,
    /// YouTube's sign-in/"not a bot" refusal after all attempts.
    pub bot_check: bool,
    /// True while the automatic default-method retry is starting/running.
    pub retrying: bool,
    /// YouTube resolution attempt: 1 = fast client, 2 = default fallback, 0 = not YouTube.
    pub attempt: u8,
}

#[cfg(windows)]
mod win {
    use super::*;
    use libloading::Library;
    use std::ptr;

    // Exact ABI constants verified against mpv/client.h.
    const MPV_FORMAT_FLAG: c_int = 3;
    const MPV_FORMAT_INT64: c_int = 4;
    const MPV_FORMAT_DOUBLE: c_int = 5;

    const MPV_EVENT_NONE: c_int = 0;
    const MPV_EVENT_SHUTDOWN: c_int = 1;
    const MPV_EVENT_LOG_MESSAGE: c_int = 2;
    const MPV_EVENT_START_FILE: c_int = 6;
    const MPV_EVENT_END_FILE: c_int = 7;
    const MPV_EVENT_FILE_LOADED: c_int = 8;
    const MPV_EVENT_PROPERTY_CHANGE: c_int = 22;

    const MPV_END_FILE_REASON_EOF: c_int = 0;
    const MPV_END_FILE_REASON_ERROR: c_int = 4;

    const OBS_TIME_POS: u64 = 1;
    const OBS_DURATION: u64 = 2;
    const OBS_PAUSE: u64 = 3;
    const OBS_VOLUME: u64 = 4;
    const OBS_MUTE: u64 = 5;
    const OBS_SPEED: u64 = 6;
    const OBS_DEMUX_CACHE: u64 = 7;

    #[repr(C)]
    struct MpvEvent {
        event_id: c_int,
        error: c_int,
        reply_userdata: u64,
        data: *mut c_void,
    }

    #[repr(C)]
    struct MpvEventProperty {
        name: *const c_char,
        format: c_int,
        data: *mut c_void,
    }

    #[repr(C)]
    struct MpvEventLogMessage {
        prefix: *const c_char,
        level: *const c_char,
        text: *const c_char,
        log_level: c_int,
    }

    #[repr(C)]
    struct MpvEventEndFile {
        reason: c_int,
        error: c_int,
        playlist_entry_id: i64,
        playlist_insert_id: i64,
        playlist_insert_num_entries: c_int,
    }

    type FnCreate = unsafe extern "C" fn() -> *mut c_void;
    type FnInitialize = unsafe extern "C" fn(*mut c_void) -> c_int;
    type FnTerminateDestroy = unsafe extern "C" fn(*mut c_void);
    type FnSetOptionString = unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> c_int;
    type FnSetPropertyString = unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> c_int;
    type FnSetProperty = unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut c_void) -> c_int;
    type FnObserveProperty = unsafe extern "C" fn(*mut c_void, u64, *const c_char, c_int) -> c_int;
    type FnCommand = unsafe extern "C" fn(*mut c_void, *const *const c_char) -> c_int;
    type FnWaitEvent = unsafe extern "C" fn(*mut c_void, c_double) -> *mut MpvEvent;
    type FnErrorString = unsafe extern "C" fn(c_int) -> *const c_char;
    type FnRequestLogMessages = unsafe extern "C" fn(*mut c_void, *const c_char) -> c_int;

    struct MpvApi {
        _lib: Arc<Library>,
        create: FnCreate,
        initialize: FnInitialize,
        terminate_destroy: FnTerminateDestroy,
        set_option_string: FnSetOptionString,
        set_property_string: FnSetPropertyString,
        set_property: FnSetProperty,
        observe_property: FnObserveProperty,
        command: FnCommand,
        wait_event: FnWaitEvent,
        error_string: FnErrorString,
        request_log_messages: FnRequestLogMessages,
    }

    impl MpvApi {
        fn load(path: &Path) -> Result<Self, String> {
            unsafe {
                let lib = Arc::new(
                    Library::new(path)
                        .map_err(|e| format!("Failed to load {}: {e}", path.display()))?,
                );
                macro_rules! sym {
                    ($name:literal, $ty:ty) => {
                        *lib.get::<$ty>($name)
                            .map_err(|e| format!("Missing libmpv symbol: {e}"))?
                    };
                }
                Ok(Self {
                    create: sym!(b"mpv_create\0", FnCreate),
                    initialize: sym!(b"mpv_initialize\0", FnInitialize),
                    terminate_destroy: sym!(b"mpv_terminate_destroy\0", FnTerminateDestroy),
                    set_option_string: sym!(b"mpv_set_option_string\0", FnSetOptionString),
                    set_property_string: sym!(b"mpv_set_property_string\0", FnSetPropertyString),
                    set_property: sym!(b"mpv_set_property\0", FnSetProperty),
                    observe_property: sym!(b"mpv_observe_property\0", FnObserveProperty),
                    command: sym!(b"mpv_command\0", FnCommand),
                    wait_event: sym!(b"mpv_wait_event\0", FnWaitEvent),
                    error_string: sym!(b"mpv_error_string\0", FnErrorString),
                    request_log_messages: sym!(b"mpv_request_log_messages\0", FnRequestLogMessages),
                    _lib: lib,
                })
            }
        }
    }

    fn format_ytdl_opt(bin: &Path) -> String {
        // Use forward slashes and mpv %len% quoting when path contains commas/spaces/semicolons
        // so ytdl_hook always parses bundled paths cleanly (e.g. "C:/Users/.../tools/yt-dlp.exe").
        let p = bin.to_string_lossy().replace('\\', "/");
        if p.contains([',', ' ', ';', '=']) {
            format!("ytdl_hook-ytdl_path=%{}%{p}", p.len())
        } else {
            format!("ytdl_hook-ytdl_path={p}")
        }
    }

    // Minimal Win32 FFI for creating, moving, showing, hiding, and destroying the child HWND.
    const WS_CHILD: u32 = 0x4000_0000;
    const WS_VISIBLE: u32 = 0x1000_0000;
    const WS_CLIPSIBLINGS: u32 = 0x0400_0000;
    const WS_CLIPCHILDREN: u32 = 0x0200_0000;
    const SW_HIDE: i32 = 0;
    const SW_SHOWNA: i32 = 8;

    #[link(name = "user32")]
    extern "system" {
        fn CreateWindowExW(
            ex_style: u32,
            class_name: *const u16,
            window_name: *const u16,
            style: u32,
            x: i32,
            y: i32,
            w: i32,
            h: i32,
            parent: *mut c_void,
            menu: *mut c_void,
            instance: *mut c_void,
            param: *mut c_void,
        ) -> *mut c_void;
        fn DestroyWindow(hwnd: *mut c_void) -> i32;
        fn MoveWindow(hwnd: *mut c_void, x: i32, y: i32, w: i32, h: i32, repaint: i32) -> i32;
        fn ShowWindow(hwnd: *mut c_void, cmd: i32) -> i32;
        fn EnableWindow(hwnd: *mut c_void, enable: i32) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn SetEnvironmentVariableW(name: *const u16, value: *const u16) -> i32;
    }

    fn wide_z(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn find_libmpv() -> Option<PathBuf> {
        let mut candidates = Vec::new();
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                // Embedded release puts libmpv-2.dll directly beside Xlite Player.exe.
                candidates.push(dir.join("libmpv-2.dll"));
                candidates.push(dir.join("tools").join("libmpv-2.dll"));
            }
        }
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            let local = PathBuf::from(local);
            candidates.push(
                local
                    .join("dev.ytlite.desktop")
                    .join("bin")
                    .join("libmpv-2.dll"),
            );
            candidates.push(
                local
                    .join("Programs")
                    .join("MPV Player")
                    .join("libmpv-2.dll"),
            );
        }
        if let Some(pf) = std::env::var_os("ProgramFiles") {
            candidates.push(PathBuf::from(pf).join("MPV Player").join("libmpv-2.dll"));
        }
        candidates.push(PathBuf::from(r"C:\Program Files\MPV Player\libmpv-2.dll"));
        candidates.into_iter().find(|p| p.is_file())
    }

    struct VideoLoadRequest {
        video_id: String,
        raw_default: String,
        attempt: u8,
    }

    pub struct EmbeddedPlayer {
        api: MpvApi,
        handle: *mut c_void,
        child_hwnd: *mut c_void,
        visible: bool,
        resume_enabled: bool,
        last_logs: std::collections::VecDeque<String>,
        video_request: Option<VideoLoadRequest>,
        pub state: PlaybackState,
    }

    // Main-thread only; Owned inside YtLiteApp.
    unsafe impl Send for EmbeddedPlayer {}

    impl EmbeddedPlayer {
        pub fn new(parent_hwnd: *mut c_void, settings: &Settings, watch_later_dir: &Path) -> Result<Self, String> {
            let dll_path = find_libmpv().ok_or_else(|| "libmpv-2.dll not found".to_string())?;

            // Ensure child processes spawned by libmpv (yt-dlp -> deno) see bundled tools\ first.
            let path_name = wide_z("PATH");
            let path_val = wide_z(&tools::child_path().to_string_lossy());
            unsafe {
                SetEnvironmentVariableW(path_name.as_ptr(), path_val.as_ptr());
            }

            let api = MpvApi::load(&dll_path)?;

            // Use Win32's built-in "STATIC" class with disabled mouse hit-testing? Keep it enabled
            // so mpv paints cleanly; double-click / keys are handled by Xlite Player's main window too.
            let class = wide_z("STATIC");
            let title = wide_z("xlite-player-video");
            let child_hwnd = unsafe {
                CreateWindowExW(
                    0,
                    class.as_ptr(),
                    title.as_ptr(),
                    WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
                    0,
                    0,
                    1,
                    1,
                    parent_hwnd,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            };
            if child_hwnd.is_null() {
                return Err("Could not create embedded video surface".into());
            }
            unsafe {
                EnableWindow(child_hwnd, 0); // Let parent window receive clicks & keyboard shortcuts.
                ShowWindow(child_hwnd, SW_HIDE);
            }

            let handle = unsafe { (api.create)() };
            if handle.is_null() {
                unsafe { DestroyWindow(child_hwnd) };
                return Err("mpv_create() returned null".into());
            }

            let set_opt = |k: &str, v: &str| {
                if let (Ok(ck), Ok(cv)) = (CString::new(k), CString::new(v)) {
                    unsafe {
                        (api.set_option_string)(handle, ck.as_ptr(), cv.as_ptr());
                    }
                }
            };

            let mut wid = child_hwnd as usize as i64;
            if let Ok(ck) = CString::new("wid") {
                unsafe {
                    (api.set_property)(
                        handle,
                        ck.as_ptr(),
                        MPV_FORMAT_INT64,
                        (&mut wid as *mut i64).cast(),
                    );
                }
            }

            set_opt("vo", "gpu");
            set_opt("hwdec", "auto");
            set_opt("keep-open", "no");
            set_opt("osc", "no");
            set_opt("osd-level", "0");
            set_opt("ytdl", "yes");
            set_opt("input-default-bindings", "no");
            set_opt("input-vo-keyboard", "no");
            set_opt("background-color", "#000000");

            // Point ytdl_hook directly at bundled or configured yt-dlp.exe.
            if let Ok(bin) = tools::resolve("yt-dlp", &settings.ytdlp_path) {
                set_opt("script-opts-append", &format_ytdl_opt(&bin));
            }
            // Keep ytdl_hook script enabled even in libmpv mode.
            set_opt("load-scripts", "yes");
            set_opt("osc", "no");

            if settings.resume_playback {
                let _ = std::fs::create_dir_all(watch_later_dir);
                set_opt("watch-later-directory", &watch_later_dir.to_string_lossy());
            }
            for flag in &settings.extra_mpv_flags {
                if let Some((k, v)) = crate::player::parse_mpv_flag(flag) {
                    set_opt(k, v);
                }
            }

            let rc = unsafe { (api.initialize)(handle) };
            if rc < 0 {
                let err = unsafe { CStr::from_ptr((api.error_string)(rc)).to_string_lossy().into_owned() };
                unsafe {
                    (api.terminate_destroy)(handle);
                    DestroyWindow(child_hwnd);
                }
                return Err(format!("mpv_initialize failed: {err}"));
            }

            if let Ok(lvl) = CString::new("warn") {
                unsafe {
                    (api.request_log_messages)(handle, lvl.as_ptr());
                }
            }

            let observe = |id: u64, name: &str, fmt: c_int| {
                if let Ok(cn) = CString::new(name) {
                    unsafe {
                        (api.observe_property)(handle, id, cn.as_ptr(), fmt);
                    }
                }
            };
            observe(OBS_TIME_POS, "time-pos", MPV_FORMAT_DOUBLE);
            observe(OBS_DURATION, "duration", MPV_FORMAT_DOUBLE);
            observe(OBS_PAUSE, "pause", MPV_FORMAT_FLAG);
            observe(OBS_VOLUME, "volume", MPV_FORMAT_DOUBLE);
            observe(OBS_MUTE, "mute", MPV_FORMAT_FLAG);
            observe(OBS_SPEED, "speed", MPV_FORMAT_DOUBLE);
            observe(OBS_DEMUX_CACHE, "demuxer-cache-time", MPV_FORMAT_DOUBLE);

            Ok(Self {
                api,
                handle,
                child_hwnd,
                visible: false,
                resume_enabled: settings.resume_playback,
                last_logs: std::collections::VecDeque::new(),
                video_request: None,
                state: PlaybackState {
                    volume: 100.0,
                    speed: 1.0,
                    ..Default::default()
                },
            })
        }

        fn set_prop_str(&self, name: &str, value: &str) {
            if let (Ok(cn), Ok(cv)) = (CString::new(name), CString::new(value)) {
                unsafe {
                    (self.api.set_property_string)(self.handle, cn.as_ptr(), cv.as_ptr());
                }
            }
        }

        fn set_prop_flag(&self, name: &str, value: bool) {
            let mut flag: c_int = if value { 1 } else { 0 };
            if let Ok(cn) = CString::new(name) {
                unsafe {
                    (self.api.set_property)(
                        self.handle,
                        cn.as_ptr(),
                        MPV_FORMAT_FLAG,
                        (&mut flag as *mut c_int).cast(),
                    );
                }
            }
        }

        fn set_prop_f64(&self, name: &str, mut value: f64) {
            if let Ok(cn) = CString::new(name) {
                unsafe {
                    (self.api.set_property)(
                        self.handle,
                        cn.as_ptr(),
                        MPV_FORMAT_DOUBLE,
                        (&mut value as *mut f64).cast(),
                    );
                }
            }
        }

        fn command(&self, args: &[&str]) {
            let cargs: Vec<CString> = args
                .iter()
                .filter_map(|s| CString::new(*s).ok())
                .collect();
            let mut ptrs: Vec<*const c_char> = cargs.iter().map(|s| s.as_ptr()).collect();
            ptrs.push(ptr::null());
            unsafe {
                (self.api.command)(self.handle, ptrs.as_ptr());
            }
        }

        fn save_watch_later(&self) {
            if self.state.active && !self.state.is_live && self.resume_enabled {
                self.command(&["write-watch-later-config"]);
            }
        }

        pub fn load_video(&mut self, settings: &Settings, video_id: &str, audio_only: bool, is_live: bool) {
            self.save_watch_later();
            self.video_request = None;
            self.resume_enabled = settings.resume_playback;
            let format = crate::player::ytdlp_format(&settings.max_res, audio_only);
            self.set_prop_str("ytdl", "yes");
            self.set_prop_str("ytdl-format", &format);
            self.set_prop_str("vid", if audio_only { "no" } else { "auto" });

            if let Some((max_mb, back_mb)) = crate::player::cache_limits_mb(settings.cache_mb) {
                self.set_prop_str("demuxer-max-bytes", &format!("{max_mb}MiB"));
                self.set_prop_str("demuxer-max-back-bytes", &format!("{back_mb}MiB"));
            } else {
                self.set_prop_str("demuxer-max-bytes", "150MiB");
                self.set_prop_str("demuxer-max-back-bytes", "50MiB");
            }

            if is_live {
                self.set_prop_flag("save-position-on-quit", false);
                self.set_prop_flag("resume-playback", false);
                self.set_prop_str("demuxer-seekable-cache", "yes");
            } else {
                self.set_prop_flag("save-position-on-quit", settings.resume_playback);
                self.set_prop_flag("resume-playback", settings.resume_playback);
                // Twitch loads set this property; restore mpv's default for on-demand YouTube videos.
                self.set_prop_str("demuxer-seekable-cache", "auto");
            }

            // Refresh PATH so ytdl_hook -> yt-dlp -> deno always see bundled tools\ first.
            let path_name = wide_z("PATH");
            let path_val = wide_z(&tools::child_path().to_string_lossy());
            unsafe {
                SetEnvironmentVariableW(path_name.as_ptr(), path_val.as_ptr());
            }

            // Fail clearly if yt-dlp is missing (e.g. quarantined by Windows Defender).
            match tools::resolve("yt-dlp", &settings.ytdlp_path) {
                Ok(bin) => self.set_prop_str("script-opts", &format_ytdl_opt(&bin)),
                Err(e) => {
                    self.state.active = false;
                    self.state.loading = false;
                    self.state.retrying = false;
                    self.state.attempt = 0;
                    self.state.bot_check = false;
                    self.state.error_detail = None;
                    self.state.error = Some(format!(
                        "{e}. Run the Xlite Player installer again to repair the tools."
                    ));
                    return;
                }
            }

            // First try the faster visionOS client; fall back once to yt-dlp's default
            // client if that fails. Both keep force-IPv4 and configured YouTube cookies.
            let raw_default =
                crate::player::ytdl_raw_options_for_attempt(settings, false).join(",");
            let raw_fast = crate::player::ytdl_raw_options_for_attempt(settings, true).join(",");
            self.set_prop_str("ytdl-raw-options", &raw_fast);

            self.last_logs.clear();
            self.set_prop_flag("pause", false);
            let url = youtube::watch_url(video_id);
            self.state.active = true;
            self.state.loading = true;
            self.state.paused = false;
            self.state.time_pos = 0.0;
            self.state.duration = 0.0;
            self.state.cached_time = 0.0;
            self.state.is_live = is_live;
            self.state.audio_only = audio_only;
            self.state.error = None;
            self.state.error_detail = None;
            self.state.bot_check = false;
            self.state.retrying = false;
            self.state.attempt = 1;
            self.state.ended = false;
            self.video_request = Some(VideoLoadRequest {
                video_id: video_id.to_string(),
                raw_default,
                attempt: 1,
            });
            self.command(&["loadfile", &url, "replace"]);
        }

        /// Play a direct HLS URL (Twitch live stream or its local ad-filter proxy).
        /// This path never invokes yt-dlp and has live-stream semantics.
        pub fn load_stream(&mut self, settings: &Settings, url: &str, audio_only: bool) {
            self.save_watch_later();
            self.video_request = None;
            self.resume_enabled = false;

            // Reset per-load properties that the YouTube path may have set.
            self.set_prop_str("ytdl", "no");
            self.set_prop_str("ytdl-format", "");
            self.set_prop_str("ytdl-raw-options", "");
            self.set_prop_str("vid", if audio_only { "no" } else { "auto" });

            if let Some((max_mb, back_mb)) = crate::player::cache_limits_mb(settings.cache_mb) {
                self.set_prop_str("demuxer-max-bytes", &format!("{max_mb}MiB"));
                self.set_prop_str("demuxer-max-back-bytes", &format!("{back_mb}MiB"));
            } else {
                self.set_prop_str("demuxer-max-bytes", "150MiB");
                self.set_prop_str("demuxer-max-back-bytes", "50MiB");
            }

            self.set_prop_flag("save-position-on-quit", false);
            self.set_prop_flag("resume-playback", false);
            self.set_prop_str("demuxer-seekable-cache", "yes");

            self.last_logs.clear();
            self.set_prop_flag("pause", false);
            self.state.active = true;
            self.state.loading = true;
            self.state.paused = false;
            self.state.time_pos = 0.0;
            self.state.duration = 0.0;
            self.state.cached_time = 0.0;
            self.state.is_live = true;
            self.state.audio_only = audio_only;
            self.state.error = None;
            self.state.error_detail = None;
            self.state.bot_check = false;
            self.state.retrying = false;
            self.state.attempt = 0;
            self.state.ended = false;
            self.command(&["loadfile", url, "replace"]);
        }

        /// Play a finite direct media URL (Twitch VOD/clip HLS or MP4) with normal seek semantics.
        pub fn load_media(&mut self, settings: &Settings, url: &str, audio_only: bool) {
            self.save_watch_later();
            self.video_request = None;
            self.resume_enabled = false;

            self.set_prop_str("ytdl", "no");
            self.set_prop_str("ytdl-format", "");
            self.set_prop_str("ytdl-raw-options", "");
            self.set_prop_str("vid", if audio_only { "no" } else { "auto" });

            if let Some((max_mb, back_mb)) = crate::player::cache_limits_mb(settings.cache_mb) {
                self.set_prop_str("demuxer-max-bytes", &format!("{max_mb}MiB"));
                self.set_prop_str("demuxer-max-back-bytes", &format!("{back_mb}MiB"));
            } else {
                self.set_prop_str("demuxer-max-bytes", "150MiB");
                self.set_prop_str("demuxer-max-back-bytes", "50MiB");
            }

            self.set_prop_flag("save-position-on-quit", false);
            self.set_prop_flag("resume-playback", false);
            self.set_prop_str("demuxer-seekable-cache", "auto");

            self.last_logs.clear();
            self.set_prop_flag("pause", false);
            self.state.active = true;
            self.state.loading = true;
            self.state.paused = false;
            self.state.time_pos = 0.0;
            self.state.duration = 0.0;
            self.state.cached_time = 0.0;
            self.state.is_live = false;
            self.state.audio_only = audio_only;
            self.state.error = None;
            self.state.error_detail = None;
            self.state.bot_check = false;
            self.state.retrying = false;
            self.state.attempt = 0;
            self.state.ended = false;
            self.command(&["loadfile", url, "replace"]);
        }

        pub fn stop(&mut self) {
            self.save_watch_later();
            self.video_request = None;
            self.command(&["stop"]);
            self.state.active = false;
            self.state.loading = false;
            self.state.ended = false;
            self.state.retrying = false;
            self.set_visible(false);
        }

        pub fn toggle_pause(&self) {
            self.set_prop_flag("pause", !self.state.paused);
        }

        pub fn seek_relative(&self, secs: f64) {
            if !self.state.is_live {
                self.command(&["seek", &format!("{secs:.1}"), "relative"]);
            }
        }

        pub fn seek_absolute(&self, secs: f64) {
            if !self.state.is_live {
                self.command(&["seek", &format!("{secs:.1}"), "absolute"]);
            }
        }

        pub fn set_volume(&self, vol: f64) {
            self.set_prop_f64("volume", vol.clamp(0.0, 150.0));
        }

        pub fn toggle_mute(&self) {
            self.set_prop_flag("mute", !self.state.muted);
        }

        pub fn set_speed(&self, speed: f64) {
            self.set_prop_f64("speed", speed.clamp(0.25, 4.0));
        }

        pub fn set_rect(&mut self, x: i32, y: i32, w: i32, h: i32) {
            if w < 10 || h < 10 {
                self.set_visible(false);
                return;
            }
            unsafe {
                MoveWindow(self.child_hwnd, x, y, w, h, 1);
            }
            self.set_visible(true);
        }

        pub fn set_visible(&mut self, show: bool) {
            if self.visible != show {
                unsafe {
                    ShowWindow(self.child_hwnd, if show { SW_SHOWNA } else { SW_HIDE });
                }
                self.visible = show;
            }
        }

        pub fn poll_events(&mut self) {
            loop {
                let ev_ptr = unsafe { (self.api.wait_event)(self.handle, 0.0) };
                if ev_ptr.is_null() {
                    break;
                }
                let ev = unsafe { &*ev_ptr };
                match ev.event_id {
                    MPV_EVENT_NONE => break,
                    MPV_EVENT_SHUTDOWN => {
                        self.state.active = false;
                        break;
                    }
                    MPV_EVENT_LOG_MESSAGE => {
                        if !ev.data.is_null() {
                            let lm = unsafe { &*(ev.data as *const MpvEventLogMessage) };
                            if !lm.prefix.is_null() && !lm.text.is_null() {
                                let prefix = unsafe { CStr::from_ptr(lm.prefix).to_string_lossy() };
                                let text = unsafe { CStr::from_ptr(lm.text).to_string_lossy() };
                                let line = format!("[{prefix}] {}", text.trim());
                                if !line.trim().is_empty() {
                                    self.last_logs.push_back(line);
                                    while self.last_logs.len() > 8 {
                                        self.last_logs.pop_front();
                                    }
                                }
                            }
                        }
                    }
                    MPV_EVENT_START_FILE => {
                        self.state.loading = true;
                        self.state.error = None;
                        self.state.error_detail = None;
                        self.state.ended = false;
                    }
                    MPV_EVENT_FILE_LOADED => {
                        self.state.loading = false;
                        self.state.retrying = false;
                        self.video_request = None;
                    }
                    MPV_EVENT_END_FILE => {
                        self.state.loading = false;
                        if !ev.data.is_null() {
                            let end = unsafe { &*(ev.data as *const MpvEventEndFile) };
                            if end.reason == MPV_END_FILE_REASON_ERROR {
                                let base = unsafe {
                                    CStr::from_ptr((self.api.error_string)(end.error))
                                        .to_string_lossy()
                                        .into_owned()
                                };
                                let logs: Vec<String> =
                                    self.last_logs.iter().cloned().collect();
                                let joined = logs.join("\n");
                                let raw_detail = if joined.is_empty() {
                                    base.clone()
                                } else {
                                    format!("{base}\n{joined}")
                                };
                                let should_retry = self.video_request.as_ref().is_some_and(|r| {
                                    crate::player::should_retry_with_default(r.attempt, true)
                                });
                                if should_retry {
                                    if let Some(req) = self.video_request.as_mut() {
                                        req.attempt = 2;
                                        let default_raw = req.raw_default.clone();
                                        let url = youtube::watch_url(&req.video_id);
                                        self.set_prop_str("ytdl-raw-options", &default_raw);
                                        self.last_logs.clear();
                                        self.state.error = None;
                                        self.state.error_detail = None;
                                        self.state.bot_check = false;
                                        self.state.retrying = true;
                                        self.state.attempt = 2;
                                        self.state.loading = true;
                                        self.state.ended = false;
                                        self.state.paused = false;
                                        self.set_prop_flag("pause", false);
                                        self.command(&["loadfile", &url, "replace"]);
                                        continue;
                                    }
                                }
                                self.video_request = None;
                                self.state.retrying = false;
                                let failure =
                                    crate::player::classify_playback_error(&base, &logs);
                                if failure == crate::player::PlaybackFailure::BotCheck {
                                    self.state.bot_check = true;
                                    self.state.error =
                                        Some("YouTube asked for a sign-in check.".into());
                                    self.state.error_detail = Some(raw_detail);
                                } else {
                                    self.state.bot_check = false;
                                    self.state.error = Some(raw_detail);
                                    self.state.error_detail = None;
                                }
                            } else if end.reason == MPV_END_FILE_REASON_EOF {
                                self.state.ended = true;
                                self.state.retrying = false;
                            }
                        }
                    }
                    MPV_EVENT_PROPERTY_CHANGE => {
                        if ev.data.is_null() {
                            continue;
                        }
                        let prop = unsafe { &*(ev.data as *const MpvEventProperty) };
                        if prop.data.is_null() {
                            continue;
                        }
                        match (ev.reply_userdata, prop.format) {
                            (OBS_TIME_POS, MPV_FORMAT_DOUBLE) => {
                                self.state.time_pos = unsafe { *(prop.data as *const f64) };
                            }
                            (OBS_DURATION, MPV_FORMAT_DOUBLE) => {
                                self.state.duration = unsafe { *(prop.data as *const f64) };
                            }
                            (OBS_DEMUX_CACHE, MPV_FORMAT_DOUBLE) => {
                                self.state.cached_time = unsafe { *(prop.data as *const f64) };
                            }
                            (OBS_VOLUME, MPV_FORMAT_DOUBLE) => {
                                self.state.volume = unsafe { *(prop.data as *const f64) };
                            }
                            (OBS_SPEED, MPV_FORMAT_DOUBLE) => {
                                self.state.speed = unsafe { *(prop.data as *const f64) };
                            }
                            (OBS_PAUSE, MPV_FORMAT_FLAG) => {
                                self.state.paused = unsafe { *(prop.data as *const c_int) != 0 };
                            }
                            (OBS_MUTE, MPV_FORMAT_FLAG) => {
                                self.state.muted = unsafe { *(prop.data as *const c_int) != 0 };
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    impl Drop for EmbeddedPlayer {
        fn drop(&mut self) {
            unsafe {
                (self.api.terminate_destroy)(self.handle);
                DestroyWindow(self.child_hwnd);
            }
        }
    }
}

#[cfg(not(windows))]
mod win {
    use super::*;

    pub fn find_libmpv() -> Option<PathBuf> {
        None
    }

    pub struct EmbeddedPlayer {
        pub state: PlaybackState,
    }

    impl EmbeddedPlayer {
        pub fn new(_parent: *mut c_void, _settings: &Settings, _wl: &Path) -> Result<Self, String> {
            Err("Embedded player is currently enabled on Windows.".into())
        }
        pub fn load_video(&mut self, _s: &Settings, _id: &str, _a: bool, _l: bool) {}
        pub fn load_stream(&mut self, _s: &Settings, _url: &str, _a: bool) {}
        pub fn load_media(&mut self, _s: &Settings, _url: &str, _a: bool) {}
        pub fn stop(&mut self) {}
        pub fn toggle_pause(&self) {}
        pub fn seek_relative(&self, _secs: f64) {}
        pub fn seek_absolute(&self, _secs: f64) {}
        pub fn set_volume(&self, _vol: f64) {}
        pub fn toggle_mute(&self) {}
        pub fn set_speed(&self, _speed: f64) {}
        pub fn set_rect(&mut self, _x: i32, _y: i32, _w: i32, _h: i32) {}
        pub fn set_visible(&mut self, _show: bool) {}
        pub fn poll_events(&mut self) {}
    }
}

pub use win::{find_libmpv, EmbeddedPlayer};

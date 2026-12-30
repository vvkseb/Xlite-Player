// Hide the console window on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod csv_io;
mod embedded_player;
mod kick;
mod player;
mod seek_preview;
mod setup;
mod store;
mod theme;
mod tools;
mod twitch;
mod twitch_hls;
mod ui_cards;
mod ui_grid;
mod ui_kick;
mod ui_player;
mod ui_settings;
mod ui_twitch;
mod youtube;

use eframe::egui::{
    self, Align, Align2, Color32, ColorImage, CornerRadius, FontId, Frame, Id, Layout, Margin,
    RichText, Sense, Shape, Stroke, TextureHandle, TextureOptions, Vec2,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs,
    path::PathBuf,
    sync::{mpsc, Arc},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use store::{Data, Settings, Store, Subscription, Video};
use tokio::sync::Semaphore;

const APP_DIR_NAME: &str = "dev.ytlite.desktop";
const PAGE: usize = 48;
const SEARCH_STEP: usize = 24;
const CHANNEL_STEP: usize = 30;
const MAX_THUMBS: usize = 128;

use theme::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Platform {
    YouTube,
    Twitch,
    Kick,
}

#[derive(Clone)]
enum SidebarLiveTarget {
    Twitch(String),
    YouTube { channel_id: String, title: String },
    Kick(kick::KickItem),
}

#[derive(Clone)]
struct SidebarLiveEntry {
    label: String,
    target: SidebarLiveTarget,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NavIcon {
    Menu,
    Search,
    Download,
    Home,
    Shorts,
    Live,
    Follow,
    Video,
    Clip,
    History,
    Bookmark,
    Settings,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum View {
    Home,
    Search,
    Channel,
    Player,
    History,
    Bookmarks,
    Subscriptions,
    Settings,
    Shorts,
    Live,
    TwitchVideos,
    TwitchClips,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum SearchSort {
    Relevance,
    Newest,
    MostViewed,
    Longest,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HomeTab {
    Recommended,
    Subscriptions,
}

impl SearchSort {
    fn label(self) -> &'static str {
        match self {
            Self::Relevance => "Relevance",
            Self::Newest => "Newest",
            Self::MostViewed => "Most viewed",
            Self::Longest => "Longest",
        }
    }
}

struct Health {
    ytdlp: tools::ToolStatus,
    libmpv: tools::ToolStatus,
    deno: tools::ToolStatus,
}

enum Msg {
    Feed { generation: u64, feed: youtube::Feed },
    Recommendations { generation: u64, result: Result<Vec<Video>, String> },
    Related { seq: u64, result: Result<Vec<Video>, String> },
    Search {
        seq: u64,
        limit: usize,
        append: bool,
        continuation: Option<String>,
        result: Result<Vec<Video>, String>,
    },
    Channel {
        seq: u64,
        tab: youtube::ChannelTab,
        result: Result<(String, Vec<Video>), String>,
    },
    Subscribed { result: Result<Subscription, String> },
    Health(Health),
    UpdateCheck { result: Result<(String, String), String> },
    ToolsUpdated { result: Result<String, String> },
    Thumb { id: String, image: Option<ColorImage> },
    TwitchResolved {
        seq: u64,
        audio_only: bool,
        result: Result<twitch::ResolvedStream, String>,
    },
    TwitchStatuses {
        seq: u64,
        result: Result<HashMap<String, twitch::StreamStatus>, String>,
    },
    TwitchRecommended {
        seq: u64,
        result: Result<Vec<twitch::TwitchItem>, String>,
    },
    TwitchFollowedMedia {
        seq: u64,
        kind: twitch::TwitchMediaKind,
        result: Result<Vec<twitch::TwitchItem>, String>,
    },
    TwitchChannelProfile {
        seq: u64,
        login: String,
        result: Result<(twitch::ChannelProfile, Option<twitch::StreamStatus>), String>,
    },
    TwitchChannelList {
        seq: u64,
        login: String,
        kind: twitch::TwitchMediaKind,
        result: Result<Vec<twitch::TwitchItem>, String>,
    },
    TwitchVodResolved {
        seq: u64,
        url: Result<String, String>,
    },
    TwitchClipResolved {
        seq: u64,
        url: Result<String, String>,
    },
    Storyboard {
        generation: u64,
        result: Option<seek_preview::Storyboard>,
    },
    PreviewSheet {
        generation: u64,
        url: String,
        image: Option<ColorImage>,
    },
    KickLive {
        seq: u64,
        result: Result<Vec<kick::KickItem>, String>,
    },
    KickStatuses {
        seq: u64,
        result: Result<HashMap<String, kick::KickItem>, String>,
    },
    KickSearch {
        seq: u64,
        query: String,
        result: Result<Vec<kick::KickItem>, String>,
    },
    KickResolved {
        seq: u64,
        audio_only: bool,
        result: Result<(kick::KickChannel, String), String>,
    },
}

enum PendingAction {
    Play(Video, bool),
    OpenChannel(String, String),
    CopyUrl(String),
    ToggleBookmark(Video),
    Subscribe(String),
    RemoveHistory(String),
    DismissVideo(String, String),
    MuteChannel(String, String),
}

struct ThumbCache {
    textures: HashMap<String, (TextureHandle, u64)>,
    order: VecDeque<String>,
    inflight: HashSet<String>,
    failed: HashSet<String>,
    current_frame: u64,
}

impl ThumbCache {
    fn new() -> Self {
        Self {
            textures: HashMap::new(),
            order: VecDeque::new(),
            inflight: HashSet::new(),
            failed: HashSet::new(),
            current_frame: 0,
        }
    }

    fn begin_frame(&mut self) {
        self.current_frame = self.current_frame.wrapping_add(1);
    }

    fn get(&mut self, id: &str) -> Option<&TextureHandle> {
        let frame = self.current_frame;
        if let Some((handle, last_used)) = self.textures.get_mut(id) {
            *last_used = frame;
            return Some(handle);
        }
        None
    }

    fn insert(&mut self, ctx: &egui::Context, id: String, image: Option<ColorImage>) {
        self.inflight.remove(&id);
        let Some(img) = image else {
            self.failed.insert(id);
            return;
        };
        let handle = ctx.load_texture(format!("thumb:{id}"), img, TextureOptions::LINEAR);
        self.textures.insert(id.clone(), (handle, self.current_frame));
        self.order.retain(|x| x != &id);
        self.order.push_back(id);
        // Never evict textures rendered on screen during the current or previous frame.
        let min_keep = self.current_frame.saturating_sub(1);
        let mut attempts = self.order.len();
        while self.order.len() > MAX_THUMBS && attempts > 0 {
            attempts -= 1;
            let Some(old) = self.order.pop_front() else {
                break;
            };
            let is_visible = self
                .textures
                .get(&old)
                .is_some_and(|(_, used)| *used >= min_keep);
            if is_visible {
                self.order.push_back(old);
            } else {
                self.textures.remove(&old);
            }
        }
    }
}

struct YtLiteApp {
    rt: tokio::runtime::Runtime,
    http: reqwest::Client,
    thumb_gate: Arc<Semaphore>,
    store: Arc<Store>,
    log_dir: PathBuf,
    data: Data,
    platform: Platform,
    twitch: ui_twitch::TwitchState,
    kick: ui_kick::KickState,
    sidebar_collapsed: bool,
    player_sidebar_collapsed: bool,
    /// Temporary expanded state below 900 px; never saved.
    narrow_sidebar_expanded: bool,

    tx: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<Msg>,

    view: View,
    prev_view: View,
    shown: usize,
    scroll_top: bool,

    // Search
    search_input: String,
    focus_search: bool,
    query: String,
    results: Vec<Video>,
    search_continuation: Option<String>,
    search_limit: usize,
    search_sort: SearchSort,
    hide_shorts: bool,
    searching: bool,
    search_error: String,
    search_seq: u64,

    // Channel page
    channel_id: String,
    channel_title: String,
    channel_tab: youtube::ChannelTab,
    channel_lists: [Vec<Video>; 3],
    channel_loaded: [bool; 3],
    channel_limit: usize,
    channel_loading: bool,
    channel_error: String,
    channel_seq: u64,

    // Feed & Recommendations
    home_tab: HomeTab,
    feed: Option<youtube::Feed>,
    feed_loading: bool,
    feed_generation: u64,
    recs: Option<Vec<Video>>,
    recs_loading: bool,
    recs_error: String,
    recs_generation: u64,
    recs_dirty: bool,

    // Subscriptions
    sub_input: String,
    submitting_sub: bool,

    // Settings
    settings_max_res: String,
    settings_cache_mb: u32,
    settings_resume: bool,
    settings_renderer: String,
    settings_cookies_source: String,
    settings_cookies_file: String,
    settings_flags: String,
    settings_ytdlp: String,
    settings_twitch_ad_filter: bool,
    settings_focus_cookies: bool,
    health: Option<Health>,
    health_checking: bool,
    missing_warned: bool,
    update_checking: bool,
    updating_tools: bool,
    update_checked: bool,
    latest_ytdlp: String,
    latest_deno: String,
    update_message: String,

    // Thumbnails
    thumbs: ThumbCache,

    // Toast
    toast: Option<(String, Instant)>,
    pending_action: Option<PendingAction>,

    // Embedded in-app player (libmpv)
    parent_hwnd: Option<*mut std::ffi::c_void>,
    embedded: Option<embedded_player::EmbeddedPlayer>,
    playing_video: Option<Video>,
    player_prev_view: View,
    player_fullscreen: bool,
    seek_drag: Option<f64>,
    related_videos: Vec<Video>,
    related_loading: bool,
    related_error: String,
    related_seq: u64,
    autoplay_next: bool,
    autoplay_fired_for: Option<String>,
    watch_progress: f64,
    watch_last_tick: Option<Instant>,
    watch_recorded: bool,
    seek_preview: ui_player::SeekPreviewState,
}

impl YtLiteApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Result<Self, String> {
        apply_theme(&cc.egui_ctx);

        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|e| format!("Failed to start async runtime: {e}"))?;

        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .user_agent("Mozilla/5.0 (compatible; xlite-player/0.1)")
            .build()
            .map_err(|e| format!("Failed to build HTTP client: {e}"))?;

        let data_dir = dirs::data_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(APP_DIR_NAME);
        let log_dir = dirs::cache_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join(APP_DIR_NAME);
        let _ = fs::create_dir_all(&log_dir);

        let (store, store_notice) =
            Store::load_with_notice(data_dir).map_err(|e| format!("Store error: {e}"))?;
        let store = Arc::new(store);
        let data = store.snapshot();
        let settings = data.settings.clone();
        let sidebar_collapsed = settings.sidebar_collapsed;

        let (tx, rx) = mpsc::channel();

        #[cfg(windows)]
        let parent_hwnd = {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            cc.window_handle()
                .ok()
                .and_then(|h| match h.as_raw() {
                    RawWindowHandle::Win32(w) => Some(w.hwnd.get() as *mut std::ffi::c_void),
                    _ => None,
                })
        };
        #[cfg(not(windows))]
        let parent_hwnd: Option<*mut std::ffi::c_void> = None;

        let initial_home_tab =
            if !data.history.is_empty() || !data.bookmarks.is_empty() || data.subscriptions.is_empty() {
                HomeTab::Recommended
            } else {
                HomeTab::Subscriptions
            };
        let mut app = Self {
            rt,
            http,
            thumb_gate: Arc::new(Semaphore::new(6)),
            store,
            log_dir,
            data,
            platform: Platform::YouTube,
            twitch: ui_twitch::TwitchState::default(),
            kick: ui_kick::KickState::default(),
            sidebar_collapsed,
            player_sidebar_collapsed: true,
            narrow_sidebar_expanded: false,
            tx,
            rx,
            view: View::Home,
            prev_view: View::Home,
            shown: PAGE,
            scroll_top: false,
            search_input: String::new(),
            focus_search: false,
            query: String::new(),
            results: Vec::new(),
            search_continuation: None,
            search_limit: SEARCH_STEP,
            search_sort: SearchSort::Relevance,
            hide_shorts: false,
            searching: false,
            search_error: String::new(),
            search_seq: 0,
            channel_id: String::new(),
            channel_title: String::new(),
            channel_tab: youtube::ChannelTab::Videos,
            channel_lists: [Vec::new(), Vec::new(), Vec::new()],
            channel_loaded: [false, false, false],
            channel_limit: CHANNEL_STEP,
            channel_loading: false,
            channel_error: String::new(),
            channel_seq: 0,
            home_tab: initial_home_tab,
            feed: None,
            feed_loading: false,
            feed_generation: 0,
            recs: None,
            recs_loading: false,
            recs_error: String::new(),
            recs_generation: 0,
            recs_dirty: false,
            sub_input: String::new(),
            submitting_sub: false,
            settings_max_res: settings.max_res,
            settings_cache_mb: settings.cache_mb,
            settings_resume: settings.resume_playback,
            settings_renderer: settings.renderer,
            settings_cookies_source: settings.cookies_source,
            settings_cookies_file: settings.cookies_file,
            settings_flags: settings.extra_mpv_flags.join("\n"),
            settings_ytdlp: settings.ytdlp_path,
            settings_twitch_ad_filter: settings.twitch_ad_filter,
            settings_focus_cookies: false,
            health: None,
            health_checking: false,
            missing_warned: false,
            update_checking: false,
            updating_tools: false,
            update_checked: false,
            latest_ytdlp: String::new(),
            latest_deno: String::new(),
            update_message: String::new(),
            thumbs: ThumbCache::new(),
            toast: None,
            pending_action: None,
            parent_hwnd,
            embedded: None,
            playing_video: None,
            player_prev_view: View::Home,
            player_fullscreen: false,
            seek_drag: None,
            related_videos: Vec::new(),
            related_loading: false,
            related_error: String::new(),
            related_seq: 0,
            autoplay_next: true,
            autoplay_fired_for: None,
            watch_progress: 0.0,
            watch_last_tick: None,
            watch_recorded: false,
            seek_preview: ui_player::SeekPreviewState::default(),
        };

        app.check_health(cc.egui_ctx.clone());
        if app.home_tab == HomeTab::Recommended {
            app.load_recommendations(cc.egui_ctx.clone());
        }
        if !app.data.subscriptions.is_empty() {
            app.load_feed(cc.egui_ctx.clone());
        }
        #[cfg(windows)]
        if let Some(hwnd) = app.parent_hwnd {
            apply_windows_icon(hwnd);
        }
        if let Some(msg) = store_notice {
            app.show_toast(msg, 20000, &cc.egui_ctx);
        }
        Ok(app)
    }

    fn show_toast(&mut self, msg: impl Into<String>, ms: u64, ctx: &egui::Context) {
        let dur = Duration::from_millis(ms);
        self.toast = Some((msg.into(), Instant::now() + dur));
        ctx.request_repaint_after(dur);
    }

    fn switch_view(&mut self, next: View, ctx: &egui::Context) {
        if self.view == View::Player && next != View::Player {
            if let Some(p) = &mut self.embedded {
                p.stop();
            }
            if self.player_fullscreen {
                self.player_fullscreen = false;
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
            }
            self.seek_drag = None;
            self.seek_preview.reset();
            if self.platform == Platform::Twitch {
                self.twitch.proxy = None;
                self.twitch.playing = None;
            }
            if self.platform == Platform::Kick {
                self.kick.playing = None;
                self.kick.resolve_seq = self.kick.resolve_seq.wrapping_add(1);
            }
        }
        if next != View::Settings {
            self.settings_focus_cookies = false;
        }
        self.view = next;
        self.shown = PAGE;
        self.scroll_top = true;
        match next {
            View::Home if self.platform == Platform::Twitch => {
                self.load_twitch_recommended(ctx, false);
            }
            View::Home if self.platform == Platform::Kick => {
                self.load_kick_live(ctx, false);
            }
            View::Subscriptions if self.platform == Platform::Twitch => {
                self.refresh_twitch_follows(ctx, false);
            }
            View::Subscriptions if self.platform == Platform::Kick => {
                self.refresh_kick_follows(ctx, false);
            }
            View::TwitchVideos if self.platform == Platform::Twitch => {
                self.load_twitch_followed_media(ctx, twitch::TwitchMediaKind::Vod, false);
            }
            View::TwitchClips if self.platform == Platform::Twitch => {
                self.load_twitch_followed_media(ctx, twitch::TwitchMediaKind::Clip, false);
            }
            View::Home => match self.home_tab {
                HomeTab::Recommended => {
                    if self.recommended_uses_feed() {
                        if self.feed.is_none() && !self.feed_loading {
                            self.load_feed(ctx.clone());
                        }
                    } else if (self.recs.is_none() || self.recs_dirty) && !self.recs_loading {
                        self.load_recommendations(ctx.clone());
                    }
                }
                HomeTab::Subscriptions => {
                    if self.feed.is_none() && !self.feed_loading {
                        self.load_feed(ctx.clone());
                    }
                }
            },
            View::Shorts | View::Live if self.platform == Platform::YouTube => {
                if !self.data.subscriptions.is_empty()
                    && self.feed.is_none()
                    && !self.feed_loading
                {
                    self.load_feed(ctx.clone());
                }
            }
            _ => {}
        }
    }

    fn switch_platform(&mut self, next: Platform, ctx: &egui::Context) {
        if self.platform == next {
            return;
        }
        if let Some(p) = &mut self.embedded {
            p.stop();
        }
        if self.player_fullscreen {
            self.player_fullscreen = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        }
        self.seek_drag = None;
        self.seek_preview.reset();
        self.playing_video = None;
        self.related_videos.clear();
        self.related_error.clear();
        self.related_seq = self.related_seq.wrapping_add(1);
        self.autoplay_fired_for = None;
        self.twitch.reset_playback();
        self.twitch.clear_channel();
        self.kick.reset_playback();
        if next == Platform::Twitch {
            self.twitch.last_error = None;
        }
        if next == Platform::Kick {
            self.kick.last_error = None;
        }
        self.search_input.clear();
        self.platform = next;
        self.narrow_sidebar_expanded = false;
        self.view = View::Home;
        self.prev_view = View::Home;
        self.switch_view(View::Home, ctx);
        match next {
            Platform::Twitch => self.refresh_twitch_follows(ctx, false),
            Platform::Kick => self.refresh_kick_follows(ctx, false),
            Platform::YouTube => {}
        }
    }

    fn recommended_uses_feed(&self) -> bool {
        self.data.history.is_empty()
            && self.data.bookmarks.is_empty()
            && !self.data.subscriptions.is_empty()
    }

    fn open_channel(&mut self, channel_id: String, title: String, ctx: &egui::Context) {
        if !youtube::is_channel_id(&channel_id) {
            self.show_toast("Channel ID unavailable for this video", 4000, ctx);
            return;
        }
        if self.view != View::Channel {
            self.prev_view = if self.view == View::Player {
                self.player_prev_view
            } else {
                self.view
            };
        }
        self.channel_id = channel_id;
        self.channel_title = title;
        self.channel_tab = youtube::ChannelTab::Videos;
        self.channel_lists = [Vec::new(), Vec::new(), Vec::new()];
        self.channel_loaded = [false, false, false];
        self.channel_error.clear();
        self.channel_limit = CHANNEL_STEP;
        self.switch_view(View::Channel, ctx);
        self.fetch_channel(ctx.clone());
    }

    pub(crate) fn channel_tab_index(tab: youtube::ChannelTab) -> usize {
        match tab {
            youtube::ChannelTab::Videos => 0,
            youtube::ChannelTab::Live => 1,
            youtube::ChannelTab::Shorts => 2,
        }
    }

    pub(crate) fn channel_visible_list(&self) -> &Vec<Video> {
        &self.channel_lists[Self::channel_tab_index(self.channel_tab)]
    }

    fn fetch_channel(&mut self, ctx: egui::Context) {
        self.channel_seq += 1;
        let seq = self.channel_seq;
        self.channel_loading = true;
        self.channel_error.clear();
        let http = self.http.clone();
        let ytdlp_setting = self.data.settings.ytdlp_path.clone();
        let cid = self.channel_id.clone();
        let title = self.channel_title.clone();
        let limit = self.channel_limit;
        let tab = self.channel_tab;
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let ytdlp = tools::resolve("yt-dlp", &ytdlp_setting).ok();
            let result =
                youtube::fetch_channel_tab(&http, ytdlp, &cid, &title, tab, limit).await;
            let _ = tx.send(Msg::Channel {
                seq,
                tab,
                result,
            });
            ctx.request_repaint();
        });
    }

    fn load_feed(&mut self, ctx: egui::Context) {
        self.feed_generation += 1;
        let generation = self.feed_generation;
        if self.data.subscriptions.is_empty() {
            self.feed = None;
            self.feed_loading = false;
            return;
        }
        self.feed_loading = true;
        let http = self.http.clone();
        let subs = self.data.subscriptions.clone();
        let ytdlp_setting = self.data.settings.ytdlp_path.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let ytdlp = tools::resolve("yt-dlp", &ytdlp_setting).ok();
            let feed = youtube::feed(&http, ytdlp, subs).await;
            let _ = tx.send(Msg::Feed { generation, feed });
            ctx.request_repaint();
        });
    }

    fn load_recommendations(&mut self, ctx: egui::Context) {
        self.recs_generation += 1;
        let generation = self.recs_generation;
        self.recs_dirty = false;
        self.recs_error.clear();
        if self.data.history.is_empty() && self.data.bookmarks.is_empty() {
            self.recs = Some(Vec::new());
            self.recs_loading = false;
            return;
        }
        self.recs_loading = true;
        let http = self.http.clone();
        let history = self.data.history.clone();
        let bookmarks = self.data.bookmarks.clone();
        let subs = self.data.subscriptions.clone();
        let dismissed = self.data.dismissed_videos.clone();
        let muted = self.data.muted_channels.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let result = youtube::build_recommendations(
                &http, &history, &bookmarks, &subs, &dismissed, &muted,
            )
            .await;
            let _ = tx.send(Msg::Recommendations { generation, result });
            ctx.request_repaint();
        });
    }

    fn load_related(&mut self, video_id: String, ctx: egui::Context) {
        self.related_seq += 1;
        let seq = self.related_seq;
        self.related_loading = true;
        self.related_error.clear();
        self.related_videos.clear();
        let http = self.http.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let result = youtube::fetch_related(&http, &video_id).await;
            let _ = tx.send(Msg::Related { seq, result });
            ctx.request_repaint();
        });
    }

    fn record_playback(&mut self, video: Video, ctx: &egui::Context) {
        match self.store.update(|d| d.record_watch(video, unix_now())) {
            Ok(()) => {
                self.data = self.store.snapshot();
                self.recs_dirty = true;
            }
            Err(e) => self.show_toast(e, 8000, ctx),
        }
    }

    fn track_embedded_playback(
        &mut self,
        state: &embedded_player::PlaybackState,
        ctx: &egui::Context,
    ) {
        if self.watch_recorded {
            return;
        }
        let Some(video) = self.playing_video.clone() else {
            self.watch_last_tick = None;
            return;
        };
        if state.active
            && !state.loading
            && !state.paused
            && !state.ended
            && state.error.is_none()
        {
            let now = Instant::now();
            if let Some(last) = self.watch_last_tick {
                self.watch_progress += now.duration_since(last).as_secs_f64();
            }
            self.watch_last_tick = Some(now);
            if self.watch_progress >= player::watch_threshold_secs(state.duration) {
                self.watch_recorded = true;
                self.record_playback(video, ctx);
            }
        } else {
            self.watch_last_tick = None;
        }
    }

    fn start_search(&mut self, ctx: egui::Context) {
        let q = self.search_input.trim().to_string();
        if q.is_empty() {
            return;
        }
        self.search_seq += 1;
        let seq = self.search_seq;
        self.query = q.clone();
        self.results.clear();
        self.search_continuation = None;
        self.search_error.clear();
        self.search_limit = SEARCH_STEP;
        self.searching = true;
        self.switch_view(View::Search, &ctx);

        let http = self.http.clone();
        let ytdlp_setting = self.data.settings.ytdlp_path.clone();
        let tx = self.tx.clone();
        let limit = self.search_limit;
        self.rt.spawn(async move {
            // Fast direct HTTP search (~0.4-1.4s); fall back to yt-dlp if it fails or returns empty.
            let (result, continuation) = match youtube::search_fast(&http, &q, None).await {
                Ok(page) if !page.videos.is_empty() => (Ok(page.videos), page.continuation),
                _ => match tools::resolve("yt-dlp", &ytdlp_setting) {
                    Ok(bin) => (youtube::search_n(&bin, &q, limit).await, None),
                    Err(e) => (Err(e), None),
                },
            };
            let _ = tx.send(Msg::Search {
                seq,
                limit,
                append: false,
                continuation,
                result,
            });
            ctx.request_repaint();
        });
    }

    fn load_more_search(&mut self, ctx: egui::Context) {
        if self.searching || self.query.is_empty() {
            return;
        }
        self.search_seq += 1;
        let seq = self.search_seq;
        let next_limit = (self.search_limit + SEARCH_STEP).min(200);
        let q = self.query.clone();
        let cont = self.search_continuation.clone();
        self.searching = true;
        let http = self.http.clone();
        let ytdlp_setting = self.data.settings.ytdlp_path.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let (result, continuation) = if let Some(tok) = cont {
                match youtube::search_fast(&http, &q, Some(&tok)).await {
                    Ok(page) if !page.videos.is_empty() => (Ok(page.videos), page.continuation),
                    _ => match tools::resolve("yt-dlp", &ytdlp_setting) {
                        Ok(bin) => (youtube::search_n(&bin, &q, next_limit).await, None),
                        Err(e) => (Err(e), None),
                    },
                }
            } else {
                match tools::resolve("yt-dlp", &ytdlp_setting) {
                    Ok(bin) => (youtube::search_n(&bin, &q, next_limit).await, None),
                    Err(e) => (Err(e), None),
                }
            };
            let _ = tx.send(Msg::Search {
                seq,
                limit: next_limit,
                append: true,
                continuation,
                result,
            });
            ctx.request_repaint();
        });
    }

    fn subscribe(&mut self, input: String, ctx: egui::Context) {
        let input = input.trim().to_string();
        if input.is_empty() || self.submitting_sub {
            return;
        }
        self.submitting_sub = true;
        let http = self.http.clone();
        let store = self.store.clone();
        let ytdlp_setting = self.data.settings.ytdlp_path.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let res: Result<Subscription, String> = async {
                let ytdlp = || tools::resolve("yt-dlp", &ytdlp_setting);
                let sub = match youtube::parse_channel_input(&input)? {
                    youtube::ChannelInput::Url(url) => youtube::resolve_channel(&ytdlp()?, &url).await?,
                    youtube::ChannelInput::Id(id) => match youtube::fetch_rss(&http, &id).await {
                        Ok((title, _)) => Subscription { channel_id: id, title },
                        Err(_) => {
                            let url = format!("https://www.youtube.com/channel/{id}");
                            youtube::resolve_channel(&ytdlp()?, &url).await?
                        }
                    },
                };
                store.try_update(|d| {
                    if d.subscriptions.iter().any(|s| s.channel_id == sub.channel_id) {
                        return Err(format!("Already subscribed to {}", sub.title));
                    }
                    d.subscriptions.push(sub.clone());
                    d.subscriptions.sort_by_key(|s| s.title.to_lowercase());
                    Ok(())
                })?;
                Ok(sub)
            }
            .await;
            let _ = tx.send(Msg::Subscribed { result: res });
            ctx.request_repaint();
        });
    }

    fn import_csv(&mut self, ctx: &egui::Context) {
        let Some(path) = csv_io::pick_open_csv() else {
            return;
        };
        let text = match fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) => {
                self.show_toast(format!("Could not read file: {e}"), 8000, ctx);
                return;
            }
        };
        let parsed = csv_io::parse_subscriptions_csv(&text);
        if parsed.is_empty() {
            self.show_toast("No valid YouTube channel IDs found in that CSV.", 8000, ctx);
            return;
        }
        let res = self.store.update(|d| {
            let mut existing: HashSet<String> =
                d.subscriptions.iter().map(|s| s.channel_id.clone()).collect();
            let mut added = 0usize;
            let mut skipped = 0usize;
            for sub in parsed {
                if existing.insert(sub.channel_id.clone()) {
                    d.subscriptions.push(sub);
                    added += 1;
                } else {
                    skipped += 1;
                }
            }
            d.subscriptions.sort_by_key(|s| s.title.to_lowercase());
            (added, skipped)
        });
        match res {
            Ok((added, skipped)) => {
                self.data = self.store.snapshot();
                self.feed = None;
                self.feed_generation += 1;
                self.feed_loading = false;
                self.show_toast(
                    format!("Imported {added} channel(s) ({skipped} already subscribed)."),
                    6000,
                    ctx,
                );
            }
            Err(e) => self.show_toast(e, 8000, ctx),
        }
    }

    fn export_csv(&mut self, ctx: &egui::Context) {
        if self.data.subscriptions.is_empty() {
            self.show_toast("No subscriptions to export.", 4000, ctx);
            return;
        }
        let Some(path) = csv_io::pick_save_csv() else {
            return;
        };
        let csv = csv_io::export_subscriptions_csv(&self.data.subscriptions);
        match fs::write(&path, csv) {
            Ok(()) => self.show_toast(
                format!("Exported {} channel(s).", self.data.subscriptions.len()),
                5000,
                ctx,
            ),
            Err(e) => self.show_toast(format!("Could not save CSV: {e}"), 8000, ctx),
        }
    }

    fn check_health(&mut self, ctx: egui::Context) {
        self.health_checking = true;
        let ytdlp_path = self.data.settings.ytdlp_path.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let has_embedded = embedded_player::find_libmpv();
            let (ytdlp, deno) = futures::join!(
                tools::check("yt-dlp", &ytdlp_path),
                tools::check("deno", ""),
            );
            let libmpv = if let Some(dll) = &has_embedded {
                tools::ToolStatus {
                    ok: true,
                    detail: format!("Ready ({})", dll.display()),
                }
            } else {
                tools::ToolStatus {
                    ok: false,
                    detail: "libmpv-2.dll not found".into(),
                }
            };
            let _ = tx.send(Msg::Health(Health {
                ytdlp,
                libmpv,
                deno,
            }));
            ctx.request_repaint();
        });
    }

    fn health_missing(&self) -> bool {
        let Some(h) = &self.health else {
            return false;
        };
        !h.ytdlp.ok || !h.deno.ok || !h.libmpv.ok
    }

    fn installed_tool_version(&self, name: &str) -> Option<String> {
        let h = self.health.as_ref()?;
        let status = match name {
            "yt-dlp" => &h.ytdlp,
            "deno" => &h.deno,
            _ => return None,
        };
        if !status.ok {
            return None;
        }
        let detail = status.detail.strip_prefix("deno ").unwrap_or(&status.detail);
        detail
            .split_whitespace()
            .next()
            .map(|v| v.trim_start_matches('v').to_string())
            .filter(|v| !v.is_empty())
    }

    fn tool_outdated(&self, name: &str) -> bool {
        let (installed, latest) = match name {
            "yt-dlp" => (
                self.installed_tool_version("yt-dlp"),
                self.latest_ytdlp.as_str(),
            ),
            "deno" => (self.installed_tool_version("deno"), self.latest_deno.as_str()),
            _ => return false,
        };
        match (installed, latest.is_empty()) {
            (Some(installed), false) => version_is_newer(latest, &installed),
            _ => false,
        }
    }

    fn update_available(&self) -> bool {
        self.update_checked && (self.tool_outdated("yt-dlp") || self.tool_outdated("deno"))
    }

    fn check_tool_updates(&mut self, ctx: &egui::Context) {
        if self.update_checking || self.updating_tools {
            return;
        }
        self.update_checking = true;
        self.update_checked = false;
        self.update_message = "Checking GitHub releases…".into();
        let http = self.http.clone();
        let tx = self.tx.clone();
        let repaint = ctx.clone();
        self.rt.spawn(async move {
            let result: Result<(String, String), String> = async {
                let yt = fetch_latest_github_release(&http, "yt-dlp/yt-dlp").await?;
                let deno = fetch_latest_github_release(&http, "denoland/deno").await?;
                Ok((yt, deno))
            }
            .await;
            let _ = tx.send(Msg::UpdateCheck { result });
            repaint.request_repaint();
        });
    }

    fn update_tools(&mut self, ctx: &egui::Context) {
        if self.updating_tools || self.update_checking {
            return;
        }
        let update_ytdlp = self.tool_outdated("yt-dlp");
        let update_deno = self.tool_outdated("deno");
        if !update_ytdlp && !update_deno {
            return;
        }
        self.updating_tools = true;
        self.update_message = "Updating tools…".into();
        let ytdlp_path = self.data.settings.ytdlp_path.clone();
        let tx = self.tx.clone();
        let repaint = ctx.clone();
        self.rt.spawn(async move {
            let mut messages = Vec::new();
            let mut failed = false;
            if update_ytdlp {
                match tools::resolve("yt-dlp", &ytdlp_path) {
                    Ok(bin) => match tools::run(&bin, &["-U"], 180).await {
                        Ok(out) => {
                            let text = format!("{}{}", out.stdout, out.stderr);
                            if !out.success {
                                failed = true;
                            }
                            messages.push(format!("yt-dlp: {}", text.trim()));
                        }
                        Err(e) => {
                            failed = true;
                            messages.push(format!("yt-dlp: {e}"));
                        }
                    },
                    Err(e) => {
                        failed = true;
                        messages.push(format!("yt-dlp: {e}"));
                    }
                }
            }
            if update_deno {
                match tools::resolve("deno", "") {
                    Ok(bin) => match tools::run(&bin, &["upgrade"], 180).await {
                        Ok(out) => {
                            let text = format!("{}{}", out.stdout, out.stderr);
                            if !out.success {
                                failed = true;
                            }
                            messages.push(format!("Deno: {}", text.trim()));
                        }
                        Err(e) => {
                            failed = true;
                            messages.push(format!("Deno: {e}"));
                        }
                    },
                    Err(e) => {
                        failed = true;
                        messages.push(format!("Deno: {e}"));
                    }
                }
            }
            let combined = messages.join("\n").trim().to_string();
            let result = if failed {
                Err(if combined.is_empty() {
                    "Tool update failed.".into()
                } else {
                    combined
                })
            } else if combined.is_empty() {
                Ok("Tools are up to date.".into())
            } else {
                Ok(combined)
            };
            let _ = tx.send(Msg::ToolsUpdated { result });
            repaint.request_repaint();
        });
    }

    fn ensure_embedded(&mut self, ctx: &egui::Context) -> bool {
        let Some(parent_hwnd) = self.parent_hwnd else {
            self.show_toast(
                "The in-app player requires the Windows embedded build with libmpv-2.dll",
                10000,
                ctx,
            );
            return false;
        };
        if embedded_player::find_libmpv().is_none() {
            self.show_toast(
                "libmpv-2.dll was not found. Run the Xlite Player installer again to repair it.",
                12000,
                ctx,
            );
            return false;
        }
        if self.embedded.is_none() {
            let wl = self.log_dir.join("watch_later");
            match embedded_player::EmbeddedPlayer::new(parent_hwnd, &self.data.settings, &wl) {
                Ok(p) => self.embedded = Some(p),
                Err(e) => {
                    self.show_toast(format!("Embedded player unavailable: {e}"), 8000, ctx);
                    return false;
                }
            }
        }
        true
    }

    fn play(&mut self, mut video: Video, audio_only: bool, ctx: &egui::Context) {
        if !youtube::is_video_id(&video.id) {
            self.show_toast("Invalid video ID", 6000, ctx);
            return;
        }
        if video.is_upcoming {
            self.show_toast("This stream has not started yet.", 5000, ctx);
            return;
        }
        video.thumbnail = youtube::thumbnail(&video.id);
        if !self.ensure_embedded(ctx) {
            return;
        }
        if self.view != View::Player {
            self.player_prev_view = self.view;
        }
        self.twitch.proxy = None;
        self.twitch.playing = None;
        self.seek_preview.reset();
        let settings = self.data.settings.clone();
        if let Some(p) = &mut self.embedded {
            p.load_video(&settings, &video.id, audio_only, video.is_live);
        }
        if !video.is_live {
            self.start_youtube_storyboard(&video.id, ctx);
        }
        self.playing_video = Some(video.clone());
        self.seek_drag = None;
        self.autoplay_fired_for = None;
        self.watch_progress = 0.0;
        self.watch_last_tick = None;
        self.watch_recorded = false;
        self.player_sidebar_collapsed = true;
        self.narrow_sidebar_expanded = false;
        self.view = View::Player;
        let vid_id = video.id.clone();
        self.load_related(vid_id, ctx.clone());
    }

    fn toggle_player_fullscreen(&mut self, ctx: &egui::Context) {
        self.player_fullscreen = !self.player_fullscreen;
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.player_fullscreen));
    }

    fn request_thumb(&mut self, video: &Video, ctx: &egui::Context) {
        if self.thumbs.textures.contains_key(&video.id)
            || self.thumbs.inflight.contains(&video.id)
            || self.thumbs.failed.contains(&video.id)
        {
            return;
        }
        let id = video.id.clone();
        let url = if video.thumbnail.is_empty() {
            youtube::thumbnail(&id)
        } else {
            video.thumbnail.clone()
        };
        self.thumbs.inflight.insert(id.clone());

        let http = self.http.clone();
        let gate = self.thumb_gate.clone();
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        self.rt.spawn(async move {
            let _permit = match gate.acquire().await {
                Ok(p) => p,
                Err(_) => return,
            };
            let bytes = match http.get(url).send().await {
                Ok(r) if r.status().is_success() => r.bytes().await.ok(),
                _ => None,
            };
            let image = match bytes {
                Some(b) => tokio::task::spawn_blocking(move || decode_thumbnail(&b))
                    .await
                    .ok()
                    .flatten(),
                None => None,
            };
            let _ = tx.send(Msg::Thumb { id, image });
            ctx.request_repaint();
        });
    }

    fn drain_messages(&mut self, ctx: &egui::Context) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Feed { generation, feed } => {
                    if generation == self.feed_generation {
                        self.feed = Some(feed);
                        self.feed_loading = false;
                    }
                }
                Msg::Recommendations { generation, result } => {
                    if generation == self.recs_generation {
                        self.recs_loading = false;
                        match result {
                            Ok(v) => {
                                self.recs = Some(v);
                                self.recs_error.clear();
                            }
                            Err(e) => {
                                self.recs_error = e;
                                if self.recs.is_none() {
                                    self.recs = Some(Vec::new());
                                }
                            }
                        }
                    }
                }
                Msg::Related { seq, result } => {
                    if seq == self.related_seq {
                        self.related_loading = false;
                        match result {
                            Ok(mut vids) => {
                                let muted: HashSet<&str> = self
                                    .data
                                    .muted_channels
                                    .iter()
                                    .map(|c| c.channel_id.as_str())
                                    .collect();
                                let dismissed: HashSet<&str> = self
                                    .data
                                    .dismissed_videos
                                    .iter()
                                    .map(|v| v.id.as_str())
                                    .collect();
                                let watched: HashSet<&str> = self
                                    .data
                                    .history
                                    .iter()
                                    .map(|h| h.video.id.as_str())
                                    .collect();
                                let hide_shorts = self.hide_shorts;
                                vids.retain(|v| {
                                    !watched.contains(v.id.as_str())
                                        && !dismissed.contains(v.id.as_str())
                                        && !v.channel_id.as_deref().is_some_and(|c| muted.contains(c))
                                        && !(hide_shorts && is_short(v))
                                });
                                self.related_error.clear();
                                self.related_videos = vids;
                            }
                            Err(e) => {
                                self.related_error = e;
                                self.related_videos.clear();
                            }
                        }
                    }
                }
                Msg::Search {
                    seq,
                    limit,
                    append,
                    continuation,
                    result,
                } => {
                    if seq == self.search_seq {
                        self.searching = false;
                        match result {
                            Ok(v) => {
                                self.search_limit = limit;
                                self.search_continuation = continuation;
                                if append {
                                    let mut seen: HashSet<String> =
                                        self.results.iter().map(|x| x.id.clone()).collect();
                                    for item in v {
                                        if seen.insert(item.id.clone()) {
                                            self.results.push(item);
                                        }
                                    }
                                } else {
                                    self.results = v;
                                }
                                self.search_error.clear();
                            }
                            Err(e) => self.search_error = e,
                        }
                    }
                }
                Msg::Channel { seq, tab, result } => {
                    if seq == self.channel_seq && tab == self.channel_tab {
                        self.channel_loading = false;
                        let idx = Self::channel_tab_index(tab);
                        match result {
                            Ok((title, videos)) => {
                                if !title.is_empty() {
                                    self.channel_title = title;
                                }
                                self.channel_lists[idx] = videos;
                                self.channel_loaded[idx] = true;
                                self.channel_error.clear();
                            }
                            Err(e) => self.channel_error = e,
                        }
                    }
                }
                Msg::Subscribed { result } => {
                    self.submitting_sub = false;
                    match result {
                        Ok(sub) => {
                            self.data = self.store.snapshot();
                            self.feed = None;
                            self.feed_generation += 1;
                            self.feed_loading = false;
                            self.sub_input.clear();
                            self.show_toast(format!("Subscribed to {}", sub.title), 4000, ctx);
                            if self.view == View::Home {
                                self.load_feed(ctx.clone());
                            }
                        }
                        Err(e) => self.show_toast(e, 8000, ctx),
                    }
                }
                Msg::Health(h) => {
                    let missing = !h.ytdlp.ok || !h.libmpv.ok || !h.deno.ok;
                    self.health = Some(h);
                    self.health_checking = false;
                    if missing && !self.missing_warned {
                        self.missing_warned = true;
                        self.show_toast(
                            "Required components are missing. Run the Xlite Player installer again to repair.",
                            10000,
                            ctx,
                        );
                    }
                }
                Msg::UpdateCheck { result } => {
                    self.update_checking = false;
                    self.update_checked = true;
                    match result {
                        Ok((yt, deno)) => {
                            self.latest_ytdlp = yt;
                            self.latest_deno = deno;
                            if self.health_missing() {
                                self.update_message =
                                    "Some required tools are missing. Run the installer again.".into();
                            } else {
                                let mut available = Vec::new();
                                if self.tool_outdated("yt-dlp") {
                                    available.push(format!("yt-dlp {}", self.latest_ytdlp));
                                }
                                if self.tool_outdated("deno") {
                                    available.push(format!("Deno {}", self.latest_deno));
                                }
                                self.update_message = if available.is_empty() {
                                    "Tools are up to date.".into()
                                } else {
                                    format!("Update available: {}", available.join(", "))
                                };
                            }
                        }
                        Err(e) => {
                            self.update_message = format!("Could not check for updates: {e}");
                        }
                    }
                }
                Msg::ToolsUpdated { result } => {
                    self.updating_tools = false;
                    self.update_checked = false;
                    self.latest_ytdlp.clear();
                    self.latest_deno.clear();
                    match result {
                        Ok(text) => {
                            self.update_message = if text.is_empty() {
                                "Tools updated.".into()
                            } else {
                                text
                            };
                            self.check_health(ctx.clone());
                        }
                        Err(e) => self.update_message = e,
                    }
                }
                Msg::Thumb { id, image } => {
                    self.thumbs.insert(ctx, id, image);
                }
                Msg::TwitchResolved {
                    seq,
                    audio_only,
                    result,
                } => {
                    self.on_twitch_resolved(seq, audio_only, result, ctx);
                }
                Msg::TwitchStatuses { seq, result } => {
                    self.on_twitch_statuses(seq, result);
                }
                Msg::TwitchRecommended { seq, result } => {
                    self.on_twitch_recommended(seq, result);
                }
                Msg::TwitchFollowedMedia { seq, kind, result } => {
                    self.on_twitch_followed_media(seq, kind, result);
                }
                Msg::TwitchChannelProfile { seq, login, result } => {
                    self.on_twitch_channel_profile(seq, &login, result);
                }
                Msg::TwitchChannelList {
                    seq,
                    login,
                    kind,
                    result,
                } => {
                    self.on_twitch_channel_list(seq, &login, kind, result);
                }
                Msg::TwitchVodResolved { seq, url } => {
                    self.on_twitch_vod_resolved(seq, url, ctx);
                }
                Msg::TwitchClipResolved { seq, url } => {
                    self.on_twitch_clip_resolved(seq, url, ctx);
                }
                Msg::Storyboard { generation, result } => {
                    self.on_storyboard(generation, result);
                }
                Msg::PreviewSheet {
                    generation,
                    url,
                    image,
                } => {
                    self.on_preview_sheet(generation, url, image, ctx);
                }
                Msg::KickLive { seq, result } => self.on_kick_live(seq, result),
                Msg::KickStatuses { seq, result } => self.on_kick_statuses(seq, result),
                Msg::KickSearch { seq, query, result } => {
                    if seq == self.kick.search_seq {
                        self.kick.search_loading = false;
                        if self.kick.search_query == query {
                            match result {
                                Ok(items) => {
                                    self.kick.search_results = items;
                                    self.kick.search_error.clear();
                                }
                                Err(e) => self.kick.search_error = e,
                            }
                        }
                    }
                }
                Msg::KickResolved {
                    seq,
                    audio_only,
                    result,
                } => self.on_kick_resolved(seq, audio_only, result, ctx),
            }
        }

        if let Some((_, expires)) = &self.toast {
            if Instant::now() >= *expires {
                self.toast = None;
            }
        }
    }

    fn run_pending_action(&mut self, ctx: &egui::Context) {
        let Some(action) = self.pending_action.take() else { return };
        match action {
            PendingAction::Play(video, audio_only) => self.play(video, audio_only, ctx),
            PendingAction::OpenChannel(id, title) => self.open_channel(id, title, ctx),
            PendingAction::CopyUrl(id) => {
                ctx.copy_text(youtube::watch_url(&id));
                self.show_toast("URL copied", 3000, ctx);
            }
            PendingAction::ToggleBookmark(mut video) => {
                if !youtube::is_video_id(&video.id) {
                    self.show_toast("Invalid video ID", 6000, ctx);
                    return;
                }
                video.thumbnail = youtube::thumbnail(&video.id);
                let res = self.store.update(|d| {
                    let before = d.bookmarks.len();
                    d.bookmarks.retain(|b| b.id != video.id);
                    let added = before == d.bookmarks.len();
                    if added {
                        d.bookmarks.insert(0, video);
                    }
                    added
                });
                match res {
                    Ok(added) => {
                        self.data = self.store.snapshot();
                        self.recs_dirty = true;
                        self.show_toast(
                            if added { "Bookmarked" } else { "Bookmark removed" },
                            3000,
                            ctx,
                        );
                    }
                    Err(e) => self.show_toast(e, 8000, ctx),
                }
            }
            PendingAction::Subscribe(channel_id) => self.subscribe(channel_id, ctx.clone()),
            PendingAction::RemoveHistory(id) => {
                if let Err(e) = self.store.update(|d| d.history.retain(|h| h.video.id != id)) {
                    self.show_toast(e, 8000, ctx);
                } else {
                    self.data = self.store.snapshot();
                    self.recs_dirty = true;
                }
            }
            PendingAction::DismissVideo(id, title) => {
                if let Err(e) = self.store.update(|d| d.dismiss_video(id.clone(), title)) {
                    self.show_toast(e, 8000, ctx);
                } else {
                    self.data = self.store.snapshot();
                    if let Some(recs) = &mut self.recs {
                        recs.retain(|v| v.id != id);
                    }
                    self.show_toast("Removed from recommendations", 3000, ctx);
                }
            }
            PendingAction::MuteChannel(cid, name) => {
                if let Err(e) = self.store.update(|d| d.mute_channel(cid.clone(), name.clone())) {
                    self.show_toast(e, 8000, ctx);
                } else {
                    self.data = self.store.snapshot();
                    if let Some(recs) = &mut self.recs {
                        recs.retain(|v| v.channel_id.as_deref() != Some(cid.as_str()));
                    }
                    self.show_toast(format!("Hiding recommendations from {name}"), 3500, ctx);
                }
            }
        }
    }

    fn sidebar_is_collapsed(&self, ctx: &egui::Context) -> bool {
        if ctx.content_rect().width() < 900.0 {
            !self.narrow_sidebar_expanded
        } else if self.view == View::Player {
            self.player_sidebar_collapsed
        } else {
            self.sidebar_collapsed
        }
    }

    fn toggle_sidebar(&mut self, ctx: &egui::Context) {
        if ctx.content_rect().width() < 900.0 {
            self.narrow_sidebar_expanded = !self.narrow_sidebar_expanded;
            ctx.request_repaint();
            return;
        }
        if self.view == View::Player {
            self.player_sidebar_collapsed = !self.player_sidebar_collapsed;
        } else {
            self.sidebar_collapsed = !self.sidebar_collapsed;
            let value = self.sidebar_collapsed;
            match self.store.update(|d| d.settings.sidebar_collapsed = value) {
                Ok(()) => self.data = self.store.snapshot(),
                Err(e) => self.show_toast(e, 8000, ctx),
            }
        }
        ctx.request_repaint();
    }

    fn sidebar_live_entries(&self) -> Vec<SidebarLiveEntry> {
        let mut out = Vec::new();
        match self.platform {
            Platform::Twitch => {
                let mut live: Vec<&twitch::StreamStatus> = self
                    .twitch
                    .statuses
                    .values()
                    .filter(|s| s.live)
                    .collect();
                live.sort_by(|a, b| b.viewers.cmp(&a.viewers));
                for st in live.into_iter().take(8) {
                    out.push(SidebarLiveEntry {
                        label: if st.display_name.is_empty() {
                            st.login.clone()
                        } else {
                            st.display_name.clone()
                        },
                        target: SidebarLiveTarget::Twitch(st.login.clone()),
                    });
                }
            }
            Platform::YouTube => {
                if let Some(feed) = &self.feed {
                    let mut seen = HashSet::new();
                    for v in feed.videos.iter().filter(|v| v.is_live) {
                        let Some(cid) = v.channel_id.clone() else { continue };
                        if !seen.insert(cid.clone()) {
                            continue;
                        }
                        out.push(SidebarLiveEntry {
                            label: if v.channel.is_empty() {
                                "YouTube channel".into()
                            } else {
                                v.channel.clone()
                            },
                            target: SidebarLiveTarget::YouTube {
                                channel_id: cid,
                                title: v.channel.clone(),
                            },
                        });
                        if out.len() >= 8 {
                            break;
                        }
                    }
                }
            }
            Platform::Kick => {
                let mut live: Vec<kick::KickItem> = Vec::new();
                for slug in &self.data.kick.follows {
                    if let Some(item) = self.kick.statuses.get(slug) {
                        if item.live {
                            live.push(item.clone());
                        }
                    } else if let Some(item) =
                        self.kick.live_items.iter().find(|i| &i.slug == slug && i.live)
                    {
                        live.push(item.clone());
                    }
                }
                live.sort_by(|a, b| b.viewers.cmp(&a.viewers));
                for item in live.into_iter().take(8) {
                    out.push(SidebarLiveEntry {
                        label: if item.display_name.is_empty() {
                            item.slug.clone()
                        } else {
                            item.display_name.clone()
                        },
                        target: SidebarLiveTarget::Kick(item),
                    });
                }
            }
        }
        out
    }

    fn render_header(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let accent = theme::accent_for(self.platform);
        let mut new_platform: Option<Platform> = None;
        let mut menu_clicked = false;
        let mut trigger_search = false;
        let mut open_settings = false;
        egui::Panel::top("header")
            .exact_size(52.0)
            .frame(Frame::new().fill(theme::BG).inner_margin(Margin::symmetric(14, 0)))
            .show(ui, |ui| {
                let full = ui.max_rect();
                ui.painter().line_segment(
                    [
                        egui::pos2(full.min.x, full.max.y - 0.5),
                        egui::pos2(full.max.x, full.max.y - 0.5),
                    ],
                    Stroke::new(1.0, theme::LINE),
                );
                ui.allocate_ui_with_layout(
                    Vec2::new(ui.available_width(), 52.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        let total_w = ui.available_width();
                        let show_logo = total_w >= 1000.0;
                        let left_w = if show_logo { 386.0 } else { 262.0 };
                        ui.allocate_ui_with_layout(
                            Vec2::new(left_w, 52.0),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                if icon_button(ui, NavIcon::Menu, "Collapse menu (Ctrl+B)").clicked()
                                {
                                    menu_clicked = true;
                                }
                                if show_logo {
                                    let (tri_rect, _) = ui
                                        .allocate_exact_size(Vec2::new(14.0, 14.0), Sense::hover());
                                    let c = tri_rect.center();
                                    ui.painter().add(Shape::convex_polygon(
                                        vec![
                                            egui::pos2(c.x - 5.0, c.y - 6.0),
                                            egui::pos2(c.x + 6.0, c.y),
                                            egui::pos2(c.x - 5.0, c.y + 6.0),
                                        ],
                                        accent,
                                        Stroke::NONE,
                                    ));
                                    ui.label(
                                        RichText::new("Xlite Player")
                                            .color(theme::TEXT)
                                            .size(16.0)
                                            .strong(),
                                    );
                                }
                                Frame::new()
                                    .fill(theme::SURFACE1)
                                    .stroke(Stroke::new(1.0, theme::LINE))
                                    .corner_radius(CornerRadius::same(theme::RADIUS_PILL))
                                    .inner_margin(Margin::same(3))
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 2.0;
                                            for (p, label) in [
                                                (Platform::YouTube, "YouTube"),
                                                (Platform::Twitch, "Twitch"),
                                                (Platform::Kick, "Kick"),
                                            ] {
                                                let active = self.platform == p;
                                                let p_accent = theme::accent_for(p);
                                                let btn = egui::Button::new(
                                                    RichText::new(label)
                                                        .color(if active {
                                                            theme::text_on_accent(p)
                                                        } else {
                                                            theme::MUTED
                                                        })
                                                        .size(12.5)
                                                        .strong(),
                                                )
                                                .fill(if active {
                                                    p_accent
                                                } else {
                                                    Color32::TRANSPARENT
                                                })
                                                .stroke(Stroke::NONE)
                                                .corner_radius(CornerRadius::same(
                                                    theme::RADIUS_PILL,
                                                ))
                                                .min_size(Vec2::new(58.0, 26.0));
                                                if ui.add(btn).clicked() && !active {
                                                    new_platform = Some(p);
                                                }
                                            }
                                        });
                                    });
                            },
                        );
                        ui.add_space(6.0);
                        let remaining = ui.available_width();
                        let right_w = 36.0;
                        let mid_w = (remaining - right_w - 12.0).max(160.0);
                        let search_w = mid_w.min(560.0);
                        let pad = ((mid_w - search_w) * 0.5).max(0.0);
                        ui.add_space(pad);
                        let search_id = Id::unique("global_search");
                        let focused = ui.memory(|m| m.has_focus(search_id));
                        let hint = match self.platform {
                            Platform::YouTube => "Search YouTube",
                            Platform::Twitch => "Twitch channel name or URL",
                            Platform::Kick => "Search Kick or channel name",
                        };
                        let frame = Frame::new()
                            .fill(theme::SURFACE1)
                            .stroke(Stroke::new(
                                1.0,
                                if focused { accent } else { theme::LINE },
                            ))
                            .corner_radius(CornerRadius::same(theme::RADIUS_PILL))
                            .inner_margin(Margin::symmetric(12, 4));
                        let resp = frame
                            .show(ui, |ui| {
                                ui.set_width((search_w - 24.0).max(80.0));
                                ui.set_height(28.0);
                                ui.horizontal_centered(|ui| {
                                    ui.spacing_mut().item_spacing.x = 8.0;
                                    let (ic_rect, _) = ui.allocate_exact_size(
                                        Vec2::new(16.0, 16.0),
                                        Sense::hover(),
                                    );
                                    draw_icon(
                                        ui.painter(),
                                        ic_rect.center(),
                                        16.0,
                                        NavIcon::Search,
                                        theme::MUTED,
                                    );
                                    let key_w = if search_w > 360.0 { 26.0 } else { 0.0 };
                                    let edit_w = (search_w - 24.0 - 16.0 - 8.0 - key_w).max(60.0);
                                    let resp = ui.add(
                                        egui::TextEdit::singleline(&mut self.search_input)
                                            .id(search_id)
                                            .frame(egui::Frame::new())
                                            .hint_text(RichText::new(hint).color(theme::MUTED))
                                            .desired_width(edit_w)
                                            .margin(Margin::symmetric(0, 4)),
                                    );
                                    if search_w > 360.0 {
                                        ui.label(
                                            RichText::new("/")
                                                .color(theme::MUTED)
                                                .monospace()
                                                .size(11.0),
                                        );
                                    }
                                    resp
                                })
                                .inner
                            })
                            .inner;
                        if self.focus_search {
                            resp.request_focus();
                            self.focus_search = false;
                        }
                        if (resp.has_focus() || resp.lost_focus())
                            && ui.input(|i| i.key_pressed(egui::Key::Enter))
                        {
                            trigger_search = true;
                        }
                        ui.add_space((mid_w - search_w - pad).max(0.0) + 8.0);
                        if icon_button(ui, NavIcon::Download, "Downloads and updates").clicked() {
                            open_settings = true;
                        }
                    },
                );
            });
        if menu_clicked {
            self.toggle_sidebar(&ctx);
        }
        if trigger_search {
            match self.platform {
                Platform::YouTube => self.start_search(ctx.clone()),
                Platform::Twitch => self.start_twitch_search(&ctx),
                Platform::Kick => self.start_kick_search(&ctx),
            }
        }
        if let Some(p) = new_platform {
            self.switch_platform(p, &ctx);
        }
        if open_settings {
            self.switch_view(View::Settings, &ctx);
        }
    }

    fn render_sidebar(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let accent = theme::accent_for(self.platform);
        let collapsed = self.sidebar_is_collapsed(&ctx);
        let target_w = if collapsed { 64.0 } else { 216.0 };
        let width = ctx.animate_value_with_time(Id::unique("sidebar_anim_width"), target_w, 0.15);
        if (width - target_w).abs() > 0.25 {
            ctx.request_repaint();
        }
        let live_entries = self.sidebar_live_entries();
        let mut nav_click: Option<View> = None;
        let mut live_click: Option<SidebarLiveEntry> = None;
        let mut settings_click = false;
        let mut player_tooltip: Option<String> = None;
        let in_player = self.view == View::Player;
        let sections: &[(&str, &[(View, &str, NavIcon)])] = match self.platform {
            Platform::YouTube => &[
                (
                    "Browse",
                    &[
                        (View::Home, "Home", NavIcon::Home),
                        (View::Shorts, "Shorts", NavIcon::Shorts),
                        (View::Live, "Live", NavIcon::Live),
                    ],
                ),
                (
                    "Library",
                    &[
                        (View::Subscriptions, "Subscriptions", NavIcon::Follow),
                        (View::History, "History", NavIcon::History),
                        (View::Bookmarks, "Bookmarks", NavIcon::Bookmark),
                    ],
                ),
            ],
            Platform::Twitch => &[
                (
                    "Browse",
                    &[
                        (View::Home, "Live", NavIcon::Live),
                        (View::TwitchVideos, "Videos", NavIcon::Video),
                        (View::TwitchClips, "Clips", NavIcon::Clip),
                    ],
                ),
                (
                    "Library",
                    &[
                        (View::Subscriptions, "Following", NavIcon::Follow),
                        (View::History, "History", NavIcon::History),
                    ],
                ),
            ],
            Platform::Kick => &[
                ("Browse", &[(View::Home, "Live", NavIcon::Live)]),
                (
                    "Library",
                    &[
                        (View::Subscriptions, "Following", NavIcon::Follow),
                        (View::History, "History", NavIcon::History),
                    ],
                ),
            ],
        };
        egui::Panel::left("sidebar")
            .exact_size(width)
            .resizable(false)
            .frame(Frame::new().fill(theme::BG).inner_margin(Margin::symmetric(8, 10)))
            .show(ui, |ui| {
                let inner_w = ui.available_width();
                let top_h = (ui.available_height() - 44.0).max(80.0);
                egui::ScrollArea::vertical()
                    .max_height(top_h)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.set_width(inner_w);
                        ui.spacing_mut().item_spacing.y = 2.0;
                        for &(title, items) in sections {
                            section_head(ui, title, collapsed);
                            for &(view, label, icon) in items {
                                let resp = nav_item_button(
                                    ui,
                                    inner_w,
                                    label,
                                    icon,
                                    self.view == view,
                                    accent,
                                    collapsed,
                                );
                                let clicked = resp.clicked();
                                if collapsed {
                                    if in_player {
                                        if resp.hovered() {
                                            player_tooltip = Some(label.to_string());
                                        }
                                    } else {
                                        resp.on_hover_text(label);
                                    }
                                }
                                if clicked {
                                    nav_click = Some(view);
                                }
                            }
                        }
                        section_head(ui, "Following · live", collapsed);
                        if live_entries.is_empty() && !collapsed {
                            ui.add_space(2.0);
                            ui.label(
                                RichText::new("No live channels")
                                    .color(theme::MUTED)
                                    .size(11.5),
                            );
                            ui.add_space(4.0);
                        } else {
                            for (idx, entry) in live_entries.iter().enumerate() {
                                let resp = sidebar_live_button(
                                    ui,
                                    inner_w,
                                    &entry.label,
                                    accent,
                                    collapsed,
                                    idx,
                                );
                                let clicked = resp.clicked();
                                if collapsed {
                                    if in_player {
                                        if resp.hovered() {
                                            player_tooltip = Some(entry.label.clone());
                                        }
                                    } else {
                                        resp.on_hover_text(&entry.label);
                                    }
                                }
                                if clicked {
                                    live_click = Some(SidebarLiveEntry {
                                        label: entry.label.clone(),
                                        target: entry.target.clone(),
                                    });
                                }
                            }
                        }
                    });
                ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                    let resp = nav_item_button(
                        ui,
                        inner_w,
                        "Settings",
                        NavIcon::Settings,
                        self.view == View::Settings,
                        accent,
                        collapsed,
                    );
                    let clicked = resp.clicked();
                    if collapsed {
                        if in_player {
                            if resp.hovered() {
                                player_tooltip = Some("Settings".to_string());
                            }
                        } else {
                            resp.on_hover_text("Settings");
                        }
                    }
                    if clicked {
                        settings_click = true;
                    }
                });
            });
        if let Some(tip) = player_tooltip {
            // In the player the video is a native child HWND; show collapsed-menu
            // tooltips below the video rectangle (inside the controls/title area).
            let pos = egui::pos2(
                width + 12.0,
                (ctx.content_rect().max.y - 136.0).max(60.0),
            );
            egui::Area::new(Id::unique("player_sidebar_tooltip"))
                .order(egui::Order::Tooltip)
                .fixed_pos(pos)
                .interactable(false)
                .show(&ctx, |ui| {
                    Frame::new()
                        .fill(theme::SURFACE3)
                        .stroke(Stroke::new(1.0, theme::LINE))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(Margin::symmetric(8, 4))
                        .show(ui, |ui| {
                            ui.label(RichText::new(tip).color(theme::TEXT).size(12.5));
                        });
                });
        }
        if settings_click {
            self.switch_view(View::Settings, &ctx);
            return;
        }
        if let Some(view) = nav_click {
            self.switch_view(view, &ctx);
            return;
        }
        if let Some(entry) = live_click {
            match entry.target {
                SidebarLiveTarget::Twitch(login) => self.open_twitch_channel(login, &ctx),
                SidebarLiveTarget::YouTube { channel_id, title } => {
                    self.open_channel(channel_id, title, &ctx)
                }
                SidebarLiveTarget::Kick(item) => self.play_kick_item(item, false, &ctx),
            }
        }
    }
    fn render_toast(&self, ctx: &egui::Context) {
        let Some((msg, _)) = &self.toast else { return };
        let in_player = self.view == View::Player;
        egui::Area::new(Id::unique("toast"))
            .anchor(Align2::RIGHT_BOTTOM, Vec2::new(-16.0, -16.0))
            .order(egui::Order::Foreground)
            .interactable(false)
            .show(ctx, |ui| {
                Frame::new()
                    .fill(Color32::from_rgb(0x33, 0x33, 0x33))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::symmetric(16, 10))
                    .show(ui, |ui| {
                        ui.set_max_width(if in_player { 560.0 } else { 460.0 });
                        if in_player {
                            // Keep the toast in the controls/title area below the
                            // native video child window: one line only.
                            ui.add(
                                egui::Label::new(RichText::new(msg).color(TEXT).size(13.0))
                                    .truncate(),
                            );
                        } else {
                            ui.label(RichText::new(msg).color(TEXT).size(13.0));
                        }
                    });
            });
    }
}

impl eframe::App for YtLiteApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        BG.to_normalized_gamma_f32()
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.drain_messages(&ctx);

        let is_player = self.view == View::Player;
        let fullscreen = is_player && self.player_fullscreen;

        // '/' focuses search when not typing in an input
        if !fullscreen
            && !ctx.egui_wants_keyboard_input()
            && ctx.input(|i| i.key_pressed(egui::Key::Slash) && !i.modifiers.any())
        {
            self.focus_search = true;
        }
        if !fullscreen
            && !ctx.egui_wants_keyboard_input()
            && ctx.input(|i| (i.modifiers.ctrl || i.modifiers.command) && i.key_pressed(egui::Key::B))
        {
            self.toggle_sidebar(&ctx);
        }

        if !fullscreen {
            self.render_header(ui);
            self.render_sidebar(ui);
        }

        if is_player {
            egui::CentralPanel::default()
                .frame(Frame::new().fill(Color32::BLACK).inner_margin(Margin::ZERO))
                .show(ui, |ui| {
                    self.render_player_view(ui);
                });
        } else {
            if let Some(p) = &mut self.embedded {
                p.set_visible(false);
            }
            egui::CentralPanel::default()
                .frame(Frame::new().fill(BG).inner_margin(Margin {
                    left: 20,
                    right: 20,
                    top: 8,
                    bottom: 20,
                }))
                .show(ui, |ui| {
                    let mut scroll = egui::ScrollArea::vertical().auto_shrink([false, false]);
                    if self.scroll_top {
                        scroll = scroll.vertical_scroll_offset(0.0);
                        self.scroll_top = false;
                    }
                    scroll.show(ui, |ui| {
                        match self.view {
                            View::Settings => self.render_settings(ui),
                            View::Subscriptions if self.platform == Platform::Twitch => {
                                self.render_twitch_following(ui)
                            }
                            View::Subscriptions if self.platform == Platform::Kick => {
                                self.render_kick_following(ui)
                            }
                            View::Subscriptions => self.render_subscriptions(ui),
                            View::Home if self.platform == Platform::Twitch => {
                                self.render_twitch_home(ui)
                            }
                            View::Home if self.platform == Platform::Kick => {
                                self.render_kick_home(ui)
                            }
                            View::TwitchVideos => self.render_twitch_videos(ui),
                            View::TwitchClips => self.render_twitch_clips(ui),
                            View::History if self.platform == Platform::Twitch => {
                                self.render_twitch_history(ui)
                            }
                            View::History if self.platform == Platform::Kick => {
                                self.render_kick_history(ui)
                            }
                            View::Search if self.platform == Platform::Kick => {
                                self.render_kick_search(ui)
                            }
                            View::Channel if self.platform == Platform::Twitch => {
                                self.render_twitch_channel(ui)
                            }
                            _ if self.platform == Platform::Twitch => {
                                self.render_twitch_home(ui)
                            }
                            _ if self.platform == Platform::Kick => self.render_kick_home(ui),
                            _ => self.render_video_view(ui),
                        }
                        ui.add_space(20.0);
                    });
                });
        }

        self.run_pending_action(&ctx);
        self.run_twitch_card_action(&ctx);
        self.run_kick_card_action(&ctx);
        self.render_toast(&ctx);
    }
}

fn draw_icon(
    painter: &egui::Painter,
    center: egui::Pos2,
    size: f32,
    icon: NavIcon,
    color: Color32,
) {
    let s = size * 0.5;
    let st = Stroke::new((size * 0.085).max(1.4), color);
    let p = |x: f32, y: f32| egui::pos2(center.x + x * s, center.y + y * s);
    let seg = |x1: f32, y1: f32, x2: f32, y2: f32| {
        painter.line_segment([p(x1, y1), p(x2, y2)], st);
    };
    let curve = |pts: &[(f32, f32)]| {
        let v: Vec<egui::Pos2> = pts.iter().map(|(x, y)| p(*x, *y)).collect();
        painter.add(Shape::line(v, st));
    };
    match icon {
        NavIcon::Menu => {
            seg(-0.8, -0.55, 0.8, -0.55);
            seg(-0.8, 0.0, 0.8, 0.0);
            seg(-0.8, 0.55, 0.8, 0.55);
        }
        NavIcon::Search => {
            painter.circle_stroke(p(-0.15, -0.15), s * 0.55, st);
            seg(0.25, 0.25, 0.82, 0.82);
        }
        NavIcon::Download => {
            seg(0.0, -0.8, 0.0, 0.25);
            seg(-0.35, -0.1, 0.0, 0.25);
            seg(0.35, -0.1, 0.0, 0.25);
            seg(-0.75, 0.7, 0.75, 0.7);
        }
        NavIcon::Home => {
            curve(&[
                (-0.85, -0.05),
                (0.0, -0.8),
                (0.85, -0.05),
                (0.85, 0.75),
                (0.28, 0.75),
                (0.28, 0.18),
                (-0.28, 0.18),
                (-0.28, 0.75),
                (-0.85, 0.75),
                (-0.85, -0.05),
            ]);
        }
        NavIcon::Shorts => {
            painter.rect_stroke(
                egui::Rect::from_center_size(center, Vec2::new(size * 0.58, size * 0.96)),
                CornerRadius::same(4),
                st,
                egui::StrokeKind::Inside,
            );
            curve(&[(-0.08, -0.22), (0.22, 0.0), (-0.08, 0.22), (-0.08, -0.22)]);
        }
        NavIcon::Live => {
            painter.circle_filled(center, s * 0.22, color);
            seg(-0.5, -0.42, -0.5, 0.42);
            seg(0.5, -0.42, 0.5, 0.42);
            curve(&[(-0.82, -0.22), (-0.9, 0.0), (-0.82, 0.22)]);
            curve(&[(0.82, -0.22), (0.9, 0.0), (0.82, 0.22)]);
        }
        NavIcon::Follow => {
            curve(&[
                (-0.8, -0.12),
                (-0.78, -0.5),
                (-0.42, -0.72),
                (-0.12, -0.42),
                (0.0, -0.18),
                (0.12, -0.42),
                (0.42, -0.72),
                (0.78, -0.5),
                (0.8, -0.12),
                (0.0, 0.78),
                (-0.8, -0.12),
            ]);
        }
        NavIcon::Video => {
            painter.rect_stroke(
                egui::Rect::from_min_max(p(-0.85, -0.55), p(0.2, 0.55)),
                CornerRadius::same(2),
                st,
                egui::StrokeKind::Inside,
            );
            curve(&[(0.3, -0.12), (0.85, -0.48), (0.85, 0.48), (0.3, 0.12)]);
        }
        NavIcon::Clip => {
            seg(-0.55, -0.55, 0.55, 0.55);
            seg(0.55, -0.55, -0.55, 0.55);
        }
        NavIcon::History => {
            painter.circle_stroke(center, s * 0.75, st);
            seg(0.0, 0.0, 0.0, -0.4);
            seg(0.0, 0.0, 0.35, 0.22);
        }
        NavIcon::Bookmark => {
            curve(&[
                (-0.5, -0.8),
                (0.5, -0.8),
                (0.5, 0.8),
                (0.0, 0.35),
                (-0.5, 0.8),
                (-0.5, -0.8),
            ]);
        }
        NavIcon::Settings => {
            painter.circle_stroke(center, s * 0.32, st);
            for (x, y) in [(0.0, -1.0), (0.7, -0.7), (1.0, 0.0), (0.7, 0.7), (0.0, 1.0), (-0.7, 0.7), (-1.0, 0.0), (-0.7, -0.7)] {
                painter.line_segment([p(x * 0.55, y * 0.55), p(x * 0.82, y * 0.82)], st);
            }
        }
    }
}

fn icon_button(ui: &mut egui::Ui, icon: NavIcon, tooltip: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(36.0, 36.0), Sense::click());
    let hovered = resp.hovered();
    let color = if hovered { theme::TEXT } else { theme::MUTED };
    if hovered {
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(theme::RADIUS_ITEM),
            theme::SURFACE2,
        );
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    draw_icon(ui.painter(), rect.center(), 18.0, icon, color);
    resp.on_hover_text(tooltip)
}

fn section_head(ui: &mut egui::Ui, title: &str, collapsed: bool) {
    if collapsed {
        ui.add_space(6.0);
        let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 13.0), Sense::hover());
        ui.painter().line_segment(
            [
                egui::pos2(rect.min.x + 10.0, rect.center().y),
                egui::pos2(rect.max.x - 10.0, rect.center().y),
            ],
            Stroke::new(1.0, theme::LINE),
        );
    } else {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.add_space(7.0);
            ui.label(
                RichText::new(title.to_uppercase())
                    .color(theme::MUTED)
                    .size(11.0)
                    .strong(),
            );
        });
        ui.add_space(2.0);
    }
}

fn nav_item_button(
    ui: &mut egui::Ui,
    width: f32,
    label: &str,
    icon: NavIcon,
    active: bool,
    accent: Color32,
    collapsed: bool,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 38.0), Sense::click());
    let hovered = resp.hovered();
    let fill = if resp.is_pointer_button_down_on() {
        theme::SURFACE3
    } else if hovered || active {
        if active {
            theme::SURFACE3
        } else {
            theme::SURFACE2
        }
    } else {
        Color32::TRANSPARENT
    };
    ui.painter()
        .rect_filled(rect, CornerRadius::same(theme::RADIUS_ITEM), fill);
    if active {
        let bar = egui::Rect::from_min_size(
            egui::pos2(rect.min.x, rect.min.y + 9.0),
            Vec2::new(3.0, rect.height() - 18.0),
        );
        ui.painter().rect_filled(bar, CornerRadius::same(2), accent);
    }
    let color = if active || hovered {
        theme::TEXT
    } else {
        Color32::from_rgb(0xd0, 0xd0, 0xd0)
    };
    let icon_center = if collapsed {
        rect.center()
    } else {
        egui::pos2(rect.min.x + 20.0, rect.center().y)
    };
    draw_icon(ui.painter(), icon_center, 18.0, icon, color);
    if !collapsed {
        ui.painter().text(
            egui::pos2(rect.min.x + 40.0, rect.center().y),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(14.0),
            color,
        );
    }
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

fn sidebar_live_button(
    ui: &mut egui::Ui,
    width: f32,
    label: &str,
    accent: Color32,
    collapsed: bool,
    _idx: usize,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 38.0), Sense::click());
    let hovered = resp.hovered();
    if hovered {
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(theme::RADIUS_ITEM),
            theme::SURFACE2,
        );
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let av_center = if collapsed {
        rect.center()
    } else {
        egui::pos2(rect.min.x + 18.0, rect.center().y)
    };
    ui.painter().circle_filled(
        av_center,
        11.0,
        avatar_color_for(label),
    );
    let initial = label
        .chars()
        .find(|c| c.is_alphanumeric())
        .unwrap_or('?')
        .to_uppercase()
        .next()
        .unwrap_or('?');
    ui.painter().text(
        av_center,
        Align2::CENTER_CENTER,
        initial.to_string(),
        FontId::proportional(10.0),
        Color32::WHITE,
    );
    ui.painter()
        .circle_filled(egui::pos2(av_center.x + 8.0, av_center.y + 8.0), 3.5, accent);
    if !collapsed {
        ui.painter().text(
            egui::pos2(rect.min.x + 40.0, rect.center().y),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(13.5),
            if hovered { theme::TEXT } else { Color32::from_rgb(0xd0, 0xd0, 0xd0) },
        );
    }
    resp
}

fn avatar_color_for(name: &str) -> Color32 {
    const COLORS: [Color32; 8] = [
        Color32::from_rgb(0x3b, 0x4a, 0x6b),
        Color32::from_rgb(0x5a, 0x3d, 0x6b),
        Color32::from_rgb(0x3d, 0x62, 0x52),
        Color32::from_rgb(0x6b, 0x4f, 0x33),
        Color32::from_rgb(0x4d, 0x4a, 0x3a),
        Color32::from_rgb(0x63, 0x3b, 0x45),
        Color32::from_rgb(0x35, 0x5b, 0x68),
        Color32::from_rgb(0x4a, 0x44, 0x6b),
    ];
    let mut h: u64 = 1469598103934665603;
    for b in name.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(1099511628211);
    }
    COLORS[(h as usize) % COLORS.len()]
}

fn version_parts(version: &str) -> Vec<u64> {
    version
        .split(|c: char| !c.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .filter_map(|part| part.parse::<u64>().ok())
        .collect()
}

fn version_is_newer(latest: &str, installed: &str) -> bool {
    let mut a = version_parts(latest);
    let mut b = version_parts(installed);
    if a.is_empty() || b.is_empty() {
        return false;
    }
    let len = a.len().max(b.len());
    a.resize(len, 0);
    b.resize(len, 0);
    a > b
}

async fn fetch_latest_github_release(
    http: &reqwest::Client,
    repo: &str,
) -> Result<String, String> {
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let resp = http
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| format!("Could not reach GitHub: {e}"))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!(
            "GitHub returned HTTP {} for {repo}",
            status.as_u16()
        ));
    }
    let value: serde_json::Value = serde_json::from_str(&text)
        .map_err(|_| format!("Unexpected GitHub response for {repo}"))?;
    let tag = value
        .get("tag_name")
        .and_then(|v| v.as_str())
        .ok_or_else(|| format!("Unexpected GitHub response for {repo}: missing tag_name"))?;
    Ok(tag.trim_start_matches('v').to_string())
}

fn styled_button(label: &str) -> egui::Button<'_> {
    // Let theme visuals drive inactive / hovered / active fill & border so buttons respond crisply.
    egui::Button::new(RichText::new(label).color(TEXT).size(13.5))
        .corner_radius(CornerRadius::same(8))
        .min_size(Vec2::new(0.0, 32.0))
}

fn accent_button(label: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(label).color(Color32::WHITE).strong().size(13.5))
        .fill(Color32::from_rgb(0xc8, 0x28, 0x28))
        .stroke(Stroke::new(1.0, Color32::from_rgb(0xe8, 0x45, 0x45)))
        .corner_radius(CornerRadius::same(8))
        .min_size(Vec2::new(0.0, 32.0))
}

fn apply_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG;
    visuals.window_fill = Color32::from_rgb(0x18, 0x18, 0x18);
    visuals.window_stroke = Stroke::new(1.0, BORDER);
    visuals.extreme_bg_color = SURFACE;
    visuals.interact_cursor = Some(egui::CursorIcon::PointingHand);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    visuals.widgets.inactive.bg_fill = Color32::from_rgb(0x20, 0x20, 0x20);
    visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(0x20, 0x20, 0x20);
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, Color32::from_rgb(0x3f, 0x3f, 0x3f));
    visuals.widgets.inactive.corner_radius = CornerRadius::same(8);
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(0x36, 0x36, 0x36);
    visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(0x36, 0x36, 0x36);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, Color32::from_rgb(0x78, 0x78, 0x78));
    visuals.widgets.hovered.expansion = 0.0;
    visuals.widgets.active.bg_fill = Color32::from_rgb(0x4c, 0x4c, 0x4c);
    visuals.widgets.active.weak_bg_fill = Color32::from_rgb(0x4c, 0x4c, 0x4c);
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, Color32::from_rgb(0xa0, 0xa0, 0xa0));
    visuals.widgets.active.expansion = 0.0;
    visuals.selection.bg_fill = Color32::from_rgb(0x3e, 0xa6, 0xff).linear_multiply(0.35);
    visuals.selection.stroke = Stroke::new(1.0, Color32::from_rgb(0x3e, 0xa6, 0xff));
    visuals.override_text_color = Some(TEXT);
    ctx.set_visuals(visuals);
}

fn decode_thumbnail(bytes: &[u8]) -> Option<ColorImage> {
    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    Some(ColorImage::from_rgba_unmultiplied(size, img.as_raw()))
}

fn load_app_icon() -> Option<egui::IconData> {
    let png = include_bytes!("../assets/icon.png");
    let img = image::load_from_memory(png).ok()?.to_rgba8();
    let (width, height) = img.dimensions();
    Some(egui::IconData {
        rgba: img.into_raw(),
        width,
        height,
    })
}

/// Explicitly set both Windows title-bar and taskbar icons from the embedded .ico resource.
#[cfg(windows)]
fn apply_windows_icon(hwnd: *mut std::ffi::c_void) {
    use std::ffi::c_void;
    const IMAGE_ICON: u32 = 1;
    const LR_DEFAULTCOLOR: u32 = 0;
    const WM_SETICON: u32 = 0x0080;
    const ICON_SMALL: usize = 0;
    const ICON_BIG: usize = 1;
    const SM_CXICON: i32 = 11;
    const SM_CXSMICON: i32 = 49;

    extern "system" {
        fn GetModuleHandleW(module_name: *const u16) -> *mut c_void;
        fn LoadImageW(
            instance: *mut c_void,
            name: *const u16,
            image_type: u32,
            cx: i32,
            cy: i32,
            flags: u32,
        ) -> *mut c_void;
        fn GetSystemMetrics(index: i32) -> i32;
        fn SendMessageW(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> isize;
    }

    unsafe {
        let module = GetModuleHandleW(std::ptr::null());
        let resource_id = 1usize as *const u16;
        for (which, metric) in [(ICON_BIG, SM_CXICON), (ICON_SMALL, SM_CXSMICON)] {
            let size = GetSystemMetrics(metric);
            let icon = LoadImageW(
                module,
                resource_id,
                IMAGE_ICON,
                size,
                size,
                LR_DEFAULTCOLOR,
            );
            if !icon.is_null() {
                SendMessageW(hwnd, WM_SETICON, which, icon as isize);
            }
        }
    }
}

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn format_duration(total: f64) -> String {
    let s = total.floor() as u64;
    let h = s / 3600;
    let m = (s % 3600) / 60;
    if h > 0 {
        format!("{h}:{m:02}:{:02}", s % 60)
    } else {
        format!("{m}:{:02}", s % 60)
    }
}

fn format_compact(n: u64) -> String {
    if n >= 1_000_000_000 {
        format!("{:.1}B", n as f64 / 1_000_000_000.0)
    } else if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        if n >= 10_000 {
            format!("{}K", n / 1_000)
        } else {
            format!("{:.1}K", n as f64 / 1_000.0)
        }
    } else {
        n.to_string()
    }
}

fn format_ago(unix: i64) -> String {
    let diff = unix_now() - unix;
    if diff < 60 {
        return "just now".into();
    }
    let units = [
        ("year", 31_536_000),
        ("month", 2_592_000),
        ("week", 604_800),
        ("day", 86_400),
        ("hour", 3_600),
        ("minute", 60),
    ];
    for (name, size) in units {
        if diff >= size {
            let count = diff / size;
            return if count == 1 {
                format!("1 {name} ago")
            } else {
                format!("{count} {name}s ago")
            };
        }
    }
    "just now".into()
}

pub(crate) fn is_short(video: &Video) -> bool {
    !video.is_live
        && !video.is_upcoming
        && (video.is_short || video.duration.is_some_and(|d| d <= 60.0))
}

fn format_meta(video: &Video) -> String {
    let mut parts = Vec::new();
    if video.is_upcoming {
        parts.push("Upcoming stream".into());
    } else if let Some(v) = video.view_count {
        if video.is_live {
            parts.push(format!("{} watching", format_compact(v)));
        } else {
            parts.push(format!("{} views", format_compact(v)));
        }
    } else if video.is_live {
        parts.push("Live now".into());
    }
    if let Some(p) = video.published {
        parts.push(format_ago(p));
    }
    parts.join(" · ")
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_tool_versions() {
        assert!(version_is_newer("2026.12.12", "2026.11.30"));
        assert!(version_is_newer("2.9.10", "2.8.99"));
        assert!(!version_is_newer("2.9.10", "2.9.10"));
        assert!(!version_is_newer("2.9.10", "2.10.0"));
        assert!(!version_is_newer("nonsense", "2.9.10"));
        assert!(!version_is_newer("2.9.10", ""));
    }
}

fn startup_log_path() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join(APP_DIR_NAME)
        .join("startup.log")
}

fn log_startup(msg: &str) {
    let path = startup_log_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let line = format!("[{}] {msg}\n", unix_now());
    use std::io::Write;
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = f.write_all(line.as_bytes());
    }
}

fn show_error_dialog(title: &str, message: &str) {
    log_startup(&format!("{title}: {message}"));
    #[cfg(windows)]
    {
        extern "system" {
            fn MessageBoxW(
                hwnd: *mut std::ffi::c_void,
                text: *const u16,
                caption: *const u16,
                utype: u32,
            ) -> i32;
        }
        const MB_OK: u32 = 0x0;
        const MB_ICONERROR: u32 = 0x10;
        let text: Vec<u16> = message.encode_utf16().chain(std::iter::once(0)).collect();
        let cap: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            MessageBoxW(std::ptr::null_mut(), text.as_ptr(), cap.as_ptr(), MB_OK | MB_ICONERROR);
        }
    }
    #[cfg(not(windows))]
    {
        eprintln!("{title}: {message}");
    }
}

fn build_viewport() -> egui::ViewportBuilder {
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Xlite Player")
        .with_inner_size([1180.0, 760.0])
        .with_min_inner_size([640.0, 420.0]);
    if let Some(icon) = load_app_icon() {
        viewport = viewport.with_icon(Arc::new(icon));
    }
    viewport
}

fn build_wgpu_options(use_vulkan: bool) -> eframe::egui_wgpu::WgpuConfiguration {
    let mut cfg = eframe::egui_wgpu::WgpuConfiguration::default();
    if cfg!(windows) && !use_vulkan {
        if let eframe::egui_wgpu::WgpuSetup::CreateNew(ref mut create_new) = cfg.wgpu_setup {
            // Avoid probing Vulkan on Windows: older Intel drivers (igvk64.dll) can segfault
            // natively during instance initialization before Rust can catch or log anything.
            create_new.instance_descriptor.backends = eframe::wgpu::Backends::DX12;
        }
    }
    cfg
}

fn main() {
    // Capture panics into startup.log + a native dialog instead of silently exiting.
    std::panic::set_hook(Box::new(|info| {
        let msg = format!("{info}");
        show_error_dialog(
            "Xlite Player failed to start",
            &format!("{msg}\n\nLog: {}", startup_log_path().display()),
        );
    }));

    let args: Vec<String> = std::env::args().collect();
    let force_gl = args.iter().any(|a| a == "--gl");
    let force_dx12 = args.iter().any(|a| a == "--dx12");
    let force_vulkan = args.iter().any(|a| a == "--vulkan");
    let saved_gl = if !force_gl && !force_dx12 && !force_vulkan {
        dirs::data_dir()
            .and_then(|d| fs::read(d.join(APP_DIR_NAME).join("data.json")).ok())
            .and_then(|b| serde_json::from_slice::<Data>(&b).ok())
            .is_some_and(|d| d.settings.renderer == "gl")
    } else {
        false
    };
    let primary = if force_gl || saved_gl {
        eframe::Renderer::Glow
    } else {
        eframe::Renderer::Wgpu
    };

    let options = eframe::NativeOptions {
        viewport: build_viewport(),
        renderer: primary,
        wgpu_options: build_wgpu_options(force_vulkan),
        ..Default::default()
    };

    if let Err(err) = eframe::run_native(
        "Xlite Player",
        options,
        Box::new(|cc| match YtLiteApp::new(cc) {
            Ok(app) => Ok(Box::new(app)),
            Err(e) => Err(e.into()),
        }),
    ) {
        log_startup(&format!("Renderer {primary:?} failed: {err}"));
        // Respawn with --gl instead of creating a second winit EventLoop in the same process.
        if !force_gl && !force_dx12 && !force_vulkan {
            if let Ok(exe) = std::env::current_exe() {
                if std::process::Command::new(exe).arg("--gl").spawn().is_ok() {
                    return;
                }
            }
        }
        show_error_dialog(
            "Xlite Player could not start",
            &format!("{err}\n\nLog: {}", startup_log_path().display()),
        );
    }
}
//! Twitch views and state. Kept separate from the YouTube Video/recommendation pipeline.

use crate::*;
use crate::ui_cards::{CardActionKind, CardMenu, CardPlatform, CardView};
use eframe::egui::{
    self, Align, Color32, CornerRadius, Frame, Layout, Margin, RichText, Sense, Stroke, Vec2,
};
use futures::{stream, StreamExt};
use std::time::{Duration, Instant};

const FOLLOWED_MEDIA_LIMIT: usize = 120;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TwitchChannelTab {
    Live,
    Videos,
    Clips,
}

#[derive(Clone, Debug)]
pub struct TwitchChannelState {
    pub login: String,
    pub profile: Option<twitch::ChannelProfile>,
    pub status: Option<twitch::StreamStatus>,
    pub loading_profile: bool,
    pub error_profile: String,
    pub profile_seq: u64,
    pub tab: TwitchChannelTab,
    pub videos: Vec<twitch::TwitchItem>,
    pub clips: Vec<twitch::TwitchItem>,
    pub videos_loaded: bool,
    pub clips_loaded: bool,
    pub list_loading: bool,
    pub list_error: String,
    pub list_seq: u64,
    pub videos_limit: usize,
    pub clips_limit: usize,
}

impl TwitchChannelState {
    fn new(login: String) -> Self {
        Self {
            login,
            profile: None,
            status: None,
            loading_profile: false,
            error_profile: String::new(),
            profile_seq: 0,
            tab: TwitchChannelTab::Live,
            videos: Vec::new(),
            clips: Vec::new(),
            videos_loaded: false,
            clips_loaded: false,
            list_loading: false,
            list_error: String::new(),
            list_seq: 0,
            videos_limit: 30,
            clips_limit: 30,
        }
    }
}

#[derive(Clone, Debug)]
pub struct TwitchActive {
    pub item: twitch::TwitchItem,
    pub audio_only: bool,
    pub resolving: bool,
}

pub enum TwitchCardAction {
    Play(twitch::TwitchItem, bool),
    OpenChannel(String),
    CopyUrl(String),
    ToggleFollow(String),
    HideRecommended(String),
}

pub struct TwitchState {
    pub playing: Option<TwitchActive>,
    pub resolve_seq: u64,
    pub proxy: Option<twitch_hls::HlsProxy>,
    pub last_error: Option<String>,

    pub statuses: HashMap<String, twitch::StreamStatus>,
    pub status_loading: bool,
    pub status_error: String,
    pub status_seq: u64,
    pub last_refresh: Option<Instant>,

    pub recommended: Vec<twitch::TwitchItem>,
    pub rec_loading: bool,
    pub rec_error: String,
    pub rec_seq: u64,
    pub rec_last_refresh: Option<Instant>,
    pub category_filter: Option<String>,

    pub followed_videos: Vec<twitch::TwitchItem>,
    pub followed_clips: Vec<twitch::TwitchItem>,
    pub vod_loading: bool,
    pub clip_loading: bool,
    pub vod_loaded: bool,
    pub clip_loaded: bool,
    pub vod_error: String,
    pub clip_error: String,
    pub followed_media_seq: u64,

    pub channel: Option<TwitchChannelState>,
    pub card_action: Option<TwitchCardAction>,

    pub watch_progress: f64,
    pub watch_last_tick: Option<Instant>,
    pub watch_recorded: bool,
}

impl Default for TwitchState {
    fn default() -> Self {
        Self {
            playing: None,
            resolve_seq: 0,
            proxy: None,
            last_error: None,
            statuses: HashMap::new(),
            status_loading: false,
            status_error: String::new(),
            status_seq: 0,
            last_refresh: None,
            recommended: Vec::new(),
            rec_loading: false,
            rec_error: String::new(),
            rec_seq: 0,
            rec_last_refresh: None,
            category_filter: None,
            followed_videos: Vec::new(),
            followed_clips: Vec::new(),
            vod_loading: false,
            clip_loading: false,
            vod_loaded: false,
            clip_loaded: false,
            vod_error: String::new(),
            clip_error: String::new(),
            followed_media_seq: 0,
            channel: None,
            card_action: None,
            watch_progress: 0.0,
            watch_last_tick: None,
            watch_recorded: false,
        }
    }
}

impl TwitchState {
    pub fn reset_playback(&mut self) {
        self.resolve_seq = self.resolve_seq.wrapping_add(1);
        self.playing = None;
        self.proxy = None;
        self.watch_progress = 0.0;
        self.watch_last_tick = None;
        self.watch_recorded = false;
        self.card_action = None;
    }

    pub fn clear_channel(&mut self) {
        self.channel = None;
    }

    pub fn is_resolving(&self) -> bool {
        self.playing.as_ref().is_some_and(|p| p.resolving)
    }

    pub fn ad_break(&self) -> bool {
        self.proxy
            .as_ref()
            .is_some_and(|p| p.ad_active.load(std::sync::atomic::Ordering::Relaxed))
    }
}

fn twitch_accent_button(label: &str) -> egui::Button<'_> {
    egui::Button::new(
        RichText::new(label)
            .color(Color32::WHITE)
            .strong()
            .size(13.5),
    )
    .fill(Color32::from_rgb(0x7e, 0x22, 0xce))
    .stroke(Stroke::new(1.0, TWITCH_ACCENT))
    .corner_radius(CornerRadius::same(8))
    .min_size(Vec2::new(0.0, 32.0))
}

impl YtLiteApp {
    pub(crate) fn twitch_is_followed(&self, login: &str) -> bool {
        self.data.twitch.follows.iter().any(|l| l == login)
    }

    pub(crate) fn start_twitch_search(&mut self, ctx: &egui::Context) {
        let input = self.search_input.trim().to_string();
        match twitch::parse_channel_input(&input) {
            Ok(login) => self.play_twitch_login(login, false, ctx),
            Err(e) => {
                self.twitch.last_error = Some(e.clone());
                self.show_toast(e, 6000, ctx);
            }
        }
    }

    pub(crate) fn play_twitch_login(
        &mut self,
        login: String,
        audio_only: bool,
        ctx: &egui::Context,
    ) {
        let item = twitch::TwitchItem {
            kind: Some(twitch::TwitchMediaKind::Live),
            id: login.clone(),
            login: login.clone(),
            display_name: login,
            title: "Resolving live stream…".into(),
            live: true,
            ..Default::default()
        };
        self.play_twitch_item(item, audio_only, ctx);
    }

    pub(crate) fn play_twitch_item(
        &mut self,
        item: twitch::TwitchItem,
        audio_only: bool,
        ctx: &egui::Context,
    ) {
        if !self.ensure_embedded(ctx) {
            return;
        }
        self.twitch.proxy = None;
        self.twitch.resolve_seq = self.twitch.resolve_seq.wrapping_add(1);
        let seq = self.twitch.resolve_seq;
        if let Some(p) = &mut self.embedded {
            p.stop();
            p.state.error = None;
            p.state.loading = false;
            p.state.ended = false;
            p.state.active = false;
        }
        if self.view != View::Player {
            self.player_prev_view = self.view;
        }
        self.playing_video = None;
        self.related_videos.clear();
        self.related_error.clear();
        self.seek_drag = None;
        self.autoplay_fired_for = None;
        self.seek_preview.reset();
        self.twitch.last_error = None;
        self.twitch.watch_progress = 0.0;
        self.twitch.watch_last_tick = None;
        self.twitch.watch_recorded = false;
        self.twitch.playing = Some(TwitchActive {
            item: item.clone(),
            audio_only,
            resolving: true,
        });
        self.player_sidebar_collapsed = true;
        self.narrow_sidebar_expanded = false;
        self.view = View::Player;
        self.shown = PAGE;
        self.scroll_top = true;

        let http = self.http.clone();
        let tx = self.tx.clone();
        let repaint = ctx.clone();
        let max_res = self.data.settings.max_res.clone();
        match item.kind() {
            twitch::TwitchMediaKind::Live => {
                let login = item.login.clone();
                self.rt.spawn(async move {
                    let result = twitch::resolve_stream(&http, &login).await;
                    let _ = tx.send(Msg::TwitchResolved {
                        seq,
                        audio_only,
                        result,
                    });
                    repaint.request_repaint();
                });
            }
            twitch::TwitchMediaKind::Vod => {
                let id = item.id.clone();
                self.rt.spawn(async move {
                    let url = twitch::resolve_vod(&http, &id, &max_res, audio_only).await;
                    let _ = tx.send(Msg::TwitchVodResolved { seq, url });
                    repaint.request_repaint();
                });
            }
            twitch::TwitchMediaKind::Clip => {
                let slug = item.id.clone();
                self.rt.spawn(async move {
                    let url = twitch::resolve_clip(&http, &slug, &max_res).await;
                    let _ = tx.send(Msg::TwitchClipResolved { seq, url });
                    repaint.request_repaint();
                });
            }
        }
    }

    pub(crate) fn on_twitch_resolved(
        &mut self,
        seq: u64,
        audio_only: bool,
        result: Result<twitch::ResolvedStream, String>,
        ctx: &egui::Context,
    ) {
        if seq != self.twitch.resolve_seq || self.twitch.playing.is_none() {
            return;
        }
        match result {
            Ok(resolved) => {
                let variant = twitch::pick_variant(
                    &resolved.variants,
                    &self.data.settings.max_res,
                    audio_only,
                );
                let Some(variant) = variant else {
                    let msg = if audio_only {
                        format!("{} has no audio-only variant", resolved.display_name)
                    } else {
                        format!("{} has no playable video variant", resolved.display_name)
                    };
                    self.fail_twitch_resolve(msg, ctx);
                    return;
                };
                let proxy = if self.data.settings.twitch_ad_filter {
                    match twitch_hls::HlsProxy::start(
                        self.rt.handle(),
                        self.http.clone(),
                        variant.url.clone(),
                    ) {
                        Ok(p) => Some(p),
                        Err(e) => {
                            self.fail_twitch_resolve(e, ctx);
                            return;
                        }
                    }
                } else {
                    None
                };
                let url = proxy
                    .as_ref()
                    .map(|p| p.url.clone())
                    .unwrap_or_else(|| variant.url.clone());
                let settings = self.data.settings.clone();
                if let Some(p) = &mut self.embedded {
                    p.load_stream(&settings, &url, audio_only);
                }
                self.twitch.proxy = proxy;
                if let Some(active) = &mut self.twitch.playing {
                    active.item.kind = Some(twitch::TwitchMediaKind::Live);
                    active.item.id = resolved.login.clone();
                    active.item.login = resolved.login;
                    active.item.display_name = resolved.display_name;
                    active.item.title = if resolved.title.is_empty() {
                        "Live stream".into()
                    } else {
                        resolved.title
                    };
                    active.item.category = resolved.category;
                    active.item.live = true;
                    active.item.thumbnail = twitch::thumbnail_url(&active.item.login);
                    active.audio_only = audio_only;
                    active.resolving = false;
                }
                self.twitch.watch_progress = 0.0;
                self.twitch.watch_last_tick = None;
                self.twitch.watch_recorded = false;
                self.seek_preview.reset();
            }
            Err(e) => self.fail_twitch_resolve(e, ctx),
        }
    }

    pub(crate) fn on_twitch_vod_resolved(
        &mut self,
        seq: u64,
        result: Result<String, String>,
        ctx: &egui::Context,
    ) {
        if seq != self.twitch.resolve_seq {
            return;
        }
        let Some(active) = self.twitch.playing.clone() else {
            return;
        };
        if active.item.kind() != twitch::TwitchMediaKind::Vod {
            return;
        }
        match result {
            Ok(url) => {
                let settings = self.data.settings.clone();
                if let Some(p) = &mut self.embedded {
                    p.load_media(&settings, &url, active.audio_only);
                }
                if let Some(a) = &mut self.twitch.playing {
                    a.resolving = false;
                }
                self.seek_preview.reset();
                if let Some(seek_url) = active.item.seek_previews_url.as_deref() {
                    self.start_twitch_storyboard(seek_url, ctx);
                }
                self.twitch.watch_progress = 0.0;
                self.twitch.watch_last_tick = None;
                self.twitch.watch_recorded = false;
            }
            Err(e) => self.fail_twitch_resolve(e, ctx),
        }
    }

    pub(crate) fn on_twitch_clip_resolved(
        &mut self,
        seq: u64,
        result: Result<String, String>,
        ctx: &egui::Context,
    ) {
        if seq != self.twitch.resolve_seq {
            return;
        }
        let Some(active) = self.twitch.playing.clone() else {
            return;
        };
        if active.item.kind() != twitch::TwitchMediaKind::Clip {
            return;
        }
        match result {
            Ok(url) => {
                let settings = self.data.settings.clone();
                if let Some(p) = &mut self.embedded {
                    p.load_media(&settings, &url, active.audio_only);
                }
                if let Some(a) = &mut self.twitch.playing {
                    a.resolving = false;
                }
                self.seek_preview.reset();
                self.twitch.watch_progress = 0.0;
                self.twitch.watch_last_tick = None;
                self.twitch.watch_recorded = false;
            }
            Err(e) => self.fail_twitch_resolve(e, ctx),
        }
    }

    fn fail_twitch_resolve(&mut self, msg: String, ctx: &egui::Context) {
        self.twitch.playing = None;
        self.twitch.proxy = None;
        self.twitch.last_error = Some(msg.clone());
        self.show_toast(msg, 10000, ctx);
        let back = self.player_prev_view;
        self.switch_view(back, ctx);
    }

    pub(crate) fn replay_twitch(&mut self, ctx: &egui::Context) {
        let Some(active) = self.twitch.playing.clone() else {
            return;
        };
        self.play_twitch_item(active.item, active.audio_only, ctx);
    }

    pub(crate) fn toggle_twitch_follow(&mut self, login: &str, ctx: &egui::Context) {
        let res = self.store.update(|d| d.toggle_twitch_follow(login));
        match res {
            Ok(followed) => {
                self.data = self.store.snapshot();
                if !followed {
                    self.twitch.statuses.remove(login);
                }
                self.twitch.last_refresh = None;
                self.twitch.vod_loaded = false;
                self.twitch.clip_loaded = false;
                self.show_toast(
                    if followed {
                        format!("Following {login} on Twitch")
                    } else {
                        format!("Unfollowed {login} on Twitch")
                    },
                    3000,
                    ctx,
                );
            }
            Err(e) => self.show_toast(e, 8000, ctx),
        }
    }

    pub(crate) fn refresh_twitch_follows(&mut self, ctx: &egui::Context, manual: bool) {
        if self.platform != Platform::Twitch {
            return;
        }
        let now = Instant::now();
        if let Some(last) = self.twitch.last_refresh {
            if now.duration_since(last) < Duration::from_secs(60) {
                if manual {
                    self.show_toast(
                        "Twitch status refreshes at most once every 60 seconds",
                        3500,
                        ctx,
                    );
                }
                return;
            }
        }
        let follows = self.data.twitch.follows.clone();
        if follows.is_empty() {
            self.twitch.statuses.clear();
            self.twitch.status_loading = false;
            self.twitch.status_error.clear();
            return;
        }
        self.twitch.status_seq = self.twitch.status_seq.wrapping_add(1);
        let seq = self.twitch.status_seq;
        self.twitch.status_loading = true;
        self.twitch.status_error.clear();
        self.twitch.last_refresh = Some(now);
        let http = self.http.clone();
        let tx = self.tx.clone();
        let repaint = ctx.clone();
        self.rt.spawn(async move {
            let result = twitch::fetch_live_statuses(&http, &follows).await;
            let _ = tx.send(Msg::TwitchStatuses { seq, result });
            repaint.request_repaint();
        });
    }

    pub(crate) fn on_twitch_statuses(
        &mut self,
        seq: u64,
        result: Result<HashMap<String, twitch::StreamStatus>, String>,
    ) {
        if seq != self.twitch.status_seq {
            return;
        }
        self.twitch.status_loading = false;
        match result {
            Ok(mut map) => {
                let follows: HashSet<&str> =
                    self.data.twitch.follows.iter().map(|s| s.as_str()).collect();
                map.retain(|login, _| follows.contains(login.as_str()));
                self.twitch.statuses = map;
                self.twitch.status_error.clear();
            }
            Err(e) => {
                self.twitch.status_error = e;
            }
        }
    }

    pub(crate) fn load_twitch_recommended(&mut self, ctx: &egui::Context, manual: bool) {
        if self.platform != Platform::Twitch {
            return;
        }
        let now = Instant::now();
        if !manual {
            if let Some(last) = self.twitch.rec_last_refresh {
                if now.duration_since(last) < Duration::from_secs(60) {
                    return;
                }
            }
        } else if let Some(last) = self.twitch.rec_last_refresh {
            if now.duration_since(last) < Duration::from_secs(10) {
                return;
            }
        }
        if self.twitch.rec_loading {
            return;
        }
        // Seed discovery from the most common categories in followed statuses and watch history.
        let mut counts: HashMap<String, usize> = HashMap::new();
        for st in self.twitch.statuses.values() {
            if st.live && !st.category.is_empty() {
                *counts.entry(st.category.clone()).or_default() += 1;
            }
        }
        for h in &self.data.twitch.history {
            if !h.category.is_empty() {
                *counts.entry(h.category.clone()).or_default() += 1;
            }
        }
        let mut cats: Vec<(String, usize)> = counts.into_iter().collect();
        cats.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let categories: Vec<String> = cats.into_iter().take(2).map(|(c, _)| c).collect();
        let followed = self.data.twitch.follows.clone();
        let hidden = self.data.twitch.hidden_recommended.clone();

        self.twitch.rec_seq = self.twitch.rec_seq.wrapping_add(1);
        let seq = self.twitch.rec_seq;
        self.twitch.rec_loading = true;
        self.twitch.rec_error.clear();
        self.twitch.rec_last_refresh = Some(now);
        let http = self.http.clone();
        let tx = self.tx.clone();
        let repaint = ctx.clone();
        self.rt.spawn(async move {
            let result = twitch::fetch_recommended(&http, &categories, &followed, &hidden).await;
            let _ = tx.send(Msg::TwitchRecommended { seq, result });
            repaint.request_repaint();
        });
    }

    pub(crate) fn on_twitch_recommended(
        &mut self,
        seq: u64,
        result: Result<Vec<twitch::TwitchItem>, String>,
    ) {
        if seq != self.twitch.rec_seq {
            return;
        }
        self.twitch.rec_loading = false;
        match result {
            Ok(items) => {
                let hidden: HashSet<&str> = self
                    .data
                    .twitch
                    .hidden_recommended
                    .iter()
                    .map(String::as_str)
                    .collect();
                self.twitch.recommended = items
                    .into_iter()
                    .filter(|i| !hidden.contains(i.login.as_str()))
                    .collect();
                self.twitch.rec_error.clear();
            }
            Err(e) => self.twitch.rec_error = e,
        }
    }

    pub(crate) fn load_twitch_followed_media(
        &mut self,
        ctx: &egui::Context,
        kind: twitch::TwitchMediaKind,
        manual: bool,
    ) {
        if self.platform != Platform::Twitch {
            return;
        }
        let follows = self.data.twitch.follows.clone();
        let already_loaded = match kind {
            twitch::TwitchMediaKind::Vod => self.twitch.vod_loaded,
            twitch::TwitchMediaKind::Clip => self.twitch.clip_loaded,
            _ => true,
        };
        if !manual && already_loaded {
            return;
        }
        if follows.is_empty() {
            match kind {
                twitch::TwitchMediaKind::Vod => {
                    self.twitch.followed_videos.clear();
                    self.twitch.vod_loading = false;
                    self.twitch.vod_error.clear();
                    self.twitch.vod_loaded = true;
                }
                twitch::TwitchMediaKind::Clip => {
                    self.twitch.followed_clips.clear();
                    self.twitch.clip_loading = false;
                    self.twitch.clip_error.clear();
                    self.twitch.clip_loaded = true;
                }
                _ => {}
            }
            return;
        }
        self.twitch.followed_media_seq = self.twitch.followed_media_seq.wrapping_add(1);
        let seq = self.twitch.followed_media_seq;
        match kind {
            twitch::TwitchMediaKind::Vod => {
                self.twitch.vod_loading = true;
                self.twitch.vod_error.clear();
            }
            twitch::TwitchMediaKind::Clip => {
                self.twitch.clip_loading = true;
                self.twitch.clip_error.clear();
            }
            _ => {}
        }
        let http = self.http.clone();
        let tx = self.tx.clone();
        let repaint = ctx.clone();
        self.rt.spawn(async move {
            let results: Vec<(String, Result<Vec<twitch::TwitchItem>, String>)> =
                stream::iter(follows)
                    .map(|login| {
                        let http = http.clone();
                        async move {
                            let res = match kind {
                                twitch::TwitchMediaKind::Vod => {
                                    twitch::fetch_channel_videos(&http, &login, &login, 6).await
                                }
                                twitch::TwitchMediaKind::Clip => {
                                    twitch::fetch_channel_clips(&http, &login, &login, 8).await
                                }
                                _ => Ok(Vec::new()),
                            };
                            (login, res)
                        }
                    })
                    .buffer_unordered(4)
                    .collect()
                    .await;
            let mut items = Vec::new();
            let mut errors = Vec::new();
            for (login, res) in results {
                match res {
                    Ok(mut list) => items.append(&mut list),
                    Err(e) => errors.push(format!("{login}: {e}")),
                }
            }
            items.sort_by_key(|i| std::cmp::Reverse(i.published.unwrap_or(0)));
            items.truncate(FOLLOWED_MEDIA_LIMIT);
            let result = if items.is_empty() && !errors.is_empty() {
                Err(errors.join("; "))
            } else {
                Ok(items)
            };
            let _ = tx.send(Msg::TwitchFollowedMedia { seq, kind, result });
            repaint.request_repaint();
        });
    }

    pub(crate) fn on_twitch_followed_media(
        &mut self,
        seq: u64,
        kind: twitch::TwitchMediaKind,
        result: Result<Vec<twitch::TwitchItem>, String>,
    ) {
        if seq != self.twitch.followed_media_seq {
            return;
        }
        match kind {
            twitch::TwitchMediaKind::Vod => {
                self.twitch.vod_loading = false;
                self.twitch.vod_loaded = true;
                match result {
                    Ok(items) => {
                        self.twitch.followed_videos = items;
                        self.twitch.vod_error.clear();
                    }
                    Err(e) => self.twitch.vod_error = e,
                }
            }
            twitch::TwitchMediaKind::Clip => {
                self.twitch.clip_loading = false;
                self.twitch.clip_loaded = true;
                match result {
                    Ok(items) => {
                        self.twitch.followed_clips = items;
                        self.twitch.clip_error.clear();
                    }
                    Err(e) => self.twitch.clip_error = e,
                }
            }
            _ => {}
        }
    }

    pub(crate) fn open_twitch_channel(&mut self, login: String, ctx: &egui::Context) {
        if self.view != View::Channel {
            self.prev_view = if self.view == View::Player {
                self.player_prev_view
            } else {
                self.view
            };
        }
        self.twitch.channel = Some(TwitchChannelState::new(login));
        self.switch_view(View::Channel, ctx);
        self.fetch_twitch_channel_profile(ctx.clone());
    }

    fn fetch_twitch_channel_profile(&mut self, ctx: egui::Context) {
        let Some(ch) = self.twitch.channel.as_mut() else {
            return;
        };
        ch.profile_seq += 1;
        let seq = ch.profile_seq;
        let login = ch.login.clone();
        ch.loading_profile = true;
        ch.error_profile.clear();
        let http = self.http.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let profile = twitch::fetch_channel_profile(&http, &login).await;
            let result = match profile {
                Ok(profile) => {
                    let status = twitch::fetch_stream_info(&http, &login).await.ok();
                    Ok((profile, status))
                }
                Err(e) => Err(e),
            };
            let _ = tx.send(Msg::TwitchChannelProfile { seq, login, result });
            ctx.request_repaint();
        });
    }

    pub(crate) fn on_twitch_channel_profile(
        &mut self,
        seq: u64,
        login: &str,
        result: Result<(twitch::ChannelProfile, Option<twitch::StreamStatus>), String>,
    ) {
        let Some(ch) = self.twitch.channel.as_mut() else {
            return;
        };
        if ch.login != login || ch.profile_seq != seq {
            return;
        }
        ch.loading_profile = false;
        match result {
            Ok((profile, status)) => {
                ch.profile = Some(profile);
                ch.status = status;
                ch.error_profile.clear();
            }
            Err(e) => {
                ch.error_profile = e;
            }
        }
    }

    fn fetch_twitch_channel_list(&mut self, ctx: egui::Context, kind: twitch::TwitchMediaKind) {
        let Some(ch) = self.twitch.channel.as_mut() else {
            return;
        };
        ch.list_seq += 1;
        let seq = ch.list_seq;
        let login = ch.login.clone();
        let display = ch
            .profile
            .as_ref()
            .map(|p| p.display_name.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| login.clone());
        let limit = match kind {
            twitch::TwitchMediaKind::Vod => ch.videos_limit,
            twitch::TwitchMediaKind::Clip => ch.clips_limit,
            _ => 30,
        };
        ch.list_loading = true;
        ch.list_error.clear();
        let http = self.http.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let result = match kind {
                twitch::TwitchMediaKind::Vod => {
                    twitch::fetch_channel_videos(&http, &login, &display, limit).await
                }
                twitch::TwitchMediaKind::Clip => {
                    twitch::fetch_channel_clips(&http, &login, &display, limit).await
                }
                _ => Ok(Vec::new()),
            };
            let _ = tx.send(Msg::TwitchChannelList {
                seq,
                login,
                kind,
                result,
            });
            ctx.request_repaint();
        });
    }

    pub(crate) fn on_twitch_channel_list(
        &mut self,
        seq: u64,
        login: &str,
        kind: twitch::TwitchMediaKind,
        result: Result<Vec<twitch::TwitchItem>, String>,
    ) {
        let Some(ch) = self.twitch.channel.as_mut() else {
            return;
        };
        if ch.login != login || ch.list_seq != seq {
            return;
        }
        ch.list_loading = false;
        match result {
            Ok(items) => {
                match kind {
                    twitch::TwitchMediaKind::Vod => {
                        ch.videos = items;
                        ch.videos_loaded = true;
                    }
                    twitch::TwitchMediaKind::Clip => {
                        ch.clips = items;
                        ch.clips_loaded = true;
                    }
                    _ => {}
                }
                ch.list_error.clear();
            }
            Err(e) => ch.list_error = e,
        }
    }

    pub(crate) fn track_twitch_playback(
        &mut self,
        state: &embedded_player::PlaybackState,
        ctx: &egui::Context,
    ) {
        if self.platform != Platform::Twitch || self.twitch.watch_recorded {
            return;
        }
        let Some(active) = self.twitch.playing.clone() else {
            self.twitch.watch_last_tick = None;
            return;
        };
        if active.resolving {
            self.twitch.watch_last_tick = None;
            return;
        }
        if state.active && !state.loading && !state.paused && !state.ended && state.error.is_none()
        {
            let now = Instant::now();
            if let Some(last) = self.twitch.watch_last_tick {
                self.twitch.watch_progress += now.duration_since(last).as_secs_f64();
            }
            self.twitch.watch_last_tick = Some(now);
            if self.twitch.watch_progress >= player::watch_threshold_secs(state.duration) {
                self.twitch.watch_recorded = true;
                let item = &active.item;
                let media_id = match item.kind() {
                    twitch::TwitchMediaKind::Live => item.login.clone(),
                    _ => item.id.clone(),
                };
                let entry = store::TwitchHistoryEntry {
                    login: item.login.clone(),
                    display_name: item.display_name.clone(),
                    title: item.title.clone(),
                    category: item.category.clone(),
                    watched_at: unix_now(),
                    kind: item.kind().as_str().to_string(),
                    media_id,
                    thumbnail: item.thumbnail.clone(),
                    seek_previews_url: item.seek_previews_url.clone().unwrap_or_default(),
                };
                if let Err(e) = self.store.update(|d| d.record_twitch_watch(entry)) {
                    self.show_toast(e, 8000, ctx);
                } else {
                    self.data = self.store.snapshot();
                }
            }
        } else {
            self.twitch.watch_last_tick = None;
        }
    }

    pub(crate) fn request_remote_thumb(
        &mut self,
        key: &str,
        url: &str,
        ctx: &egui::Context,
    ) {
        if url.is_empty()
            || self.thumbs.textures.contains_key(key)
            || self.thumbs.inflight.contains(key)
            || self.thumbs.failed.contains(key)
        {
            return;
        }
        self.thumbs.inflight.insert(key.to_string());
        let http = self.http.clone();
        let gate = self.thumb_gate.clone();
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let key_owned = key.to_string();
        let url = url.to_string();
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
            let _ = tx.send(Msg::Thumb {
                id: key_owned,
                image,
            });
            ctx.request_repaint();
        });
    }

    pub(crate) fn run_twitch_card_action(&mut self, ctx: &egui::Context) {
        let Some(action) = self.twitch.card_action.take() else {
            return;
        };
        match action {
            TwitchCardAction::Play(item, audio_only) => self.play_twitch_item(item, audio_only, ctx),
            TwitchCardAction::OpenChannel(login) => self.open_twitch_channel(login, ctx),
            TwitchCardAction::CopyUrl(url) => {
                ctx.copy_text(url);
                self.show_toast("URL copied", 3000, ctx);
            }
            TwitchCardAction::ToggleFollow(login) => self.toggle_twitch_follow(&login, ctx),
            TwitchCardAction::HideRecommended(login) => {
                let hidden = self
                    .data
                    .twitch
                    .hidden_recommended
                    .iter()
                    .any(|l| l == &login);
                if hidden {
                    if let Err(e) = self
                        .store
                        .update(|d| d.twitch.hidden_recommended.retain(|l| l != &login))
                    {
                        self.show_toast(e, 8000, ctx);
                    } else {
                        self.data = self.store.snapshot();
                        self.show_toast(format!("Restored {login}"), 3000, ctx);
                    }
                } else if let Err(e) = self
                    .store
                    .update(|d| d.toggle_twitch_hidden_recommended(&login))
                {
                    self.show_toast(e, 8000, ctx);
                } else {
                    self.data = self.store.snapshot();
                    self.twitch.recommended.retain(|i| i.login != login);
                    self.show_toast(
                        format!("Hiding {login} from recommendations"),
                        3000,
                        ctx,
                    );
                }
            }
        }
    }

    fn render_twitch_grid(&mut self, ui: &mut egui::Ui, items: &[twitch::TwitchItem]) {
        let ctx = ui.ctx().clone();
        let gap = 16.0;
        let avail_w = ui.available_width().max(240.0);
        let cols = ((avail_w + gap) / (250.0 + gap)).floor().max(1.0) as usize;
        let card_w = ((avail_w - gap * (cols as f32 - 1.0)) / cols as f32).max(180.0);
        self.thumbs.begin_frame();
        for chunk in items.chunks(cols) {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for item in chunk {
                    self.render_twitch_card(ui, item, card_w);
                }
            });
            ui.add_space(18.0);
        }
        let _ = ctx;
    }

    fn render_twitch_card(
        &mut self,
        ui: &mut egui::Ui,
        item: &twitch::TwitchItem,
        width: f32,
    ) {
        let key = format!("tw:{}:{}", item.kind().as_str(), item.id);
        let mut meta = Vec::new();
        if item.live && item.viewers > 0 {
            meta.push(format!("{} viewers", format_compact(item.viewers)));
        } else if item.kind() != twitch::TwitchMediaKind::Live && item.views > 0 {
            meta.push(format!("{} views", format_compact(item.views)));
        }
        if !item.category.is_empty() {
            meta.push(item.category.clone());
        }
        if let Some(ts) = item.published {
            meta.push(format_ago(ts));
        }
        let card = CardView {
            platform: CardPlatform::Twitch,
            thumb_key: key.clone(),
            thumb_url: item.thumbnail.clone(),
            title: item.title.clone(),
            channel: if item.display_name.is_empty() {
                item.login.clone()
            } else {
                item.display_name.clone()
            },
            meta: meta.join(" · "),
            duration: item.duration,
            live: item.live && item.kind() == twitch::TwitchMediaKind::Live,
            upcoming: false,
            offline: item.kind() == twitch::TwitchMediaKind::Live && !item.live,
            type_badge: match item.kind() {
                twitch::TwitchMediaKind::Vod => Some("VOD"),
                twitch::TwitchMediaKind::Clip => Some("CLIP"),
                twitch::TwitchMediaKind::Live => None,
            },
            viewers: if item.live { Some(item.viewers) } else { None },
        };
        let followed = self.twitch_is_followed(&item.login);
        let menu = CardMenu {
            open_channel: true,
            follow: Some(followed),
            bookmark: None,
            subscribe: None,
            not_interested: self.view == View::Home,
            hide_channel: self.view == View::Home,
            remove_history: false,
        };
        let action = self.render_shared_card(
            ui,
            &card,
            width,
            menu,
            Id::unique(("tw_card", &key, self.view as u8)),
        );
        if let Some(action) = action {
            self.twitch.card_action = Some(match action {
                CardActionKind::Play => TwitchCardAction::Play(item.clone(), false),
                CardActionKind::AudioOnly => TwitchCardAction::Play(item.clone(), true),
                CardActionKind::OpenChannel => TwitchCardAction::OpenChannel(item.login.clone()),
                CardActionKind::CopyUrl => TwitchCardAction::CopyUrl(item.watch_url()),
                CardActionKind::ToggleFollow => TwitchCardAction::ToggleFollow(item.login.clone()),
                CardActionKind::NotInterested | CardActionKind::DontRecommendChannel => {
                    TwitchCardAction::HideRecommended(item.login.clone())
                }
                _ => return,
            });
        }
    }
    pub(crate) fn render_twitch_home(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Live on Twitch")
                    .size(20.0)
                    .strong()
                    .color(TEXT),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(!self.twitch.rec_loading, styled_button("Refresh"))
                    .clicked()
                {
                    self.load_twitch_recommended(&ctx, true);
                }
                if self.twitch.rec_loading {
                    ui.spinner();
                    ui.label(RichText::new("Loading live streams…").color(MUTED).size(12.5));
                }
            });
        });
        ui.add_space(8.0);
        if let Some(err) = self.twitch.last_error.clone() {
            Frame::new()
                .fill(WARN_BG)
                .stroke(Stroke::new(1.0, WARN_BORDER))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(err).color(TEXT).size(13.0));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.add(styled_button("Dismiss")).clicked() {
                                self.twitch.last_error = None;
                            }
                        });
                    });
                });
            ui.add_space(8.0);
        }
        if !self.twitch.rec_error.is_empty() {
            ui.label(
                RichText::new(format!(
                    "Could not load Twitch recommendations: {}",
                    self.twitch.rec_error
                ))
                .color(MUTED)
                .size(13.0),
            );
            ui.add_space(8.0);
        }
        let all_items = self.twitch.recommended.clone();
        if all_items.is_empty() {
            if !self.twitch.rec_loading {
                ui.label(
                    RichText::new("No recommended live streams found. Try Refresh.")
                        .color(MUTED)
                        .size(13.0),
                );
            }
            return;
        }
        // Category filter chips (All + up to four live categories).
        let mut categories = vec!["All".to_string()];
        let mut seen = HashSet::new();
        for item in &all_items {
            if !item.category.is_empty() && seen.insert(item.category.to_lowercase()) {
                categories.push(item.category.clone());
                if categories.len() >= 5 {
                    break;
                }
            }
        }
        let current = self.twitch.category_filter.clone();
        ui.horizontal_wrapped(|ui| {
            for cat in &categories {
                let selected = current
                    .as_deref()
                    .map(|c| c.eq_ignore_ascii_case(cat))
                    .unwrap_or_else(|| cat == "All");
                if ui_cards::chip_button(ui, cat, selected, TWITCH_ACCENT) {
                    self.twitch.category_filter = if cat == "All" {
                        None
                    } else {
                        Some(cat.clone())
                    };
                }
            }
        });
        ui.add_space(theme::SPACE_12);
        let items: Vec<twitch::TwitchItem> = all_items
            .into_iter()
            .filter(|i| {
                self.twitch
                    .category_filter
                    .as_deref()
                    .is_none_or(|c| i.category.eq_ignore_ascii_case(c))
            })
            .collect();
        self.render_twitch_grid(ui, &items);
    }

    pub(crate) fn render_twitch_following(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Following on Twitch")
                    .size(20.0)
                    .strong()
                    .color(TEXT),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let loading = self.twitch.status_loading;
                if ui.add_enabled(!loading, styled_button("Refresh")).clicked() {
                    self.refresh_twitch_follows(&ctx, true);
                }
                if loading {
                    ui.spinner();
                    ui.label(RichText::new("Checking live status…").color(MUTED).size(12.5));
                }
            });
        });
        ui.add_space(8.0);
        if !self.twitch.status_error.is_empty() {
            ui.label(
                RichText::new(format!(
                    "Could not check Twitch live status: {}",
                    self.twitch.status_error
                ))
                .color(MUTED)
                .size(13.0),
            );
            ui.add_space(8.0);
        }
        let follows = self.data.twitch.follows.clone();
        if follows.is_empty() {
            Frame::new()
                .fill(SURFACE)
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::same(16))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(
                        RichText::new("You are not following any Twitch channels yet.")
                            .color(TEXT)
                            .size(14.0),
                    );
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(
                            "Type a channel name or twitch.tv URL in the search bar to watch, then click Follow on the player.",
                        )
                        .color(MUTED)
                        .size(12.5),
                    );
                });
            return;
        }
        let mut items: Vec<twitch::TwitchItem> = Vec::new();
        for login in follows {
            if let Some(st) = self.twitch.statuses.get(&login) {
                items.push(st.to_item());
            } else {
                items.push(twitch::TwitchItem {
                    kind: Some(twitch::TwitchMediaKind::Live),
                    id: login.clone(),
                    login: login.clone(),
                    display_name: login,
                    live: false,
                    ..Default::default()
                });
            }
        }
        items.sort_by(|a, b| {
            b.live
                .cmp(&a.live)
                .then_with(|| b.viewers.cmp(&a.viewers))
                .then_with(|| a.login.cmp(&b.login))
        });
        self.render_twitch_grid(ui, &items);
    }

    pub(crate) fn render_twitch_videos(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        ui.horizontal(|ui| {
            ui.label(RichText::new("Twitch Videos").size(20.0).strong().color(TEXT));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(!self.twitch.vod_loading, styled_button("Refresh"))
                    .clicked()
                {
                    self.load_twitch_followed_media(
                        &ctx,
                        twitch::TwitchMediaKind::Vod,
                        true,
                    );
                }
                if self.twitch.vod_loading {
                    ui.spinner();
                    ui.label(RichText::new("Loading VODs…").color(MUTED).size(12.5));
                }
            });
        });
        ui.add_space(8.0);
        if self.data.twitch.follows.is_empty() {
            ui.label(
                RichText::new("Follow Twitch channels to see their recent VODs here.")
                    .color(MUTED)
                    .size(13.0),
            );
            return;
        }
        if !self.twitch.vod_error.is_empty() {
            ui.label(
                RichText::new(format!("Could not load VODs: {}", self.twitch.vod_error))
                    .color(MUTED)
                    .size(13.0),
            );
            ui.add_space(8.0);
        }
        let items = self.twitch.followed_videos.clone();
        if items.is_empty() {
            if !self.twitch.vod_loading {
                ui.label(
                    RichText::new("No VODs found from followed channels.")
                        .color(MUTED)
                        .size(13.0),
                );
            }
        } else {
            self.render_twitch_grid(ui, &items);
        }
    }

    pub(crate) fn render_twitch_clips(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        ui.horizontal(|ui| {
            ui.label(RichText::new("Twitch Clips").size(20.0).strong().color(TEXT));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(!self.twitch.clip_loading, styled_button("Refresh"))
                    .clicked()
                {
                    self.load_twitch_followed_media(
                        &ctx,
                        twitch::TwitchMediaKind::Clip,
                        true,
                    );
                }
                if self.twitch.clip_loading {
                    ui.spinner();
                    ui.label(RichText::new("Loading clips…").color(MUTED).size(12.5));
                }
            });
        });
        ui.add_space(8.0);
        if self.data.twitch.follows.is_empty() {
            ui.label(
                RichText::new("Follow Twitch channels to see their clips here.")
                    .color(MUTED)
                    .size(13.0),
            );
            return;
        }
        if !self.twitch.clip_error.is_empty() {
            ui.label(
                RichText::new(format!("Could not load clips: {}", self.twitch.clip_error))
                    .color(MUTED)
                    .size(13.0),
            );
            ui.add_space(8.0);
        }
        let items = self.twitch.followed_clips.clone();
        if items.is_empty() {
            if !self.twitch.clip_loading {
                ui.label(
                    RichText::new("No clips found from followed channels.")
                        .color(MUTED)
                        .size(13.0),
                );
            }
        } else {
            self.render_twitch_grid(ui, &items);
        }
    }

    pub(crate) fn render_twitch_channel(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let Some(ch) = self.twitch.channel.clone() else {
            let back = self.prev_view;
            self.switch_view(back, &ctx);
            return;
        };
        let display_name = ch
            .profile
            .as_ref()
            .map(|p| p.display_name.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| ch.login.clone());
        let followed = self.twitch_is_followed(&ch.login);
        let mut watch_live = false;
        let mut audio_only = false;
        let mut toggle_follow = false;
        let mut open_tab: Option<TwitchChannelTab> = None;

        ui.horizontal(|ui| {
            if ui.add(styled_button("← Back")).clicked() {
                let back = self.prev_view;
                self.switch_view(back, &ctx);
            }
            ui.add_space(8.0);
            ui.label(RichText::new(&display_name).size(20.0).strong().color(TEXT));
            if ch.status.as_ref().is_some_and(|s| s.live) {
                ui.label(RichText::new("● LIVE").color(LIVE_RED).strong().size(12.0));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let follow_label = if followed && !ch.status.as_ref().is_some_and(|s| s.live) {
                    "Unfollow"
                } else if followed {
                    "Following"
                } else {
                    "Follow"
                };
                if ui.add(styled_button(follow_label)).clicked() {
                    toggle_follow = true;
                }
                if ch.status.as_ref().is_some_and(|s| s.live) {
                    if ui.add(styled_button("Audio only")).clicked() {
                        watch_live = true;
                        audio_only = true;
                    }
                    if ui.add(twitch_accent_button("Watch live")).clicked() {
                        watch_live = true;
                    }
                }
            });
        });
        ui.add_space(8.0);

        Frame::new()
            .fill(SURFACE)
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::same(14))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let avatar_key = format!("tw:avatar:{}", ch.login);
                    if let Some(p) = &ch.profile {
                        self.request_remote_thumb(&avatar_key, &p.avatar_url, &ctx);
                    }
                    let (avatar_rect, _) =
                        ui.allocate_exact_size(Vec2::new(72.0, 72.0), Sense::hover());
                    ui.painter().rect_filled(avatar_rect, CornerRadius::same(36), BG);
                    if let Some(tex) = self.thumbs.get(&avatar_key) {
                        ui.painter().image(
                            tex.id(),
                            avatar_rect,
                            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    }
                    ui.add_space(10.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new(&display_name).color(TEXT).strong().size(16.0));
                        ui.label(
                            RichText::new(format!("twitch.tv/{}", ch.login))
                                .color(MUTED)
                                .size(12.0),
                        );
                        if let Some(p) = &ch.profile {
                            let mut meta = Vec::new();
                            if p.followers > 0 {
                                meta.push(format!("{} followers", format_compact(p.followers)));
                            }
                            if !p.description.is_empty() {
                                meta.push(truncate_chars(&p.description.replace('\n', " "), 120));
                            }
                            if !meta.is_empty() {
                                ui.label(RichText::new(meta.join(" · ")).color(MUTED).size(12.0));
                            }
                        }
                        if let Some(s) = &ch.status {
                            if s.live {
                                let mut live_meta = Vec::new();
                                if !s.category.is_empty() {
                                    live_meta.push(s.category.clone());
                                }
                                if s.viewers > 0 {
                                    live_meta.push(format!("{} viewers", format_compact(s.viewers)));
                                }
                                ui.label(
                                    RichText::new(format!(
                                        "Live: {}  ({})",
                                        if s.title.is_empty() { "(untitled)" } else { &s.title },
                                        live_meta.join(" · ")
                                    ))
                                    .color(TWF_LIVE_LABEL)
                                    .size(12.5),
                                );
                            } else {
                                ui.label(RichText::new("Offline").color(MUTED).size(12.5));
                            }
                        }
                    });
                });
                if ch.loading_profile && ch.profile.is_none() {
                    ui.add_space(6.0);
                    ui.label(RichText::new("Loading channel…").color(MUTED).size(12.5));
                }
                if !ch.error_profile.is_empty() {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(format!("Could not load channel: {}", ch.error_profile))
                            .color(MUTED)
                            .size(12.5),
                    );
                }
            });
        ui.add_space(12.0);

        ui.horizontal(|ui| {
            for (tab, label) in [
                (TwitchChannelTab::Live, "Live"),
                (TwitchChannelTab::Videos, "Videos"),
                (TwitchChannelTab::Clips, "Clips"),
            ] {
                let active = ch.tab == tab;
                let btn = if active {
                    twitch_accent_button(label)
                } else {
                    styled_button(label)
                };
                if ui.add(btn).clicked() && !active {
                    open_tab = Some(tab);
                }
            }
        });
        ui.add_space(10.0);

        if let Some(tab) = open_tab {
            if let Some(c) = self.twitch.channel.as_mut() {
                c.tab = tab;
            }
            match tab {
                TwitchChannelTab::Videos => {
                    let need = self
                        .twitch
                        .channel
                        .as_ref()
                        .is_some_and(|c| !c.videos_loaded);
                    if need {
                        self.fetch_twitch_channel_list(ctx.clone(), twitch::TwitchMediaKind::Vod);
                    }
                }
                TwitchChannelTab::Clips => {
                    let need = self
                        .twitch
                        .channel
                        .as_ref()
                        .is_some_and(|c| !c.clips_loaded);
                    if need {
                        self.fetch_twitch_channel_list(ctx.clone(), twitch::TwitchMediaKind::Clip);
                    }
                }
                TwitchChannelTab::Live => {}
            }
            return;
        }
        if toggle_follow {
            self.toggle_twitch_follow(&ch.login, &ctx);
        }
        if watch_live {
            if let Some(status) = self.twitch.channel.as_ref().and_then(|c| c.status.clone()) {
                if status.live {
                    self.play_twitch_item(status.to_item(), audio_only, &ctx);
                }
            }
        }

        match ch.tab {
            TwitchChannelTab::Live => {
                if let Some(st) = self.twitch.channel.as_ref().and_then(|c| c.status.clone()) {
                    if st.live {
                        self.render_twitch_grid(ui, &[st.to_item()]);
                    } else {
                        ui.label(
                            RichText::new(format!("{display_name} is offline right now."))
                                .color(MUTED)
                                .size(13.0),
                        );
                    }
                }
            }
            TwitchChannelTab::Videos | TwitchChannelTab::Clips => {
                let is_vod = ch.tab == TwitchChannelTab::Videos;
                let items = if is_vod { &ch.videos } else { &ch.clips };
                if ch.list_loading {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new("Loading…").color(MUTED).size(12.5));
                    });
                }
                if !ch.list_error.is_empty() {
                    ui.label(
                        RichText::new(format!("Could not load content: {}", ch.list_error))
                            .color(MUTED)
                            .size(13.0),
                    );
                }
                if items.is_empty() {
                    if !ch.list_loading && ch.list_error.is_empty() {
                        ui.label(
                            RichText::new(if is_vod {
                                "No VODs found on this channel."
                            } else {
                                "No clips found on this channel."
                            })
                            .color(MUTED)
                            .size(13.0),
                        );
                    }
                } else {
                    self.render_twitch_grid(ui, items);
                    let can_more = if is_vod {
                        ch.videos.len() >= ch.videos_limit
                    } else {
                        ch.clips.len() >= ch.clips_limit
                    };
                    if can_more && !ch.list_loading {
                        let label = "Load more";
                        if ui.add(styled_button(label)).clicked() {
                            if let Some(c) = self.twitch.channel.as_mut() {
                                if is_vod {
                                    c.videos_limit += 30;
                                } else {
                                    c.clips_limit += 30;
                                }
                            }
                            self.fetch_twitch_channel_list(
                                ctx.clone(),
                                if is_vod {
                                    twitch::TwitchMediaKind::Vod
                                } else {
                                    twitch::TwitchMediaKind::Clip
                                },
                            );
                        }
                    }
                }
            }
        }
    }

    fn history_entry_to_item(&self, entry: &store::TwitchHistoryEntry) -> twitch::TwitchItem {
        let kind = twitch::TwitchMediaKind::from_history(&entry.kind);
        let id = match kind {
            twitch::TwitchMediaKind::Live => entry.login.clone(),
            _ => {
                if entry.media_id.is_empty() {
                    entry.login.clone()
                } else {
                    entry.media_id.clone()
                }
            }
        };
        twitch::TwitchItem {
            kind: Some(kind),
            id,
            login: entry.login.clone(),
            display_name: entry.display_name.clone(),
            title: entry.title.clone(),
            category: entry.category.clone(),
            viewers: 0,
            views: 0,
            duration: None,
            published: None,
            thumbnail: entry.thumbnail.clone(),
            live: kind == twitch::TwitchMediaKind::Live,
            seek_previews_url: if entry.seek_previews_url.is_empty() {
                None
            } else {
                Some(entry.seek_previews_url.clone())
            },
            clip_qualities: Vec::new(),
        }
    }

    pub(crate) fn render_twitch_history(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Twitch history")
                    .size(20.0)
                    .strong()
                    .color(TEXT),
            );
            if !self.data.twitch.history.is_empty() {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(styled_button("Clear history")).clicked() {
                        if let Err(e) = self.store.update(|d| d.twitch.history.clear()) {
                            self.show_toast(e, 8000, &ctx);
                        } else {
                            self.data = self.store.snapshot();
                        }
                    }
                });
            }
        });
        ui.add_space(8.0);
        if self.data.twitch.history.is_empty() {
            ui.label(
                RichText::new("Twitch channels, VODs and clips you watch show up here.")
                    .color(MUTED)
                    .size(13.0),
            );
            return;
        }
        let entries = self.data.twitch.history.clone();
        let mut watch: Option<twitch::TwitchItem> = None;
        let mut remove: Option<(String, String)> = None;
        for entry in entries {
            let kind = twitch::TwitchMediaKind::from_history(&entry.kind);
            Frame::new()
                .fill(SURFACE)
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::same(10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.set_min_width((ui.available_width() - 190.0).max(120.0));
                            ui.horizontal(|ui| {
                                let badge = match kind {
                                    twitch::TwitchMediaKind::Live => "LIVE",
                                    twitch::TwitchMediaKind::Vod => "VOD",
                                    twitch::TwitchMediaKind::Clip => "CLIP",
                                };
                                ui.label(
                                    RichText::new(badge)
                                        .color(if kind == twitch::TwitchMediaKind::Live {
                                            LIVE_RED
                                        } else {
                                            MUTED
                                        })
                                        .strong()
                                        .size(10.5),
                                );
                                ui.label(
                                    RichText::new(if entry.title.is_empty() {
                                        &entry.login
                                    } else {
                                        &entry.title
                                    })
                                    .color(TEXT)
                                    .size(13.5),
                                );
                            });
                            let meta = [
                                entry.display_name.clone(),
                                entry.category.clone(),
                                format_ago(entry.watched_at),
                            ]
                            .into_iter()
                            .filter(|s| !s.is_empty())
                            .collect::<Vec<_>>()
                            .join(" · ");
                            ui.label(RichText::new(meta).color(MUTED).size(12.0));
                        });
                        if ui.add(styled_button("Watch")).clicked() {
                            watch = Some(self.history_entry_to_item(&entry));
                        }
                        if ui.add(styled_button("Remove")).clicked() {
                            remove = Some((entry.kind.clone(), entry.media_id.clone()));
                        }
                    });
                });
            ui.add_space(6.0);
        }
        if let Some((kind, media_id)) = remove {
            if let Err(e) = self.store.update(|d| {
                d.twitch.history.retain(|h| {
                    !(h.kind == kind && h.media_id == media_id)
                })
            }) {
                self.show_toast(e, 8000, &ctx);
            } else {
                self.data = self.store.snapshot();
            }
        }
        if let Some(item) = watch {
            self.play_twitch_item(item, false, &ctx);
        }
    }
}

const TWF_LIVE_LABEL: Color32 = LIVE_RED;
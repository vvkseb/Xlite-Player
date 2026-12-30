//! Kick views and state (live browse, search, following and history).

use crate::*;
use crate::ui_cards::{CardActionKind, CardMenu, CardPlatform, CardView};
use eframe::egui::{
    self, Align, Color32, CornerRadius, Frame, Layout, Margin, RichText, Stroke, Vec2,
};
use futures::{stream, StreamExt};
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct KickActive {
    pub item: kick::KickItem,
    pub audio_only: bool,
    pub resolving: bool,
}

pub enum KickCardAction {
    Play(kick::KickItem, bool),
    CopyUrl(String),
    ToggleFollow(String),
    HideRecommended(String),
}

pub struct KickState {
    pub playing: Option<KickActive>,
    pub resolve_seq: u64,
    pub last_error: Option<String>,

    pub live_items: Vec<kick::KickItem>,
    pub live_loading: bool,
    pub live_error: String,
    pub live_seq: u64,
    pub live_last_refresh: Option<Instant>,

    pub statuses: HashMap<String, kick::KickItem>,
    pub status_loading: bool,
    pub status_error: String,
    pub status_seq: u64,
    pub last_refresh: Option<Instant>,

    pub search_query: String,
    pub search_results: Vec<kick::KickItem>,
    pub search_loading: bool,
    pub search_error: String,
    pub search_seq: u64,

    pub card_action: Option<KickCardAction>,
    pub category_filter: Option<String>,
    pub watch_progress: f64,
    pub watch_last_tick: Option<Instant>,
    pub watch_recorded: bool,
}

impl Default for KickState {
    fn default() -> Self {
        Self {
            playing: None,
            resolve_seq: 0,
            last_error: None,
            live_items: Vec::new(),
            live_loading: false,
            live_error: String::new(),
            live_seq: 0,
            live_last_refresh: None,
            statuses: HashMap::new(),
            status_loading: false,
            status_error: String::new(),
            status_seq: 0,
            last_refresh: None,
            search_query: String::new(),
            search_results: Vec::new(),
            search_loading: false,
            search_error: String::new(),
            search_seq: 0,
            card_action: None,
            category_filter: None,
            watch_progress: 0.0,
            watch_last_tick: None,
            watch_recorded: false,
        }
    }
}

impl KickState {
    pub fn reset_playback(&mut self) {
        self.resolve_seq = self.resolve_seq.wrapping_add(1);
        self.playing = None;
        self.watch_progress = 0.0;
        self.watch_last_tick = None;
        self.watch_recorded = false;
        self.card_action = None;
    }

    pub fn is_resolving(&self) -> bool {
        self.playing.as_ref().is_some_and(|p| p.resolving)
    }
}

impl YtLiteApp {
    pub(crate) fn kick_is_followed(&self, slug: &str) -> bool {
        self.data.kick.follows.iter().any(|l| l == slug)
    }

    pub(crate) fn start_kick_search(&mut self, ctx: &egui::Context) {
        let raw = self.search_input.trim().to_string();
        if raw.is_empty() {
            return;
        }
        let query = if raw.contains("://") || raw.starts_with("kick.com/") || raw.starts_with("www.kick.com/") {
            match kick::parse_channel_input(&raw) {
                Ok(slug) => slug,
                Err(e) => {
                    self.kick.search_error = e.clone();
                    self.show_toast(e, 6000, ctx);
                    return;
                }
            }
        } else {
            raw
        };
        self.kick.search_seq = self.kick.search_seq.wrapping_add(1);
        let seq = self.kick.search_seq;
        self.kick.search_query = query.clone();
        self.kick.search_results.clear();
        self.kick.search_error.clear();
        self.kick.search_loading = true;
        self.view = View::Search;
        self.shown = PAGE;
        self.scroll_top = true;
        let http = self.http.clone();
        let tx = self.tx.clone();
        let repaint = ctx.clone();
        self.rt.spawn(async move {
            let result = kick::search(&http, &query).await;
            let _ = tx.send(Msg::KickSearch { seq, query, result });
            repaint.request_repaint();
        });
    }

    pub(crate) fn play_kick_item(
        &mut self,
        item: kick::KickItem,
        audio_only: bool,
        ctx: &egui::Context,
    ) {
        if !self.ensure_embedded(ctx) {
            return;
        }
        self.kick.resolve_seq = self.kick.resolve_seq.wrapping_add(1);
        let seq = self.kick.resolve_seq;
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
        self.kick.last_error = None;
        self.kick.watch_progress = 0.0;
        self.kick.watch_last_tick = None;
        self.kick.watch_recorded = false;
        let mut placeholder = item.clone();
        if placeholder.live && placeholder.title.is_empty() {
            placeholder.title = "Resolving live stream…".into();
        }
        self.kick.playing = Some(KickActive {
            item: placeholder,
            audio_only,
            resolving: true,
        });
        self.player_sidebar_collapsed = true;
        self.narrow_sidebar_expanded = false;
        self.view = View::Player;
        self.shown = PAGE;
        self.scroll_top = true;
        let slug = item.slug.clone();
        let http = self.http.clone();
        let tx = self.tx.clone();
        let repaint = ctx.clone();
        let max_res = self.data.settings.max_res.clone();
        self.rt.spawn(async move {
            let result = kick::resolve_stream(&http, &slug, &max_res).await;
            let _ = tx.send(Msg::KickResolved {
                seq,
                audio_only,
                result,
            });
            repaint.request_repaint();
        });
    }

    pub(crate) fn on_kick_resolved(
        &mut self,
        seq: u64,
        audio_only: bool,
        result: Result<(kick::KickChannel, String), String>,
        ctx: &egui::Context,
    ) {
        if seq != self.kick.resolve_seq || self.kick.playing.is_none() {
            return;
        }
        match result {
            Ok((channel, media_url)) => {
                let settings = self.data.settings.clone();
                if let Some(p) = &mut self.embedded {
                    p.load_stream(&settings, &media_url, audio_only);
                }
                if let Some(active) = &mut self.kick.playing {
                    active.item = kick::KickItem::from_channel(&channel);
                    active.audio_only = audio_only;
                    active.resolving = false;
                }
                self.kick.watch_progress = 0.0;
                self.kick.watch_last_tick = None;
                self.kick.watch_recorded = false;
                self.seek_preview.reset();
            }
            Err(e) => {
                self.kick.playing = None;
                self.kick.last_error = Some(e.clone());
                self.show_toast(e, 10000, ctx);
                let back = self.player_prev_view;
                self.switch_view(back, ctx);
            }
        }
    }

    pub(crate) fn replay_kick(&mut self, ctx: &egui::Context) {
        let Some(active) = self.kick.playing.clone() else {
            return;
        };
        self.play_kick_item(active.item, active.audio_only, ctx);
    }

    pub(crate) fn toggle_kick_follow(&mut self, slug: &str, ctx: &egui::Context) {
        let res = self.store.update(|d| d.toggle_kick_follow(slug));
        match res {
            Ok(followed) => {
                self.data = self.store.snapshot();
                if !followed {
                    self.kick.statuses.remove(slug);
                }
                self.kick.last_refresh = None;
                self.show_toast(
                    if followed {
                        format!("Following {slug} on Kick")
                    } else {
                        format!("Unfollowed {slug} on Kick")
                    },
                    3000,
                    ctx,
                );
            }
            Err(e) => self.show_toast(e, 8000, ctx),
        }
    }

    pub(crate) fn load_kick_live(&mut self, ctx: &egui::Context, manual: bool) {
        if self.platform != Platform::Kick {
            return;
        }
        let now = Instant::now();
        if let Some(last) = self.kick.live_last_refresh {
            if !manual && now.duration_since(last) < Duration::from_secs(60) {
                return;
            }
            if manual && now.duration_since(last) < Duration::from_secs(10) {
                return;
            }
        }
        if self.kick.live_loading {
            return;
        }
        self.kick.live_seq = self.kick.live_seq.wrapping_add(1);
        let seq = self.kick.live_seq;
        self.kick.live_loading = true;
        self.kick.live_error.clear();
        self.kick.live_last_refresh = Some(now);
        let http = self.http.clone();
        let tx = self.tx.clone();
        let repaint = ctx.clone();
        self.rt.spawn(async move {
            let result = kick::fetch_live(&http, 30).await;
            let _ = tx.send(Msg::KickLive { seq, result });
            repaint.request_repaint();
        });
    }

    pub(crate) fn on_kick_live(
        &mut self,
        seq: u64,
        result: Result<Vec<kick::KickItem>, String>,
    ) {
        if seq != self.kick.live_seq {
            return;
        }
        self.kick.live_loading = false;
        match result {
            Ok(mut items) => {
                let hidden: HashSet<&str> = self
                    .data
                    .kick
                    .hidden_recommended
                    .iter()
                    .map(String::as_str)
                    .collect();
                items.retain(|i| !hidden.contains(i.slug.as_str()));
                items.sort_by(|a, b| b.viewers.cmp(&a.viewers));
                self.kick.live_items = items;
                self.kick.live_error.clear();
            }
            Err(e) => self.kick.live_error = e,
        }
    }

    pub(crate) fn refresh_kick_follows(&mut self, ctx: &egui::Context, manual: bool) {
        if self.platform != Platform::Kick {
            return;
        }
        let now = Instant::now();
        if let Some(last) = self.kick.last_refresh {
            if now.duration_since(last) < Duration::from_secs(60) {
                if manual {
                    self.show_toast(
                        "Kick status refreshes at most once every 60 seconds",
                        3500,
                        ctx,
                    );
                }
                return;
            }
        }
        let follows = self.data.kick.follows.clone();
        if follows.is_empty() {
            self.kick.statuses.clear();
            self.kick.status_loading = false;
            self.kick.status_error.clear();
            return;
        }
        self.kick.status_seq = self.kick.status_seq.wrapping_add(1);
        let seq = self.kick.status_seq;
        self.kick.status_loading = true;
        self.kick.status_error.clear();
        self.kick.last_refresh = Some(now);
        let http = self.http.clone();
        let tx = self.tx.clone();
        let repaint = ctx.clone();
        self.rt.spawn(async move {
            let results: Vec<(String, Result<kick::KickChannel, String>)> =
                stream::iter(follows)
                    .map(|slug| {
                        let http = http.clone();
                        async move {
                            let res = kick::fetch_channel(&http, &slug).await;
                            (slug, res)
                        }
                    })
                    .buffer_unordered(4)
                    .collect()
                    .await;
            let mut map = HashMap::new();
            let mut errors = Vec::new();
            for (slug, res) in results {
                match res {
                    Ok(ch) => {
                        map.insert(slug, kick::KickItem::from_channel(&ch));
                    }
                    Err(e) => errors.push(format!("{slug}: {e}")),
                }
            }
            let result = if map.is_empty() && !errors.is_empty() {
                Err(errors.join("; "))
            } else {
                Ok(map)
            };
            let _ = tx.send(Msg::KickStatuses { seq, result });
            repaint.request_repaint();
        });
    }

    pub(crate) fn on_kick_statuses(
        &mut self,
        seq: u64,
        result: Result<HashMap<String, kick::KickItem>, String>,
    ) {
        if seq != self.kick.status_seq {
            return;
        }
        self.kick.status_loading = false;
        match result {
            Ok(map) => {
                self.kick.statuses = map;
                self.kick.status_error.clear();
            }
            Err(e) => self.kick.status_error = e,
        }
    }

    pub(crate) fn track_kick_playback(
        &mut self,
        state: &embedded_player::PlaybackState,
        ctx: &egui::Context,
    ) {
        if self.platform != Platform::Kick || self.kick.watch_recorded {
            return;
        }
        let Some(active) = self.kick.playing.clone() else {
            self.kick.watch_last_tick = None;
            return;
        };
        if active.resolving {
            self.kick.watch_last_tick = None;
            return;
        }
        if state.active && !state.loading && !state.paused && !state.ended && state.error.is_none()
        {
            let now = Instant::now();
            if let Some(last) = self.kick.watch_last_tick {
                self.kick.watch_progress += now.duration_since(last).as_secs_f64();
            }
            self.kick.watch_last_tick = Some(now);
            if self.kick.watch_progress >= player::watch_threshold_secs(0.0) {
                self.kick.watch_recorded = true;
                let item = &active.item;
                let entry = store::KickHistoryEntry {
                    login: item.slug.clone(),
                    display_name: item.display_name.clone(),
                    title: item.title.clone(),
                    category: item.category.clone(),
                    watched_at: unix_now(),
                    kind: "live".into(),
                    media_id: item.slug.clone(),
                    thumbnail: item.thumbnail.clone(),
                };
                if let Err(e) = self.store.update(|d| d.record_kick_watch(entry)) {
                    self.show_toast(e, 8000, ctx);
                } else {
                    self.data = self.store.snapshot();
                }
            }
        } else {
            self.kick.watch_last_tick = None;
        }
    }

    pub(crate) fn run_kick_card_action(&mut self, ctx: &egui::Context) {
        let Some(action) = self.kick.card_action.take() else {
            return;
        };
        match action {
            KickCardAction::Play(item, audio_only) => {
                self.play_kick_item(item, audio_only, ctx);
            }
            KickCardAction::CopyUrl(url) => {
                ctx.copy_text(url);
                self.show_toast("URL copied", 3000, ctx);
            }
            KickCardAction::ToggleFollow(slug) => self.toggle_kick_follow(&slug, ctx),
            KickCardAction::HideRecommended(slug) => {
                let hidden = self.data.kick.hidden_recommended.iter().any(|l| l == &slug);
                if hidden {
                    if let Err(e) = self
                        .store
                        .update(|d| d.kick.hidden_recommended.retain(|l| l != &slug))
                    {
                        self.show_toast(e, 8000, ctx);
                    } else {
                        self.data = self.store.snapshot();
                        self.show_toast(format!("Restored {slug}"), 3000, ctx);
                    }
                } else if let Err(e) = self
                    .store
                    .update(|d| d.toggle_kick_hidden_recommended(&slug))
                {
                    self.show_toast(e, 8000, ctx);
                } else {
                    self.data = self.store.snapshot();
                    self.kick.live_items.retain(|i| i.slug != slug);
                    self.show_toast(format!("Hiding {slug} from recommendations"), 3000, ctx);
                }
            }
        }
    }

    fn render_kick_card(&mut self, ui: &mut egui::Ui, item: &kick::KickItem, width: f32) {
        let key = format!("ki:live:{}", item.slug);
        let mut meta = Vec::new();
        if item.live && item.viewers > 0 {
            meta.push(format!("{} viewers", format_compact(item.viewers)));
        } else if item.followers > 0 {
            meta.push(format!("{} followers", format_compact(item.followers)));
        }
        if !item.category.is_empty() {
            meta.push(item.category.clone());
        }
        let card = CardView {
            platform: CardPlatform::Kick,
            thumb_key: key.clone(),
            thumb_url: item.thumbnail.clone(),
            title: item.title.clone(),
            channel: item.display_name.clone(),
            meta: meta.join(" · "),
            duration: None,
            live: item.live,
            upcoming: false,
            offline: !item.live,
            type_badge: None,
            viewers: if item.live { Some(item.viewers) } else { None },
        };
        let followed = self.kick_is_followed(&item.slug);
        let menu = CardMenu {
            open_channel: false,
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
            Id::unique(("ki_card", &key, self.view as u8)),
        );
        if let Some(action) = action {
            self.kick.card_action = Some(match action {
                CardActionKind::Play => KickCardAction::Play(item.clone(), false),
                CardActionKind::AudioOnly => KickCardAction::Play(item.clone(), true),
                CardActionKind::OpenChannel => KickCardAction::Play(item.clone(), false),
                CardActionKind::CopyUrl => {
                    KickCardAction::CopyUrl(format!("https://kick.com/{}", item.slug))
                }
                CardActionKind::ToggleFollow => KickCardAction::ToggleFollow(item.slug.clone()),
                CardActionKind::NotInterested | CardActionKind::DontRecommendChannel => {
                    KickCardAction::HideRecommended(item.slug.clone())
                }
                _ => return,
            });
        }
    }

    fn render_kick_grid(&mut self, ui: &mut egui::Ui, items: &[kick::KickItem]) {
        let gap = 14.0;
        let avail_w = ui.available_width().max(240.0);
        let cols = ((avail_w + gap) / (250.0 + gap)).floor().max(1.0) as usize;
        let card_w = ((avail_w - gap * (cols as f32 - 1.0)) / cols as f32).max(180.0);
        self.thumbs.begin_frame();
        for chunk in items.chunks(cols) {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for item in chunk {
                    self.render_kick_card(ui, item, card_w);
                }
            });
            ui.add_space(18.0);
        }
    }

    pub(crate) fn render_kick_home(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let accent = theme::ACCENT_KICK;
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Live on Kick")
                    .size(20.0)
                    .strong()
                    .color(theme::TEXT),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(!self.kick.live_loading, styled_button("Refresh"))
                    .clicked()
                {
                    self.load_kick_live(&ctx, true);
                }
                if self.kick.live_loading {
                    ui.spinner();
                    ui.label(
                        RichText::new("Loading live streams…")
                            .color(theme::MUTED)
                            .size(12.5),
                    );
                }
            });
        });
        ui.add_space(theme::SPACE_8);
        if let Some(err) = self.kick.last_error.clone() {
            Frame::new()
                .fill(theme::WARN_BG)
                .stroke(Stroke::new(1.0, theme::WARN_BORDER))
                .corner_radius(CornerRadius::same(theme::RADIUS_ITEM))
                .inner_margin(Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(err).color(theme::TEXT).size(13.0));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.add(styled_button("Dismiss")).clicked() {
                                self.kick.last_error = None;
                            }
                        });
                    });
                });
            ui.add_space(theme::SPACE_8);
        }
        if !self.kick.live_error.is_empty() {
            ui.label(
                RichText::new(format!("Could not load Kick: {}", self.kick.live_error))
                    .color(theme::MUTED)
                    .size(13.0),
            );
            ui.add_space(theme::SPACE_8);
        }
        let selected_category = self.kick.category_filter.clone();
        let categories = self.kick_categories(&self.kick.live_items);
        self.render_category_chips(ui, &categories, accent);
        let items: Vec<kick::KickItem> = self
            .kick
            .live_items
            .iter()
            .filter(|i| {
                selected_category
                    .as_deref()
                    .is_none_or(|c| c == "All" || i.category.eq_ignore_ascii_case(c))
            })
            .cloned()
            .collect();
        if items.is_empty() && !self.kick.live_loading {
            ui.label(
                RichText::new("No live Kick streams found. Try Refresh.")
                    .color(theme::MUTED)
                    .size(13.0),
            );
        } else {
            self.render_kick_grid(ui, &items);
        }
    }

    pub(crate) fn render_kick_following(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Following on Kick")
                    .size(20.0)
                    .strong()
                    .color(theme::TEXT),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(!self.kick.status_loading, styled_button("Refresh"))
                    .clicked()
                {
                    self.refresh_kick_follows(&ctx, true);
                }
                if self.kick.status_loading {
                    ui.spinner();
                    ui.label(
                        RichText::new("Checking live status…")
                            .color(theme::MUTED)
                            .size(12.5),
                    );
                }
            });
        });
        ui.add_space(theme::SPACE_8);
        if !self.kick.status_error.is_empty() {
            ui.label(
                RichText::new(format!(
                    "Could not check Kick live status: {}",
                    self.kick.status_error
                ))
                .color(theme::MUTED)
                .size(13.0),
            );
            ui.add_space(theme::SPACE_8);
        }
        let follows = self.data.kick.follows.clone();
        if follows.is_empty() {
            Frame::new()
                .fill(theme::SURFACE2)
                .corner_radius(CornerRadius::same(theme::RADIUS_ITEM))
                .inner_margin(Margin::same(16))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(
                        RichText::new("You are not following any Kick channels yet.")
                            .color(theme::TEXT)
                            .size(14.0),
                    );
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new("Search for a Kick channel, play it, then click Follow on the player or card menu.")
                            .color(theme::MUTED)
                            .size(12.5),
                    );
                });
            return;
        }
        let mut items: Vec<kick::KickItem> = Vec::new();
        for slug in follows {
            if let Some(item) = self.kick.statuses.get(&slug) {
                items.push(item.clone());
            } else {
                items.push(kick::KickItem {
                    slug,
                    live: false,
                    ..Default::default()
                });
            }
        }
        items.sort_by(|a, b| b.live.cmp(&a.live).then_with(|| b.viewers.cmp(&a.viewers)));
        self.render_kick_grid(ui, &items);
    }

    pub(crate) fn render_kick_search(&mut self, ui: &mut egui::Ui) {
        let q = self.kick.search_query.clone();
        ui.label(
            RichText::new(if q.is_empty() {
                "Search Kick".to_string()
            } else {
                format!("Kick results for “{q}”")
            })
            .size(20.0)
            .strong()
            .color(theme::TEXT),
        );
        ui.add_space(theme::SPACE_8);
        if self.kick.search_loading {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new("Searching Kick…").color(theme::MUTED).size(13.0));
            });
        } else if !self.kick.search_error.is_empty() {
            ui.label(
                RichText::new(format!("Kick search failed: {}", self.kick.search_error))
                    .color(theme::MUTED)
                    .size(13.0),
            );
        } else if self.kick.search_results.is_empty() {
            ui.label(
                RichText::new("No Kick channels found.")
                    .color(theme::MUTED)
                    .size(13.0),
            );
        } else {
            let items = self.kick.search_results.clone();
            self.render_kick_grid(ui, &items);
        }
    }

    pub(crate) fn render_kick_history(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Kick history")
                    .size(20.0)
                    .strong()
                    .color(theme::TEXT),
            );
            if !self.data.kick.history.is_empty() {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(styled_button("Clear history")).clicked() {
                        if let Err(e) = self.store.update(|d| d.kick.history.clear()) {
                            self.show_toast(e, 8000, &ctx);
                        } else {
                            self.data = self.store.snapshot();
                        }
                    }
                });
            }
        });
        ui.add_space(theme::SPACE_8);
        if self.data.kick.history.is_empty() {
            ui.label(
                RichText::new("Kick channels you watch show up here.")
                    .color(theme::MUTED)
                    .size(13.0),
            );
            return;
        }
        let entries = self.data.kick.history.clone();
        let mut watch: Option<kick::KickItem> = None;
        let mut remove: Option<(String, String)> = None;
        for entry in entries {
            Frame::new()
                .fill(theme::SURFACE2)
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::same(10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.set_min_width((ui.available_width() - 190.0).max(120.0));
                            ui.label(
                                RichText::new(if entry.title.is_empty() {
                                    &entry.login
                                } else {
                                    &entry.title
                                })
                                .color(theme::TEXT)
                                .size(13.5),
                            );
                            let meta = [
                                entry.display_name.clone(),
                                entry.category.clone(),
                                format_ago(entry.watched_at),
                            ]
                            .into_iter()
                            .filter(|s| !s.is_empty())
                            .collect::<Vec<_>>()
                            .join(" · ");
                            ui.label(RichText::new(meta).color(theme::MUTED).size(12.0));
                        });
                        if ui.add(kick_accent_button("Watch")).clicked()
                        {
                            watch = Some(kick::KickItem {
                                slug: entry.login.clone(),
                                display_name: entry.display_name.clone(),
                                title: entry.title.clone(),
                                category: entry.category.clone(),
                                thumbnail: entry.thumbnail.clone(),
                                live: true,
                                ..Default::default()
                            });
                        }
                        if ui.add(styled_button("Remove")).clicked() {
                            remove = Some((entry.login.clone(), entry.media_id.clone()));
                        }
                    });
                });
            ui.add_space(6.0);
        }
        if let Some((login, media_id)) = remove {
            if let Err(e) = self.store.update(|d| {
                d.kick
                    .history
                    .retain(|h| !(h.login == login && h.media_id == media_id))
            }) {
                self.show_toast(e, 8000, &ctx);
            } else {
                self.data = self.store.snapshot();
            }
        }
        if let Some(item) = watch {
            self.play_kick_item(item, false, &ctx);
        }
    }

    fn kick_categories(&self, items: &[kick::KickItem]) -> Vec<String> {
        let mut out = vec!["All".to_string()];
        let mut seen = HashSet::new();
        for item in items {
            if !item.category.is_empty() && seen.insert(item.category.to_lowercase()) {
                out.push(item.category.clone());
                if out.len() >= 5 {
                    break;
                }
            }
        }
        out
    }

    fn render_category_chips(&mut self, ui: &mut egui::Ui, categories: &[String], accent: Color32) {
        let current = self.kick.category_filter.clone();
        ui.horizontal_wrapped(|ui| {
            for cat in categories {
                let selected = current
                    .as_deref()
                    .map(|c| c.eq_ignore_ascii_case(cat))
                    .unwrap_or_else(|| cat == "All");
                if ui_cards::chip_button(ui, cat, selected, accent) {
                    self.kick.category_filter = if cat == "All" {
                        None
                    } else {
                        Some(cat.clone())
                    };
                }
            }
        });
        ui.add_space(theme::SPACE_12);
    }
}

fn kick_accent_button(label: &str) -> egui::Button<'_> {
    egui::Button::new(
        RichText::new(label)
            .color(Color32::from_rgb(0x10, 0x10, 0x10))
            .strong()
            .size(13.5),
    )
    .fill(theme::ACCENT_KICK)
    .stroke(Stroke::new(1.0, theme::ACCENT_KICK))
    .corner_radius(CornerRadius::same(theme::RADIUS_ITEM))
    .min_size(Vec2::new(0.0, 32.0))
}

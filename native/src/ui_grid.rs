use crate::*;
use crate::ui_cards::{CardActionKind, CardMenu, CardPlatform, CardView};
use eframe::egui::{self, Align, Layout, RichText, Sense, Vec2};

impl YtLiteApp {
    fn subscription_feed_status(&self) -> String {
        if self.data.subscriptions.is_empty() {
            "Add channels (or import subscriptions.csv) under Subscriptions to fill your feed."
                .into()
        } else if self.feed_loading {
            "Loading feed…".into()
        } else if let Some(feed) = &self.feed {
            let mut notes = Vec::new();
            if feed.fallback_count > 0 {
                notes.push(format!(
                    "RSS unavailable for {} channel(s); used yt-dlp (dates are approximate).",
                    feed.fallback_count
                ));
            }
            if !feed.errors.is_empty() {
                notes.push(format!("Failed: {}", feed.errors.join("; ")));
            }
            notes.join(" ")
        } else {
            String::new()
        }
    }

    fn apply_filter_and_sort(&self, mut videos: Vec<Video>) -> Vec<Video> {
        let viewing_shorts_tab =
            self.view == View::Channel && self.channel_tab == youtube::ChannelTab::Shorts;
        if self.hide_shorts && !viewing_shorts_tab {
            videos.retain(|v| !is_short(v));
        }
        match self.search_sort {
            SearchSort::Relevance => {}
            SearchSort::Newest => videos.sort_by_key(|v| std::cmp::Reverse(v.published.unwrap_or(0))),
            SearchSort::MostViewed => {
                videos.sort_by_key(|v| std::cmp::Reverse(v.view_count.unwrap_or(0)))
            }
            SearchSort::Longest => {
                videos.sort_by_key(|v| std::cmp::Reverse(v.duration.unwrap_or(0.0) as u64))
            }
        }
        videos
    }

    fn set_home_tab(&mut self, tab: HomeTab, ctx: &egui::Context) {
        self.home_tab = tab;
        self.shown = PAGE;
        match tab {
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
        }
    }

    fn collect_short_videos(&self) -> Vec<Video> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        let mut push = |v: &Video| {
            if is_short(v) && !v.is_live && !v.is_upcoming && seen.insert(v.id.clone()) {
                out.push(v.clone());
            }
        };
        if let Some(recs) = &self.recs {
            for v in recs {
                push(v);
            }
        }
        if let Some(feed) = &self.feed {
            for v in &feed.videos {
                push(v);
            }
        }
        for h in &self.data.history {
            push(&h.video);
        }
        for v in &self.data.bookmarks {
            push(v);
        }
        for v in &self.results {
            push(v);
        }
        for list in &self.channel_lists {
            for v in list {
                push(v);
            }
        }
        out.sort_by_key(|v| std::cmp::Reverse(v.published.unwrap_or(0)));
        out
    }

    fn collect_live_videos(&self) -> Vec<Video> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        let mut push = |v: &Video| {
            if (v.is_live || v.is_upcoming) && seen.insert(v.id.clone()) {
                out.push(v.clone());
            }
        };
        if let Some(feed) = &self.feed {
            for v in &feed.videos {
                push(v);
            }
        }
        if let Some(recs) = &self.recs {
            for v in recs {
                push(v);
            }
        }
        for h in &self.data.history {
            push(&h.video);
        }
        out.sort_by(|a, b| {
            b.is_live
                .cmp(&a.is_live)
                .then_with(|| b.published.unwrap_or(0).cmp(&a.published.unwrap_or(0)))
        });
        out
    }

    pub(crate) fn render_video_view(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let (title, status, raw_videos): (String, String, Vec<Video>) = match self.view {
            View::Search => {
                let status = if self.searching {
                    if self.results.is_empty() {
                        "Searching…".into()
                    } else {
                        "Loading more results…".into()
                    }
                } else if !self.search_error.is_empty() {
                    self.search_error.clone()
                } else if self.results.is_empty() {
                    "No results.".into()
                } else {
                    String::new()
                };
                (
                    format!("Results for “{}”", self.query),
                    status,
                    self.results.clone(),
                )
            }
            View::Channel => {
                let list = self.channel_visible_list().clone();
                let status = if self.channel_loading {
                    format!("Loading {}…", self.channel_tab.label().to_lowercase())
                } else if !self.channel_error.is_empty() {
                    self.channel_error.clone()
                } else if list.is_empty() && self.channel_loaded[Self::channel_tab_index(self.channel_tab)] {
                    match self.channel_tab {
                        youtube::ChannelTab::Videos => "No videos found.".into(),
                        youtube::ChannelTab::Live => "No live streams or past broadcasts found.".into(),
                        youtube::ChannelTab::Shorts => "No Shorts found on this channel.".into(),
                    }
                } else if list.is_empty() {
                    String::new()
                } else {
                    String::new()
                };
                let t = if self.channel_title.is_empty() {
                    self.channel_id.clone()
                } else {
                    self.channel_title.clone()
                };
                (t, status, list)
            }
            View::Shorts => {
                let vids = self.collect_short_videos();
                let status = if vids.is_empty() {
                    "No Shorts discovered yet. Open a channel's Shorts tab or keep browsing.".into()
                } else {
                    String::new()
                };
                ("Shorts".into(), status, vids)
            }
            View::Live => {
                let vids = self.collect_live_videos();
                let status = if self.data.subscriptions.is_empty() {
                    "Subscribe to channels to see their live streams here.".into()
                } else if vids.is_empty() {
                    "No live or upcoming streams from subscriptions right now.".into()
                } else {
                    String::new()
                };
                ("Live now".into(), status, vids)
            }
            View::History => {
                let status = if self.data.history.is_empty() {
                    "Videos you play show up here.".into()
                } else {
                    String::new()
                };
                (
                    "Watch history".into(),
                    status,
                    self.data.history.iter().map(|h| h.video.clone()).collect(),
                )
            }
            View::Bookmarks => {
                let status = if self.data.bookmarks.is_empty() {
                    "Right-click a video to bookmark it.".into()
                } else {
                    String::new()
                };
                ("Bookmarks".into(), status, self.data.bookmarks.clone())
            }
            _ => match self.home_tab {
                HomeTab::Recommended => {
                    if self.recommended_uses_feed() {
                        let feed_status = self.subscription_feed_status();
                        let status = if feed_status.is_empty() {
                            "Showing your subscription feed until you watch or bookmark videos."
                                .into()
                        } else {
                            format!(
                                "Showing your subscription feed until you watch or bookmark videos. {feed_status}"
                            )
                        };
                        let vids = self
                            .feed
                            .as_ref()
                            .map(|f| f.videos.clone())
                            .unwrap_or_default();
                        ("Recommended for you".into(), status, vids)
                    } else {
                        let status = if self.data.history.is_empty() && self.data.bookmarks.is_empty() {
                            "Watch a few videos or bookmark some to personalize your Home recommendations.".into()
                        } else if self.recs_loading {
                            "Personalizing recommendations from your watch history…".into()
                        } else if !self.recs_error.is_empty() {
                            format!("Could not load recommendations: {}", self.recs_error)
                        } else {
                            String::new()
                        };
                        let vids = self.recs.clone().unwrap_or_default();
                        ("Recommended for you".into(), status, vids)
                    }
                }
                HomeTab::Subscriptions => {
                    let status = self.subscription_feed_status();
                    let vids = self
                        .feed
                        .as_ref()
                        .map(|f| f.videos.clone())
                        .unwrap_or_default();
                    ("Latest from subscriptions".into(), status, vids)
                }
            },
        };

        let videos = match self.view {
            View::Search | View::Channel => self.apply_filter_and_sort(raw_videos),
            View::Home if self.hide_shorts => raw_videos
                .into_iter()
                .filter(|v| !is_short(v))
                .collect(),
            _ => raw_videos,
        };

        // Toolbar
        ui.horizontal(|ui| {
            if self.view == View::Channel {
                if ui.add(styled_button("← Back")).clicked() {
                    let back = self.prev_view;
                    self.switch_view(back, &ctx);
                    return;
                }
                ui.add_space(6.0);
            }
            ui.label(RichText::new(&title).size(20.0).strong().color(TEXT));
            if self.view == View::Channel && self.platform == Platform::YouTube {
                ui.add_space(12.0);
                for tab in [
                    youtube::ChannelTab::Videos,
                    youtube::ChannelTab::Live,
                    youtube::ChannelTab::Shorts,
                ] {
                    let active = self.channel_tab == tab;
                    let btn = if active {
                        accent_button(tab.label())
                    } else {
                        styled_button(tab.label())
                    };
                    if ui.add(btn).clicked() && !active {
                        self.channel_tab = tab;
                        self.channel_seq += 1;
                        self.channel_loading = false;
                        self.channel_error.clear();
                        self.channel_limit = CHANNEL_STEP;
                        let idx = Self::channel_tab_index(tab);
                        if !self.channel_loaded[idx] {
                            self.fetch_channel(ctx.clone());
                        }
                    }
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if self.view == View::Home {
                    let recs_use_feed =
                        self.home_tab == HomeTab::Recommended && self.recommended_uses_feed();
                    let busy = match self.home_tab {
                        HomeTab::Recommended => {
                            if recs_use_feed {
                                self.feed_loading
                            } else {
                                self.recs_loading
                            }
                        }
                        HomeTab::Subscriptions => self.feed_loading,
                    };
                    let resp = ui.add_enabled(!busy, styled_button("Refresh"));
                    if resp.clicked() {
                        match self.home_tab {
                            HomeTab::Recommended => {
                                if recs_use_feed {
                                    self.load_feed(ctx.clone());
                                } else {
                                    self.load_recommendations(ctx.clone());
                                }
                            }
                            HomeTab::Subscriptions => self.load_feed(ctx.clone()),
                        }
                    }
                } else if self.view == View::Live {
                    if ui.add(styled_button("Refresh")).clicked() {
                        self.load_feed(ctx.clone());
                    }
                } else if self.view == View::Channel {
                    let cid = self.channel_id.clone();
                    let is_sub = self
                        .data
                        .subscriptions
                        .iter()
                        .any(|s| s.channel_id == cid);
                    if is_sub {
                        if ui.add(styled_button("Subscribed ✓")).clicked() {
                            if let Err(e) = self
                                .store
                                .update(|d| d.subscriptions.retain(|s| s.channel_id != cid))
                            {
                                self.show_toast(e, 8000, &ctx);
                            } else {
                                self.data = self.store.snapshot();
                                self.feed = None;
                                self.feed_generation += 1;
                                self.feed_loading = false;
                            }
                        }
                    } else if ui
                        .add_enabled(!self.submitting_sub, accent_button("Subscribe"))
                        .clicked()
                    {
                        self.subscribe(cid, ctx.clone());
                    }
                } else if self.view == View::History && !self.data.history.is_empty() {
                    if ui.add(styled_button("Clear history")).clicked() {
                        if let Err(e) = self.store.update(|d| d.history.clear()) {
                            self.show_toast(e, 8000, &ctx);
                        } else {
                            self.data = self.store.snapshot();
                            self.recs_dirty = true;
                        }
                    }
                }
            });
        });

        // Filter chips above the grid.
        let viewing_channel_shorts =
            self.view == View::Channel && self.channel_tab == youtube::ChannelTab::Shorts;
        if self.view == View::Home {
            ui.add_space(theme::SPACE_8);
            ui.horizontal_wrapped(|ui| {
                let accent = theme::ACCENT_YOUTUBE;
                if ui_cards::chip_button(
                    ui,
                    "Recommended",
                    self.home_tab == HomeTab::Recommended,
                    accent,
                ) {
                    self.set_home_tab(HomeTab::Recommended, &ctx);
                }
                if ui_cards::chip_button(
                    ui,
                    "Subscriptions",
                    self.home_tab == HomeTab::Subscriptions,
                    accent,
                ) {
                    self.set_home_tab(HomeTab::Subscriptions, &ctx);
                }
                if ui_cards::chip_button(ui, "Hide Shorts", self.hide_shorts, accent) {
                    self.hide_shorts = !self.hide_shorts;
                }
            });
        } else if matches!(self.view, View::Search | View::Channel) {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Sort:").color(MUTED).size(12.5));
                egui::ComboBox::from_id_salt("sort_mode")
                    .selected_text(self.search_sort.label())
                    .show_ui(ui, |ui| {
                        for mode in [
                            SearchSort::Relevance,
                            SearchSort::Newest,
                            SearchSort::MostViewed,
                            SearchSort::Longest,
                        ] {
                            ui.selectable_value(&mut self.search_sort, mode, mode.label());
                        }
                    });
                ui.add_space(12.0);
                if !viewing_channel_shorts
                    && ui_cards::chip_button(
                        ui,
                        "Hide Shorts",
                        self.hide_shorts,
                        theme::ACCENT_YOUTUBE,
                    )
                {
                    self.hide_shorts = !self.hide_shorts;
                }
            });
        }

        if !status.is_empty() {
            ui.add_space(4.0);
            ui.label(RichText::new(status).color(MUTED).size(13.5));
        }
        ui.add_space(12.0);

        let visible_count = videos.len().min(self.shown);
        let gap = 16.0;
        let row_spacing = 22.0;
        let avail_w = ui.available_width().max(240.0);
        let cols = ((avail_w + gap) / (250.0 + gap)).floor().max(1.0) as usize;
        let card_w = ((avail_w - gap * (cols as f32 - 1.0)) / cols as f32).max(180.0);
        let card_h = (card_w * 9.0 / 16.0).round() + 78.0;
        let clip = ui.clip_rect();
        let overscan = 240.0;

        self.thumbs.begin_frame();
        for chunk in videos[..visible_count].chunks(cols) {
            let row_top = ui.cursor().min.y;
            let row_bottom = row_top + card_h;
            let in_view = row_bottom >= clip.min.y - overscan && row_top <= clip.max.y + overscan;
            if in_view {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    for video in chunk {
                        self.request_thumb(video, &ctx);
                        self.render_card(ui, video, card_w);
                    }
                });
            } else {
                // Skip layout, painting, and thumbnail fetches for off-screen rows.
                ui.allocate_space(Vec2::new(avail_w, card_h));
            }
            ui.add_space(row_spacing);
        }

        ui.vertical_centered(|ui| {
            if videos.len() > self.shown {
                if ui.add(styled_button("Show more")).clicked() {
                    self.shown += PAGE;
                }
            } else if self.view == View::Search && !self.results.is_empty() && self.search_limit < 200
            {
                let label = if self.searching {
                    "Loading…"
                } else {
                    "Load more results"
                };
                if ui
                    .add_enabled(!self.searching, styled_button(label))
                    .clicked()
                {
                    self.load_more_search(ctx.clone());
                }
            } else if self.view == View::Channel
                && !self.channel_visible_list().is_empty()
                && self.channel_limit < 150
            {
                let label = if self.channel_loading {
                    "Loading…"
                } else {
                    "Load more videos"
                };
                if ui
                    .add_enabled(!self.channel_loading, styled_button(label))
                    .clicked()
                {
                    self.channel_limit += CHANNEL_STEP;
                    self.fetch_channel(ctx.clone());
                }
            }
        });
        ui.add_space(16.0);
    }

    fn render_card(&mut self, ui: &mut egui::Ui, video: &Video, width: f32) {
        let is_bookmarked = self.data.bookmarks.iter().any(|b| b.id == video.id);
        let is_subscribed = video
            .channel_id
            .as_ref()
            .is_some_and(|cid| self.data.subscriptions.iter().any(|s| s.channel_id == *cid));
        let card = CardView {
            platform: CardPlatform::YouTube,
            thumb_key: video.id.clone(),
            thumb_url: if video.thumbnail.is_empty() {
                youtube::thumbnail(&video.id)
            } else {
                video.thumbnail.clone()
            },
            title: video.title.clone(),
            channel: video.channel.clone(),
            meta: format_meta(video),
            duration: video.duration,
            live: video.is_live,
            upcoming: video.is_upcoming,
            offline: false,
            type_badge: if video.is_short {
                Some("SHORTS")
            } else if video.was_live {
                Some("STREAM")
            } else {
                None
            },
            viewers: video.view_count,
        };
        let menu = CardMenu {
            open_channel: video.channel_id.is_some(),
            follow: None,
            bookmark: Some(is_bookmarked),
            subscribe: if is_subscribed { None } else { Some(false) },
            not_interested: self.view == View::Home && self.home_tab == HomeTab::Recommended,
            hide_channel: self.view == View::Home
                && self.home_tab == HomeTab::Recommended
                && video.channel_id.is_some(),
            remove_history: self.view == View::History,
        };
        let action = self.render_shared_card(
            ui,
            &card,
            width,
            menu,
            Id::unique(("yt_card", &video.id, self.view as u8)),
        );
        if let Some(action) = action {
            match action {
                CardActionKind::Play => {
                    self.pending_action = Some(PendingAction::Play(video.clone(), false));
                }
                CardActionKind::AudioOnly => {
                    self.pending_action = Some(PendingAction::Play(video.clone(), true));
                }
                CardActionKind::OpenChannel => {
                    if let Some(cid) = &video.channel_id {
                        self.pending_action = Some(PendingAction::OpenChannel(
                            cid.clone(),
                            video.channel.clone(),
                        ));
                    }
                }
                CardActionKind::CopyUrl => {
                    self.pending_action = Some(PendingAction::CopyUrl(video.id.clone()));
                }
                CardActionKind::ToggleBookmark => {
                    self.pending_action =
                        Some(PendingAction::ToggleBookmark(video.clone()));
                }
                CardActionKind::ToggleSubscribe => {
                    if let Some(cid) = &video.channel_id {
                        self.pending_action = Some(PendingAction::Subscribe(cid.clone()));
                    }
                }
                CardActionKind::NotInterested => {
                    self.pending_action = Some(PendingAction::DismissVideo(
                        video.id.clone(),
                        video.title.clone(),
                    ));
                }
                CardActionKind::DontRecommendChannel => {
                    if let Some(cid) = &video.channel_id {
                        self.pending_action = Some(PendingAction::MuteChannel(
                            cid.clone(),
                            video.channel.clone(),
                        ));
                    }
                }
                CardActionKind::RemoveHistory => {
                    self.pending_action =
                        Some(PendingAction::RemoveHistory(video.id.clone()));
                }
                _ => {}
            }
        }
    }
    pub(crate) fn render_subscriptions(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        ui.label(RichText::new("Subscriptions").size(20.0).strong().color(TEXT));
        ui.add_space(12.0);

        ui.horizontal(|ui| {
            let input_w = (ui.available_width() - 120.0).clamp(160.0, 520.0);
            let resp = ui.add(
                egui::TextEdit::singleline(&mut self.sub_input)
                    .hint_text("Channel URL, @handle or UC… ID")
                    .desired_width(input_w)
                    .margin(Margin::symmetric(12, 7)),
            );
            let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let clicked = ui
                .add_enabled(!self.submitting_sub, styled_button("Subscribe"))
                .clicked();
            if enter || clicked {
                let input = self.sub_input.clone();
                self.subscribe(input, ctx.clone());
            }
        });

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.add(accent_button("Import subscriptions.csv")).clicked() {
                self.import_csv(&ctx);
            }
            if ui.add(styled_button("Export CSV")).clicked() {
                self.export_csv(&ctx);
            }
            if ui.add(styled_button("How to export from Google Takeout")).clicked() {
                setup::open_url("https://takeout.google.com/settings/takeout/custom/youtube");
            }
        });
        ui.label(
            RichText::new(
                "No login needed: export your YouTube subscriptions from Google Takeout as subscriptions.csv and import it here.",
            )
            .color(MUTED)
            .size(12.0),
        );

        ui.add_space(14.0);
        let subs = self.data.subscriptions.clone();
        if subs.is_empty() {
            ui.label(
                RichText::new(
                    "No subscriptions yet. Paste a channel URL / @handle above or import subscriptions.csv.",
                )
                .color(MUTED),
            );
            return;
        }

        let row_w = ui.available_width().min(640.0);
        let mut to_remove = None;
        let mut to_open = None;
        for sub in subs {
            ui.allocate_ui(Vec2::new(row_w, 46.0), |ui| {
                ui.set_width(row_w);
                ui.horizontal_centered(|ui| {
                    ui.vertical(|ui| {
                        let name_resp = ui.add(
                            egui::Label::new(RichText::new(&sub.title).color(TEXT).strong())
                                .sense(Sense::click()),
                        );
                        if name_resp.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        if name_resp.clicked() {
                            to_open = Some((sub.channel_id.clone(), sub.title.clone()));
                        }
                        ui.label(RichText::new(&sub.channel_id).color(MUTED).size(11.5));
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(styled_button("Remove")).clicked() {
                            to_remove = Some(sub.channel_id.clone());
                        }
                        if ui.add(styled_button("Open")).clicked() {
                            to_open = Some((sub.channel_id.clone(), sub.title.clone()));
                        }
                    });
                });
            });
            ui.separator();
        }
        if let Some((cid, title)) = to_open {
            self.open_channel(cid, title, &ctx);
        }
        if let Some(cid) = to_remove {
            if let Err(e) = self.store.update(|d| d.subscriptions.retain(|s| s.channel_id != cid)) {
                self.show_toast(e, 8000, &ctx);
            } else {
                self.data = self.store.snapshot();
                self.feed = None;
                self.feed_generation += 1;
                self.feed_loading = false;
            }
        }
    }

}
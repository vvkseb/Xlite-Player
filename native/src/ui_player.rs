use crate::*;
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontId, Frame, Layout, Margin, RichText, Sense,
    Shape, Stroke, Vec2,
};
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Duration;

const PREVIEW_CACHE_LIMIT: usize = 4;

pub struct SeekPreviewState {
    pub storyboard: Option<seek_preview::Storyboard>,
    pub generation: u64,
    pub textures: HashMap<String, TextureHandle>,
    pub order: VecDeque<String>,
    pub inflight: HashSet<String>,
    pub failed: HashSet<String>,
    pub hover_time: Option<f64>,
}

impl Default for SeekPreviewState {
    fn default() -> Self {
        Self {
            storyboard: None,
            generation: 0,
            textures: HashMap::new(),
            order: VecDeque::new(),
            inflight: HashSet::new(),
            failed: HashSet::new(),
            hover_time: None,
        }
    }
}

impl SeekPreviewState {
    pub fn reset(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.storyboard = None;
        self.textures.clear();
        self.order.clear();
        self.inflight.clear();
        self.failed.clear();
        self.hover_time = None;
    }
}

impl YtLiteApp {
    pub(crate) fn render_player_view(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if let Some(p) = &mut self.embedded {
            p.poll_events();
        }
        let state = self
            .embedded
            .as_ref()
            .map(|p| p.state.clone())
            .unwrap_or_default();
        self.track_embedded_playback(&state, &ctx);
        self.track_twitch_playback(&state, &ctx);
        self.track_kick_playback(&state, &ctx);
        if state.active
            || state.loading
            || self.twitch.is_resolving()
            || self.kick.is_resolving()
        {
            ctx.request_repaint_after(Duration::from_millis(120));
        }

        // Player keyboard shortcuts
        if !ctx.egui_wants_keyboard_input() {
            let (space, left, right, up, down, mute, full, esc) = ctx.input(|i| {
                (
                    i.key_pressed(egui::Key::Space),
                    i.key_pressed(egui::Key::ArrowLeft),
                    i.key_pressed(egui::Key::ArrowRight),
                    i.key_pressed(egui::Key::ArrowUp),
                    i.key_pressed(egui::Key::ArrowDown),
                    i.key_pressed(egui::Key::M),
                    i.key_pressed(egui::Key::F),
                    i.key_pressed(egui::Key::Escape),
                )
            });
            if state.ended && space {
                if self.platform == Platform::Twitch {
                    self.replay_twitch(&ctx);
                    return;
                }
                if self.platform == Platform::Kick {
                    self.replay_kick(&ctx);
                    return;
                }
                if let Some(v) = self.playing_video.clone() {
                    self.play(v, state.audio_only, &ctx);
                    return;
                }
            }
            if let Some(p) = &mut self.embedded {
                if space { p.toggle_pause(); }
                if left { p.seek_relative(-10.0); }
                if right { p.seek_relative(10.0); }
                if up { p.set_volume(state.volume + 5.0); }
                if down { p.set_volume(state.volume - 5.0); }
                if mute { p.toggle_mute(); }
            }
            if full {
                self.toggle_player_fullscreen(&ctx);
            }
            if esc {
                if self.player_fullscreen {
                    self.toggle_player_fullscreen(&ctx);
                } else {
                    let back = self.player_prev_view;
                    self.switch_view(back, &ctx);
                    return;
                }
            }
        }

        let is_twitch = self.platform == Platform::Twitch;
        let is_kick = self.platform == Platform::Kick;
        let twitch_active = if is_twitch {
            self.twitch.playing.clone()
        } else {
            None
        };
        if is_twitch && twitch_active.is_none() {
            let back = self.player_prev_view;
            self.switch_view(back, &ctx);
            return;
        }
        let kick_active = if is_kick {
            self.kick.playing.clone()
        } else {
            None
        };
        if is_kick && kick_active.is_none() {
            let back = self.player_prev_view;
            self.switch_view(back, &ctx);
            return;
        }
        let video = if is_twitch || is_kick {
            None
        } else {
            self.playing_video.clone()
        };
        if !is_twitch && !is_kick && video.is_none() {
            let back = self.player_prev_view;
            self.switch_view(back, &ctx);
            return;
        }
        let (header_title, header_channel, header_channel_id) = if let Some(t) = &twitch_active {
            (
                t.item.title.clone(),
                t.item.display_name.clone(),
                None,
            )
        } else if let Some(k) = &kick_active {
            (k.item.title.clone(), k.item.display_name.clone(), None)
        } else {
            let v = video.as_ref().expect("video or platform stream");
            (v.title.clone(), v.channel.clone(), v.channel_id.clone())
        };
        let resolving = (is_twitch && twitch_active.as_ref().is_some_and(|t| t.resolving))
            || (is_kick && kick_active.as_ref().is_some_and(|k| k.resolving));
        let ad_break = is_twitch && self.twitch.ad_break();
        let twitch_live = is_twitch
            && twitch_active.as_ref().is_some_and(|t| {
                t.item.kind() == twitch::TwitchMediaKind::Live && (t.item.live || !t.resolving)
            });
        let kick_live = is_kick
            && kick_active
                .as_ref()
                .is_some_and(|k| k.item.live || !k.resolving);
        let twitch_kind_label = twitch_active.as_ref().and_then(|t| {
            if t.resolving {
                None
            } else {
                match t.item.kind() {
                    twitch::TwitchMediaKind::Live => None,
                    twitch::TwitchMediaKind::Vod => Some("VOD"),
                    twitch::TwitchMediaKind::Clip => Some("CLIP"),
                }
            }
        });
        let twitch_login = twitch_active.as_ref().map(|t| t.item.login.clone());
        let kick_slug = kick_active.as_ref().map(|k| k.item.slug.clone());
        let followed = if is_kick {
            kick_slug
                .as_deref()
                .is_some_and(|slug| self.kick_is_followed(slug))
        } else {
            twitch_login
                .as_deref()
                .is_some_and(|login| self.twitch_is_followed(login))
        };
        let platform_live = twitch_live || kick_live;
        let platform_category = twitch_active
            .as_ref()
            .map(|t| t.item.category.clone())
            .or_else(|| kick_active.as_ref().map(|k| k.item.category.clone()))
            .unwrap_or_default();

        let mut go_back = false;
        let mut open_chan = false;
        let mut toggle_follow = false;
        let mut toggle_bookmark = false;
        // Autoplay next unwatched related video when current video ends (YouTube only).
        if !is_twitch && !is_kick {
            if let Some(video) = &video {
                if state.ended
                    && self.autoplay_next
                    && self.autoplay_fired_for.as_deref() != Some(video.id.as_str())
                {
                    let next_vid = self
                        .related_videos
                        .iter()
                        .find(|v| !self.data.history.iter().any(|h| h.video.id == v.id))
                        .cloned();
                    if let Some(next_vid) = next_vid {
                        self.autoplay_fired_for = Some(video.id.clone());
                        self.play(next_vid, state.audio_only, &ctx);
                        return;
                    }
                }
            }
        }

        // Right-hand "Up Next" panel (YouTube only, when not fullscreen and window is wide enough).
        let mut play_next: Option<Video> = None;
        let wide_player = ui.available_width() >= 1000.0;
        if !is_twitch && !is_kick && !self.player_fullscreen && wide_player {
            egui::Panel::right("up_next_panel")
                .exact_size(340.0)
                .resizable(false)
                .frame(Frame::new().fill(theme::SURFACE1).inner_margin(Margin::same(12)))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Up Next").color(TEXT).strong().size(14.5));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.checkbox(
                                &mut self.autoplay_next,
                                RichText::new("Autoplay").color(MUTED).size(12.0),
                            );
                        });
                    });
                    ui.add_space(6.0);
                    if self.related_loading {
                        ui.label(RichText::new("Loading recommendations…").color(MUTED).size(12.5));
                    } else if !self.related_error.is_empty() {
                        ui.add(
                            egui::Label::new(
                                RichText::new(&self.related_error).color(MUTED).size(12.5),
                            )
                            .wrap(),
                        );
                    } else if self.related_videos.is_empty() {
                        ui.label(RichText::new("No related videos found.").color(MUTED).size(12.5));
                    } else {
                        self.thumbs.begin_frame();
                        egui::ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 8.0;
                                let list = self.related_videos.clone();
                                for rel in &list {
                                    self.request_thumb(rel, &ctx);
                                    let row_h = 84.0;
                                    let row_w = ui.available_width();
                                    let (rect, resp) = ui.allocate_exact_size(
                                        Vec2::new(row_w, row_h),
                                        Sense::click(),
                                    );
                                    if resp.hovered() {
                                        ui.painter().rect_filled(rect, CornerRadius::same(6), HOVER);
                                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                    }
                                    let thumb_w = 150.0;
                                    let thumb_rect = egui::Rect::from_min_size(
                                        egui::pos2(rect.min.x + 2.0, rect.min.y + 2.0),
                                        Vec2::new(thumb_w, row_h - 4.0),
                                    );
                                    ui.painter().rect_filled(thumb_rect, CornerRadius::same(6), SURFACE);
                                    if let Some(tex) = self.thumbs.get(&rel.id) {
                                        ui.painter().image(
                                            tex.id(),
                                            thumb_rect,
                                            egui::Rect::from_min_max(
                                                egui::pos2(0.0, 0.0),
                                                egui::pos2(1.0, 1.0),
                                            ),
                                            Color32::WHITE,
                                        );
                                    }
                                    if let Some(dur) = rel.duration.filter(|&d| d > 0.0) {
                                        let badge = format_duration(dur);
                                        let galley = ui.painter().layout_no_wrap(
                                            badge,
                                            FontId::proportional(10.0),
                                            Color32::WHITE,
                                        );
                                        let pad = Vec2::new(4.0, 2.0);
                                        let bpos = egui::pos2(
                                            thumb_rect.max.x - galley.size().x - pad.x * 2.0 - 3.0,
                                            thumb_rect.max.y - galley.size().y - pad.y * 2.0 - 3.0,
                                        );
                                        let brect = egui::Rect::from_min_size(
                                            bpos,
                                            galley.size() + pad * 2.0,
                                        );
                                        ui.painter().rect_filled(
                                            brect,
                                            CornerRadius::same(3),
                                            Color32::from_black_alpha(200),
                                        );
                                        ui.painter().galley(bpos + pad, galley, Color32::WHITE);
                                    }
                                    let text_rect = egui::Rect::from_min_max(
                                        egui::pos2(thumb_rect.max.x + 8.0, rect.min.y + 3.0),
                                        egui::pos2(rect.max.x - 4.0, rect.max.y - 3.0),
                                    );
                                    ui.scope_builder(egui::UiBuilder::new().max_rect(text_rect), |ui| {
                                        ui.vertical(|ui| {
                                            ui.spacing_mut().item_spacing.y = 2.0;
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(truncate_chars(&rel.title, 48))
                                                        .color(TEXT)
                                                        .size(12.0),
                                                )
                                                .wrap(),
                                            );
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(&rel.channel)
                                                        .color(MUTED)
                                                        .size(11.0),
                                                )
                                                .truncate(),
                                            );
                                        });
                                    });
                                    if resp.clicked() {
                                        play_next = Some(rel.clone());
                                    }
                                }
                            });
                    }
                });
        }
        if let Some(next_vid) = play_next {
            self.play(next_vid, state.audio_only, &ctx);
            return;
        }

        // Video viewport area. Reserve controls + title row + (on narrow windows) Up Next below.
        let preview_ready = self.seek_preview.storyboard.is_some()
            && !state.is_live
            && !platform_live
            && !resolving;
        let controls_h = if preview_ready { 118.0 } else { 78.0 };
        let title_h = if self.player_fullscreen { 0.0 } else { 68.0 };
        let upnext_below_h = if !self.player_fullscreen && !wide_player && !is_twitch && !is_kick {
            220.0
        } else {
            0.0
        };
        let video_h = (ui.available_height() - controls_h - title_h - upnext_below_h).max(120.0);
        let (video_rect, video_resp) = ui.allocate_exact_size(
            Vec2::new(ui.available_width(), video_h),
            Sense::click(),
        );
        ui.painter()
            .rect_filled(video_rect, CornerRadius::same(theme::RADIUS_THUMB), Color32::BLACK);

        if video_resp.double_clicked() {
            // Undo the pause toggled by the first click of the double-click.
            if let Some(p) = &self.embedded {
                p.toggle_pause();
            }
            self.toggle_player_fullscreen(&ctx);
        } else if video_resp.clicked()
            && !resolving
            && !state.loading
            && state.error.is_none()
            && !state.ended
        {
            if let Some(p) = &self.embedded {
                p.toggle_pause();
            }
        }

        let show_native_surface = !resolving
            && !state.audio_only
            && !state.loading
            && state.error.is_none()
            && !state.ended;

        if let Some(p) = &mut self.embedded {
            if show_native_surface {
                let ppp = ctx.pixels_per_point();
                let x = (video_rect.min.x * ppp).round() as i32;
                let y = (video_rect.min.y * ppp).round() as i32;
                let w = (video_rect.width() * ppp).round() as i32;
                let h = (video_rect.height() * ppp).round() as i32;
                p.set_rect(x, y, w, h);
            } else {
                p.set_visible(false);
            }
        }

        // Draw loading / audio-only / error / ended overlay inside the dark video frame.
        let mut retry_clicked = false;
        let mut open_settings_clicked = false;
        let cookies_configured = !self.data.settings.cookies_source.is_empty();
        if !show_native_surface {
            let center = video_rect.center();
            if let Some(err) = &state.error {
                let err_rect = video_rect.shrink2(Vec2::new(40.0, 40.0));
                ui.scope_builder(egui::UiBuilder::new().max_rect(err_rect), |ui| {
                    ui.vertical_centered(|ui| {
                        if state.bot_check {
                            ui.add_space((err_rect.height() * 0.20).max(0.0));
                            ui.label(
                                RichText::new("YouTube asked for a sign-in check")
                                    .color(ACCENT)
                                    .strong()
                                    .size(17.0),
                            );
                            ui.add_space(8.0);
                            ui.add(
                                egui::Label::new(
                                    RichText::new(
                                        "YouTube blocked this request with a \"not a bot\" check. This can happen on shared Wi-Fi, VPNs, or after repeated requests. It is not necessarily a problem with this video.",
                                    )
                                    .color(TEXT)
                                    .size(13.0),
                                )
                                .wrap(),
                            );
                            ui.add_space(12.0);
                            ui.horizontal(|ui| {
                                if ui.add(accent_button("Retry")).clicked() {
                                    retry_clicked = true;
                                }
                                if ui.add(styled_button("Open YouTube cookies settings")).clicked()
                                {
                                    open_settings_clicked = true;
                                }
                            });
                            ui.add_space(10.0);
                            let hint = if cookies_configured {
                                "Cookies are configured but YouTube still asked for a check. They may be expired or from the wrong browser profile. Try another source or a fresh cookies.txt file in Settings → Playback → YouTube cookies."
                            } else {
                                "Open Settings → Playback → YouTube cookies to use Firefox (best on Windows) or a cookies.txt file."
                            };
                            ui.add(
                                egui::Label::new(RichText::new(hint).color(MUTED).size(12.0))
                                    .wrap(),
                            );
                            if let Some(detail) = &state.error_detail {
                                ui.add_space(8.0);
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(detail)
                                            .color(MUTED)
                                            .monospace()
                                            .size(10.5),
                                    )
                                    .wrap(),
                                );
                            }
                        } else {
                            ui.add_space((err_rect.height() * 0.28).max(0.0));
                            ui.label(
                                RichText::new(if is_twitch {
                                    "Could not play Twitch stream"
                                } else if is_kick {
                                    "Could not play Kick stream"
                                } else {
                                    "Could not play video"
                                })
                                .color(theme::accent_for(self.platform))
                                .strong()
                                .size(16.0),
                            );
                            ui.add_space(6.0);
                            ui.add(
                                egui::Label::new(
                                    RichText::new(err).color(TEXT).monospace().size(12.0),
                                )
                                .wrap(),
                            );
                            ui.add_space(10.0);
                            ui.horizontal(|ui| {
                                if ui.add(accent_button("Retry")).clicked() {
                                    retry_clicked = true;
                                }
                                if !is_twitch && !is_kick
                                    && ui
                                        .add(styled_button("YouTube cookies settings"))
                                        .clicked()
                                {
                                    open_settings_clicked = true;
                                }
                            });
                            ui.add_space(8.0);
                            ui.label(
                                RichText::new(if is_twitch {
                                    "Try again, or check that the channel is still live."
                                } else if is_kick {
                                    "Try again, or search for a live Kick channel."
                                } else if cookies_configured {
                                    "Try Retry, or adjust YouTube cookies in Settings → Playback if YouTube keeps blocking playback."
                                } else {
                                    "Try Retry, or configure YouTube cookies in Settings → Playback if YouTube keeps blocking playback."
                                })
                                .color(MUTED)
                                .size(12.5),
                            );
                        }
                    });
                });
                if retry_clicked {
                    if is_twitch {
                        self.replay_twitch(&ctx);
                        return;
                    }
                    if is_kick {
                        self.replay_kick(&ctx);
                        return;
                    }
                    if let Some(v) = video.clone() {
                        self.play(v, state.audio_only, &ctx);
                        return;
                    }
                }
                if open_settings_clicked {
                    self.settings_focus_cookies = true;
                    self.switch_view(View::Settings, &ctx);
                    return;
                }
            } else if resolving {
                ui.painter().text(
                    center,
                    Align2::CENTER_CENTER,
                    if is_kick {
                        "Resolving Kick stream…"
                    } else {
                        "Resolving live stream…"
                    },
                    FontId::proportional(15.0),
                    TEXT,
                );
            } else if state.loading {
                let loading_text = if state.retrying
                    || (!is_twitch && !is_kick && state.attempt >= 2)
                {
                    "Retrying with standard YouTube method…"
                } else if !is_twitch && !is_kick && state.attempt == 1 {
                    "Trying faster YouTube method…"
                } else {
                    "Loading stream…"
                };
                ui.painter().text(
                    center,
                    Align2::CENTER_CENTER,
                    loading_text,
                    FontId::proportional(15.0),
                    TEXT,
                );
            } else if state.audio_only {
                ui.painter().text(
                    center - Vec2::new(0.0, 10.0),
                    Align2::CENTER_CENTER,
                    "Audio only mode",
                    FontId::proportional(16.0),
                    TEXT,
                );
                ui.painter().text(
                    center + Vec2::new(0.0, 14.0),
                    Align2::CENTER_CENTER,
                    &header_title,
                    FontId::proportional(13.0),
                    MUTED,
                );
            } else if state.ended {
                let end_rect = video_rect.shrink2(Vec2::new(40.0, 40.0));
                let mut replay = false;
                ui.scope_builder(egui::UiBuilder::new().max_rect(end_rect), |ui| {
                    ui.vertical_centered(|ui| {
                        ui.add_space((end_rect.height() * 0.42).max(0.0));
                        ui.label(
                            RichText::new("Playback finished")
                                .color(TEXT)
                                .strong()
                                .size(16.0),
                        );
                        ui.add_space(10.0);
                        if ui.add(accent_button("Replay (Space)")).clicked() {
                            replay = true;
                        }
                    });
                });
                if replay {
                    if is_twitch {
                        self.replay_twitch(&ctx);
                        return;
                    }
                    if is_kick {
                        self.replay_kick(&ctx);
                        return;
                    }
                    if let Some(v) = video.clone() {
                        self.play(v, state.audio_only, &ctx);
                        return;
                    }
                }
            }
        }

        // Bottom controls bar
        Frame::new()
            .fill(theme::SURFACE1)
            .inner_margin(Margin::symmetric(16, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let accent = theme::accent_for(self.platform);
                ui.horizontal(|ui| {
                    if preview_ready {
                        let target = self
                            .seek_preview
                            .hover_time
                            .or(self.seek_drag)
                            .unwrap_or(state.time_pos)
                            .clamp(0.0, state.duration.max(0.0));
                        let live_hover = self.seek_preview.hover_time.is_some()
                            || self.seek_drag.is_some();
                        self.render_preview_box(ui, target, live_hover, accent);
                        ui.add_space(10.0);
                    }
                    let col_w = ui.available_width();
                    ui.vertical(|ui| {
                        ui.set_width(col_w);
                // Seek bar (or live indicator)
                if state.is_live || platform_live || resolving {
                    ui.horizontal(|ui| {
                        let live_text = if ad_break {
                            "● Ad break, waiting for the stream"
                        } else if resolving {
                            if is_kick {
                                "● Connecting to Kick…"
                            } else {
                                "● Connecting to Twitch…"
                            }
                        } else {
                            "● LIVE STREAM"
                        };
                        ui.label(RichText::new(live_text).color(LIVE_RED).strong().size(12.0));
                        if state.cached_time > 0.0 && !ad_break && !resolving {
                            ui.label(
                                RichText::new(format!("· Buffer {:.0}s", state.cached_time))
                                    .color(MUTED)
                                    .size(12.0),
                            );
                        }
                    });
                } else {
                    let total = state.duration.max(0.0);
                    let display_pos = self.seek_drag.unwrap_or(state.time_pos).clamp(0.0, total);
                    let bar_w = ui.available_width().max(100.0);
                    let (seek_rect, seek_resp) = ui.allocate_exact_size(
                        Vec2::new(bar_w, 16.0),
                        Sense::click_and_drag(),
                    );
                    let cy = seek_rect.center().y;
                    let track_rect = egui::Rect::from_min_max(
                        egui::pos2(seek_rect.min.x, cy - 2.5),
                        egui::pos2(seek_rect.max.x, cy + 2.5),
                    );
                    let painter = ui.painter();
                    painter.rect_filled(track_rect, CornerRadius::same(3), Color32::from_rgb(0x3a, 0x3a, 0x3a));

                    if total > 0.0 {
                        let cached_frac = ((state.time_pos + state.cached_time) / total).clamp(0.0, 1.0) as f32;
                        let buf_rect = egui::Rect::from_min_max(
                            track_rect.min,
                            egui::pos2(track_rect.min.x + track_rect.width() * cached_frac, track_rect.max.y),
                        );
                        painter.rect_filled(buf_rect, CornerRadius::same(3), Color32::from_rgb(0x66, 0x66, 0x66));

                        let played_frac = (display_pos / total).clamp(0.0, 1.0) as f32;
                        let played_x = track_rect.min.x + track_rect.width() * played_frac;
                        let fill_rect = egui::Rect::from_min_max(
                            track_rect.min,
                            egui::pos2(played_x, track_rect.max.y),
                        );
                        painter.rect_filled(fill_rect, CornerRadius::same(3), accent);

                        let knob_r = if seek_resp.hovered() || seek_resp.dragged() { 7.0 } else { 5.0 };
                        painter.circle_filled(egui::pos2(played_x, cy), knob_r, accent);
                    }

                    if seek_resp.hovered() || seek_resp.dragged() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if total > 0.0 && (seek_resp.hovered() || seek_resp.dragged()) {
                        if let Some(pos) = seek_resp
                            .hover_pos()
                            .or_else(|| seek_resp.interact_pointer_pos())
                        {
                            let frac = ((pos.x - track_rect.min.x) / track_rect.width())
                                .clamp(0.0, 1.0) as f64;
                            let target = frac * total;
                            if self.seek_preview.hover_time != Some(target) {
                                self.seek_preview.hover_time = Some(target);
                                ui.ctx().request_repaint();
                            }
                        }
                    } else if self.seek_preview.hover_time.is_some() {
                        self.seek_preview.hover_time = None;
                        ui.ctx().request_repaint();
                    }
                    if total > 0.0 && (seek_resp.dragged() || seek_resp.clicked()) {
                        if let Some(pos) = seek_resp.interact_pointer_pos() {
                            let frac = ((pos.x - track_rect.min.x) / track_rect.width()).clamp(0.0, 1.0) as f64;
                            let target = frac * total;
                            if seek_resp.dragged() {
                                self.seek_drag = Some(target);
                                self.seek_preview.hover_time = Some(target);
                            } else {
                                self.seek_drag = None;
                                if let Some(p) = &self.embedded {
                                    p.seek_absolute(target);
                                }
                            }
                        }
                    }
                    if seek_resp.drag_stopped() {
                        if let Some(target) = self.seek_drag.take() {
                            if let Some(p) = &self.embedded {
                                p.seek_absolute(target);
                            }
                        }
                    }
                }

                ui.add_space(6.0);

                // Transport & audio controls row
                ui.horizontal(|ui| {
                    // Play / Pause with crisp painted icon
                    let (pp_rect, pp_resp) =
                        ui.allocate_exact_size(Vec2::new(36.0, 32.0), Sense::click());
                    let pp_fill = if pp_resp.is_pointer_button_down_on() {
                        Color32::from_rgb(0x4c, 0x4c, 0x4c)
                    } else if pp_resp.hovered() {
                        Color32::from_rgb(0x36, 0x36, 0x36)
                    } else {
                        Color32::from_rgb(0x24, 0x24, 0x24)
                    };
                    ui.painter().rect_filled(pp_rect, CornerRadius::same(8), pp_fill);
                    let c = pp_rect.center();
                    if state.paused {
                        ui.painter().add(Shape::convex_polygon(
                            vec![
                                egui::pos2(c.x - 4.5, c.y - 6.5),
                                egui::pos2(c.x + 6.5, c.y),
                                egui::pos2(c.x - 4.5, c.y + 6.5),
                            ],
                            Color32::WHITE,
                            Stroke::NONE,
                        ));
                    } else {
                        ui.painter().rect_filled(
                            egui::Rect::from_center_size(egui::pos2(c.x - 3.5, c.y), Vec2::new(3.5, 12.0)),
                            CornerRadius::same(1),
                            Color32::WHITE,
                        );
                        ui.painter().rect_filled(
                            egui::Rect::from_center_size(egui::pos2(c.x + 3.5, c.y), Vec2::new(3.5, 12.0)),
                            CornerRadius::same(1),
                            Color32::WHITE,
                        );
                    }
                    if pp_resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if pp_resp.clicked() {
                        if let Some(p) = &self.embedded {
                            p.toggle_pause();
                        }
                    }

                    if !state.is_live && !platform_live && !resolving {
                        if ui.add(styled_button("-10s")).clicked() {
                            if let Some(p) = &self.embedded { p.seek_relative(-10.0); }
                        }
                        if ui.add(styled_button("+10s")).clicked() {
                            if let Some(p) = &self.embedded { p.seek_relative(10.0); }
                        }
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(format!(
                                "{} / {}",
                                format_duration(self.seek_drag.unwrap_or(state.time_pos)),
                                format_duration(state.duration)
                            ))
                            .color(TEXT)
                            .monospace()
                            .size(12.5),
                        );
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let fs_label = if self.player_fullscreen {
                            "Exit Fullscreen"
                        } else {
                            "Fullscreen"
                        };
                        if ui.add(styled_button(fs_label)).clicked() {
                            self.toggle_player_fullscreen(&ctx);
                        }

                        let speeds = [0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0];
                        let speed_label = format!("{:.2}", state.speed)
                            .trim_end_matches('0')
                            .trim_end_matches('.')
                            .to_string()
                            + "x";
                        if ui
                            .add(styled_button(&speed_label))
                            .on_hover_text("Click to cycle playback speed")
                            .clicked()
                        {
                            let next = speeds
                                .iter()
                                .copied()
                                .find(|&s| s > state.speed + 0.05)
                                .unwrap_or(speeds[0]);
                            if let Some(p) = &self.embedded {
                                p.set_speed(next);
                            }
                        }

                        let mut vol = state.volume;
                        if ui
                            .add(
                                egui::Slider::new(&mut vol, 0.0..=100.0)
                                    .show_value(false)
                                    .trailing_fill(true),
                            )
                            .changed()
                        {
                            if let Some(p) = &self.embedded {
                                p.set_volume(vol);
                            }
                        }

                        let mute_label = if state.muted || state.volume <= 0.5 {
                            "Unmute"
                        } else {
                            "Mute"
                        };
                        if ui.add(styled_button(mute_label)).clicked() {
                            if let Some(p) = &self.embedded {
                                p.toggle_mute();
                            }
                        }
                    });
                });
                    });
                });
            });

        // Title / channel row below the controls.
        if !self.player_fullscreen {
            let info_meta = if let Some(v) = &video {
                format_meta(v)
            } else if !platform_category.is_empty() {
                platform_category.clone()
            } else {
                String::new()
            };
            Frame::new()
                .fill(theme::BG)
                .inner_margin(Margin::symmetric(16, 10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        if ui.add(styled_button("← Back")).clicked() {
                            go_back = true;
                        }
                        ui.add_space(6.0);
                        let (av_rect, _) =
                            ui.allocate_exact_size(Vec2::new(40.0, 40.0), Sense::hover());
                        ui.painter().circle_filled(
                            av_rect.center(),
                            20.0,
                            avatar_color_for(&header_channel),
                        );
                        let initial = header_channel
                            .chars()
                            .find(|c| c.is_alphanumeric())
                            .unwrap_or('?')
                            .to_uppercase()
                            .next()
                            .unwrap_or('?');
                        ui.painter().text(
                            av_rect.center(),
                            Align2::CENTER_CENTER,
                            initial.to_string(),
                            FontId::proportional(15.0),
                            Color32::WHITE,
                        );
                        ui.add_space(8.0);
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&header_title)
                                        .color(theme::TEXT)
                                        .strong()
                                        .size(15.0),
                                )
                                .truncate(),
                            );
                            ui.horizontal(|ui| {
                                let ch = ui.add(
                                    egui::Label::new(
                                        RichText::new(&header_channel)
                                            .color(theme::MUTED)
                                            .size(12.5),
                                    )
                                    .sense(Sense::click()),
                                );
                                let ch_clickable = is_twitch || header_channel_id.is_some();
                                if ch.hovered() && ch_clickable {
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                }
                                if ch.clicked() && ch_clickable {
                                    open_chan = true;
                                }
                                if state.is_live || platform_live {
                                    ui.label(
                                        RichText::new("  ● LIVE")
                                            .color(theme::LIVE_RED)
                                            .strong()
                                            .size(11.5),
                                    );
                                }
                                if let Some(kind) = twitch_kind_label {
                                    ui.label(
                                        RichText::new(format!("  {kind}"))
                                            .color(theme::accent_for(self.platform))
                                            .strong()
                                            .size(11.0),
                                    );
                                }
                                if !info_meta.is_empty() {
                                    ui.label(
                                        RichText::new(format!("  · {info_meta}"))
                                            .color(theme::MUTED)
                                            .size(12.0),
                                    );
                                }
                            });
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if is_twitch || is_kick {
                                let label = if followed { "Following" } else { "Follow" };
                                if ui.add(styled_button(label)).clicked() {
                                    toggle_follow = true;
                                }
                            } else if video.is_some() {
                                let label = if self.data.bookmarks.iter().any(|b| {
                                    video.as_ref().is_some_and(|v| b.id == v.id)
                                }) {
                                    "Remove bookmark"
                                } else {
                                    "Bookmark"
                                };
                                if ui.add(styled_button(label)).clicked() {
                                    toggle_bookmark = true;
                                }
                            }
                        });
                    });
                });
            if toggle_bookmark {
                if let Some(v) = video.clone() {
                    self.pending_action = Some(PendingAction::ToggleBookmark(v));
                }
            }
        }

        // Under 1000 px, Up Next moves below the player.
        if !self.player_fullscreen && !wide_player && !is_twitch && !is_kick {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Up Next")
                        .color(theme::TEXT)
                        .strong()
                        .size(14.5),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.checkbox(
                        &mut self.autoplay_next,
                        RichText::new("Autoplay").color(theme::MUTED).size(12.0),
                    );
                });
            });
            ui.add_space(4.0);
            if self.related_loading {
                ui.label(
                    RichText::new("Loading recommendations…")
                        .color(theme::MUTED)
                        .size(12.5),
                );
            } else if !self.related_error.is_empty() {
                ui.label(
                    RichText::new(&self.related_error)
                        .color(theme::MUTED)
                        .size(12.5),
                );
            } else if self.related_videos.is_empty() {
                ui.label(
                    RichText::new("No related videos found.")
                        .color(theme::MUTED)
                        .size(12.5),
                );
            } else {
                let list: Vec<Video> = self.related_videos.iter().take(3).cloned().collect();
                let mut next_click = None;
                for rel in &list {
                    self.request_thumb(rel, &ctx);
                    let row_h = 52.0;
                    let (rect, resp) = ui.allocate_exact_size(
                        Vec2::new(ui.available_width(), row_h),
                        Sense::click(),
                    );
                    if resp.hovered() {
                        ui.painter().rect_filled(
                            rect,
                            CornerRadius::same(6),
                            theme::HOVER,
                        );
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    let thumb_rect = egui::Rect::from_min_size(
                        egui::pos2(rect.min.x + 2.0, rect.min.y + 2.0),
                        Vec2::new(84.0, row_h - 4.0),
                    );
                    ui.painter().rect_filled(
                        thumb_rect,
                        CornerRadius::same(5),
                        theme::SURFACE2,
                    );
                    if let Some(tex) = self.thumbs.get(&rel.id) {
                        ui.painter().image(
                            tex.id(),
                            thumb_rect,
                            egui::Rect::from_min_max(
                                egui::pos2(0.0, 0.0),
                                egui::pos2(1.0, 1.0),
                            ),
                            Color32::WHITE,
                        );
                    }
                    ui.painter().text(
                        egui::pos2(thumb_rect.max.x + 8.0, rect.center().y),
                        Align2::LEFT_CENTER,
                        truncate_chars(&rel.title, 78),
                        FontId::proportional(12.5),
                        theme::TEXT,
                    );
                    if resp.clicked() {
                        next_click = Some(rel.clone());
                    }
                }
                if let Some(next_vid) = next_click {
                    self.play(next_vid, state.audio_only, &ctx);
                    return;
                }
            }
        }

        if go_back {
            let back = self.player_prev_view;
            self.switch_view(back, &ctx);
            return;
        }
        if toggle_follow {
            if is_kick {
                if let Some(slug) = kick_slug.clone() {
                    self.toggle_kick_follow(&slug, &ctx);
                }
            } else if let Some(login) = twitch_login.clone() {
                self.toggle_twitch_follow(&login, &ctx);
            }
        }
        if open_chan {
            if is_twitch {
                if let Some(login) = twitch_login.clone() {
                    self.open_twitch_channel(login, &ctx);
                    return;
                }
            } else if !is_kick {
                if let Some(cid) = header_channel_id.clone() {
                    let title = header_channel.clone();
                    self.open_channel(cid, title, &ctx);
                    return;
                }
            }
        }
    }

    pub(crate) fn start_youtube_storyboard(&mut self, video_id: &str, ctx: &egui::Context) {
        self.seek_preview.reset();
        let generation = self.seek_preview.generation;
        let http = self.http.clone();
        let tx = self.tx.clone();
        let id = video_id.to_string();
        let repaint = ctx.clone();
        self.rt.spawn(async move {
            let result = crate::youtube::fetch_storyboard(&http, &id).await;
            let _ = tx.send(Msg::Storyboard { generation, result });
            repaint.request_repaint();
        });
    }

    pub(crate) fn start_twitch_storyboard(&mut self, seek_url: &str, ctx: &egui::Context) {
        self.seek_preview.reset();
        let generation = self.seek_preview.generation;
        let http = self.http.clone();
        let tx = self.tx.clone();
        let url = seek_url.to_string();
        let repaint = ctx.clone();
        self.rt.spawn(async move {
            let result = crate::twitch::fetch_storyboard(&http, &url).await;
            let _ = tx.send(Msg::Storyboard { generation, result });
            repaint.request_repaint();
        });
    }

    pub(crate) fn on_storyboard(
        &mut self,
        generation: u64,
        result: Option<seek_preview::Storyboard>,
    ) {
        if generation == self.seek_preview.generation {
            self.seek_preview.storyboard = result;
        }
    }

    pub(crate) fn on_preview_sheet(
        &mut self,
        generation: u64,
        url: String,
        image: Option<ColorImage>,
        ctx: &egui::Context,
    ) {
        if generation != self.seek_preview.generation {
            return;
        }
        self.seek_preview.inflight.remove(&url);
        let Some(img) = image else {
            self.seek_preview.failed.insert(url);
            return;
        };
        let handle = ctx.load_texture(format!("preview:{url}"), img, TextureOptions::LINEAR);
        self.seek_preview.textures.insert(url.clone(), handle);
        self.seek_preview.order.retain(|x| x != &url);
        self.seek_preview.order.push_back(url);
        while self.seek_preview.order.len() > PREVIEW_CACHE_LIMIT {
            if let Some(old) = self.seek_preview.order.pop_front() {
                self.seek_preview.textures.remove(&old);
            }
        }
    }

    fn request_preview_sheet(&mut self, url: &str, ctx: &egui::Context) {
        if self.seek_preview.textures.contains_key(url)
            || self.seek_preview.inflight.contains(url)
            || self.seek_preview.failed.contains(url)
        {
            return;
        }
        self.seek_preview.inflight.insert(url.to_string());
        let generation = self.seek_preview.generation;
        let http = self.http.clone();
        let tx = self.tx.clone();
        let repaint = ctx.clone();
        let url_owned = url.to_string();
        self.rt.spawn(async move {
            let bytes = match http
                .get(&url_owned)
                .header("User-Agent", "Mozilla/5.0")
                .send()
                .await
            {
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
            let _ = tx.send(Msg::PreviewSheet {
                generation,
                url: url_owned,
                image,
            });
            repaint.request_repaint();
        });
    }

    fn render_preview_box(
        &mut self,
        ui: &mut egui::Ui,
        target_secs: f64,
        live_hover: bool,
        accent: Color32,
    ) {
        let ctx = ui.ctx().clone();
        let (rect, _) = ui.allocate_exact_size(Vec2::new(160.0, 90.0), Sense::hover());
        ui.painter().rect_filled(rect, CornerRadius::same(6), Color32::from_rgb(0x22, 0x22, 0x22));
        let frame = self
            .seek_preview
            .storyboard
            .as_ref()
            .and_then(|sb| sb.frame_at(target_secs));
        if let Some(frame) = frame {
            if !self.seek_preview.textures.contains_key(&frame.sheet_url)
                && !self.seek_preview.inflight.contains(&frame.sheet_url)
                && !self.seek_preview.failed.contains(&frame.sheet_url)
            {
                self.request_preview_sheet(&frame.sheet_url, &ctx);
            }
            if let Some(tex) = self.seek_preview.textures.get(&frame.sheet_url) {
                let cols = frame.cols.max(1) as f32;
                let rows = frame.rows.max(1) as f32;
                let u0 = frame.col as f32 / cols;
                let v0 = frame.row as f32 / rows;
                let uv = egui::Rect::from_min_max(
                    egui::pos2(u0, v0),
                    egui::pos2((frame.col + 1) as f32 / cols, (frame.row + 1) as f32 / rows),
                );
                ui.painter().image(tex.id(), rect, uv, Color32::WHITE);
            } else {
                let msg = if self.seek_preview.failed.contains(&frame.sheet_url) {
                    "Preview unavailable"
                } else {
                    "Loading preview…"
                };
                ui.painter().text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    msg,
                    FontId::proportional(11.5),
                    MUTED,
                );
            }
        } else {
            ui.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                "No preview",
                FontId::proportional(11.5),
                MUTED,
            );
        }
        let label = format_duration(target_secs.max(0.0));
        let galley = ui
            .painter()
            .layout_no_wrap(label, FontId::proportional(11.0), Color32::WHITE);
        let pad = Vec2::new(4.0, 2.0);
        let size = galley.size() + pad * 2.0;
        let pos = egui::pos2(rect.max.x - size.x - 4.0, rect.max.y - size.y - 4.0);
        ui.painter().rect_filled(
            egui::Rect::from_min_size(pos, size),
            CornerRadius::same(3),
            Color32::from_black_alpha(190),
        );
        ui.painter().galley(pos + pad, galley, Color32::WHITE);
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(6),
            Stroke::new(
                1.0,
                if live_hover {
                    accent
                } else {
                    Color32::from_rgb(0x44, 0x44, 0x44)
                },
            ),
            egui::StrokeKind::Inside,
        );
    }

}

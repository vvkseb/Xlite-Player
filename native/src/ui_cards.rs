//! Shared YouTube / Twitch / Kick card widget.

use crate::*;
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontId, Layout, RichText, Sense, Shape, Stroke,
    Vec2,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardPlatform {
    YouTube,
    Twitch,
    Kick,
}

#[derive(Clone, Debug)]
pub struct CardView {
    pub platform: CardPlatform,
    pub thumb_key: String,
    pub thumb_url: String,
    pub title: String,
    pub channel: String,
    pub meta: String,
    pub duration: Option<f64>,
    pub live: bool,
    pub upcoming: bool,
    pub offline: bool,
    pub type_badge: Option<&'static str>,
    pub viewers: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct CardMenu {
    pub open_channel: bool,
    pub follow: Option<bool>,
    pub bookmark: Option<bool>,
    pub subscribe: Option<bool>,
    pub not_interested: bool,
    pub hide_channel: bool,
    pub remove_history: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardActionKind {
    Play,
    AudioOnly,
    OpenChannel,
    CopyUrl,
    ToggleFollow,
    ToggleBookmark,
    ToggleSubscribe,
    NotInterested,
    DontRecommendChannel,
    RemoveHistory,
}

impl CardView {
    pub fn accent(&self) -> Color32 {
        match self.platform {
            CardPlatform::YouTube => theme::ACCENT_YOUTUBE,
            CardPlatform::Twitch => theme::ACCENT_TWITCH,
            CardPlatform::Kick => theme::ACCENT_KICK,
        }
    }
}

impl YtLiteApp {
    pub(crate) fn render_shared_card(
        &mut self,
        ui: &mut egui::Ui,
        card: &CardView,
        width: f32,
        menu: CardMenu,
        id_salt: Id,
    ) -> Option<CardActionKind> {
        let ctx = ui.ctx().clone();
        if !card.thumb_url.is_empty() {
            self.request_remote_thumb(&card.thumb_key, &card.thumb_url, &ctx);
        }
        let thumb_h = (width * 9.0 / 16.0).round();
        let accent = card.accent();
        let mut action: Option<CardActionKind> = None;

        ui.allocate_ui_with_layout(
            Vec2::new(width, thumb_h + 78.0),
            Layout::top_down(Align::Min),
            |ui| {
                ui.set_width(width);
                let (thumb_rect, thumb_resp) =
                    ui.allocate_exact_size(Vec2::new(width, thumb_h), Sense::click());
                let painter = ui.painter();
                painter.rect_filled(
                    thumb_rect,
                    CornerRadius::same(theme::RADIUS_THUMB),
                    theme::SURFACE2,
                );
                if let Some(tex) = self.thumbs.get(&card.thumb_key) {
                    painter.image(
                        tex.id(),
                        thumb_rect,
                        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                } else if card.offline {
                    painter.text(
                        thumb_rect.center(),
                        Align2::CENTER_CENTER,
                        "OFFLINE",
                        FontId::proportional(13.0),
                        theme::MUTED,
                    );
                }

                if thumb_resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    painter.rect_filled(
                        thumb_rect,
                        CornerRadius::same(theme::RADIUS_THUMB),
                        Color32::from_black_alpha(65),
                    );
                    let c = thumb_rect.center();
                    painter.circle_filled(c, 22.0, Color32::from_black_alpha(190));
                    painter.add(Shape::convex_polygon(
                        vec![
                            egui::pos2(c.x - 6.0, c.y - 9.0),
                            egui::pos2(c.x + 10.0, c.y),
                            egui::pos2(c.x - 6.0, c.y + 9.0),
                        ],
                        Color32::WHITE,
                        Stroke::NONE,
                    ));
                }
                // Accent outline on hover (drawn after the overlay so it stays visible).
                if thumb_resp.hovered() {
                    painter.rect_stroke(
                        thumb_rect,
                        CornerRadius::same(theme::RADIUS_THUMB),
                        Stroke::new(2.0, accent),
                        egui::StrokeKind::Inside,
                    );
                }

                // Top-left status/type badge.
                let (top_label, top_fill, top_text) = if card.live {
                    ("● LIVE", theme::LIVE_RED, Color32::WHITE)
                } else if card.upcoming {
                    ("UPCOMING", theme::WARN_BORDER, Color32::WHITE)
                } else if let Some(label) = card.type_badge {
                    let text = match card.platform {
                        CardPlatform::Kick => theme::text_on_accent(Platform::Kick),
                        _ => Color32::WHITE,
                    };
                    (label, accent, text)
                } else {
                    ("", Color32::TRANSPARENT, Color32::WHITE)
                };
                if !top_label.is_empty() {
                    paint_badge(
                        painter,
                        thumb_rect.min + Vec2::new(7.0, 7.0),
                        top_label,
                        top_fill,
                        top_text,
                    );
                }
                // Bottom-right badge: duration or live viewers/offline.
                let bottom_label = if card.live {
                    card.viewers
                        .filter(|v| *v > 0)
                        .map(|v| format!("{} watching", format_compact(v)))
                } else if card.offline {
                    Some("OFFLINE".to_string())
                } else {
                    card.duration.filter(|d| *d > 0.0).map(format_duration)
                };
                if let Some(label) = bottom_label {
                    paint_badge_bottom_right(
                        painter,
                        thumb_rect,
                        &label,
                        Color32::from_black_alpha(205),
                        Color32::WHITE,
                    );
                }

                if thumb_resp.clicked() {
                    action = Some(CardActionKind::Play);
                }

                let menu_fn = |ui: &mut egui::Ui, out: &mut Option<CardActionKind>| {
                    if ui.button("Play").clicked() {
                        *out = Some(CardActionKind::Play);
                        ui.close();
                    }
                    if ui.button("Audio only").clicked() {
                        *out = Some(CardActionKind::AudioOnly);
                        ui.close();
                    }
                    if menu.open_channel && ui.button("Open channel").clicked() {
                        *out = Some(CardActionKind::OpenChannel);
                        ui.close();
                    }
                    if ui.button("Copy URL").clicked() {
                        *out = Some(CardActionKind::CopyUrl);
                        ui.close();
                    }
                    if let Some(followed) = menu.follow {
                        let label = if followed { "Unfollow" } else { "Follow" };
                        if ui.button(label).clicked() {
                            *out = Some(CardActionKind::ToggleFollow);
                            ui.close();
                        }
                    }
                    if let Some(bookmarked) = menu.bookmark {
                        let label = if bookmarked { "Remove bookmark" } else { "Bookmark" };
                        if ui.button(label).clicked() {
                            *out = Some(CardActionKind::ToggleBookmark);
                            ui.close();
                        }
                    }
                    if let Some(subscribed) = menu.subscribe {
                        let label = if subscribed {
                            "Unsubscribe from channel"
                        } else {
                            "Subscribe to channel"
                        };
                        if ui.button(label).clicked() {
                            *out = Some(CardActionKind::ToggleSubscribe);
                            ui.close();
                        }
                    }
                    if menu.not_interested && ui.button("Not interested").clicked() {
                        *out = Some(CardActionKind::NotInterested);
                        ui.close();
                    }
                    if menu.hide_channel && ui.button("Don't recommend channel").clicked() {
                        *out = Some(CardActionKind::DontRecommendChannel);
                        ui.close();
                    }
                    if menu.remove_history && ui.button("Remove from history").clicked() {
                        *out = Some(CardActionKind::RemoveHistory);
                        ui.close();
                    }
                };
                thumb_resp.context_menu(|ui| menu_fn(ui, &mut action));

                ui.add_space(10.0);
                ui.horizontal_top(|ui| {
                    // Avatar circle with initial.
                    let (av_rect, _) =
                        ui.allocate_exact_size(Vec2::new(34.0, 34.0), Sense::hover());
                    let av_color = avatar_color(&card.channel);
                    ui.painter().circle_filled(av_rect.center(), 17.0, av_color);
                    let initial = card
                        .channel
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
                        FontId::proportional(13.0),
                        Color32::WHITE,
                    );
                    ui.add_space(8.0);
                    let text_w = (width - 34.0 - 32.0).max(100.0);
                    ui.allocate_ui_with_layout(
                        Vec2::new(text_w, 64.0),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_max_width(text_w);
                            ui.spacing_mut().item_spacing.y = 2.0;
                            let t = ui.add(
                                egui::Label::new(
                                    RichText::new(truncate_chars(
                                        if card.title.is_empty() {
                                            &card.channel
                                        } else {
                                            &card.title
                                        },
                                        72,
                                    ))
                                    .color(theme::TEXT)
                                    .strong()
                                    .size(13.5),
                                )
                                .wrap()
                                .sense(Sense::click()),
                            );
                            if t.clicked() {
                                action = Some(CardActionKind::Play);
                            }
                            t.context_menu(|ui| menu_fn(ui, &mut action));
                            let channel_resp = ui.add(
                                egui::Label::new(
                                    RichText::new(&card.channel)
                                        .color(theme::MUTED)
                                        .size(12.0),
                                )
                                .truncate()
                                .sense(Sense::click()),
                            );
                            if channel_resp.hovered() {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            if channel_resp.clicked() {
                                action = Some(if menu.open_channel {
                                    CardActionKind::OpenChannel
                                } else {
                                    CardActionKind::Play
                                });
                            }
                            channel_resp.context_menu(|ui| menu_fn(ui, &mut action));
                            if !card.meta.is_empty() {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&card.meta)
                                            .color(theme::MUTED)
                                            .size(12.0),
                                    )
                                    .truncate(),
                                );
                            }
                        },
                    );
                    let dots = ui.add(
                        egui::Button::new(RichText::new("⋮").color(theme::TEXT).size(16.0))
                            .fill(Color32::TRANSPARENT)
                            .stroke(Stroke::NONE)
                            .min_size(Vec2::new(22.0, 24.0)),
                    );
                    egui::Popup::menu(&dots).id(id_salt).show(|ui| {
                        menu_fn(ui, &mut action);
                    });
                });
            },
        );
        action
    }
}

fn avatar_color(name: &str) -> Color32 {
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

fn paint_badge(painter: &egui::Painter, pos: egui::Pos2, label: &str, fill: Color32, text: Color32) {
    let galley = painter.layout_no_wrap(label.to_string(), FontId::proportional(11.0), text);
    let pad = Vec2::new(6.0, 2.0);
    let size = galley.size() + pad * 2.0;
    painter.rect_filled(
        egui::Rect::from_min_size(pos, size),
        CornerRadius::same(5),
        fill,
    );
    painter.galley(pos + pad, galley, text);
}

fn paint_badge_bottom_right(
    painter: &egui::Painter,
    rect: egui::Rect,
    label: &str,
    fill: Color32,
    text: Color32,
) {
    let galley = painter.layout_no_wrap(label.to_string(), FontId::proportional(11.0), text);
    let pad = Vec2::new(6.0, 2.0);
    let size = galley.size() + pad * 2.0;
    let pos = egui::pos2(rect.max.x - size.x - 7.0, rect.max.y - size.y - 7.0);
    painter.rect_filled(
        egui::Rect::from_min_size(pos, size),
        CornerRadius::same(5),
        fill,
    );
    painter.galley(pos + pad, galley, text);
}

/// Chip button used above grids.
pub fn chip_button(
    ui: &mut egui::Ui,
    label: &str,
    selected: bool,
    accent: Color32,
) -> bool {
    let text_color = if selected {
        match accent {
            c if c == theme::ACCENT_KICK => Color32::from_rgb(0x10, 0x10, 0x10),
            _ => Color32::WHITE,
        }
    } else {
        theme::TEXT
    };
    let fill = if selected { accent } else { theme::SURFACE2 };
    let btn = egui::Button::new(RichText::new(label).color(text_color).size(13.0))
        .fill(fill)
        .stroke(Stroke::new(1.0, if selected { accent } else { theme::LINE }))
        .corner_radius(CornerRadius::same(8))
        .min_size(Vec2::new(0.0, 28.0));
    ui.add(btn).clicked()
}

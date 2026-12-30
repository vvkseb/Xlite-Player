use crate::*;
use eframe::egui::{self, Align, CornerRadius, Frame, Layout, Margin, RichText, Stroke, Vec2};

impl YtLiteApp {
    pub(crate) fn render_settings(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        ui.set_max_width(640.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Settings").size(20.0).strong().color(TEXT));
            ui.label(
                RichText::new(format!("Xlite Player v{}", env!("CARGO_PKG_VERSION")))
                    .color(MUTED)
                    .size(12.0),
            );
        });
        if self.settings_focus_cookies {
            ui.add_space(10.0);
            Frame::new()
                .fill(Color32::from_rgb(0x3a, 0x22, 0x22))
                .stroke(Stroke::new(1.0, ACCENT))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::same(12))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(
                        RichText::new("YouTube cookies")
                            .color(TEXT)
                            .strong()
                            .size(14.0),
                    );
                    ui.label(
                        RichText::new(
                            "YouTube asked for a sign-in check. Configure cookies below under Playback → YouTube cookies (Firefox works best on Windows, or use a cookies.txt file).",
                        )
                        .color(TEXT)
                        .size(12.5),
                    );
                });
        }
        ui.add_space(16.0);

        ui.label(RichText::new("Installed components").size(15.0).strong().color(TEXT));
        ui.add_space(6.0);
        if self.health_checking && self.health.is_none() {
            ui.label(RichText::new("Checking installed tools…").color(MUTED));
        } else if let Some(h) = &self.health {
            for (name, st) in [
                ("yt-dlp", &h.ytdlp),
                ("Deno", &h.deno),
                ("libmpv", &h.libmpv),
            ] {
                ui.horizontal(|ui| {
                    let color = if st.ok { GREEN } else { ACCENT };
                    let mark = if st.ok { "✓" } else { "✗" };
                    ui.allocate_ui(Vec2::new(82.0, 20.0), |ui| {
                        ui.label(RichText::new(format!("{mark} {name}")).color(color).strong());
                    });
                    ui.add(egui::Label::new(RichText::new(&st.detail).color(MUTED).size(12.5)).wrap());
                });
                if name == "yt-dlp" && self.tool_outdated("yt-dlp") {
                    ui.label(
                        RichText::new(format!("Latest release: {}", self.latest_ytdlp))
                            .color(MUTED)
                            .size(12.0),
                    );
                } else if name == "Deno" && self.tool_outdated("deno") {
                    ui.label(
                        RichText::new(format!("Latest release: {}", self.latest_deno))
                            .color(MUTED)
                            .size(12.0),
                    );
                }
                ui.separator();
            }
        }
        if self.health_missing() {
            Frame::new()
                .fill(WARN_BG)
                .stroke(Stroke::new(1.0, WARN_BORDER))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(
                            "Required components are missing. Run the Xlite Player installer again to repair.",
                        )
                        .color(TEXT)
                        .size(13.0),
                    );
                });
        }
        ui.add_space(6.0);
        let mut check_clicked = false;
        let mut update_clicked = false;
        ui.horizontal(|ui| {
            let busy = self.update_checking || self.updating_tools;
            if ui
                .add_enabled(!busy, styled_button("Check for updates"))
                .clicked()
            {
                check_clicked = true;
            }
            if self.update_available() && !busy {
                if ui.add(accent_button("Update")).clicked() {
                    update_clicked = true;
                }
            }
            if self.update_checking || self.updating_tools {
                ui.spinner();
            }
        });
        if check_clicked {
            self.check_tool_updates(&ctx);
        }
        if update_clicked {
            self.update_tools(&ctx);
        }
        if !self.update_message.is_empty() {
            ui.add_space(6.0);
            Frame::new()
                .fill(SURFACE)
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::same(12))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(
                        RichText::new(&self.update_message)
                            .monospace()
                            .color(TEXT)
                            .size(12.0),
                    );
                });
        }

        ui.add_space(24.0);
        ui.label(RichText::new("Playback").size(15.0).strong().color(TEXT));
        ui.add_space(8.0);

        ui.horizontal(|ui| {
            ui.allocate_ui(Vec2::new(160.0, 22.0), |ui| {
                ui.label(RichText::new("Max resolution").color(TEXT));
            });
            egui::ComboBox::from_id_salt("max_res")
                .selected_text(if self.settings_max_res == "best" {
                    "Best".to_string()
                } else {
                    format!("{}p", self.settings_max_res)
                })
                .show_ui(ui, |ui| {
                    for (val, label) in [
                        ("720", "720p"),
                        ("1080", "1080p"),
                        ("1440", "1440p"),
                        ("2160", "2160p"),
                        ("best", "Best"),
                    ] {
                        ui.selectable_value(&mut self.settings_max_res, val.to_string(), label);
                    }
                });
        });

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.allocate_ui(Vec2::new(160.0, 22.0), |ui| {
                ui.label(RichText::new("Buffer cache (MiB)").color(TEXT));
            });
            ui.add(
                egui::DragValue::new(&mut self.settings_cache_mb)
                    .range(0..=512)
                    .speed(1.0)
                    .suffix(" MiB"),
            );
            for (preset, label) in [(16, "16"), (24, "24"), (48, "48"), (96, "96"), (0, "Auto")] {
                let selected = self.settings_cache_mb == preset;
                let btn = egui::Button::new(RichText::new(label).color(TEXT).size(12.0))
                    .fill(if selected { HOVER } else { SURFACE })
                    .stroke(Stroke::new(1.0, BORDER))
                    .corner_radius(CornerRadius::same(6));
                if ui.add(btn).clicked() {
                    self.settings_cache_mb = preset;
                }
            }
        });
        let cache_hint = if self.settings_cache_mb == 0 {
            "Uses mpv's default (~150 MiB ahead buffer)."
        } else {
            "Lower values save RAM (24 MiB ≈ 30s at 1080p; back-buffer = 1/3)."
        };
        ui.label(RichText::new(cache_hint).color(MUTED).size(12.0));

        ui.add_space(10.0);
        ui.checkbox(
            &mut self.settings_resume,
            RichText::new("Resume videos where you left off (saves mpv watch-later positions)")
                .color(TEXT),
        );

        ui.add_space(10.0);
        ui.checkbox(
            &mut self.settings_twitch_ad_filter,
            RichText::new("Filter Twitch ad segments (pauses during ad breaks)").color(TEXT),
        );
        ui.label(
            RichText::new(
                "Removes ad segments instead of replacing them: during a Twitch ad break playback waits for the live stream to return. This is not seamless and blocks streamers' ad revenue.",
            )
            .color(MUTED)
            .size(12.0),
        );

        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.allocate_ui(Vec2::new(160.0, 22.0), |ui| {
                ui.label(RichText::new("Graphics backend").color(TEXT));
            });
            egui::ComboBox::from_id_salt("gfx_backend")
                .selected_text(if self.settings_renderer == "gl" {
                    "OpenGL (lower RAM on Intel)"
                } else {
                    "DirectX 12 (default)"
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut self.settings_renderer,
                        "dx12".to_string(),
                        "DirectX 12 (default)",
                    );
                    ui.selectable_value(
                        &mut self.settings_renderer,
                        "gl".to_string(),
                        "OpenGL (lower RAM on Intel)",
                    );
                });
        });
        ui.label(
            RichText::new("Takes effect after restarting Xlite Player (OpenGL can save ~100+ MB on Intel laptops).")
                .color(MUTED)
                .size(12.0),
        );

        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.allocate_ui(Vec2::new(160.0, 22.0), |ui| {
                ui.label(RichText::new("YouTube cookies").color(TEXT));
            });
            let sel_label = match self.settings_cookies_source.as_str() {
                "firefox" => "Firefox (recommended)",
                "edge" => "Edge",
                "chrome" => "Chrome",
                "brave" => "Brave",
                "file" => "cookies.txt file",
                _ => "None (default)",
            };
            egui::ComboBox::from_id_salt("yt_cookies")
                .selected_text(sel_label)
                .show_ui(ui, |ui| {
                    for (val, label) in [
                        ("", "None (default)"),
                        ("firefox", "Firefox (recommended)"),
                        ("edge", "Edge"),
                        ("chrome", "Chrome"),
                        ("brave", "Brave"),
                        ("file", "cookies.txt file"),
                    ] {
                        ui.selectable_value(&mut self.settings_cookies_source, val.to_string(), label);
                    }
                });
        });
        if self.settings_cookies_source == "file" {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.settings_cookies_file)
                        .desired_width(480.0)
                        .hint_text("Path to Netscape-format cookies.txt"),
                );
                if ui.add(styled_button("Browse…")).clicked() {
                    if let Some(p) = csv_io::pick_open_txt() {
                        self.settings_cookies_file = p.display().to_string();
                    }
                }
            });
        }
        ui.label(
            RichText::new("Only needed if YouTube asks 'Sign in to confirm you're not a bot' (common on cafe/VPN IPs).")
                .color(MUTED)
                .size(12.0),
        );

        ui.add_space(12.0);
        ui.label(RichText::new("Extra mpv flags (one per line)").color(TEXT));
        ui.add(
            egui::TextEdit::multiline(&mut self.settings_flags)
                .desired_rows(4)
                .desired_width(600.0)
                .hint_text("--keep-open=yes")
                .font(egui::TextStyle::Monospace),
        );

        ui.add_space(20.0);
        ui.label(RichText::new("Binaries").size(15.0).strong().color(TEXT));
        ui.add_space(6.0);
        ui.label(RichText::new("yt-dlp path").color(TEXT));
        ui.add(
            egui::TextEdit::singleline(&mut self.settings_ytdlp)
                .desired_width(600.0)
                .hint_text("Empty = find automatically"),
        );

        ui.add_space(12.0);
        if ui.add(accent_button("Save settings")).clicked() {
            let candidate = Settings {
                max_res: self.settings_max_res.clone(),
                cache_mb: self.settings_cache_mb,
                resume_playback: self.settings_resume,
                renderer: self.settings_renderer.clone(),
                cookies_source: self.settings_cookies_source.clone(),
                cookies_file: self.settings_cookies_file.clone(),
                extra_mpv_flags: self.settings_flags.lines().map(String::from).collect(),
                ytdlp_path: self.settings_ytdlp.clone(),
                twitch_ad_filter: self.settings_twitch_ad_filter,
                sidebar_collapsed: self.data.settings.sidebar_collapsed,
            };
            match candidate.validated() {
                Ok(valid) => match self.store.update(|d| d.settings = valid.clone()) {
                    Ok(()) => {
                        self.data.settings = valid.clone();
                        self.settings_max_res = valid.max_res;
                        self.settings_cache_mb = valid.cache_mb;
                        self.settings_resume = valid.resume_playback;
                        self.settings_renderer = valid.renderer;
                        self.settings_cookies_source = valid.cookies_source;
                        self.settings_cookies_file = valid.cookies_file;
                        self.settings_flags = valid.extra_mpv_flags.join("\n");
                        self.settings_ytdlp = valid.ytdlp_path;
                        self.settings_twitch_ad_filter = valid.twitch_ad_filter;
                        self.settings_focus_cookies = false;
                        // mpv flags are constructor-time options, so recreate the embedded player
                        // on the next play instead of requiring an app restart.
                        self.embedded = None;
                        self.show_toast("Settings saved — new mpv flags apply on next play", 4000, &ctx);
                        self.check_health(ctx.clone());
                    }
                    Err(e) => self.show_toast(e, 8000, &ctx),
                },
                Err(e) => self.show_toast(e, 8000, &ctx),
            }
        }

        ui.add_space(24.0);
        ui.label(RichText::new("Recommendations").size(15.0).strong().color(TEXT));
        ui.add_space(6.0);
        if self.data.muted_channels.is_empty()
            && self.data.dismissed_videos.is_empty()
            && self.data.twitch.hidden_recommended.is_empty()
            && self.data.kick.hidden_recommended.is_empty()
        {
            ui.label(
                RichText::new("No hidden channels or dismissed videos.")
                    .color(MUTED)
                    .size(12.5),
            );
        } else {
            let mut unmute_cid: Option<String> = None;
            let mut undismiss_id: Option<String> = None;
            let mut restore_twitch: Option<String> = None;
            let mut restore_kick: Option<String> = None;
            let mut clear_all = false;
            if ui.add(styled_button("Reset all recommendation filters")).clicked() {
                clear_all = true;
            }
            if !self.data.muted_channels.is_empty() {
                ui.add_space(8.0);
                ui.label(RichText::new("Hidden channels").color(MUTED).size(12.5));
                for ch in &self.data.muted_channels {
                    ui.horizontal(|ui| {
                        let label = if ch.title.is_empty() {
                            ch.channel_id.as_str()
                        } else {
                            ch.title.as_str()
                        };
                        ui.label(RichText::new(label).color(TEXT).size(13.0));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.add(styled_button("Restore")).clicked() {
                                unmute_cid = Some(ch.channel_id.clone());
                            }
                        });
                    });
                }
            }
            if !self.data.dismissed_videos.is_empty() {
                ui.add_space(8.0);
                ui.label(RichText::new("Dismissed videos (Not interested)").color(MUTED).size(12.5));
                for vid in &self.data.dismissed_videos {
                    ui.horizontal(|ui| {
                        let label = if vid.title.is_empty() {
                            vid.id.as_str()
                        } else {
                            vid.title.as_str()
                        };
                        ui.add(
                            egui::Label::new(RichText::new(truncate_chars(label, 64)).color(TEXT).size(13.0))
                                .truncate(),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.add(styled_button("Restore")).clicked() {
                                undismiss_id = Some(vid.id.clone());
                            }
                        });
                    });
                }
            }
            if !self.data.twitch.hidden_recommended.is_empty() {
                ui.add_space(8.0);
                ui.label(
                    RichText::new("Hidden Twitch channels (Not interested)")
                        .color(MUTED)
                        .size(12.5),
                );
                for login in &self.data.twitch.hidden_recommended {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(login).color(TEXT).size(13.0));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.add(styled_button("Restore")).clicked() {
                                restore_twitch = Some(login.clone());
                            }
                        });
                    });
                }
            }
            if !self.data.kick.hidden_recommended.is_empty() {
                ui.add_space(8.0);
                ui.label(
                    RichText::new("Hidden Kick channels (Not interested)")
                        .color(MUTED)
                        .size(12.5),
                );
                for slug in &self.data.kick.hidden_recommended {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(slug).color(TEXT).size(13.0));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.add(styled_button("Restore")).clicked() {
                                restore_kick = Some(slug.clone());
                            }
                        });
                    });
                }
            }
            if clear_all {
                if let Err(e) = self.store.update(|d| {
                    d.muted_channels.clear();
                    d.dismissed_videos.clear();
                    d.twitch.hidden_recommended.clear();
                    d.kick.hidden_recommended.clear();
                }) {
                    self.show_toast(e, 8000, &ctx);
                } else {
                    self.data = self.store.snapshot();
                    self.recs_dirty = true;
                    self.show_toast("Recommendation filters cleared", 3000, &ctx);
                }
            } else if let Some(cid) = unmute_cid {
                if let Err(e) = self
                    .store
                    .update(|d| d.muted_channels.retain(|c| c.channel_id != cid))
                {
                    self.show_toast(e, 8000, &ctx);
                } else {
                    self.data = self.store.snapshot();
                    self.recs_dirty = true;
                }
            } else if let Some(id) = undismiss_id {
                if let Err(e) = self
                    .store
                    .update(|d| d.dismissed_videos.retain(|v| v.id != id))
                {
                    self.show_toast(e, 8000, &ctx);
                } else {
                    self.data = self.store.snapshot();
                    self.recs_dirty = true;
                }
            } else if let Some(login) = restore_twitch {
                if let Err(e) = self
                    .store
                    .update(|d| d.twitch.hidden_recommended.retain(|l| l != &login))
                {
                    self.show_toast(e, 8000, &ctx);
                } else {
                    self.data = self.store.snapshot();
                    self.twitch.rec_last_refresh = None;
                    self.show_toast(format!("Restored {login}"), 3000, &ctx);
                }
            } else if let Some(slug) = restore_kick {
                if let Err(e) = self
                    .store
                    .update(|d| d.kick.hidden_recommended.retain(|l| l != &slug))
                {
                    self.show_toast(e, 8000, &ctx);
                } else {
                    self.data = self.store.snapshot();
                    self.kick.live_last_refresh = None;
                    self.show_toast(format!("Restored {slug}"), 3000, &ctx);
                }
            }
        }
    }

}

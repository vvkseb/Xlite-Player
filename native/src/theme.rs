//! Shared colour, radius and spacing tokens for the Xlite Player UI.

use eframe::egui::Color32;

pub const BG: Color32 = Color32::from_rgb(0x0f, 0x0f, 0x0f);
pub const SURFACE1: Color32 = Color32::from_rgb(0x16, 0x16, 0x16);
pub const SURFACE2: Color32 = Color32::from_rgb(0x1f, 0x1f, 0x1f);
pub const SURFACE3: Color32 = Color32::from_rgb(0x2a, 0x2a, 0x2a);
pub const LINE: Color32 = Color32::from_rgb(0x2e, 0x2e, 0x2e);
pub const TEXT: Color32 = Color32::from_rgb(0xf1, 0xf1, 0xf1);
pub const MUTED: Color32 = Color32::from_rgb(0x9a, 0x9a, 0x9a);

// Compatibility names used by existing widgets.
pub const SURFACE: Color32 = SURFACE2;
pub const HOVER: Color32 = SURFACE3;
pub const BORDER: Color32 = LINE;

/// Final platform accents: red YouTube, purple Twitch, green Kick.
pub const ACCENT_YOUTUBE: Color32 = Color32::from_rgb(0xff, 0x3b, 0x3b);
pub const ACCENT_TWITCH: Color32 = Color32::from_rgb(0xa8, 0x55, 0xf7);
pub const ACCENT_KICK: Color32 = Color32::from_rgb(0x53, 0xfc, 0x18);
pub const ACCENT: Color32 = ACCENT_YOUTUBE;
pub const TWITCH_ACCENT: Color32 = ACCENT_TWITCH;
#[allow(dead_code)]
pub const KICK_ACCENT: Color32 = ACCENT_KICK;
pub const LIVE_RED: Color32 = Color32::from_rgb(0xcc, 0x18, 0x18);
pub const GREEN: Color32 = Color32::from_rgb(0x4a, 0xde, 0x80);
pub const WARN_BG: Color32 = Color32::from_rgb(0x3a, 0x2a, 0x0c);
pub const WARN_BORDER: Color32 = Color32::from_rgb(0x7a, 0x5a, 0x12);

pub const RADIUS_ITEM: u8 = 10;
pub const RADIUS_THUMB: u8 = 12;
pub const RADIUS_PILL: u8 = 255;

#[allow(dead_code)]
pub const SPACE_4: f32 = 4.0;
pub const SPACE_8: f32 = 8.0;
pub const SPACE_12: f32 = 12.0;
#[allow(dead_code)]
pub const SPACE_16: f32 = 16.0;
#[allow(dead_code)]
pub const SPACE_20: f32 = 20.0;

pub fn accent_for(platform: crate::Platform) -> Color32 {
    match platform {
        crate::Platform::YouTube => ACCENT_YOUTUBE,
        crate::Platform::Twitch => ACCENT_TWITCH,
        crate::Platform::Kick => ACCENT_KICK,
    }
}

/// Kick's bright green needs dark text on filled controls.
pub fn text_on_accent(platform: crate::Platform) -> Color32 {
    match platform {
        crate::Platform::Kick => Color32::from_rgb(0x10, 0x10, 0x10),
        _ => Color32::WHITE,
    }
}

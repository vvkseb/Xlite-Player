//! Shared playback settings helpers for the in-app libmpv player.

use crate::store::Settings;

/// Only count a regular video as watched after roughly this much playback.
pub const WATCH_THRESHOLD_SECS: u64 = 30;

/// Short videos count once most of the clip has played so they are not excluded from history.
pub fn watch_threshold_secs(duration: f64) -> f64 {
    if duration.is_finite() && duration > 0.0 && duration < WATCH_THRESHOLD_SECS as f64 {
        (duration * 0.8).max(0.25)
    } else {
        WATCH_THRESHOLD_SECS as f64
    }
}

pub fn ytdl_raw_options(settings: &Settings) -> Vec<String> {
    // Prefer IPv4: Python/yt-dlp can stall 30s+ on broken or throttled IPv6 routes on Windows.
    let mut opts = vec!["force-ipv4=".to_string()];
    match settings.cookies_source.as_str() {
        "firefox" | "edge" | "chrome" | "brave" => {
            opts.push(format!("cookies-from-browser={}", settings.cookies_source));
        }
        "file" if !settings.cookies_file.is_empty() => {
            let p = settings.cookies_file.replace('\\', "/");
            if p.contains([',', ' ', ';', '=']) {
                opts.push(format!("cookies=%{}%{p}", p.len()));
            } else {
                opts.push(format!("cookies={p}"));
            }
        }
        _ => {}
    }
    opts
}

/// Raw options for one YouTube load attempt. The first attempt asks yt-dlp for the
/// faster visionOS client; the fallback uses yt-dlp's default client selection.
pub fn ytdl_raw_options_for_attempt(settings: &Settings, fast: bool) -> Vec<String> {
    let mut opts = ytdl_raw_options(settings);
    if fast {
        opts.push("extractor-args=youtube:player_client=visionos".to_string());
    }
    opts
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaybackFailure {
    BotCheck,
    Other,
}

/// Recognise YouTube's intermittent sign-in / "not a bot" refusal in mpv/yt-dlp logs.
pub fn is_bot_check_text(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("not a bot")
        || lower.contains("confirm you")
        || lower.contains("login_required")
        || lower.contains("sign in to confirm")
        || (lower.contains("sign in") && lower.contains("bot"))
}

pub fn classify_playback_error(base: &str, logs: &[String]) -> PlaybackFailure {
    if is_bot_check_text(base) || logs.iter().any(|line| is_bot_check_text(line)) {
        PlaybackFailure::BotCheck
    } else {
        PlaybackFailure::Other
    }
}

/// Retry once with the default yt-dlp client after the fast attempt fails.
/// Attempt 1 = fast, attempt 2 = default. EOF/user stop never call this.
pub fn should_retry_with_default(attempt: u8, reason_is_error: bool) -> bool {
    attempt == 1 && reason_is_error
}

pub fn ytdlp_format(max_res: &str, audio_only: bool) -> String {
    if audio_only {
        "bestaudio/best".to_string()
    } else if max_res == "best" {
        "bestvideo+bestaudio/best".to_string()
    } else {
        format!("bestvideo[height<={max_res}]+bestaudio/best[height<={max_res}]/best")
    }
}

pub fn cache_limits_mb(cache_mb: u32) -> Option<(u32, u32)> {
    if cache_mb > 0 {
        Some((cache_mb, (cache_mb / 3).max(4)))
    } else {
        None
    }
}

pub fn parse_mpv_flag(flag: &str) -> Option<(&str, &str)> {
    let trimmed = flag.trim().strip_prefix("--")?;
    if trimmed.is_empty() {
        return None;
    }
    Some(match trimmed.split_once('=') {
        Some((k, v)) => (k, v),
        None => (trimmed, "yes"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_and_options() {
        assert_eq!(
            ytdlp_format("1080", false),
            "bestvideo[height<=1080]+bestaudio/best[height<=1080]/best"
        );
        assert_eq!(ytdlp_format("best", false), "bestvideo+bestaudio/best");
        assert_eq!(ytdlp_format("720", true), "bestaudio/best");
        assert_eq!(cache_limits_mb(24), Some((24, 8)));
        assert_eq!(cache_limits_mb(0), None);
        assert_eq!(parse_mpv_flag("--keep-open=yes"), Some(("keep-open", "yes")));
        assert_eq!(parse_mpv_flag("--mute"), Some(("mute", "yes")));
        assert_eq!(parse_mpv_flag("file.mp4"), None);

        let mut s = Settings::default();
        let raw = ytdl_raw_options(&s);
        assert_eq!(raw, vec!["force-ipv4="]);
        let fast = ytdl_raw_options_for_attempt(&s, true);
        assert_eq!(fast[0], "force-ipv4=");
        assert!(fast.iter().any(|o| o.contains("player_client=visionos")));
        let fallback = ytdl_raw_options_for_attempt(&s, false);
        assert!(!fallback.iter().any(|o| o.contains("visionos")));

        s.cookies_source = "firefox".into();
        let raw = ytdl_raw_options(&s);
        assert_eq!(raw, vec!["force-ipv4=", "cookies-from-browser=firefox"]);
        let fast = ytdl_raw_options_for_attempt(&s, true);
        assert!(fast.iter().any(|o| o == "cookies-from-browser=firefox"));
        assert!(fast.iter().any(|o| o.contains("visionos")));
        let fallback = ytdl_raw_options_for_attempt(&s, false);
        assert!(fallback.iter().any(|o| o == "cookies-from-browser=firefox"));
        assert!(!fallback.iter().any(|o| o.contains("visionos")));
        s.cookies_source = "file".into();
        s.cookies_file = "C:\\a b\\cookies.txt".into();
        let raw = ytdl_raw_options(&s);
        assert!(raw[1].starts_with("cookies=%"));
    }

    #[test]
    fn classifies_bot_check_and_retry_once() {
        let logs = vec!["[ytdl_hook] ERROR: Sign in to confirm you're not a bot".to_string()];
        assert_eq!(classify_playback_error("", &logs), PlaybackFailure::BotCheck);
        assert_eq!(
            classify_playback_error("not a bot", &[]),
            PlaybackFailure::BotCheck
        );
        assert_eq!(
            classify_playback_error("Failed to open https://example", &[]),
            PlaybackFailure::Other
        );
        assert!(should_retry_with_default(1, true));
        assert!(!should_retry_with_default(1, false));
        assert!(!should_retry_with_default(2, true));
        assert!(!should_retry_with_default(0, true));
    }

    #[test]
    fn short_video_watch_thresholds() {
        assert_eq!(watch_threshold_secs(0.0), 30.0);
        assert_eq!(watch_threshold_secs(10.0), 8.0);
        assert!((watch_threshold_secs(29.0) - 23.2).abs() < 1e-6);
        assert_eq!(watch_threshold_secs(30.0), 30.0);
        assert_eq!(watch_threshold_secs(120.0), 30.0);
        assert_eq!(watch_threshold_secs(0.2), 0.25);
    }
}

//! JSON persistence in the app data directory.

use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf, sync::Mutex};

const HISTORY_LIMIT: usize = 1000;

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Video {
    pub id: String,
    pub title: String,
    pub channel: String,
    pub channel_id: Option<String>,
    pub duration: Option<f64>,
    pub view_count: Option<u64>,
    /// Unix seconds.
    pub published: Option<i64>,
    pub thumbnail: String,
    pub is_live: bool,
    /// YouTube Shorts (portrait short-form videos).
    #[serde(default)]
    pub is_short: bool,
    /// Scheduled/premiere stream that has not started yet.
    #[serde(default)]
    pub is_upcoming: bool,
    /// Past livestream (YouTube "was_live" / Twitch VOD-like stream recording).
    #[serde(default)]
    pub was_live: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Subscription {
    pub channel_id: String,
    pub title: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    pub video: Video,
    pub watched_at: i64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub ytdlp_path: String,
    /// "720" | "1080" | "1440" | "2160" | "best"
    pub max_res: String,
    /// Ahead-buffer cache in MiB (`0` leaves mpv's own default).
    pub cache_mb: u32,
    /// Save playback position on quit so long videos resume where you left off.
    pub resume_playback: bool,
    /// Graphics backend on Windows: "dx12" (default) | "gl" (lower RAM on older Intel GPUs).
    pub renderer: String,
    /// Optional yt-dlp cookies source: "" | "firefox" | "edge" | "chrome" | "brave" | "file"
    pub cookies_source: String,
    /// Path to a Netscape-format cookies.txt file when `cookies_source == "file"`.
    pub cookies_file: String,
    pub extra_mpv_flags: Vec<String>,
    /// Drop segments during Twitch ad breaks instead of playing them.
    pub twitch_ad_filter: bool,
    /// Collapsed icon-only navigation menu.
    #[serde(default)]
    pub sidebar_collapsed: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            ytdlp_path: String::new(),
            max_res: "1080".into(),
            cache_mb: 24,
            resume_playback: true,
            renderer: "dx12".into(),
            cookies_source: String::new(),
            cookies_file: String::new(),
            extra_mpv_flags: Vec::new(),
            twitch_ad_filter: true,
            sidebar_collapsed: false,
        }
    }
}

impl Settings {
    pub fn validated(mut self) -> Result<Self, String> {
        if !["720", "1080", "1440", "2160", "best"].contains(&self.max_res.as_str()) {
            return Err("Unknown resolution".into());
        }
        if !["dx12", "gl"].contains(&self.renderer.as_str()) {
            return Err("Unknown renderer".into());
        }
        if !["", "firefox", "edge", "chrome", "brave", "file"].contains(&self.cookies_source.as_str()) {
            return Err("Unknown cookies source".into());
        }
        self.cookies_file = self.cookies_file.trim().into();
        if self.cookies_source == "file" && self.cookies_file.is_empty() {
            return Err("Choose a cookies.txt file or change YouTube cookies to None".into());
        }
        if self.cache_mb != 0 && !(4..=512).contains(&self.cache_mb) {
            return Err("Cache size must be 0 (mpv default) or between 4 and 512 MiB".into());
        }
        self.ytdlp_path = self.ytdlp_path.trim().into();
        self.extra_mpv_flags = self
            .extra_mpv_flags
            .iter()
            .map(|f| f.trim().to_string())
            .filter(|f| !f.is_empty())
            .collect();
        // Anything not starting with "--" would be treated by mpv as a file to play.
        if let Some(bad) = self
            .extra_mpv_flags
            .iter()
            .find(|f| !f.starts_with("--") || f.len() < 3)
        {
            return Err(format!("mpv flags must look like --name=value (got \"{bad}\")"));
        }
        Ok(self)
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DismissedVideo {
    pub id: String,
    pub title: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct TwitchHistoryEntry {
    pub login: String,
    pub display_name: String,
    pub title: String,
    pub category: String,
    pub watched_at: i64,
    /// "live", "vod" or "clip". Empty in older data means live.
    pub kind: String,
    /// VOD id or clip slug (live uses the login).
    pub media_id: String,
    pub thumbnail: String,
    pub seek_previews_url: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TwitchData {
    /// Normalised channel logins.
    pub follows: Vec<String>,
    pub history: Vec<TwitchHistoryEntry>,
    /// Channels hidden from Twitch recommended cards.
    pub hidden_recommended: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct KickHistoryEntry {
    pub login: String,
    pub display_name: String,
    pub title: String,
    pub category: String,
    pub watched_at: i64,
    pub kind: String,
    pub media_id: String,
    pub thumbnail: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct KickData {
    pub follows: Vec<String>,
    pub history: Vec<KickHistoryEntry>,
    pub hidden_recommended: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Data {
    pub subscriptions: Vec<Subscription>,
    pub history: Vec<HistoryEntry>,
    pub bookmarks: Vec<Video>,
    pub dismissed_videos: Vec<DismissedVideo>,
    pub muted_channels: Vec<Subscription>,
    pub settings: Settings,
    #[serde(default)]
    pub twitch: TwitchData,
    #[serde(default)]
    pub kick: KickData,
}

impl Data {
    pub fn record_twitch_watch(&mut self, entry: TwitchHistoryEntry) {
        let kind = if entry.kind.is_empty() { "live" } else { &entry.kind };
        let media = if entry.media_id.is_empty() { &entry.login } else { &entry.media_id };
        self.twitch.history.retain(|h| {
            let hk = if h.kind.is_empty() { "live" } else { &h.kind };
            let hm = if h.media_id.is_empty() { &h.login } else { &h.media_id };
            !(hk == kind && hm == media && h.login == entry.login)
        });
        self.twitch.history.insert(0, entry);
        self.twitch.history.truncate(500);
    }

    pub fn toggle_twitch_hidden_recommended(&mut self, login: &str) -> bool {
        let login = login.to_ascii_lowercase();
        if let Some(pos) = self.twitch.hidden_recommended.iter().position(|l| *l == login) {
            self.twitch.hidden_recommended.remove(pos);
            false
        } else {
            self.twitch.hidden_recommended.push(login);
            self.twitch.hidden_recommended.sort();
            true
        }
    }

    pub fn record_kick_watch(&mut self, entry: KickHistoryEntry) {
        let media = if entry.media_id.is_empty() {
            &entry.login
        } else {
            &entry.media_id
        };
        self.kick.history.retain(|h| {
            let hm = if h.media_id.is_empty() { &h.login } else { &h.media_id };
            !(h.login == entry.login && hm == media && h.kind == entry.kind)
        });
        self.kick.history.insert(0, entry);
        self.kick.history.truncate(500);
    }

    pub fn toggle_kick_follow(&mut self, login: &str) -> bool {
        let login = login.to_ascii_lowercase();
        if let Some(pos) = self.kick.follows.iter().position(|l| *l == login) {
            self.kick.follows.remove(pos);
            false
        } else {
            self.kick.follows.push(login);
            self.kick.follows.sort();
            true
        }
    }

    pub fn toggle_kick_hidden_recommended(&mut self, login: &str) -> bool {
        let login = login.to_ascii_lowercase();
        if let Some(pos) = self.kick.hidden_recommended.iter().position(|l| *l == login) {
            self.kick.hidden_recommended.remove(pos);
            false
        } else {
            self.kick.hidden_recommended.push(login);
            self.kick.hidden_recommended.sort();
            true
        }
    }

    pub fn toggle_twitch_follow(&mut self, login: &str) -> bool {
        let login = login.to_ascii_lowercase();
        if let Some(pos) = self.twitch.follows.iter().position(|l| *l == login) {
            self.twitch.follows.remove(pos);
            false
        } else {
            self.twitch.follows.push(login);
            self.twitch.follows.sort();
            true
        }
    }

    pub fn record_watch(&mut self, video: Video, now: i64) {
        self.history.retain(|h| h.video.id != video.id);
        self.history.insert(0, HistoryEntry { video, watched_at: now });
        self.history.truncate(HISTORY_LIMIT);
    }

    pub fn dismiss_video(&mut self, id: String, title: String) {
        if !self.dismissed_videos.iter().any(|v| v.id == id) {
            self.dismissed_videos.push(DismissedVideo { id, title });
            if self.dismissed_videos.len() > 500 {
                self.dismissed_videos.remove(0);
            }
        }
    }

    pub fn mute_channel(&mut self, channel_id: String, title: String) {
        if !self.muted_channels.iter().any(|c| c.channel_id == channel_id) {
            self.muted_channels.push(Subscription { channel_id, title });
        }
    }
}

pub struct Store {
    path: PathBuf,
    data: Mutex<Data>,
}

impl Store {
    #[cfg(test)]
    pub fn load(dir: PathBuf) -> std::io::Result<Self> {
        Ok(Self::load_with_notice(dir)?.0)
    }

    /// Loads stored data and returns a user-facing notice when an unreadable file was moved aside.
    pub fn load_with_notice(dir: PathBuf) -> std::io::Result<(Self, Option<String>)> {
        fs::create_dir_all(&dir)?;
        let path = dir.join("data.json");
        let mut notice = None;
        let data = match fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice(&bytes) {
                Ok(data) => data,
                Err(e) => {
                    // Keep the unreadable file so nothing is silently lost.
                    let backup = dir.join("data.json.bak");
                    eprintln!(
                        "data.json is unreadable ({e}); moving it to {}",
                        backup.display()
                    );
                    fs::rename(&path, &backup)?;
                    notice = Some(format!(
                        "data.json could not be read ({e}). The unreadable file was backed up to {} and Xlite Player started with fresh data.",
                        backup.display()
                    ));
                    Data::default()
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Data::default(),
            Err(e) => return Err(e),
        };
        Ok((Self { path, data: Mutex::new(data) }, notice))
    }

    pub fn snapshot(&self) -> Data {
        self.data.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// Apply a change and persist it. Memory is only updated if the write succeeds.
    pub fn update<T>(&self, change: impl FnOnce(&mut Data) -> T) -> Result<T, String> {
        self.try_update(|d| Ok(change(d)))
    }

    /// Like `update`, but skips serializing and writing if `change` returns `Err`.
    pub fn try_update<T>(
        &self,
        change: impl FnOnce(&mut Data) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut guard = self.data.lock().unwrap_or_else(|p| p.into_inner());
        let mut next = guard.clone();
        let out = change(&mut next)?;
        let json = serde_json::to_vec_pretty(&next).map_err(|e| e.to_string())?;
        let tmp = self.path.with_extension("json.tmp");
        fs::write(&tmp, json)
            .and_then(|_| fs::rename(&tmp, &self.path))
            .map_err(|e| format!("Could not save data: {e}"))?;
        *guard = next;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persists_and_dedupes_history() {
        let dir = std::env::temp_dir().join(format!("ytlite-store-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let store = Store::load(dir.clone()).unwrap();
        for (id, t) in [("a", 1), ("b", 2), ("a", 3)] {
            let v = Video { id: id.into(), ..Default::default() };
            store.update(|d| d.record_watch(v, t)).unwrap();
        }
        let again = Store::load(dir.clone()).unwrap().snapshot();
        assert_eq!(again.history.len(), 2);
        assert_eq!(again.history[0].video.id, "a");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rejects_bad_flags() {
        let s = Settings { extra_mpv_flags: vec!["file.mp4".into()], ..Default::default() };
        assert!(s.validated().is_err());
        let bad_cache = Settings { cache_mb: 2, ..Default::default() };
        assert!(bad_cache.validated().is_err());
        assert!(Settings { cache_mb: 0, ..Default::default() }.validated().is_ok());
        assert!(Settings { cache_mb: 24, ..Default::default() }.validated().is_ok());
    }

    #[test]
    fn unreadable_data_is_backed_up_and_reported() {
        let dir = std::env::temp_dir().join(format!("ytlite-store-bad-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("data.json"), b"not valid json").unwrap();
        let (_store, notice) = Store::load_with_notice(dir.clone()).unwrap();
        let msg = notice.expect("expected a load notice");
        assert!(msg.contains("data.json.bak"));
        assert!(dir.join("data.json.bak").exists());
        assert!(!dir.join("data.json").exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn loads_old_data_without_twitch_field() {
        let dir = std::env::temp_dir().join(format!("ytlite-store-old-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let old = r#"{
            "subscriptions": [{"channelId": "UC123", "title": "Test Channel"}],
            "history": [],
            "bookmarks": [],
            "dismissedVideos": [],
            "mutedChannels": [],
            "settings": {
                "ytdlpPath": "",
                "maxRes": "720",
                "cacheMb": 16,
                "resumePlayback": false,
                "renderer": "gl",
                "cookiesSource": "",
                "cookiesFile": "",
                "extraMpvFlags": ["--keep-open=yes"]
            }
        }"#;
        fs::write(dir.join("data.json"), old).unwrap();
        let snapshot = Store::load(dir.clone()).unwrap().snapshot();
        assert_eq!(snapshot.subscriptions.len(), 1);
        assert_eq!(snapshot.subscriptions[0].title, "Test Channel");
        assert_eq!(snapshot.settings.max_res, "720");
        assert_eq!(snapshot.settings.cache_mb, 16);
        assert!(!snapshot.settings.resume_playback);
        assert_eq!(snapshot.settings.renderer, "gl");
        assert_eq!(snapshot.settings.extra_mpv_flags, vec!["--keep-open=yes"]);
        assert!(snapshot.settings.twitch_ad_filter);
        assert!(!snapshot.settings.sidebar_collapsed);
        assert!(snapshot.twitch.follows.is_empty());
        assert!(snapshot.twitch.history.is_empty());
        assert!(snapshot.kick.follows.is_empty());
        assert!(snapshot.kick.history.is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn try_update_skips_write_on_err() {
        let dir = std::env::temp_dir().join(format!("ytlite-store-err-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let store = Store::load(dir.clone()).unwrap();
        let res: Result<(), String> = store.try_update(|_| Err("nope".into()));
        assert_eq!(res.unwrap_err(), "nope");
        assert!(!dir.join("data.json").exists());
        let _ = fs::remove_dir_all(&dir);
    }
}

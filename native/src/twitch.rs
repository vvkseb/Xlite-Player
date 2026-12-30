//! Twitch endpoints and parsing.
//!
//! Twitch's endpoints used here are unofficial and can change. Keep all of them
//! in this module and return descriptive errors when a response is unexpected.
//!
//! Endpoint ideas are ported from Streamlink's `plugins/twitch.py` (BSD-2-Clause)
//! and TwitchAdSolutions (MIT); see `THIRD_PARTY_NOTICES.md`.

use futures::StreamExt;
use reqwest::Url;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

const CLIENT_ID: &str = "kimne78kx3ncx6brgo4mv6wki5h1ko";
const GQL_URL: &str = "https://gql.twitch.tv/gql";
const PLAYBACK_TOKEN_HASH: &str = "ed230aa1e33e07eebb8928504583da78a5173989fadfb1ac94be06a04f3cdbe9";
const STREAM_INFO_QUERY: &str =
    "query StreamInfo($login: String!) { user(login: $login) { login displayName stream { id title viewersCount game { name } } } }";
const STATUS_BATCH_SIZE: usize = 20;
const STATUS_CONCURRENCY: usize = 3;

/// A single quality entry from Twitch's master playlist.
#[derive(Clone, Debug, PartialEq)]
pub struct Variant {
    pub bandwidth: u64,
    /// `(width, height)` when the variant has video.
    pub resolution: Option<(u32, u32)>,
    pub fps: Option<f64>,
    pub name: String,
    pub url: String,
    pub audio_only: bool,
}

#[derive(Clone, Debug, Default)]
pub struct StreamStatus {
    pub login: String,
    pub display_name: String,
    pub live: bool,
    pub title: String,
    pub category: String,
    pub viewers: u64,
    pub thumbnail: String,
}

#[derive(Clone, Debug)]
pub struct ResolvedStream {
    pub login: String,
    pub display_name: String,
    pub title: String,
    pub category: String,
    pub variants: Vec<Variant>,
}

#[derive(Clone, Debug)]
struct AccessToken {
    value: String,
    signature: String,
}

/// Accept a channel login or a `twitch.tv/<login>` URL and return the normalised login.
/// Logins are limited to ASCII `[a-z0-9_]` and at most 25 characters.
pub fn parse_channel_input(input: &str) -> Result<String, String> {
    let raw = input.trim();
    if raw.is_empty() {
        return Err("Enter a Twitch channel name or URL".into());
    }
    let path_part = if raw.contains("://") {
        let url = Url::parse(raw).map_err(|_| "That is not a valid Twitch URL".to_string())?;
        let host = url.host_str().unwrap_or("").to_ascii_lowercase();
        if !matches!(host.as_str(), "twitch.tv" | "www.twitch.tv" | "m.twitch.tv") {
            return Err("Only twitch.tv channel URLs are supported".into());
        }
        url.path().trim_matches('/').to_string()
    } else {
        let lower = raw.to_ascii_lowercase();
        let rest = lower
            .strip_prefix("www.twitch.tv/")
            .or_else(|| lower.strip_prefix("m.twitch.tv/"))
            .or_else(|| lower.strip_prefix("twitch.tv/"));
        match rest {
            Some(r) => r.trim_matches('/').to_string(),
            None => lower,
        }
    };
    let path_no_slash = path_part.trim_matches('/');
    if path_no_slash.contains('/') {
        return Err("Use a channel URL like twitch.tv/<channel>".into());
    }
    let login = path_no_slash
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if login.is_empty() {
        return Err("Twitch URL has no channel name".into());
    }
    if login.len() > 25
        || !login
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    {
        return Err(format!(
            "\"{}\" is not a valid Twitch channel name (use letters, numbers and _)",
            truncate(input.trim(), 40)
        ));
    }
    Ok(login)
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(max).collect::<String>())
    }
}

/// Parse an HLS attribute list such as `BANDWIDTH=1,RESOLUTION=1x2,CODECS="a,b"`.
fn parse_attrs(input: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    for ch in input.chars() {
        match ch {
            '"' => {
                in_quotes = !in_quotes;
                current.push(ch);
            }
            ',' if !in_quotes => {
                parts.push(std::mem::take(&mut current));
            }
            _ => current.push(ch),
        }
    }
    if !current.is_empty() {
        parts.push(current);
    }
    for part in parts {
        if let Some((k, v)) = part.split_once('=') {
            let v = v.trim();
            let v = v
                .strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .unwrap_or(v);
            out.insert(k.trim().to_string(), v.to_string());
        }
    }
    out
}

fn parse_resolution(value: &str) -> Option<(u32, u32)> {
    let (w, h) = value.split_once('x').or_else(|| value.split_once('X'))?;
    Some((w.trim().parse().ok()?, h.trim().parse().ok()?))
}

/// Parse a Twitch master playlist into its variants.
pub fn parse_master_playlist(text: &str) -> Result<Vec<Variant>, String> {
    let mut variants = Vec::new();
    let mut pending: Option<HashMap<String, String>> = None;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            pending = Some(parse_attrs(rest));
        } else if line.starts_with('#') {
            continue;
        } else if let Some(attrs) = pending.take() {
            if !line.starts_with("http://") && !line.starts_with("https://") {
                return Err("Unexpected Twitch master playlist: variant URL is not absolute".into());
            }
            let bandwidth = attrs
                .get("BANDWIDTH")
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(0);
            let resolution = attrs.get("RESOLUTION").and_then(|v| parse_resolution(v));
            let fps = attrs.get("FRAME-RATE").and_then(|v| v.parse::<f64>().ok());
            let stable = attrs.get("STABLE-VARIANT-ID").cloned();
            let ivs = attrs.get("IVS-NAME").cloned();
            let codecs = attrs.get("CODECS").map(|s| s.to_ascii_lowercase());
            let audio_only = resolution.is_none()
                || stable.as_deref() == Some("audio_only")
                || ivs.as_deref() == Some("audio_only")
                || codecs
                    .as_deref()
                    .is_some_and(|c| !c.contains("avc1") && !c.contains("hvc1") && !c.contains("hev1"));
            let name = ivs
                .or(stable)
                .or_else(|| {
                    resolution.map(|(_, h)| format!("{h}p"))
                        .or_else(|| if audio_only { Some("audio_only".into()) } else { None })
                })
                .unwrap_or_else(|| format!("{}kbps", bandwidth / 1000));
            variants.push(Variant {
                bandwidth,
                resolution,
                fps,
                name,
                url: line.to_string(),
                audio_only,
            });
        }
    }
    if variants.is_empty() {
        return Err("Unexpected Twitch master playlist: no quality variants found".into());
    }
    Ok(variants)
}

/// Pick the best variant for the configured max resolution or audio-only mode.
/// This is a pure function so it can be tested without the network.
pub fn pick_variant(variants: &[Variant], max_res: &str, audio_only: bool) -> Option<Variant> {
    if audio_only {
        return variants
            .iter()
            .filter(|v| v.audio_only)
            .max_by_key(|v| v.bandwidth)
            .cloned();
    }
    let videos: Vec<&Variant> = variants.iter().filter(|v| !v.audio_only).collect();
    if videos.is_empty() {
        return None;
    }
    if max_res == "best" {
        return videos
            .iter()
            .max_by(|a, b| {
                let ah = a.resolution.map(|(_, h)| h).unwrap_or(0);
                let bh = b.resolution.map(|(_, h)| h).unwrap_or(0);
                ah.cmp(&bh).then(a.bandwidth.cmp(&b.bandwidth))
            })
            .map(|v| (*v).clone());
    }
    let target: u32 = max_res.parse().unwrap_or(1080);
    let mut fitting: Vec<&Variant> = videos
        .iter()
        .copied()
        .filter(|v| v.resolution.map(|(_, h)| h).unwrap_or(0) <= target)
        .collect();
    if fitting.is_empty() {
        // Nothing fits under the cap: take the smallest available quality.
        return videos
            .iter()
            .min_by_key(|v| (v.resolution.map(|(_, h)| h).unwrap_or(u32::MAX), v.bandwidth))
            .map(|v| (*v).clone());
    }
    fitting.sort_by_key(|v| (v.resolution.map(|(_, h)| h).unwrap_or(0), v.bandwidth));
    fitting.pop().cloned()
}

fn parse_gql_value(text: &str, operation: &str) -> Result<Value, String> {
    let value: Value = serde_json::from_str(text).map_err(|_| {
        format!(
            "Unexpected Twitch {operation} response: not valid JSON ({})",
            truncate(text, 120)
        )
    })?;
    if let Some(errors) = value.get("errors").and_then(|e| e.as_array()) {
        if !errors.is_empty() {
            let msg = errors
                .iter()
                .filter_map(|e| e.get("message").and_then(|m| m.as_str()))
                .collect::<Vec<_>>()
                .join("; ");
            return Err(format!(
                "Twitch {operation} returned an error: {}",
                if msg.is_empty() { "unknown error".into() } else { msg }
            ));
        }
    }
    Ok(value)
}

async fn fetch_access_token(
    http: &reqwest::Client,
    login: &str,
) -> Result<Option<AccessToken>, String> {
    let body = json!({
        "operationName": "PlaybackAccessToken",
        "extensions": {
            "persistedQuery": { "version": 1, "sha256Hash": PLAYBACK_TOKEN_HASH }
        },
        "variables": {
            "isLive": true,
            "login": login,
            "isVod": false,
            "vodID": "",
            "playerType": "embed",
            "platform": "site"
        }
    });
    let resp = http
        .post(GQL_URL)
        .header("Client-ID", CLIENT_ID)
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("Could not reach Twitch: {e}"))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!(
            "Twitch PlaybackAccessToken request failed (HTTP {}): {}",
            status.as_u16(),
            truncate(text.trim(), 160)
        ));
    }
    let value = parse_gql_value(&text, "PlaybackAccessToken")?;
    let token = value
        .pointer("/data/streamPlaybackAccessToken")
        .ok_or_else(|| {
            format!(
                "Unexpected Twitch PlaybackAccessToken response: missing streamPlaybackAccessToken ({})",
                truncate(text.trim(), 160)
            )
        })?;
    if token.is_null() {
        return Ok(None);
    }
    let value = token
        .get("value")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "Unexpected Twitch PlaybackAccessToken response: missing token value".to_string())?;
    let signature = token
        .get("signature")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "Unexpected Twitch PlaybackAccessToken response: missing token signature".to_string())?;
    Ok(Some(AccessToken {
        value: value.to_string(),
        signature: signature.to_string(),
    }))
}

fn usher_url(login: &str, token: &AccessToken) -> Result<Url, String> {
    let mut url = Url::parse(&format!(
        "https://usher.ttvnw.net/api/v2/channel/hls/{login}.m3u8"
    ))
    .map_err(|e| format!("Could not build Twitch playlist URL: {e}"))?;
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() % 1_000_000_000)
        .unwrap_or(123456789);
    url.query_pairs_mut()
        .append_pair("platform", "web")
        .append_pair("p", &nonce.to_string())
        .append_pair("allow_source", "true")
        .append_pair("allow_audio_only", "true")
        .append_pair("supported_codecs", "h264")
        .append_pair("fast_bread", "true")
        .append_pair("sig", &token.signature)
        .append_pair("token", &token.value);
    Ok(url)
}

async fn fetch_master_playlist(
    http: &reqwest::Client,
    login: &str,
    token: &AccessToken,
) -> Result<String, String> {
    let url = usher_url(login, token)?;
    let resp = http
        .get(url)
        .header("User-Agent", "Mozilla/5.0")
        .send()
        .await
        .map_err(|e| format!("Could not reach Twitch playlist service: {e}"))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!(
            "Twitch playlist request failed (HTTP {}): {}",
            status.as_u16(),
            truncate(text.trim(), 160)
        ));
    }
    if !text.trim_start().starts_with("#EXTM3U") {
        return Err(format!(
            "Unexpected Twitch master playlist response: {}",
            truncate(text.trim(), 160)
        ));
    }
    Ok(text)
}

fn parse_stream_info_value(login: &str, value: &Value) -> Result<StreamStatus, String> {
    let data = value
        .get("data")
        .ok_or_else(|| "Unexpected Twitch StreamInfo response: missing data".to_string())?;
    let user = match data.get("user") {
        Some(u) if !u.is_null() => u,
        Some(_) => {
            return Ok(StreamStatus {
                login: login.to_string(),
                display_name: login.to_string(),
                ..Default::default()
            })
        }
        None => return Err("Unexpected Twitch StreamInfo response: missing user".into()),
    };
    let display_name = user
        .get("displayName")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(login)
        .to_string();
    let stream = user.get("stream");
    let stream = match stream {
        Some(s) if !s.is_null() => s,
        Some(_) => {
            return Ok(StreamStatus {
                login: login.to_string(),
                display_name,
                ..Default::default()
            })
        }
        None => return Err("Unexpected Twitch StreamInfo response: missing stream".into()),
    };
    let title = stream
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let category = stream
        .pointer("/game/name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let viewers = stream
        .get("viewersCount")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    Ok(StreamStatus {
        login: login.to_string(),
        display_name,
        live: true,
        title,
        category,
        viewers,
        thumbnail: thumbnail_url(login),
    })
}

pub fn thumbnail_url(login: &str) -> String {
    format!("https://static-cdn.jtvnw.net/previews-ttv/live_user_{login}-320x180.jpg")
}

pub async fn fetch_stream_info(
    http: &reqwest::Client,
    login: &str,
) -> Result<StreamStatus, String> {
    let body = json!({
        "operationName": "StreamInfo",
        "variables": { "login": login },
        "query": STREAM_INFO_QUERY
    });
    let resp = http
        .post(GQL_URL)
        .header("Client-ID", CLIENT_ID)
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("Could not reach Twitch: {e}"))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!(
            "Twitch StreamInfo request failed (HTTP {}): {}",
            status.as_u16(),
            truncate(text.trim(), 160)
        ));
    }
    let value = parse_gql_value(&text, "StreamInfo")?;
    parse_stream_info_value(login, &value)
}

/// Resolve a channel to its quality variants. `Ok` with an error string means the
/// caller should show a clear message (offline, unknown channel, or unexpected API reply).
pub async fn resolve_stream(
    http: &reqwest::Client,
    login: &str,
) -> Result<ResolvedStream, String> {
    let (token_result, info_result) = tokio::join!(fetch_access_token(http, login), fetch_stream_info(http, login));
    let info = info_result.ok();
    let token = token_result?;
    let Some(token) = token else {
        let name = info
            .as_ref()
            .map(|i| i.display_name.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| login.to_string());
        return Err(format!("{name} is offline or does not exist"));
    };
    let master = fetch_master_playlist(http, login, &token).await?;
    let variants = parse_master_playlist(&master)?;
    let info = info.unwrap_or_else(|| StreamStatus {
        login: login.to_string(),
        display_name: login.to_string(),
        live: true,
        thumbnail: thumbnail_url(login),
        ..Default::default()
    });
    Ok(ResolvedStream {
        login: login.to_string(),
        display_name: info.display_name,
        title: info.title,
        category: info.category,
        variants,
    })
}

async fn fetch_status_batch(
    http: &reqwest::Client,
    logins: &[String],
) -> Result<Vec<StreamStatus>, String> {
    let body: Vec<Value> = logins
        .iter()
        .map(|login| {
            json!({
                "operationName": "StreamInfo",
                "variables": { "login": login },
                "query": STREAM_INFO_QUERY
            })
        })
        .collect();
    let resp = http
        .post(GQL_URL)
        .header("Client-ID", CLIENT_ID)
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("Could not reach Twitch: {e}"))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!(
            "Twitch status request failed (HTTP {}): {}",
            status.as_u16(),
            truncate(text.trim(), 160)
        ));
    }
    let value: Value = serde_json::from_str(&text).map_err(|_| {
        format!(
            "Unexpected Twitch status response: not valid JSON ({})",
            truncate(text.trim(), 120)
        )
    })?;
    let arr = value
        .as_array()
        .ok_or_else(|| "Unexpected Twitch status response: expected a batch array".to_string())?;
    if arr.len() != logins.len() {
        return Err(format!(
            "Unexpected Twitch status response: expected {} results, got {}",
            logins.len(),
            arr.len()
        ));
    }
    let mut out = Vec::with_capacity(arr.len());
    for (login, item) in logins.iter().zip(arr.iter()) {
        if let Some(errors) = item.get("errors").and_then(|e| e.as_array()) {
            if !errors.is_empty() {
                let msg = errors
                    .iter()
                    .filter_map(|e| e.get("message").and_then(|m| m.as_str()))
                    .collect::<Vec<_>>()
                    .join("; ");
                return Err(format!("Twitch status error: {}", truncate(&msg, 160)));
            }
        }
        out.push(parse_stream_info_value(login, item)?);
    }
    Ok(out)
}

/// Fetch live status for many channels in batched GraphQL requests with limited concurrency.
/// When `logins` is empty, no request is made.
pub async fn fetch_live_statuses(
    http: &reqwest::Client,
    logins: &[String],
) -> Result<HashMap<String, StreamStatus>, String> {
    if logins.is_empty() {
        return Ok(HashMap::new());
    }
    let chunks: Vec<Vec<String>> = logins
        .chunks(STATUS_BATCH_SIZE)
        .map(|c| c.to_vec())
        .collect();
    let futs = chunks.into_iter().map(|chunk| {
        let http = http.clone();
        async move { fetch_status_batch(&http, &chunk).await }
    });
    let results: Vec<Result<Vec<StreamStatus>, String>> =
        futures::stream::iter(futs).buffer_unordered(STATUS_CONCURRENCY).collect().await;
    let mut map = HashMap::new();
    for result in results {
        for status in result? {
            map.insert(status.login.clone(), status);
        }
    }
    Ok(map)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TwitchMediaKind {
    Live,
    Vod,
    Clip,
}

impl TwitchMediaKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Live => "live",
            Self::Vod => "vod",
            Self::Clip => "clip",
        }
    }

    pub fn from_history(s: &str) -> Self {
        match s {
            "vod" => Self::Vod,
            "clip" => Self::Clip,
            _ => Self::Live,
        }
    }
}

/// A card model for Twitch live streams, VODs and clips.
#[derive(Clone, Debug, Default)]
pub struct TwitchItem {
    pub kind: Option<TwitchMediaKind>,
    pub id: String,
    pub login: String,
    pub display_name: String,
    pub title: String,
    pub category: String,
    pub viewers: u64,
    pub views: u64,
    pub duration: Option<f64>,
    pub published: Option<i64>,
    pub thumbnail: String,
    pub live: bool,
    pub seek_previews_url: Option<String>,
    #[allow(dead_code)]
    pub clip_qualities: Vec<String>,
}

impl TwitchItem {
    pub fn kind(&self) -> TwitchMediaKind {
        self.kind.unwrap_or(TwitchMediaKind::Live)
    }

    pub fn watch_url(&self) -> String {
        match self.kind() {
            TwitchMediaKind::Live => format!("https://www.twitch.tv/{}", self.login),
            TwitchMediaKind::Vod => format!("https://www.twitch.tv/videos/{}", self.id),
            TwitchMediaKind::Clip => format!("https://clips.twitch.tv/{}", self.id),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct ChannelProfile {
    #[allow(dead_code)]
    pub login: String,
    pub display_name: String,
    pub description: String,
    pub followers: u64,
    pub avatar_url: String,
    #[allow(dead_code)]
    pub banner_url: String,
}

impl StreamStatus {
    pub fn to_item(&self) -> TwitchItem {
        TwitchItem {
            kind: Some(TwitchMediaKind::Live),
            id: self.login.clone(),
            login: self.login.clone(),
            display_name: self.display_name.clone(),
            title: self.title.clone(),
            category: self.category.clone(),
            viewers: self.viewers,
            views: 0,
            duration: None,
            published: None,
            thumbnail: self.thumbnail.clone(),
            live: self.live,
            seek_previews_url: None,
            clip_qualities: Vec::new(),
        }
    }
}

fn parse_ts_opt(value: Option<&Value>) -> Option<i64> {
    value
        .and_then(|v| v.as_str())
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|d| d.timestamp())
}

fn twitch_thumb_template(template: &str, login: &str) -> String {
    if template.is_empty() || template.contains("404_processing") {
        return thumbnail_url(login);
    }
    template
        .replace("{width}", "320")
        .replace("{height}", "180")
}

fn parse_stream_node(node: &Value) -> Result<TwitchItem, String> {
    let login = node
        .pointer("/broadcaster/login")
        .and_then(Value::as_str)
        .ok_or_else(|| "Unexpected Twitch stream response: missing broadcaster login".to_string())?;
    let display_name = node
        .pointer("/broadcaster/displayName")
        .and_then(Value::as_str)
        .unwrap_or(login);
    let thumb = node
        .get("previewImageURL")
        .and_then(Value::as_str)
        .map(|t| twitch_thumb_template(t, login))
        .unwrap_or_else(|| thumbnail_url(login));
    Ok(TwitchItem {
        kind: Some(TwitchMediaKind::Live),
        id: login.to_string(),
        login: login.to_string(),
        display_name: display_name.to_string(),
        title: node
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        category: node
            .pointer("/game/name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        viewers: node.get("viewersCount").and_then(Value::as_u64).unwrap_or(0),
        views: 0,
        duration: None,
        published: None,
        thumbnail: thumb,
        live: true,
        seek_previews_url: None,
        clip_qualities: Vec::new(),
    })
}

fn parse_user_container<'a>(value: &'a Value, op: &str) -> Result<&'a Value, String> {
    let data = value
        .get("data")
        .ok_or_else(|| format!("Unexpected Twitch {op} response: missing data"))?;
    match data.get("user") {
        Some(u) if !u.is_null() => Ok(u),
        Some(_) => Err("Twitch channel was not found".into()),
        None => Err(format!("Unexpected Twitch {op} response: missing user")),
    }
}

async fn gql_post(
    http: &reqwest::Client,
    operation: &str,
    body: &Value,
) -> Result<Value, String> {
    let resp = http
        .post(GQL_URL)
        .header("Client-ID", CLIENT_ID)
        .json(body)
        .send()
        .await
        .map_err(|e| format!("Could not reach Twitch: {e}"))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!(
            "Twitch {operation} request failed (HTTP {}): {}",
            status.as_u16(),
            truncate(text.trim(), 160)
        ));
    }
    parse_gql_value(&text, operation)
}

pub async fn fetch_channel_profile(
    http: &reqwest::Client,
    login: &str,
) -> Result<ChannelProfile, String> {
    let query = "query ChannelProfile($login:String!){ user(login:$login){ id login displayName description followers{totalCount} profileImageURL(width:150) bannerImageURL } }";
    let body = json!({
        "operationName": "ChannelProfile",
        "variables": { "login": login },
        "query": query
    });
    let value = gql_post(http, "ChannelProfile", &body).await?;
    let user = parse_user_container(&value, "ChannelProfile")?;
    Ok(ChannelProfile {
        login: user
            .get("login")
            .and_then(Value::as_str)
            .unwrap_or(login)
            .to_string(),
        display_name: user
            .get("displayName")
            .and_then(Value::as_str)
            .unwrap_or(login)
            .to_string(),
        description: user
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        followers: user
            .pointer("/followers/totalCount")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        avatar_url: user
            .get("profileImageURL")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        banner_url: user
            .get("bannerImageURL")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
    })
}

pub async fn fetch_channel_videos(
    http: &reqwest::Client,
    login: &str,
    display_name: &str,
    limit: usize,
) -> Result<Vec<TwitchItem>, String> {
    let query = "query ChannelVideos($login:String!,$first:Int!){ user(login:$login){ videos(first:$first, type: ARCHIVE, sort: TIME){ edges{ node{ id title lengthSeconds publishedAt viewCount previewThumbnailURL seekPreviewsURL game{ name } } } } } }";
    let body = json!({
        "operationName": "ChannelVideos",
        "variables": { "login": login, "first": limit.clamp(1, 50) },
        "query": query
    });
    let value = gql_post(http, "ChannelVideos", &body).await?;
    let user = parse_user_container(&value, "ChannelVideos")?;
    let edges = user
        .pointer("/videos/edges")
        .and_then(Value::as_array)
        .ok_or_else(|| "Unexpected Twitch ChannelVideos response: missing videos.edges".to_string())?;
    let mut out = Vec::new();
    for edge in edges {
        let Some(node) = edge.get("node") else { continue };
        let Some(id) = node.get("id").and_then(Value::as_str) else { continue };
        let thumb = node
            .get("previewThumbnailURL")
            .and_then(Value::as_str)
            .map(|t| twitch_thumb_template(t, login))
            .unwrap_or_else(|| thumbnail_url(login));
        out.push(TwitchItem {
            kind: Some(TwitchMediaKind::Vod),
            id: id.to_string(),
            login: login.to_string(),
            display_name: display_name.to_string(),
            title: node.get("title").and_then(Value::as_str).unwrap_or("").to_string(),
            category: node
                .pointer("/game/name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            viewers: 0,
            views: node.get("viewCount").and_then(Value::as_u64).unwrap_or(0),
            duration: node.get("lengthSeconds").and_then(Value::as_f64),
            published: parse_ts_opt(node.get("publishedAt")),
            thumbnail: thumb,
            live: false,
            seek_previews_url: node
                .get("seekPreviewsURL")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(String::from),
            clip_qualities: Vec::new(),
        });
    }
    Ok(out)
}

pub async fn fetch_channel_clips(
    http: &reqwest::Client,
    login: &str,
    display_name: &str,
    limit: usize,
) -> Result<Vec<TwitchItem>, String> {
    let query = "query ChannelClips($login:String!,$first:Int!){ user(login:$login){ clips(first:$first){ edges{ node{ id slug title durationSeconds viewCount createdAt thumbnailURL game{ name } } } } } }";
    let body = json!({
        "operationName": "ChannelClips",
        "variables": { "login": login, "first": limit.clamp(1, 50) },
        "query": query
    });
    let value = gql_post(http, "ChannelClips", &body).await?;
    let user = parse_user_container(&value, "ChannelClips")?;
    let edges = user
        .pointer("/clips/edges")
        .and_then(Value::as_array)
        .ok_or_else(|| "Unexpected Twitch ChannelClips response: missing clips.edges".to_string())?;
    let mut out = Vec::new();
    for edge in edges {
        let Some(node) = edge.get("node") else { continue };
        let Some(slug) = node.get("slug").and_then(Value::as_str) else { continue };
        out.push(TwitchItem {
            kind: Some(TwitchMediaKind::Clip),
            id: slug.to_string(),
            login: login.to_string(),
            display_name: display_name.to_string(),
            title: node.get("title").and_then(Value::as_str).unwrap_or("").to_string(),
            category: node
                .pointer("/game/name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            viewers: 0,
            views: node.get("viewCount").and_then(Value::as_u64).unwrap_or(0),
            duration: node.get("durationSeconds").and_then(Value::as_f64),
            published: parse_ts_opt(node.get("createdAt")),
            thumbnail: node
                .get("thumbnailURL")
                .and_then(Value::as_str)
                .unwrap_or("")
                .replace("-1920x1080.jpg", "-320x180.jpg")
                .replace("-1280x720.jpg", "-320x180.jpg"),
            live: false,
            seek_previews_url: None,
            clip_qualities: Vec::new(),
        });
    }
    Ok(out)
}

pub async fn fetch_popular_streams(
    http: &reqwest::Client,
    first: usize,
) -> Result<Vec<TwitchItem>, String> {
    let query = "query PopularStreams($first:Int!){ streams(first:$first, options:{sort: VIEWER_COUNT}) { edges { node { id title viewersCount broadcaster{ login displayName } game{ id name } previewImageURL(width:320,height:180) } } } }";
    let body = json!({
        "operationName": "PopularStreams",
        "variables": { "first": first.clamp(1, 30) },
        "query": query
    });
    let value = gql_post(http, "PopularStreams", &body).await?;
    let edges = value
        .pointer("/data/streams/edges")
        .and_then(Value::as_array)
        .ok_or_else(|| "Unexpected Twitch PopularStreams response: missing streams.edges".to_string())?;
    let mut out = Vec::new();
    for edge in edges {
        if let Some(node) = edge.get("node") {
            out.push(parse_stream_node(node)?);
        }
    }
    Ok(out)
}

pub async fn fetch_category_streams(
    http: &reqwest::Client,
    category: &str,
    first: usize,
) -> Result<Vec<TwitchItem>, String> {
    let query = "query CategoryStreams($name:String!,$first:Int!){ game(name:$name){ id name streams(first:$first){ edges{ node{ id title viewersCount broadcaster{login displayName} game{id name} previewImageURL(width:320,height:180) } } } } }";
    let body = json!({
        "operationName": "CategoryStreams",
        "variables": { "name": category, "first": first.clamp(1, 50) },
        "query": query
    });
    let value = gql_post(http, "CategoryStreams", &body).await?;
    let edges = value
        .pointer("/data/game/streams/edges")
        .and_then(Value::as_array)
        .ok_or_else(|| "Unexpected Twitch CategoryStreams response: missing game.streams.edges".to_string())?;
    let mut out = Vec::new();
    for edge in edges {
        if let Some(node) = edge.get("node") {
            out.push(parse_stream_node(node)?);
        }
    }
    Ok(out)
}

/// Locally rank and deduplicate recommended live streams. Pure so it can be tested.
pub fn rank_recommended(
    items: Vec<TwitchItem>,
    categories: &[String],
    followed: &[String],
    hidden: &[String],
) -> Vec<TwitchItem> {
    let hidden_set: std::collections::HashSet<&str> = hidden.iter().map(String::as_str).collect();
    let followed_set: std::collections::HashSet<&str> =
        followed.iter().map(String::as_str).collect();
    let mut best: HashMap<String, (f64, TwitchItem)> = HashMap::new();
    for item in items {
        if !item.live || hidden_set.contains(item.login.as_str()) {
            continue;
        }
        let mut score = item.viewers as f64;
        if categories.iter().any(|c| c.eq_ignore_ascii_case(&item.category)) {
            score += 100_000_000.0;
        }
        if followed_set.contains(item.login.as_str()) {
            score += 500_000_000.0;
        }
        let replace = match best.get(&item.login) {
            Some((old, _)) => score > *old,
            None => true,
        };
        if replace {
            best.insert(item.login.clone(), (score, item));
        }
    }
    let mut scored: Vec<(f64, TwitchItem)> = best.into_values().collect();
    scored.sort_by(|a, b| {
        b.0.partial_cmp(&a.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.1.viewers.cmp(&a.1.viewers))
            .then_with(|| a.1.login.cmp(&b.1.login))
    });
    scored.into_iter().map(|(_, item)| item).collect()
}

pub async fn fetch_recommended(
    http: &reqwest::Client,
    categories: &[String],
    followed: &[String],
    hidden: &[String],
) -> Result<Vec<TwitchItem>, String> {
    let popular = fetch_popular_streams(http, 30);
    let cats: Vec<String> = categories.iter().take(2).cloned().collect();
    let cat_futs = cats.iter().map(|c| fetch_category_streams(http, c, 12));
    let (popular_res, cat_results) = tokio::join!(popular, futures::future::join_all(cat_futs));
    let mut items = popular_res?;
    for res in cat_results {
        if let Ok(mut extra) = res {
            items.append(&mut extra);
        }
    }
    Ok(rank_recommended(items, categories, followed, hidden))
}

async fn fetch_vod_token(
    http: &reqwest::Client,
    vod_id: &str,
) -> Result<(String, String), String> {
    let body = json!({
        "operationName": "PlaybackAccessToken",
        "extensions": { "persistedQuery": { "version": 1, "sha256Hash": PLAYBACK_TOKEN_HASH } },
        "variables": {
            "isLive": false,
            "login": "",
            "isVod": true,
            "vodID": vod_id,
            "playerType": "embed",
            "platform": "site"
        }
    });
    let value = gql_post(http, "PlaybackAccessToken(VOD)", &body).await?;
    let token = value
        .pointer("/data/videoPlaybackAccessToken")
        .or_else(|| value.pointer("/data/streamPlaybackAccessToken"))
        .filter(|t| !t.is_null())
        .ok_or_else(|| "Unexpected Twitch VOD token response: missing videoPlaybackAccessToken".to_string())?;
    let val = token
        .get("value")
        .and_then(Value::as_str)
        .ok_or_else(|| "Unexpected Twitch VOD token response: missing value".to_string())?;
    let sig = token
        .get("signature")
        .and_then(Value::as_str)
        .ok_or_else(|| "Unexpected Twitch VOD token response: missing signature".to_string())?;
    Ok((val.to_string(), sig.to_string()))
}

/// Resolve a Twitch VOD id to a directly playable HLS media playlist URL.
pub async fn resolve_vod(
    http: &reqwest::Client,
    vod_id: &str,
    max_res: &str,
    audio_only: bool,
) -> Result<String, String> {
    if !vod_id.chars().all(|c| c.is_ascii_digit()) {
        return Err("Invalid Twitch VOD id".into());
    }
    let (val, sig) = fetch_vod_token(http, vod_id).await?;
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() % 1_000_000_000)
        .unwrap_or(123456789);
    let mut url = Url::parse(&format!("https://usher.ttvnw.net/vod/{vod_id}.m3u8"))
        .map_err(|e| format!("Could not build Twitch VOD playlist URL: {e}"))?;
    url.query_pairs_mut()
        .append_pair("allow_source", "true")
        .append_pair("allow_audio_only", "true")
        .append_pair("supported_codecs", "h264")
        .append_pair("fast_bread", "true")
        .append_pair("p", &nonce.to_string())
        .append_pair("sig", &sig)
        .append_pair("token", &val);
    let resp = http
        .get(url)
        .header("User-Agent", "Mozilla/5.0")
        .send()
        .await
        .map_err(|e| format!("Could not reach Twitch VOD service: {e}"))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!(
            "Twitch VOD playlist request failed (HTTP {}): {}",
            status.as_u16(),
            truncate(text.trim(), 160)
        ));
    }
    if !text.trim_start().starts_with("#EXTM3U") {
        return Err(format!(
            "Unexpected Twitch VOD master playlist: {}",
            truncate(text.trim(), 160)
        ));
    }
    let variants = parse_master_playlist(&text)?;
    pick_variant(&variants, max_res, audio_only)
        .map(|v| v.url)
        .ok_or_else(|| "No playable Twitch VOD quality variant found".into())
}

fn clip_height(url: &str) -> Option<u32> {
    let parts: Vec<&str> = url.split('/').collect();
    for w in parts.windows(2) {
        if w[1].split('?').next() == Some("index.mp4") {
            if let Ok(h) = w[0].parse::<u32>() {
                return Some(h);
            }
        }
    }
    None
}

/// Pick the best clip MP4 URL under the configured max resolution.
pub fn pick_clip_url(urls: &[String], max_res: &str) -> Option<String> {
    let mut scored: Vec<(u32, &String)> = urls
        .iter()
        .map(|u| (clip_height(u).unwrap_or(0), u))
        .collect();
    if scored.is_empty() {
        return None;
    }
    scored.sort_by_key(|(h, _)| *h);
    if max_res == "best" {
        return scored.last().map(|(_, u)| (*u).clone());
    }
    let target: u32 = max_res.parse().unwrap_or(1080);
    scored
        .iter()
        .filter(|(h, _)| *h > 0 && *h <= target)
        .max_by_key(|(h, _)| *h)
        .map(|(_, u)| (*u).clone())
        .or_else(|| scored.into_iter().filter(|(h, _)| *h > 0).min_by_key(|(h, _)| *h).map(|(_, u)| u.clone()))
}

async fn fetch_clip_qualities(
    http: &reqwest::Client,
    slug: &str,
) -> Result<Vec<String>, String> {
    let query = "query ClipInfo($slug:ID!){ clip(slug:$slug){ id slug title durationSeconds thumbnailURL viewCount createdAt broadcaster{login displayName} game{name} videoQualities{ sourceURL } playbackAccessToken(params:{platform:\"web\", playerBackend:\"mediaplayer\", playerType:\"site\"}){ value signature } } }";
    let body = json!({
        "operationName": "ClipInfo",
        "variables": { "slug": slug },
        "query": query
    });
    let value = gql_post(http, "ClipInfo", &body).await?;
    let clip = value
        .pointer("/data/clip")
        .filter(|c| !c.is_null())
        .ok_or_else(|| "Twitch clip was not found".to_string())?;
    let qualities = clip
        .get("videoQualities")
        .and_then(Value::as_array)
        .ok_or_else(|| "Unexpected Twitch ClipInfo response: missing videoQualities".to_string())?;
    let token = clip
        .pointer("/playbackAccessToken/value")
        .and_then(Value::as_str);
    let sig = clip
        .pointer("/playbackAccessToken/signature")
        .and_then(Value::as_str);
    let mut urls = Vec::new();
    for q in qualities {
        let Some(raw) = q.get("sourceURL").and_then(Value::as_str) else {
            continue;
        };
        if !raw.starts_with("http") {
            continue;
        }
        let mut url = raw.to_string();
        if let (Some(token), Some(sig)) = (token, sig) {
            if let Ok(mut parsed) = Url::parse(raw) {
                parsed.query_pairs_mut().append_pair("sig", sig).append_pair("token", token);
                url = parsed.to_string();
            }
        }
        urls.push(url);
    }
    if urls.is_empty() {
        return Err("Twitch clip has no playable qualities".into());
    }
    Ok(urls)
}

/// Resolve a Twitch clip slug to a direct MP4 URL.
pub async fn resolve_clip(
    http: &reqwest::Client,
    slug: &str,
    max_res: &str,
) -> Result<String, String> {
    let urls = fetch_clip_qualities(http, slug).await?;
    pick_clip_url(&urls, max_res).ok_or_else(|| "No playable Twitch clip quality found".into())
}

pub async fn fetch_storyboard(
    http: &reqwest::Client,
    seek_previews_url: &str,
) -> Option<crate::seek_preview::Storyboard> {
    let resp = http
        .get(seek_previews_url)
        .header("User-Agent", "Mozilla/5.0")
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let text = resp.text().await.ok()?;
    crate::seek_preview::parse_twitch_storyboard_info(&text, seek_previews_url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_channel_inputs() {
        assert_eq!(parse_channel_input("Jynxzi").unwrap(), "jynxzi");
        assert_eq!(parse_channel_input("  tarik ").unwrap(), "tarik");
        assert_eq!(parse_channel_input("https://twitch.tv/Lirik?x=1").unwrap(), "lirik");
        assert_eq!(parse_channel_input("https://www.twitch.tv/shroud/").unwrap(), "shroud");
        assert_eq!(parse_channel_input("twitch.tv/caseoh_").unwrap(), "caseoh_");
        assert_eq!(parse_channel_input("m.twitch.tv/abc").unwrap(), "abc");
        assert!(parse_channel_input("").is_err());
        assert!(parse_channel_input("bad-name").is_err());
        assert!(parse_channel_input("https://youtube.com/watch?v=1").is_err());
        assert!(parse_channel_input("https://twitch.tv/videos/123").is_err());
        assert!(parse_channel_input("twitch.tv/abc/about").is_err());
        assert!(parse_channel_input(&"a".repeat(26)).is_err());
    }

    #[test]
    fn parses_and_picks_variants() {
        let master = "#EXTM3U\n\
#EXT-X-STREAM-INF:BANDWIDTH=8000000,RESOLUTION=1920x1080,CODECS=\"avc1.64002A,mp4a.40.2\",FRAME-RATE=60.000,STABLE-VARIANT-ID=\"1080p60\",IVS-NAME=\"1080p60\"\n\
https://example.invalid/1080.m3u8\n\
#EXT-X-STREAM-INF:BANDWIDTH=3000000,RESOLUTION=1280x720,CODECS=\"avc1.4D4020,mp4a.40.2\",FRAME-RATE=60.000,STABLE-VARIANT-ID=\"720p60\",IVS-NAME=\"720p60\"\n\
https://example.invalid/720.m3u8\n\
#EXT-X-STREAM-INF:BANDWIDTH=1427999,RESOLUTION=852x480,CODECS=\"avc1.4D401F,mp4a.40.2\",FRAME-RATE=30.000,STABLE-VARIANT-ID=\"480p30\",IVS-NAME=\"480p\"\n\
https://example.invalid/480.m3u8\n\
#EXT-X-STREAM-INF:BANDWIDTH=160000,CODECS=\"mp4a.40.2\",STABLE-VARIANT-ID=\"audio_only\",IVS-NAME=\"audio_only\"\n\
https://example.invalid/audio.m3u8\n";
        let variants = parse_master_playlist(master).unwrap();
        assert_eq!(variants.len(), 4);
        assert!(variants[3].audio_only);
        assert_eq!(variants[0].resolution, Some((1920, 1080)));
        assert_eq!(variants[0].fps, Some(60.0));
        assert_eq!(pick_variant(&variants, "720", false).unwrap().name, "720p60");
        assert_eq!(pick_variant(&variants, "1080", false).unwrap().name, "1080p60");
        assert_eq!(pick_variant(&variants, "480", false).unwrap().name, "480p");
        assert_eq!(pick_variant(&variants, "360", false).unwrap().name, "480p");
        assert_eq!(pick_variant(&variants, "best", false).unwrap().name, "1080p60");
        assert_eq!(pick_variant(&variants, "720", true).unwrap().name, "audio_only");
        assert!(parse_master_playlist("#EXTM3U\n# nothing\n").is_err());
    }

    #[test]
    #[ignore = "requires network access and at least one live Twitch channel"]
    fn live_endpoints_resolve_and_fetch_statuses() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(20))
            .user_agent("Mozilla/5.0 (compatible; xlite-player/0.1)")
            .build()
            .unwrap();
        let candidates: Vec<String> = [
            "jynxzi", "tarik", "shroud", "lirik", "kaicenat", "caseoh_", "xqc", "summit1g",
            "sodapoppin", "hasanabi",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let statuses = rt.block_on(fetch_live_statuses(&http, &candidates)).unwrap();
        assert_eq!(statuses.len(), candidates.len());
        let live_login = statuses
            .values()
            .find(|s| s.live)
            .map(|s| s.login.clone())
            .expect("no candidate channel is live right now");
        let resolved = rt.block_on(resolve_stream(&http, &live_login)).unwrap();
        assert_eq!(resolved.login, live_login);
        assert!(!resolved.variants.is_empty());
        assert!(pick_variant(&resolved.variants, "1080", false).is_some());
        assert!(pick_variant(&resolved.variants, "1080", true).is_some());
        let missing = rt.block_on(resolve_stream(&http, "zzzz_no_such_channel_zzzz"));
        assert!(missing.is_err());
    }

    #[test]
    fn empty_follow_list_makes_no_request() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let http = reqwest::Client::new();
        let map = rt.block_on(fetch_live_statuses(&http, &[])).unwrap();
        assert!(map.is_empty());
    }

    #[test]
    fn picks_clip_quality_and_ranks_recommendations() {
        let urls = vec![
            "https://cdn.example/landscape/avc/1080/index.mp4".to_string(),
            "https://cdn.example/landscape/avc/720/index.mp4".to_string(),
            "https://cdn.example/landscape/avc/360/index.mp4".to_string(),
        ];
        assert!(pick_clip_url(&urls, "720").unwrap().contains("/720/"));
        assert!(pick_clip_url(&urls, "best").unwrap().contains("/1080/"));
        assert!(pick_clip_url(&urls, "240").unwrap().contains("/360/"));

        let mk = |login: &str, cat: &str, viewers: u64| TwitchItem {
            kind: Some(TwitchMediaKind::Live),
            id: login.into(),
            login: login.into(),
            display_name: login.into(),
            title: login.into(),
            category: cat.into(),
            viewers,
            live: true,
            ..Default::default()
        };
        let items = vec![
            mk("a", "Chess", 100),
            mk("b", "Chess", 5000),
            mk("c", "IRL", 9000),
            mk("hidden", "Chess", 99999),
            mk("a", "Chess", 50),
        ];
        let ranked = rank_recommended(
            items,
            &["Chess".into()],
            &["c".into()],
            &["hidden".into()],
        );
        let logins: Vec<&str> = ranked.iter().map(|i| i.login.as_str()).collect();
        assert_eq!(logins[0], "c"); // followed boost
        assert_eq!(logins[1], "b"); // matching category beats raw viewers
        assert!(!logins.contains(&"hidden"));
        assert_eq!(logins.len(), 3);
    }

    #[test]
    #[ignore = "requires network access"]
    fn live_channel_vods_clips_and_recommended() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(20))
            .user_agent("Mozilla/5.0 (compatible; xlite-player/0.1)")
            .build()
            .unwrap();
        let profile = rt
            .block_on(fetch_channel_profile(&http, "shroud"))
            .unwrap();
        assert_eq!(profile.login, "shroud");
        assert!(profile.followers > 0);
        let vods = rt
            .block_on(fetch_channel_videos(&http, "shroud", &profile.display_name, 5))
            .unwrap();
        assert!(!vods.is_empty());
        assert!(vods[0].seek_previews_url.is_some());
        let url = rt
            .block_on(resolve_vod(&http, &vods[0].id, "720", false))
            .unwrap();
        assert!(url.contains(".m3u8"));
        let vod_status = rt.block_on(async {
            let resp = http
                .get(&url)
                .header("User-Agent", "Mozilla/5.0")
                .send()
                .await
                .unwrap();
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            (status, text)
        });
        assert!(vod_status.0.is_success(), "VOD URL failed: {}", vod_status.0);
        assert!(vod_status.1.starts_with("#EXTM3U"));
        let sb = vods
            .iter()
            .filter_map(|v| v.seek_previews_url.as_deref())
            .find_map(|url| rt.block_on(fetch_storyboard(&http, url)))
            .expect("expected a storyboard for at least one recent VOD");
        assert!(!sb.sheet_urls.is_empty());
        let clips = rt
            .block_on(fetch_channel_clips(&http, "shroud", &profile.display_name, 5))
            .unwrap();
        assert!(!clips.is_empty());
        let clip_url = rt.block_on(resolve_clip(&http, &clips[0].id, "720")).unwrap();
        assert!(clip_url.contains(".mp4"));
        let clip_status = rt.block_on(async {
            http.get(&clip_url)
                .header("User-Agent", "Mozilla/5.0")
                .send()
                .await
                .unwrap()
                .status()
        });
        assert!(clip_status.is_success(), "clip URL was not playable: {clip_status}");
        let rec = rt
            .block_on(fetch_recommended(
                &http,
                &["Just Chatting".into()],
                &["shroud".into()],
                &[],
            ))
            .unwrap();
        assert!(!rec.is_empty());
        assert!(rec[0].live);
    }

    #[test]
    fn parses_stream_info_shapes() {
        let live = r#"{"data":{"user":{"login":"x","displayName":"X","stream":{"id":"1","title":"Hi","viewersCount":12,"game":{"name":"Cat"}}}}}"#;
        let v = parse_gql_value(live, "StreamInfo").unwrap();
        let s = parse_stream_info_value("x", &v).unwrap();
        assert!(s.live);
        assert_eq!(s.display_name, "X");
        assert_eq!(s.title, "Hi");
        assert_eq!(s.category, "Cat");
        assert_eq!(s.viewers, 12);
        assert_eq!(s.thumbnail, thumbnail_url("x"));
        let offline = r#"{"data":{"user":{"login":"x","displayName":"X","stream":null}}}"#;
        let v = parse_gql_value(offline, "StreamInfo").unwrap();
        assert!(!parse_stream_info_value("x", &v).unwrap().live);
        let unknown = r#"{"data":{"user":null}}"#;
        let v = parse_gql_value(unknown, "StreamInfo").unwrap();
        let s = parse_stream_info_value("nobody", &v).unwrap();
        assert!(!s.live);
        let bad = r#"{"data":{}}"#;
        let v = parse_gql_value(bad, "StreamInfo").unwrap();
        assert!(parse_stream_info_value("x", &v).is_err());
    }
}

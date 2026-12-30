//! Search, channel resolution and subscription feeds.

use crate::{
    seek_preview::{self, Storyboard},
    store::{DismissedVideo, HistoryEntry, Subscription, Video},
    tools,
};
use futures::{stream, StreamExt};
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};

const FEED_LIMIT: usize = 300;

pub fn is_video_id(s: &str) -> bool {
    s.len() == 11 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub fn is_channel_id(s: &str) -> bool {
    s.len() == 24
        && s.starts_with("UC")
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub fn watch_url(id: &str) -> String {
    format!("https://www.youtube.com/watch?v={id}")
}

pub fn thumbnail(id: &str) -> String {
    format!("https://i.ytimg.com/vi/{id}/mqdefault.jpg")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelTab {
    Videos,
    Live,
    Shorts,
}

impl ChannelTab {
    pub fn label(self) -> &'static str {
        match self {
            Self::Videos => "Videos",
            Self::Live => "Live",
            Self::Shorts => "Shorts",
        }
    }

    pub fn url_part(self) -> &'static str {
        match self {
            Self::Videos => "videos",
            Self::Live => "streams",
            Self::Shorts => "shorts",
        }
    }
}

/// Parse `--flat-playlist --dump-json` output (one JSON object per line).
pub fn parse_flat(stdout: &str) -> Vec<Video> {
    stdout
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter_map(|v| {
            let text = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
            let id = text("id").filter(|id| is_video_id(id))?;
            let live_status = text("live_status");
            let is_live = v.get("is_live").and_then(Value::as_bool) == Some(true)
                || live_status.as_deref() == Some("is_live");
            let is_upcoming = live_status.as_deref() == Some("is_upcoming")
                || v.get("is_upcoming").and_then(Value::as_bool) == Some(true);
            let was_live = live_status.as_deref() == Some("was_live")
                || v.get("was_live").and_then(Value::as_bool) == Some(true);
            let url_is_short = ["url", "webpage_url", "original_url"]
                .iter()
                .filter_map(|k| text(k))
                .any(|u| u.contains("/shorts/"));
            Some(Video {
                title: text("title").unwrap_or_else(|| "(untitled)".into()),
                channel: text("channel").or_else(|| text("uploader")).unwrap_or_default(),
                channel_id: text("channel_id").filter(|c| is_channel_id(c)),
                duration: v.get("duration").and_then(Value::as_f64),
                view_count: v.get("view_count").and_then(Value::as_u64),
                published: v
                    .get("timestamp")
                    .and_then(Value::as_i64)
                    .or_else(|| v.get("release_timestamp").and_then(Value::as_i64)),
                thumbnail: thumbnail(&id),
                id,
                is_live,
                is_short: url_is_short,
                is_upcoming,
                was_live,
            })
        })
        .collect()
}

pub struct SearchPage {
    pub videos: Vec<Video>,
    pub continuation: Option<String>,
}

fn parse_duration_text(s: &str) -> Option<f64> {
    let mut total: u64 = 0;
    for part in s.trim().split(':') {
        let v: u64 = part.parse().ok()?;
        total = total.checked_mul(60)?.checked_add(v)?;
    }
    Some(total as f64)
}

fn parse_view_count_text(s: &str) -> Option<u64> {
    let digits: String = s.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    digits.parse().ok()
}

fn parse_relative_published(s: &str, now: i64) -> Option<i64> {
    let s = s.to_ascii_lowercase();
    let mut parts = s.split_whitespace();
    let mut num: Option<i64> = None;
    let mut unit: Option<&str> = None;
    while let Some(tok) = parts.next() {
        if num.is_none() {
            if let Ok(n) = tok.parse::<i64>() {
                num = Some(n);
                unit = parts.next();
                break;
            }
        }
    }
    let (n, u) = (num?, unit?);
    let secs = if u.starts_with("sec") {
        1
    } else if u.starts_with("min") {
        60
    } else if u.starts_with("hour") {
        3600
    } else if u.starts_with("day") {
        86_400
    } else if u.starts_with("week") {
        604_800
    } else if u.starts_with("month") {
        2_592_000
    } else if u.starts_with("year") {
        31_536_000
    } else {
        return None;
    };
    Some(now.saturating_sub(n.saturating_mul(secs)))
}

fn run_text(v: &Value, key: &str) -> Option<String> {
    let node = v.get(key)?;
    if let Some(s) = node.get("simpleText").and_then(Value::as_str) {
        return Some(s.to_string());
    }
    if let Some(runs) = node.get("runs").and_then(Value::as_array) {
        let joined: String = runs
            .iter()
            .filter_map(|r| r.get("text").and_then(Value::as_str))
            .collect();
        if !joined.is_empty() {
            return Some(joined);
        }
    }
    None
}

/// Parse YouTube InnerTube `/youtubei/v1/search` JSON response (initial or continuation).
pub fn parse_innertube_search(body: &str, now: i64) -> Result<SearchPage, String> {
    let root: Value = serde_json::from_str(body).map_err(|e| format!("Invalid search JSON: {e}"))?;
    let sections = root
        .pointer("/contents/twoColumnSearchResultsRenderer/primaryContents/sectionListRenderer/contents")
        .and_then(Value::as_array)
        .or_else(|| {
            root.pointer("/onResponseReceivedCommands/0/appendContinuationItemsAction/continuationItems")
                .and_then(Value::as_array)
        });

    let Some(sections) = sections else {
        return Err("Unexpected search response shape".into());
    };

    let mut videos = Vec::new();
    let mut continuation = None;
    let mut saw_results = false;

    for section in sections {
        if let Some(tok) = section
            .pointer("/continuationItemRenderer/continuationEndpoint/continuationCommand/token")
            .and_then(Value::as_str)
        {
            continuation = Some(tok.to_string());
        }
        let Some(items) = section
            .pointer("/itemSectionRenderer/contents")
            .and_then(Value::as_array)
        else {
            continue;
        };
        for item in items {
            let Some(v) = item.get("videoRenderer") else {
                if item.get("continuationItemRenderer").is_none() {
                    saw_results = true;
                }
                continue;
            };
            saw_results = true;
            let Some(id) = v.get("videoId").and_then(Value::as_str).filter(|id| is_video_id(id)) else {
                continue;
            };
            let title = run_text(v, "title").unwrap_or_else(|| "(untitled)".into());
            let channel = run_text(v, "ownerText")
                .or_else(|| run_text(v, "longBylineText"))
                .unwrap_or_default();
            let channel_id = v
                .pointer("/ownerText/runs/0/navigationEndpoint/browseEndpoint/browseId")
                .or_else(|| v.pointer("/longBylineText/runs/0/navigationEndpoint/browseEndpoint/browseId"))
                .and_then(Value::as_str)
                .filter(|c| is_channel_id(c))
                .map(String::from);
            let duration = run_text(v, "lengthText").and_then(|s| parse_duration_text(&s));
            let view_text = run_text(v, "viewCountText");
            let has_live_badge = v
                .get("badges")
                .and_then(Value::as_array)
                .is_some_and(|badges| {
                    badges.iter().any(|b| {
                        let style = b.pointer("/metadataBadgeRenderer/style").and_then(Value::as_str);
                        let label = b.pointer("/metadataBadgeRenderer/label").and_then(Value::as_str);
                        style == Some("BADGE_STYLE_TYPE_LIVE_NOW")
                            || label.is_some_and(|l| l.eq_ignore_ascii_case("LIVE"))
                    })
                });
            let view_lower = view_text.as_deref().map(|t| t.to_ascii_lowercase());
            let is_live = has_live_badge
                || view_lower
                    .as_deref()
                    .is_some_and(|t| t.contains("watching"));
            let is_upcoming = v.get("upcomingEventData").is_some()
                || view_lower
                    .as_deref()
                    .is_some_and(|t| t.contains("waiting") || t.contains("scheduled"))
                || v.get("badges")
                    .and_then(Value::as_array)
                    .is_some_and(|badges| {
                        badges.iter().any(|b| {
                            let label = b
                                .pointer("/metadataBadgeRenderer/label")
                                .and_then(Value::as_str)
                                .unwrap_or("");
                            label.eq_ignore_ascii_case("UPCOMING")
                                || label.eq_ignore_ascii_case("SCHEDULED")
                        })
                    });
            let is_short = v.get("reelWatchEndpoint").is_some()
                || v.get("navigationEndpoint")
                    .and_then(|n| n.get("reelWatchEndpoint"))
                    .is_some()
                || v.pointer("/navigationEndpoint/commandMetadata/webCommandMetadata/webCommandMetadata/url")
                    .and_then(Value::as_str)
                    .is_some_and(|u| u.contains("/shorts/"));
            let view_count = view_text.and_then(|s| parse_view_count_text(&s));
            let published =
                run_text(v, "publishedTimeText").and_then(|s| parse_relative_published(&s, now));

            videos.push(Video {
                id: id.to_string(),
                title,
                channel,
                channel_id,
                duration,
                view_count,
                published,
                thumbnail: thumbnail(id),
                is_live: is_live && !is_upcoming,
                is_short,
                is_upcoming,
                was_live: false,
            });
        }
    }

    if videos.is_empty() && saw_results {
        return Err("YouTube returned results, but none could be read".into());
    }

    Ok(SearchPage {
        videos,
        continuation,
    })
}

/// Fast direct HTTP search via YouTube's public InnerTube endpoint (~0.4-1.4s, no Python/yt-dlp boot).
pub async fn search_fast(
    http: &reqwest::Client,
    query: &str,
    continuation: Option<&str>,
) -> Result<SearchPage, String> {
    let mut payload = serde_json::json!({
        "context": {
            "client": {
                "clientName": "WEB",
                "clientVersion": "2.20250101.00.00",
                "hl": "en",
                "gl": "US"
            }
        }
    });
    if let Some(tok) = continuation {
        payload["continuation"] = Value::String(tok.to_string());
    } else {
        payload["query"] = Value::String(query.to_string());
    }

    let body_bytes = serde_json::to_vec(&payload).map_err(|e| e.to_string())?;
    let body = http
        .post("https://www.youtube.com/youtubei/v1/search?prettyPrint=false")
        .header("content-type", "application/json")
        .body(body_bytes)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| e.to_string())?
        .text()
        .await
        .map_err(|e| e.to_string())?;

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    parse_innertube_search(&body, now)
}

fn parse_compact_view_count(s: &str) -> Option<u64> {
    let lower = s.to_ascii_lowercase();
    let mult = if lower.contains("billion") || lower.contains('b') {
        1_000_000_000.0
    } else if lower.contains("million") || lower.contains('m') {
        1_000_000.0
    } else if lower.contains("thousand") || lower.contains('k') {
        1_000.0
    } else {
        return parse_view_count_text(s);
    };
    let num_str: String = lower
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.' || *c == ',' || c.is_whitespace())
        .filter(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let val: f64 = num_str.parse().ok()?;
    Some((val * mult).round() as u64)
}

fn parse_compact_relative_published(s: &str, now: i64) -> Option<i64> {
    if let Some(ts) = parse_relative_published(s, now) {
        return Some(ts);
    }
    // Handle compact forms like "10h ago", "3d ago", "2w ago", "1mo ago", "1y ago".
    let tok = s.split_whitespace().next()?.to_ascii_lowercase();
    let split_at = tok.find(|c: char| !c.is_ascii_digit())?;
    let n: i64 = tok[..split_at].parse().ok()?;
    let unit = &tok[split_at..];
    let secs = match unit {
        "s" => 1,
        "m" => 60,
        "h" => 3600,
        "d" => 86_400,
        "w" => 604_800,
        "mo" => 2_592_000,
        "y" => 31_536_000,
        _ => return None,
    };
    Some(now.saturating_sub(n.saturating_mul(secs)))
}

fn parse_lockup_video(lockup: &Value, now: i64) -> Option<Video> {
    let mut is_short = false;
    if let Some(ct) = lockup.get("contentType").and_then(Value::as_str) {
        if ct.contains("SHORT") || ct.contains("REEL") {
            is_short = true;
        } else if ct != "LOCKUP_CONTENT_TYPE_VIDEO" {
            return None;
        }
    }
    let id = lockup
        .get("contentId")
        .and_then(Value::as_str)
        .filter(|id| is_video_id(id))?;
    let meta = lockup.pointer("/metadata/lockupMetadataViewModel")?;
    let title = meta
        .pointer("/title/content")
        .and_then(Value::as_str)
        .unwrap_or("(untitled)")
        .to_string();

    let rows = meta
        .pointer("/metadata/contentMetadataViewModel/metadataRows")
        .and_then(Value::as_array);
    let channel = rows
        .and_then(|r| r.first())
        .and_then(|r| r.pointer("/metadataParts/0/text/content"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();

    let channel_id = meta
        .pointer("/image/decoratedAvatarViewModel/rendererContext/commandContext/onTap/innertubeCommand/browseEndpoint/browseId")
        .and_then(Value::as_str)
        .filter(|c| is_channel_id(c))
        .map(String::from);

    let mut view_count = None;
    let mut published = None;
    let mut is_live = false;
    let mut is_upcoming = false;
    let mut was_live = false;

    if let Some(parts) = rows
        .and_then(|r| r.get(1))
        .and_then(|r| r.get("metadataParts"))
        .and_then(Value::as_array)
    {
        for part in parts {
            let text = part.pointer("/text/content").and_then(Value::as_str).unwrap_or("");
            let a11y = part.get("accessibilityLabel").and_then(Value::as_str).unwrap_or("");
            let combined = if !a11y.is_empty() { a11y } else { text };
            let lower = combined.to_ascii_lowercase();
            if lower.contains("watching") {
                is_live = true;
                view_count = parse_compact_view_count(combined);
            } else if lower.contains("waiting") || lower.contains("scheduled") || lower.contains("premiere") {
                is_upcoming = true;
            } else if lower.contains("ago") {
                if combined.to_ascii_lowercase().contains("streamed") {
                    was_live = true;
                }
                published = parse_compact_relative_published(combined, now);
            } else if lower.contains("view") || (!text.is_empty() && view_count.is_none()) {
                if let Some(vc) = parse_compact_view_count(combined) {
                    view_count = Some(vc);
                }
            }
        }
    }

    let badge = lockup
        .pointer("/contentImage/thumbnailViewModel/overlays/0/thumbnailBottomOverlayViewModel/badges/0/thumbnailBadgeViewModel");
    let badge_text = badge.and_then(|b| b.get("text")).and_then(Value::as_str);
    let badge_style = badge.and_then(|b| b.get("badgeStyle")).and_then(Value::as_str);
    if badge_style.is_some_and(|s| s.contains("LIVE"))
        || badge_text.is_some_and(|t| t.eq_ignore_ascii_case("LIVE"))
    {
        is_live = true;
    }
    if badge_style.is_some_and(|s| s.contains("UPCOMING") || s.contains("SCHEDULED"))
        || badge_text.is_some_and(|t| {
            t.eq_ignore_ascii_case("UPCOMING") || t.eq_ignore_ascii_case("SCHEDULED")
        })
    {
        is_upcoming = true;
    }
    if badge_style.is_some_and(|s| s.contains("SHORTS")) {
        is_short = true;
    }
    let duration = badge_text.and_then(parse_duration_text);

    Some(Video {
        id: id.to_string(),
        title,
        channel,
        channel_id,
        duration,
        view_count,
        published,
        thumbnail: thumbnail(id),
        is_live: is_live && !is_upcoming,
        is_short,
        is_upcoming,
        was_live,
    })
}

fn parse_compact_video(v: &Value, now: i64) -> Option<Video> {
    let id = v.get("videoId").and_then(Value::as_str).filter(|id| is_video_id(id))?;
    let title = run_text(v, "title").unwrap_or_else(|| "(untitled)".into());
    let channel = run_text(v, "longBylineText")
        .or_else(|| run_text(v, "shortBylineText"))
        .unwrap_or_default();
    let channel_id = v
        .pointer("/longBylineText/runs/0/navigationEndpoint/browseEndpoint/browseId")
        .or_else(|| v.pointer("/shortBylineText/runs/0/navigationEndpoint/browseEndpoint/browseId"))
        .and_then(Value::as_str)
        .filter(|c| is_channel_id(c))
        .map(String::from);
    let duration = run_text(v, "lengthText").and_then(|s| parse_duration_text(&s));
    let view_text = run_text(v, "viewCountText");
    let lower_view = view_text.as_deref().map(|s| s.to_ascii_lowercase());
    let is_live = lower_view.as_deref().is_some_and(|t| t.contains("watching"));
    let is_upcoming = v.get("upcomingEventData").is_some()
        || lower_view
            .as_deref()
            .is_some_and(|t| t.contains("waiting") || t.contains("scheduled"));
    let view_count = view_text.and_then(|s| parse_compact_view_count(&s));
    let published = run_text(v, "publishedTimeText").and_then(|s| parse_relative_published(&s, now));
    let is_short = v.pointer("/navigationEndpoint/reelWatchEndpoint").is_some()
        || v.pointer("/navigationEndpoint/commandMetadata/webCommandMetadata/webCommandMetadata/url")
            .and_then(Value::as_str)
            .is_some_and(|u| u.contains("/shorts/"));
    Some(Video {
        id: id.to_string(),
        title,
        channel,
        channel_id,
        duration,
        view_count,
        published,
        thumbnail: thumbnail(id),
        is_live: is_live && !is_upcoming,
        is_short,
        is_upcoming,
        was_live: false,
    })
}

/// Parse YouTube InnerTube `/youtubei/v1/next` JSON response for related/Up Next videos.
pub fn parse_innertube_next(body: &str, now: i64) -> Result<Vec<Video>, String> {
    let root: Value = serde_json::from_str(body).map_err(|e| format!("Invalid next JSON: {e}"))?;
    let Some(results) = root
        .pointer("/contents/twoColumnWatchNextResults/secondaryResults/secondaryResults/results")
        .and_then(Value::as_array)
    else {
        return Err("Unexpected next response shape".into());
    };

    let mut videos = Vec::new();
    for item in results {
        if let Some(lockup) = item.get("lockupViewModel") {
            if let Some(v) = parse_lockup_video(lockup, now) {
                videos.push(v);
            }
        } else if let Some(compact) = item.get("compactVideoRenderer") {
            if let Some(v) = parse_compact_video(compact, now) {
                videos.push(v);
            }
        }
    }
    if videos.is_empty() && !results.is_empty() {
        return Err("YouTube returned results, but none could be read".into());
    }
    Ok(videos)
}

/// Fetch YouTube's "Up Next" / related videos for a given video ID via InnerTube `/next`.
pub async fn fetch_related(http: &reqwest::Client, video_id: &str) -> Result<Vec<Video>, String> {
    if !is_video_id(video_id) {
        return Err("Invalid video ID".into());
    }
    let payload = serde_json::json!({
        "context": {
            "client": {
                "clientName": "WEB",
                "clientVersion": "2.20250101.00.00",
                "hl": "en",
                "gl": "US"
            }
        },
        "videoId": video_id
    });
    let body_bytes = serde_json::to_vec(&payload).map_err(|e| e.to_string())?;
    let body = http
        .post("https://www.youtube.com/youtubei/v1/next?prettyPrint=false")
        .header("content-type", "application/json")
        .body(body_bytes)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| e.to_string())?
        .text()
        .await
        .map_err(|e| e.to_string())?;

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    parse_innertube_next(&body, now)
}

fn next_random(state: &mut u64) -> u64 {
    // Small xorshift64* PRNG so Refresh can vary older seeds without an extra dependency.
    let mut x = *state;
    if x == 0 {
        x = 0x9E37_79B9_7F4A_7C15;
    }
    x ^= x >> 12;
    x ^= x << 25;
    x ^= x >> 27;
    *state = x;
    x.wrapping_mul(0x2545_F491_4F6C_DD1D)
}

fn shuffle<T>(items: &mut [T], seed: u64) {
    let mut state = seed;
    for i in (1..items.len()).rev() {
        let j = (next_random(&mut state) % (i as u64 + 1)) as usize;
        items.swap(i, j);
    }
}

fn video_is_muted(video: &Video, muted: &HashSet<&str>) -> bool {
    video
        .channel_id
        .as_deref()
        .is_some_and(|c| muted.contains(c))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecommendationSeed {
    pub id: String,
    pub title: String,
    pub recent: bool,
}

/// Pick a couple of recent seeds plus a few random older ones so Refresh varies the feed.
pub fn select_seeds(
    history: &[HistoryEntry],
    bookmarks: &[Video],
    muted_channels: &[Subscription],
    random_seed: u64,
) -> Vec<RecommendationSeed> {
    let muted: HashSet<&str> = muted_channels.iter().map(|c| c.channel_id.as_str()).collect();
    let mut seeds = Vec::new();
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut seed_channels: HashSet<String> = HashSet::new();

    // Keep a couple of recent, distinct-channel seeds.
    let mut recent = 0;
    for entry in history {
        if recent >= 2 {
            break;
        }
        let v = &entry.video;
        if v.id.is_empty() || video_is_muted(v, &muted) {
            continue;
        }
        let ch_key = v
            .channel_id
            .as_deref()
            .unwrap_or(&v.channel)
            .to_string();
        if !ch_key.is_empty() && !seed_channels.insert(ch_key) {
            continue;
        }
        if seen_ids.insert(v.id.clone()) {
            seeds.push(RecommendationSeed {
                id: v.id.clone(),
                title: v.title.clone(),
                recent: true,
            });
            recent += 1;
        }
    }

    // Fill the rest randomly from older history and bookmarks (still skipping muted channels).
    let mut pool: Vec<(String, String)> = Vec::new();
    let mut pool_seen: HashSet<String> = HashSet::new();
    for entry in history {
        let v = &entry.video;
        if v.id.is_empty()
            || video_is_muted(v, &muted)
            || seen_ids.contains(&v.id)
            || !pool_seen.insert(v.id.clone())
        {
            continue;
        }
        pool.push((v.id.clone(), v.title.clone()));
    }
    for b in bookmarks {
        if b.id.is_empty()
            || video_is_muted(b, &muted)
            || seen_ids.contains(&b.id)
            || !pool_seen.insert(b.id.clone())
        {
            continue;
        }
        pool.push((b.id.clone(), b.title.clone()));
    }
    shuffle(&mut pool, random_seed);
    for (id, title) in pool {
        if seeds.len() >= 6 {
            break;
        }
        if seen_ids.insert(id.clone()) {
            seeds.push(RecommendationSeed {
                id,
                title,
                recent: false,
            });
        }
    }
    seeds
}

const STOP_WORDS: &[&str] = &[
    "the", "and", "for", "with", "that", "this", "from", "you", "your", "are", "was", "were",
    "have", "has", "had", "not", "but", "all", "can", "how", "why", "what", "when", "where",
    "who", "will", "would", "could", "should", "about", "into", "over", "under", "out", "off",
    "its", "it's", "our", "their", "they", "them", "his", "her", "she", "him", "video", "videos",
    "youtube", "official", "music", "full", "part", "new", "best", "top", "vs", "feat", "ft",
];

fn title_tokens(text: &str) -> HashSet<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .map(|word| word.to_lowercase())
        .filter(|word| word.len() >= 3 && !STOP_WORDS.contains(&word.as_str()))
        .collect()
}

/// Score and rank already-fetched video lists. Pure function for testability.
pub fn rank_recommendations(
    sources: &[(f64, Vec<Video>)],
    history: &[HistoryEntry],
    bookmarks: &[Video],
    subscriptions: &[Subscription],
    dismissed_videos: &[DismissedVideo],
    muted_channels: &[Subscription],
    now: i64,
) -> Vec<Video> {
    let watched: HashSet<&str> = history.iter().map(|h| h.video.id.as_str()).collect();
    let dismissed: HashSet<&str> = dismissed_videos.iter().map(|v| v.id.as_str()).collect();
    let muted: HashSet<&str> = muted_channels.iter().map(|c| c.channel_id.as_str()).collect();

    // Compute channel affinity from history (recency-decayed), bookmarks, and subscriptions.
    let mut channel_affinity: HashMap<String, f64> = HashMap::new();
    for entry in history {
        let age_days = ((now - entry.watched_at).max(0) as f64) / 86_400.0;
        let weight = 1.0 / (1.0 + age_days / 7.0);
        if let Some(cid) = &entry.video.channel_id {
            *channel_affinity.entry(cid.clone()).or_default() += weight;
        }
        if !entry.video.channel.is_empty() {
            *channel_affinity.entry(entry.video.channel.clone()).or_default() += weight * 0.5;
        }
    }
    for b in bookmarks {
        if let Some(cid) = &b.channel_id {
            *channel_affinity.entry(cid.clone()).or_default() += 1.5;
        }
    }
    for s in subscriptions {
        *channel_affinity.entry(s.channel_id.clone()).or_default() += 0.8;
    }

    // Topic tokens from recent watched videos help surface related content rather than generic hits.
    let mut interest_tokens: HashSet<String> = HashSet::new();
    for entry in history.iter().take(20) {
        interest_tokens.extend(title_tokens(&entry.video.title));
    }
    if interest_tokens.is_empty() {
        for b in bookmarks.iter().take(10) {
            interest_tokens.extend(title_tokens(&b.title));
        }
    }

    struct Scored {
        video: Video,
        score: f64,
        hits: usize,
        strong_support: bool,
    }
    let mut by_id: HashMap<String, Scored> = HashMap::new();

    for (source_weight, videos) in sources {
        let source_weight = source_weight.max(0.0);
        for (rank, v) in videos.iter().enumerate() {
            if watched.contains(v.id.as_str()) || dismissed.contains(v.id.as_str()) {
                continue;
            }
            if video_is_muted(v, &muted) {
                continue;
            }
            let rank_weight = 1.0 / (1.0 + rank as f64 * 0.12);
            let entry = by_id.entry(v.id.clone()).or_insert_with(|| Scored {
                video: v.clone(),
                score: 0.0,
                hits: 0,
                strong_support: false,
            });
            entry.score += source_weight * rank_weight;
            entry.hits += 1;
            if source_weight >= 0.55 {
                entry.strong_support = true;
            }
        }
    }

    let mut scored: Vec<Scored> = by_id
        .into_values()
        .map(|mut s| {
            // Consensus boost when multiple sources recommend the same video.
            if s.hits > 1 {
                s.score += 0.5 * (s.hits - 1).min(4) as f64;
            }
            // Topic overlap with recent watches.
            let candidate_tokens = title_tokens(&s.video.title);
            let overlap = candidate_tokens.intersection(&interest_tokens).count();
            s.score += 0.28 * overlap.min(3) as f64;
            // Channel affinity boost, capped so familiar channels cannot crowd out discovery.
            let aff = s
                .video
                .channel_id
                .as_ref()
                .and_then(|c| channel_affinity.get(c))
                .or_else(|| channel_affinity.get(&s.video.channel))
                .copied()
                .unwrap_or(0.0);
            s.score += (aff * 0.35).min(0.5);
            // Freshness boost.
            if let Some(pub_ts) = s.video.published {
                let age_days = (now - pub_ts).max(0) as f64 / 86_400.0;
                if age_days < 7.0 {
                    s.score += 0.35;
                } else if age_days < 30.0 {
                    s.score += 0.15;
                }
            }
            // Videos supported only by random older seeds are lighter discovery candidates.
            if !s.strong_support {
                s.score *= 0.55;
            }
            s
        })
        .collect();

    scored.sort_by(|a, b| b.score.total_cmp(&a.score));

    // Diversity cap: keep at most 3 videos per channel in the primary pass.
    let mut per_channel: HashMap<String, usize> = HashMap::new();
    let mut primary = Vec::new();
    let mut overflow = Vec::new();
    for s in scored {
        let key = s
            .video
            .channel_id
            .clone()
            .unwrap_or_else(|| s.video.channel.clone());
        let count = per_channel.entry(key).or_insert(0);
        if *count < 3 {
            *count += 1;
            primary.push(s.video);
        } else {
            overflow.push(s.video);
        }
    }
    primary.extend(overflow);
    primary.truncate(72);
    primary
}

enum FetchJob {
    Related(String),
    Search(String),
}

/// Build personalized home recommendations from local watch history, bookmarks, and subscriptions
/// by querying YouTube's related graph plus search results from recent watches, then ranking locally.
pub async fn build_recommendations(
    http: &reqwest::Client,
    history: &[HistoryEntry],
    bookmarks: &[Video],
    subscriptions: &[Subscription],
    dismissed_videos: &[DismissedVideo],
    muted_channels: &[Subscription],
) -> Result<Vec<Video>, String> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let random_seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or_else(|_| now as u64)
        ^ (std::process::id() as u64);

    let seeds = select_seeds(history, bookmarks, muted_channels, random_seed);
    if seeds.is_empty() {
        return Ok(Vec::new());
    }

    let mut jobs: Vec<(f64, FetchJob)> = Vec::new();
    for (idx, seed) in seeds.iter().enumerate() {
        let weight = if seed.recent {
            1.0 / (1.0 + idx as f64 * 0.10)
        } else {
            0.32 / (1.0 + idx.saturating_sub(2) as f64 * 0.12)
        };
        jobs.push((weight, FetchJob::Related(seed.id.clone())));
    }

    // Search YouTube for a couple of recent watched titles to broaden topic-relevant candidates.
    let muted: HashSet<&str> = muted_channels.iter().map(|c| c.channel_id.as_str()).collect();
    let mut queries: HashSet<String> = HashSet::new();
    for entry in history.iter().filter(|e| !video_is_muted(&e.video, &muted)) {
        if queries.len() >= 2 {
            break;
        }
        let query = entry.video.title.trim();
        if query.len() < 3 || title_tokens(query).is_empty() || !queries.insert(query.to_string()) {
            continue;
        }
        let idx = queries.len().saturating_sub(1);
        jobs.push((
            0.50 / (1.0 + idx as f64 * 0.15),
            FetchJob::Search(query.to_string()),
        ));
    }

    let results: Vec<(f64, Result<Vec<Video>, String>)> = stream::iter(jobs)
        .map(|(weight, job)| async move {
            let res = match job {
                FetchJob::Related(id) => fetch_related(http, &id).await,
                FetchJob::Search(query) => {
                    search_fast(http, &query, None).await.map(|page| page.videos)
                }
            };
            (weight, res)
        })
        .buffer_unordered(4)
        .collect()
        .await;

    let mut last_err: Option<String> = None;
    let mut any_ok = false;
    let mut ok_sources = Vec::new();
    for (weight, res) in results {
        match res {
            Ok(videos) => {
                any_ok = true;
                ok_sources.push((weight, videos));
            }
            Err(e) => last_err = Some(e),
        }
    }

    if !any_ok {
        return Err(last_err.unwrap_or_else(|| "Could not fetch recommendations".into()));
    }

    let ranked = rank_recommendations(
        &ok_sources,
        history,
        bookmarks,
        subscriptions,
        dismissed_videos,
        muted_channels,
        now,
    );
    if ranked.is_empty() {
        if let Some(err) = last_err {
            return Err(err);
        }
    }
    Ok(ranked)
}

pub async fn search_n(ytdlp: &PathBuf, query: &str, limit: usize) -> Result<Vec<Video>, String> {
    let target = format!("ytsearch{limit}:{query}");
    let out = tools::run(
        ytdlp,
        &["--flat-playlist", "--dump-json", "--no-warnings", "--", &target],
        60,
    )
    .await?;
    let videos = parse_flat(&out.stdout);
    if videos.is_empty() && !out.success {
        return Err(out.error_line());
    }
    Ok(videos)
}

pub enum ChannelInput {
    Id(String),
    Url(String),
}

/// Accept a channel ID, @handle, or YouTube URL. Other hosts are refused.
pub fn parse_channel_input(input: &str) -> Result<ChannelInput, String> {
    let input = input.trim();
    if is_channel_id(input) {
        return Ok(ChannelInput::Id(input.into()));
    }
    let full = if input.starts_with('@') {
        format!("https://www.youtube.com/{input}")
    } else if input.contains("://") {
        input.to_string()
    } else {
        format!("https://{input}")
    };
    let url = url::Url::parse(&full).map_err(|_| "Not a valid channel URL or ID".to_string())?;
    let host = url.host_str().unwrap_or("");
    let youtube = ["youtube.com", "www.youtube.com", "m.youtube.com", "youtu.be"];
    if !matches!(url.scheme(), "http" | "https") || !youtube.contains(&host) {
        return Err("Paste a youtube.com channel URL, @handle or UC… channel ID".into());
    }
    let mut parts = url.path().split('/').filter(|p| !p.is_empty());
    if parts.next() == Some("channel") {
        if let Some(id) = parts.next().filter(|id| is_channel_id(id)) {
            return Ok(ChannelInput::Id(id.into()));
        }
    }
    Ok(ChannelInput::Url(url.into()))
}

pub fn parse_channel_json(stdout: &str) -> Result<Subscription, String> {
    let v: Value = serde_json::from_str(stdout).map_err(|e| format!("Bad yt-dlp output: {e}"))?;
    let entry = v.get("entries").and_then(Value::as_array).and_then(|e| e.first());
    let channel_id = v["channel_id"]
        .as_str()
        .or_else(|| entry.and_then(|e| e["channel_id"].as_str()))
        .filter(|c| is_channel_id(c))
        .ok_or("No channel found at that URL")?;
    let title = v["channel"]
        .as_str()
        .or_else(|| v["uploader"].as_str())
        .or_else(|| entry.and_then(|e| e["channel"].as_str().or_else(|| e["uploader"].as_str())))
        .unwrap_or(channel_id);
    Ok(Subscription { channel_id: channel_id.into(), title: title.into() })
}

pub async fn resolve_channel(ytdlp: &PathBuf, url: &str) -> Result<Subscription, String> {
    let out = tools::run(
        ytdlp,
        &["--flat-playlist", "--playlist-end", "1", "-J", "--no-warnings", "--", url],
        60,
    )
    .await?;
    if !out.success {
        return Err(out.error_line());
    }
    parse_channel_json(&out.stdout)
}

/// Returns the channel title and its videos.
pub fn parse_rss(xml: &str) -> Result<(String, Vec<Video>), String> {
    let doc = roxmltree::Document::parse(xml).map_err(|e| format!("Invalid feed: {e}"))?;
    let root = doc.root_element();
    if root.tag_name().name() != "feed" {
        return Err("Response was not a feed".into());
    }
    fn text<'a>(node: roxmltree::Node<'a, '_>, name: &str) -> Option<&'a str> {
        node.children()
            .find(|c| c.is_element() && c.tag_name().name() == name)
            .and_then(|c| c.text())
    }
    let title = text(root, "title").unwrap_or_default().to_string();
    let videos = root
        .children()
        .filter(|n| n.tag_name().name() == "entry")
        .filter_map(|e| {
            let id = text(e, "videoId").filter(|id| is_video_id(id))?.to_string();
            let channel = e
                .children()
                .find(|c| c.tag_name().name() == "author")
                .and_then(|a| text(a, "name"))
                .unwrap_or(&title)
                .to_string();
            Some(Video {
                title: text(e, "title").unwrap_or("(untitled)").to_string(),
                channel,
                channel_id: text(e, "channelId").filter(|c| is_channel_id(c)).map(String::from),
                duration: None,
                view_count: e
                    .descendants()
                    .find(|d| d.tag_name().name() == "statistics")
                    .and_then(|s| s.attribute("views"))
                    .and_then(|v| v.parse().ok()),
                published: text(e, "published")
                    .and_then(|d| chrono::DateTime::parse_from_rfc3339(d).ok())
                    .map(|d| d.timestamp()),
                thumbnail: thumbnail(&id),
                id,
                is_live: false,
                is_short: false,
                is_upcoming: false,
                was_live: false,
            })
        })
        .collect();
    Ok((title, videos))
}

pub async fn fetch_rss(http: &reqwest::Client, channel_id: &str) -> Result<(String, Vec<Video>), String> {
    if !is_channel_id(channel_id) {
        return Err(format!("Invalid channel ID: {channel_id}"));
    }
    let url = format!("https://www.youtube.com/feeds/videos.xml?channel_id={channel_id}");
    let body = http
        .get(url)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| e.to_string())?
        .text()
        .await
        .map_err(|e| e.to_string())?;
    parse_rss(&body)
}

/// Used when RSS is down or when loading more than RSS's 15 latest videos.
async fn fetch_with_ytdlp_tab(
    ytdlp: &PathBuf,
    sub: &Subscription,
    tab: ChannelTab,
    limit: usize,
) -> Result<Vec<Video>, String> {
    let url = format!(
        "https://www.youtube.com/channel/{}/{}",
        sub.channel_id,
        tab.url_part()
    );
    let lim = limit.to_string();
    let out = tools::run(
        ytdlp,
        &[
            "--flat-playlist",
            "--dump-json",
            "--no-warnings",
            "--playlist-end",
            &lim,
            "--extractor-args",
            "youtubetab:approximate_date",
            "--",
            &url,
        ],
        60,
    )
    .await?;
    let mut videos = parse_flat(&out.stdout);
    if videos.is_empty() && !out.success {
        return Err(out.error_line());
    }
    if videos.is_empty() && out.success {
        // Some versions write warnings on stderr and still return no entries when empty.
        return Ok(Vec::new());
    }
    for v in &mut videos {
        if v.channel.is_empty() {
            v.channel = sub.title.clone();
        }
        v.channel_id = Some(sub.channel_id.clone());
        if tab == ChannelTab::Shorts {
            v.is_short = true;
            v.is_live = false;
            v.is_upcoming = false;
            v.was_live = false;
        }
    }
    if tab == ChannelTab::Videos {
        // The Videos tab should not mix Shorts into regular uploads.
        videos.retain(|v| !v.is_short);
    }
    Ok(videos)
}

async fn fetch_with_ytdlp(ytdlp: &PathBuf, sub: &Subscription) -> Result<Vec<Video>, String> {
    fetch_with_ytdlp_tab(ytdlp, sub, ChannelTab::Videos, 15)
        .await
        .map(|mut vids| {
            vids.retain(|v| !v.is_short);
            vids.truncate(15);
            vids
        })
}

/// Fetch one channel tab (Videos, Live or Shorts).
pub async fn fetch_channel_tab(
    http: &reqwest::Client,
    ytdlp: Option<PathBuf>,
    channel_id: &str,
    title: &str,
    tab: ChannelTab,
    limit: usize,
) -> Result<(String, Vec<Video>), String> {
    if !is_channel_id(channel_id) {
        return Err(format!("Invalid channel ID: {channel_id}"));
    }
    let sub = Subscription {
        channel_id: channel_id.to_string(),
        title: title.to_string(),
    };
    let mut ytdlp_err = None;
    if let Some(bin) = ytdlp {
        match fetch_with_ytdlp_tab(&bin, &sub, tab, limit).await {
            Ok(videos) => {
                let resolved_title = if !title.is_empty() {
                    title.to_string()
                } else {
                    videos
                        .first()
                        .map(|v| v.channel.clone())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| channel_id.to_string())
                };
                return Ok((resolved_title, videos));
            }
            Err(e) => ytdlp_err = Some(e),
        }
    }
    if tab == ChannelTab::Videos {
        return fetch_rss(http, channel_id).await;
    }
    Err(ytdlp_err.unwrap_or_else(|| {
        format!(
            "yt-dlp is needed to load the channel's {} tab",
            tab.label()
        )
    }))
}



/// Fetch seek-bar snapshot storyboards from the YouTube watch page.
pub async fn fetch_storyboard(http: &reqwest::Client, video_id: &str) -> Option<Storyboard> {
    if !is_video_id(video_id) {
        return None;
    }
    let resp = http
        .get(watch_url(video_id))
        .header(
            "User-Agent",
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36",
        )
        .header("Accept-Language", "en-US,en;q=0.8")
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let html = resp.text().await.ok()?;
    seek_preview::parse_youtube_storyboard_from_html(&html)
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Feed {
    pub videos: Vec<Video>,
    pub errors: Vec<String>,
    pub fallback_count: usize,
}

pub async fn feed(http: &reqwest::Client, ytdlp: Option<PathBuf>, subs: Vec<Subscription>) -> Feed {
    // Phase 1: run all fast RSS requests first so slow yt-dlp fallbacks cannot block healthy channels.
    let rss_results: Vec<_> = stream::iter(subs)
        .map(|sub| async move {
            let res = fetch_rss(http, &sub.channel_id).await;
            (sub, res)
        })
        .buffer_unordered(6)
        .collect()
        .await;

    let mut feed = Feed::default();
    let mut failed = Vec::new();
    for (sub, result) in rss_results {
        match result {
            Ok((_, videos)) => feed.videos.extend(videos),
            Err(err) => failed.push((sub, err)),
        }
    }

    // Phase 2: fall back to yt-dlp for RSS failures, at most two processes at once to limit RAM.
    if let Some(bin) = ytdlp {
        let bin = &bin;
        let fallback_results: Vec<_> = stream::iter(failed)
            .map(|(sub, _)| async move {
                fetch_with_ytdlp(bin, &sub)
                    .await
                    .map_err(|e| format!("{}: {e}", sub.title))
            })
            .buffer_unordered(2)
            .collect()
            .await;

        for result in fallback_results {
            match result {
                Ok(videos) => {
                    feed.videos.extend(videos);
                    feed.fallback_count += 1;
                }
                Err(e) => feed.errors.push(e),
            }
        }
    } else {
        for (sub, rss_error) in failed {
            feed.errors.push(format!("{}: {rss_error}", sub.title));
        }
    }

    sort_newest_first(&mut feed.videos);
    feed.videos.truncate(FEED_LIMIT);
    feed
}

pub fn sort_newest_first(videos: &mut [Video]) {
    videos.sort_by_key(|v| std::cmp::Reverse(v.published.unwrap_or(0)));
}

#[cfg(test)]
mod tests {
    use super::*;

    const RSS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns:yt="http://www.youtube.com/xml/schemas/2015" xmlns:media="http://search.yahoo.com/mrss/" xmlns="http://www.w3.org/2005/Atom">
 <title>Chan</title>
 <entry>
  <yt:videoId>dQw4w9WgXcQ</yt:videoId>
  <yt:channelId>UCuAXFkgsw1L7xaCfnd5JJOw</yt:channelId>
  <title>A &amp; B</title>
  <author><name>Chan</name></author>
  <published>2026-01-02T03:04:05+00:00</published>
  <media:group><media:community><media:statistics views="42"/></media:community></media:group>
 </entry>
</feed>"#;

    #[test]
    fn parses_rss() {
        let (title, v) = parse_rss(RSS).unwrap();
        assert_eq!(title, "Chan");
        assert_eq!(v[0].title, "A & B");
        assert_eq!(v[0].view_count, Some(42));
        assert_eq!(v[0].published, Some(1767323045));
        assert!(parse_rss("<html></html>").is_err());
    }

    #[test]
    fn parses_flat_lines_and_skips_non_videos() {
        let out = "noise\n{\"id\":\"dQw4w9WgXcQ\",\"title\":\"T\",\"uploader\":\"U\",\"duration\":61.0}\n{\"id\":\"UCuAXFkgsw1L7xaCfnd5JJOw\"}";
        let v = parse_flat(out);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].channel, "U");
    }

    #[test]
    fn channel_inputs() {
        let id = "UCuAXFkgsw1L7xaCfnd5JJOw";
        for s in [id.to_string(), format!("https://youtube.com/channel/{id}/videos")] {
            assert!(matches!(parse_channel_input(&s), Ok(ChannelInput::Id(_))));
        }
        assert!(matches!(parse_channel_input("@handle"), Ok(ChannelInput::Url(_))));
        assert!(parse_channel_input("https://youtube.com.evil.test/@x").is_err());
        assert!(parse_channel_input("--exec=rm").is_err());
    }

    #[test]
    fn channel_json_falls_back_to_first_entry() {
        let json = r#"{"entries":[{"channel_id":"UCuAXFkgsw1L7xaCfnd5JJOw","uploader":"Chan"}]}"#;
        let sub = parse_channel_json(json).unwrap();
        assert_eq!(sub.channel_id, "UCuAXFkgsw1L7xaCfnd5JJOw");
        assert_eq!(sub.title, "Chan");
    }

    #[test]
    fn parses_innertube_search_json() {
        let json = r#"{
          "contents":{"twoColumnSearchResultsRenderer":{"primaryContents":{"sectionListRenderer":{"contents":[
            {"itemSectionRenderer":{"contents":[
              {"videoRenderer":{
                "videoId":"dQw4w9WgXcQ",
                "title":{"runs":[{"text":"Test Video"}]},
                "ownerText":{"runs":[{"text":"Test Chan","navigationEndpoint":{"browseEndpoint":{"browseId":"UCuAXFkgsw1L7xaCfnd5JJOw"}}}]},
                "lengthText":{"simpleText":"12:34"},
                "viewCountText":{"simpleText":"12,345 views"},
                "publishedTimeText":{"simpleText":"3 days ago"}
              }}
            ]}},
            {"continuationItemRenderer":{"continuationEndpoint":{"continuationCommand":{"token":"abc123"}}}}
          ]}}}}
        }"#;
        let page = parse_innertube_search(json, 1_000_000).unwrap();
        assert_eq!(page.videos.len(), 1);
        let v = &page.videos[0];
        assert_eq!(v.id, "dQw4w9WgXcQ");
        assert_eq!(v.channel, "Test Chan");
        assert_eq!(v.channel_id.as_deref(), Some("UCuAXFkgsw1L7xaCfnd5JJOw"));
        assert_eq!(v.duration, Some(754.0));
        assert_eq!(v.view_count, Some(12_345));
        assert_eq!(v.published, Some(1_000_000 - 3 * 86_400));
        assert_eq!(page.continuation.as_deref(), Some("abc123"));
    }

    #[test]
    fn detects_live_stream_in_innertube_and_flat() {
        let json = r#"{
          "contents":{"twoColumnSearchResultsRenderer":{"primaryContents":{"sectionListRenderer":{"contents":[
            {"itemSectionRenderer":{"contents":[
              {"videoRenderer":{
                "videoId":"rFZHOHl-L8A",
                "title":{"runs":[{"text":"lofi live"}]},
                "ownerText":{"runs":[{"text":"Lofi Girl"}]},
                "viewCountText":{"runs":[{"text":"5,806"},{"text":" watching"}]},
                "badges":[{"metadataBadgeRenderer":{"style":"BADGE_STYLE_TYPE_LIVE_NOW","label":"LIVE"}}]
              }}
            ]}}
          ]}}}}
        }"#;
        let page = parse_innertube_search(json, 1_000_000).unwrap();
        assert!(page.videos[0].is_live);
        assert_eq!(page.videos[0].view_count, Some(5_806));

        let flat = r#"{"id":"rFZHOHl-L8A","title":"Live","live_status":"is_live"}"#;
        assert!(parse_flat(flat)[0].is_live);
    }

    #[test]
    fn classifies_streams_and_shorts() {
        let flat = concat!(
            r#"{"id":"aaaaaaaaaaa","title":"Live","live_status":"is_live"}"#,
            "\n",
            r#"{"id":"bbbbbbbbbbb","title":"Soon","live_status":"is_upcoming"}"#,
            "\n",
            r#"{"id":"ccccccccccc","title":"Past","live_status":"was_live","duration":3600}"#,
            "\n",
            r#"{"id":"ddddddddddd","title":"Short","url":"https://www.youtube.com/shorts/ddddddddddd"}"#
        );
        let v = parse_flat(flat);
        assert_eq!(v.len(), 4);
        assert!(v[0].is_live && !v[0].is_upcoming);
        assert!(v[1].is_upcoming && !v[1].is_live);
        assert!(v[2].was_live && !v[2].is_live);
        assert!(v[3].is_short);

        let upcoming_json = r#"{
          "contents":{"twoColumnSearchResultsRenderer":{"primaryContents":{"sectionListRenderer":{"contents":[
            {"itemSectionRenderer":{"contents":[
              {"videoRenderer":{
                "videoId":"rFZHOHl-L8A",
                "title":{"runs":[{"text":"Premiere soon"}]},
                "viewCountText":{"simpleText":"Waiting for premiere"},
                "upcomingEventData":{"startTime":"1800000000"}
              }}
            ]}}
          ]}}}}
        }"#;
        let page = parse_innertube_search(upcoming_json, 1_000_000).unwrap();
        assert!(page.videos[0].is_upcoming);
        assert!(!page.videos[0].is_live);
    }

    #[test]
    #[ignore = "requires network access and bundled yt-dlp"]
    fn live_youtube_channel_tabs() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .unwrap();
        let bin = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../Xlite-Player/tools/yt-dlp.exe");
        if !bin.is_file() {
            return;
        }
        let cid = "UCBJycsmduvYEL83R_U4JriQ";
        let (_, shorts) = rt
            .block_on(fetch_channel_tab(
                &http,
                Some(bin.clone()),
                cid,
                "Marques Brownlee",
                ChannelTab::Shorts,
                3,
            ))
            .unwrap();
        assert!(!shorts.is_empty());
        assert!(shorts.iter().all(|v| v.is_short));
        let (_, live) = rt
            .block_on(fetch_channel_tab(
                &http,
                Some(bin.clone()),
                cid,
                "Marques Brownlee",
                ChannelTab::Live,
                3,
            ))
            .unwrap();
        assert!(!live.is_empty());
        assert!(live.iter().all(|v| v.was_live || v.is_live || v.is_upcoming));
        let (_, videos) = rt
            .block_on(fetch_channel_tab(
                &http,
                Some(bin),
                cid,
                "Marques Brownlee",
                ChannelTab::Videos,
                3,
            ))
            .unwrap();
        assert!(!videos.is_empty());
        assert!(videos.iter().all(|v| !v.is_short));
    }

    #[test]
    #[ignore = "requires network access"]
    fn live_youtube_storyboard_spec() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .unwrap();
        let sb = rt.block_on(fetch_storyboard(&http, "UuPoIBXOttw"));
        let sb = sb.expect("expected storyboard spec from watch page");
        assert!(!sb.sheet_urls.is_empty());
        assert!(sb.interval_ms > 0);
    }

    #[test]
    fn parses_innertube_next_lockup_json() {
        let json = r#"{
          "contents":{"twoColumnWatchNextResults":{"secondaryResults":{"secondaryResults":{"results":[
            {"lockupViewModel":{
              "contentId":"o303KKBQHQ8",
              "contentType":"LOCKUP_CONTENT_TYPE_VIDEO",
              "contentImage":{"thumbnailViewModel":{"overlays":[{"thumbnailBottomOverlayViewModel":{"badges":[{"thumbnailBadgeViewModel":{"text":"22:07","badgeStyle":"THUMBNAIL_OVERLAY_BADGE_STYLE_DEFAULT"}}]}}]}},
              "metadata":{"lockupMetadataViewModel":{
                "title":{"content":"What If You Were Born as a Pawn?"},
                "image":{"decoratedAvatarViewModel":{"rendererContext":{"commandContext":{"onTap":{"innertubeCommand":{"browseEndpoint":{"browseId":"UCG4Du2Vw0Tj-T8_Pt90qJwg"}}}}}}},
                "metadata":{"contentMetadataViewModel":{"metadataRows":[
                  {"metadataParts":[{"text":{"content":"Hypo Room"}}]},
                  {"metadataParts":[
                    {"text":{"content":"1.5M"},"accessibilityLabel":"1.5 million views"},
                    {"text":{"content":"10h ago"},"accessibilityLabel":"10 hours ago"}
                  ]}
                ]}}
              }}
            }}
          ]}}}}
        }"#;
        let videos = parse_innertube_next(json, 1_000_000).unwrap();
        assert_eq!(videos.len(), 1);
        let v = &videos[0];
        assert_eq!(v.id, "o303KKBQHQ8");
        assert_eq!(v.title, "What If You Were Born as a Pawn?");
        assert_eq!(v.channel, "Hypo Room");
        assert_eq!(v.channel_id.as_deref(), Some("UCG4Du2Vw0Tj-T8_Pt90qJwg"));
        assert_eq!(v.duration, Some(1327.0));
        assert_eq!(v.view_count, Some(1_500_000));
        assert_eq!(v.published, Some(1_000_000 - 10 * 3600));
    }

    #[test]
    fn reports_unreadable_related_results() {
        let json = r#"{
          "contents":{"twoColumnWatchNextResults":{"secondaryResults":{"secondaryResults":{"results":[
            {"unexpectedRenderer":{"foo":"bar"}}
          ]}}}}
        }"#;
        let err = parse_innertube_next(json, 1_000_000).unwrap_err();
        assert!(err.contains("none could be read"));
    }

    fn test_video(id: &str, channel_id: &str) -> Video {
        Video {
            id: id.into(),
            title: id.into(),
            channel: channel_id.into(),
            channel_id: Some(channel_id.into()),
            thumbnail: String::new(),
            ..Default::default()
        }
    }

    #[test]
    fn ranking_filters_and_caps_channel_boost() {
        let now = 1_000_000;
        let watched_channel = "UCwatchedchannel0000000";
        let fresh_channel = "UCfreshchannel000000000";
        let watched = test_video("history0000", "UCotherchannel000000000");
        let dismissed = test_video("dismissvid1", "UCotherchannel000000000");
        let muted = test_video("mutedvid001", "UCmutedchannel000000000");
        let familiar = test_video("familiarv01", watched_channel);
        let discovery = test_video("discovery01", fresh_channel);

        let history: Vec<HistoryEntry> = (0..12)
            .map(|i| HistoryEntry {
                video: test_video(&format!("history{i:04}"), watched_channel),
                watched_at: now - i,
            })
            .collect();
        let dismissed_videos = vec![DismissedVideo {
            id: dismissed.id.clone(),
            title: dismissed.title.clone(),
        }];
        let muted_channels = vec![Subscription {
            channel_id: "UCmutedchannel000000000".into(),
            title: "Muted".into(),
        }];

        // Rank 0 (base 1.0) should beat a familiar-channel video at rank 11
        // (base ~0.43 + capped 0.5 boost = ~0.93). With a 2.0 boost it would win.
        let mut videos = vec![discovery.clone()];
        for i in 0..10 {
            videos.push(test_video(&format!("filler{i:05}"), &format!("UCfillerchannel{i:08}")));
        }
        videos.push(familiar.clone());
        videos.push(watched.clone());
        videos.push(dismissed.clone());
        videos.push(muted.clone());

        let ranked = rank_recommendations(
            &[(1.0, videos)],
            &history,
            &[],
            &[],
            &dismissed_videos,
            &muted_channels,
            now,
        );
        let ids: Vec<&str> = ranked.iter().map(|v| v.id.as_str()).collect();
        assert!(ids.contains(&discovery.id.as_str()));
        assert!(ids.contains(&familiar.id.as_str()));
        assert!(!ids.contains(&watched.id.as_str()));
        assert!(!ids.contains(&dismissed.id.as_str()));
        assert!(!ids.contains(&muted.id.as_str()));
        assert!(
            ids.iter().position(|id| *id == discovery.id) < ids.iter().position(|id| *id == familiar.id)
        );
    }

    #[test]
    fn seeds_skip_muted_and_vary_older_picks() {
        let history: Vec<HistoryEntry> = ["m1", "a1", "b1", "c1", "d1", "e1", "f1", "g1", "h1"]
            .iter()
            .enumerate()
            .map(|(i, id)| {
                let channel_id = if *id == "m1" {
                    "UCmutedchannel000000000".to_string()
                } else {
                    format!("UCchannel{i:016}")
                };
                HistoryEntry {
                    video: Video {
                        id: (*id).into(),
                        channel: format!("Chan {i}"),
                        channel_id: Some(channel_id),
                        ..Default::default()
                    },
                    watched_at: 100 - i as i64,
                }
            })
            .collect();
        let muted = vec![Subscription {
            channel_id: "UCmutedchannel000000000".into(),
            title: "Muted".into(),
        }];
        let seeds = select_seeds(&history, &[], &muted, 7);
        let ids: Vec<&str> = seeds.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(&ids[..2], &["a1", "b1"]);
        assert!(seeds[0].recent && seeds[1].recent);
        assert!(seeds[2..].iter().all(|s| !s.recent));
        assert!(!ids.contains(&"m1"));
        assert_eq!(seeds.len(), 6);

        let mut variants = HashSet::new();
        for seed in 1..30 {
            let ids: Vec<String> = select_seeds(&history, &[], &muted, seed)
                .into_iter()
                .map(|s| s.id)
                .collect();
            variants.insert(ids);
        }
        assert!(variants.len() > 1);
    }

    #[test]
    fn ranking_prefers_topic_matches_from_recent_watches() {
        let now = 1_000_000;
        let history = vec![HistoryEntry {
            video: Video {
                id: "watched0001".into(),
                title: "Rust async programming tutorial".into(),
                channel: "Rust Channel".into(),
                channel_id: Some("UCrustchannel000000000".into()),
                ..Default::default()
            },
            watched_at: now - 60,
        }];
        let mut unrelated = test_video("unrelated01", "UCcooking0000000000000");
        unrelated.title = "Cooking pasta recipe".into();
        let mut related = test_video("related0001", "UCotherrust00000000000");
        related.title = "Async Rust programming advanced".into();

        // Related is shown after unrelated, but topic overlap should rank it first.
        let ranked = rank_recommendations(
            &[(1.0, vec![unrelated.clone(), related.clone()])],
            &history,
            &[],
            &[],
            &[],
            &[],
            now,
        );
        let ids: Vec<&str> = ranked.iter().map(|v| v.id.as_str()).collect();
        assert_eq!(&ids[..2], &[related.id.as_str(), unrelated.id.as_str()]);
    }

    #[test]
    fn ranking_downweights_random_old_seed_only_results() {
        let now = 1_000_000;
        let history = vec![HistoryEntry {
            video: Video {
                id: "watched0001".into(),
                title: "Space documentary".into(),
                ..Default::default()
            },
            watched_at: now - 60,
        }];
        let mut recent_pick = test_video("recentpick1", "UCrecent0000000000000");
        recent_pick.title = "Space documentary".into();
        let mut old_pick = test_video("oldpick0001", "UCOldchannel0000000000");
        old_pick.title = "Random unrelated clip".into();

        // Recent source weight 0.8; random older source weight 0.3 with old_pick ranked first.
        let ranked = rank_recommendations(
            &[(0.8, vec![recent_pick.clone()]), (0.3, vec![old_pick.clone()])],
            &history,
            &[],
            &[],
            &[],
            &[],
            now,
        );
        assert_eq!(ranked[0].id, recent_pick.id);
    }
}

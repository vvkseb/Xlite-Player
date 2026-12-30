//! Kick endpoints and parsing. All unofficial Kick HTTP endpoints live here.
//!
//! Kick's API is unofficial and may block requests or change at any time.
//! Fresh playback URLs are fetched on every play and never stored or logged.

use reqwest::Url;
use serde_json::Value;

const API_BASE: &str = "https://kick.com";
const LIVE_PATH: &str = "https://kick.com/stream/livestreams/en";
const USER_AGENT: &str = "Mozilla/5.0 (compatible; xlite-player/0.1)";

#[derive(Clone, Debug, Default)]
pub struct KickChannel {
    pub id: String,
    pub slug: String,
    pub display_name: String,
    pub title: String,
    pub category: String,
    pub viewers: u64,
    pub followers: u64,
    pub live: bool,
    pub thumbnail: String,
    pub avatar_url: String,
    pub playback_url: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct KickItem {
    pub slug: String,
    pub display_name: String,
    pub title: String,
    pub category: String,
    pub viewers: u64,
    pub followers: u64,
    pub live: bool,
    pub thumbnail: String,
    #[allow(dead_code)]
    pub avatar_url: String,
}

impl KickItem {
    pub fn from_channel(ch: &KickChannel) -> Self {
        Self {
            slug: ch.slug.clone(),
            display_name: ch.display_name.clone(),
            title: if ch.live { ch.title.clone() } else { String::new() },
            category: ch.category.clone(),
            viewers: ch.viewers,
            followers: ch.followers,
            live: ch.live,
            thumbnail: ch.thumbnail.clone(),
            avatar_url: ch.avatar_url.clone(),
        }
    }
}

/// Accept a Kick slug or a `kick.com/<slug>` URL.
pub fn parse_channel_input(input: &str) -> Result<String, String> {
    let raw = input.trim();
    if raw.is_empty() {
        return Err("Enter a Kick channel name or URL".into());
    }
    let path = if raw.contains("://") {
        let url = Url::parse(raw).map_err(|_| "That is not a valid Kick URL".to_string())?;
        let host = url.host_str().unwrap_or("").to_ascii_lowercase();
        if !matches!(host.as_str(), "kick.com" | "www.kick.com" | "m.kick.com") {
            return Err("Only kick.com channel URLs are supported".into());
        }
        url.path().trim_matches('/').to_string()
    } else {
        let lower = raw.to_ascii_lowercase();
        let rest = lower
            .strip_prefix("www.kick.com/")
            .or_else(|| lower.strip_prefix("m.kick.com/"))
            .or_else(|| lower.strip_prefix("kick.com/"));
        rest.unwrap_or(&lower).trim_matches('/').to_string()
    };
    if path.contains('/') {
        return Err("Use a channel URL like kick.com/<channel>".into());
    }
    let slug = path.to_ascii_lowercase();
    if slug.is_empty()
        || slug.len() > 50
        || !slug
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
    {
        return Err("That is not a valid Kick channel name".into());
    }
    Ok(slug)
}

#[allow(dead_code)]
fn parse_ts(s: Option<&str>) -> Option<i64> {
    let s = s?.trim();
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(s) {
        return Some(dt.timestamp());
    }
    if let Ok(naive) = chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S") {
        return Some(naive.and_utc().timestamp());
    }
    if let Ok(naive) = chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f") {
        return Some(naive.and_utc().timestamp());
    }
    None
}

fn https_only(url: &str) -> Option<String> {
    let trimmed = url.trim();
    if trimmed.starts_with("https://") {
        Some(trimmed.to_string())
    } else {
        None
    }
}

fn parse_channel_value(v: &Value) -> Result<KickChannel, String> {
    let slug = v
        .get("slug")
        .and_then(Value::as_str)
        .ok_or_else(|| "Unexpected Kick channel response: missing slug".to_string())?
        .to_ascii_lowercase();
    let id = v
        .get("id")
        .and_then(|x| x.as_u64().map(|n| n.to_string()).or_else(|| x.as_str().map(String::from)))
        .unwrap_or_default();
    let display_name = v
        .pointer("/user/username")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(&slug)
        .to_string();
    let avatar_url = v
        .pointer("/user/profile_pic")
        .or_else(|| v.pointer("/user/profilePic"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let followers = v
        .get("followers_count")
        .or_else(|| v.get("followersCount"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let mut ch = KickChannel {
        id,
        slug,
        display_name,
        followers,
        avatar_url,
        ..Default::default()
    };
    let live_val = v.get("livestream").filter(|x| !x.is_null());
    if let Some(ls) = live_val {
        let is_live = ls.get("is_live").and_then(Value::as_bool).unwrap_or(true);
        if is_live {
            ch.live = true;
            ch.title = ls
                .get("session_title")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            ch.viewers = ls
                .get("viewer_count")
                .or_else(|| ls.get("viewers"))
                .and_then(Value::as_u64)
                .unwrap_or(0);
            ch.category = ls
                .pointer("/categories/0/name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if ch.category.is_empty() {
                ch.category = v
                    .pointer("/recent_categories/0/name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
            }
            let thumb = ls
                .pointer("/thumbnail/src")
                .and_then(Value::as_str)
                .unwrap_or("");
            ch.thumbnail = if !thumb.is_empty() {
                thumb.to_string()
            } else if !ch.id.is_empty() {
                format!("https://web.kick.com/api/v1/channels/{}/thumbnail.jpeg?height=360", ch.id)
            } else {
                String::new()
            };
            ch.playback_url = v.get("playback_url").and_then(Value::as_str).and_then(https_only);
        }
    }
    if !ch.live {
        ch.playback_url = None;
    }
    Ok(ch)
}

fn get_json_url(path: &str) -> String {
    format!("{API_BASE}{path}")
}

async fn get_json(http: &reqwest::Client, url: &str, what: &str) -> Result<Value, String> {
    let resp = http
        .get(url)
        .header("User-Agent", USER_AGENT)
        .header("Accept", "application/json")
        .header("Referer", "https://kick.com/")
        .send()
        .await
        .map_err(|e| format!("Could not reach Kick ({what}): {e}"))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if status.as_u16() == 404 {
        return Err(format!("Kick {what} was not found"));
    }
    if status.as_u16() == 403 || status.as_u16() == 429 {
        return Err(format!(
            "Kick blocked this request (HTTP {}). Kick's bot protection may be blocking the app.",
            status.as_u16()
        ));
    }
    if !status.is_success() {
        let snippet: String = text.trim().chars().take(160).collect();
        return Err(format!(
            "Kick {what} request failed (HTTP {}): {snippet}",
            status.as_u16()
        ));
    }
    serde_json::from_str(&text).map_err(|_| {
        format!(
            "Unexpected Kick {what} response (not JSON): {}",
            text.trim().chars().take(120).collect::<String>()
        )
    })
}

async fn fetch_json(http: &reqwest::Client, url: &str, what: &str) -> Result<Value, String> {
    get_json(http, url, what).await
}

pub async fn fetch_channel(http: &reqwest::Client, slug: &str) -> Result<KickChannel, String> {
    let url = get_json_url(&format!("/api/v2/channels/{slug}"));
    let value = fetch_json(http, &url, "channel").await.map_err(|e| {
        if e.contains("was not found") {
            format!("Kick channel \"{slug}\" was not found")
        } else {
            e
        }
    })?;
    parse_channel_value(&value)
}

fn parse_live_item(v: &Value) -> Option<KickItem> {
    let ch = v.get("channel")?;
    let slug = ch.get("slug").and_then(Value::as_str)?.to_ascii_lowercase();
    let display_name = ch
        .pointer("/user/username")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(&slug)
        .to_string();
    let title = v
        .get("session_title")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let viewers = v
        .get("viewer_count")
        .or_else(|| v.get("viewers"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let category = v
        .pointer("/categories/0/name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let thumbnail = v
        .pointer("/thumbnail/src")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let avatar_url = ch
        .pointer("/user/profile_pic")
        .or_else(|| ch.pointer("/user/profilePic"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    Some(KickItem {
        slug,
        display_name,
        title,
        category,
        viewers,
        followers: 0,
        live: v.get("is_live").and_then(Value::as_bool).unwrap_or(true),
        thumbnail,
        avatar_url,
    })
}

pub fn parse_live_list(value: &Value) -> Result<Vec<KickItem>, String> {
    let arr = value
        .get("data")
        .and_then(Value::as_array)
        .or_else(|| value.as_array())
        .ok_or_else(|| "Unexpected Kick live list response: missing data array".to_string())?;
    Ok(arr.iter().filter_map(parse_live_item).collect())
}

pub async fn fetch_live(http: &reqwest::Client, limit: usize) -> Result<Vec<KickItem>, String> {
    let mut url = Url::parse(LIVE_PATH).map_err(|e| e.to_string())?;
    url.query_pairs_mut()
        .append_pair("page", "1")
        .append_pair("limit", &limit.clamp(1, 60).to_string())
        .append_pair("sort", "desc");
    let value = fetch_json(http, url.as_str(), "live list").await?;
    parse_live_list(&value)
}

pub fn parse_search_results(value: &Value) -> Result<Vec<KickItem>, String> {
    let arr = value
        .get("channels")
        .and_then(Value::as_array)
        .ok_or_else(|| "Unexpected Kick search response: missing channels".to_string())?;
    let mut out = Vec::new();
    for ch in arr {
        let Some(slug) = ch.get("slug").and_then(Value::as_str) else {
            continue;
        };
        let id = ch
            .get("id")
            .and_then(|x| x.as_u64().map(|n| n.to_string()).or_else(|| x.as_str().map(String::from)))
            .unwrap_or_default();
        let display_name = ch
            .pointer("/user/username")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or(slug)
            .to_string();
        let live = ch
            .get("isLive")
            .or_else(|| ch.get("is_live"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let followers = ch
            .get("followers_count")
            .or_else(|| ch.get("followersCount"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let avatar_url = ch
            .pointer("/user/profilePic")
            .or_else(|| ch.pointer("/user/profile_pic"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let thumbnail = if live && !id.is_empty() {
            format!("https://web.kick.com/api/v1/channels/{id}/thumbnail.jpeg?height=360")
        } else {
            String::new()
        };
        let category = ch
            .pointer("/recentCategories/0/name")
            .or_else(|| ch.pointer("/recent_categories/0/name"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        out.push(KickItem {
            slug: slug.to_ascii_lowercase(),
            display_name,
            title: String::new(),
            category,
            viewers: 0,
            followers,
            live,
            thumbnail,
            avatar_url,
        });
    }
    Ok(out)
}

pub async fn search(http: &reqwest::Client, query: &str) -> Result<Vec<KickItem>, String> {
    let mut url = Url::parse(&get_json_url("/api/search")).map_err(|e| e.to_string())?;
    url.query_pairs_mut().append_pair("searched_word", query);
    let value = fetch_json(http, url.as_str(), "search").await?;
    parse_search_results(&value)
}

fn parse_master_variants(text: &str) -> Result<Vec<(u32, String)>, String> {
    // Kick's IVS master playlists are standard HLS STREAM-INF entries with 16:9 variants.
    let mut out = Vec::new();
    let mut pending_res: Option<u32> = None;
    let mut pending_audio_only = false;
    for raw in text.lines() {
        let line = raw.trim();
        if let Some(rest) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            let mut res = None;
            let mut audio_only = true;
            for part in rest.split(',') {
                if let Some(v) = part.strip_prefix("RESOLUTION=") {
                    if let Some((_, h)) = v.trim().trim_matches('"').split_once('x') {
                        if let Ok(h) = h.parse::<u32>() {
                            res = Some(h);
                            audio_only = false;
                        }
                    }
                }
            }
            pending_res = res;
            pending_audio_only = audio_only;
        } else if !line.is_empty() && !line.starts_with('#') {
            if let Some(h) = pending_res.take() {
                if line.starts_with("https://") {
                    out.push((h, line.to_string()));
                }
            } else if pending_audio_only {
                pending_audio_only = false;
            }
        }
    }
    if out.is_empty() {
        return Err("Unexpected Kick master playlist: no quality variants found".into());
    }
    Ok(out)
}

pub fn pick_variant(variants: &[(u32, String)], max_res: &str) -> Option<String> {
    if variants.is_empty() {
        return None;
    }
    if max_res == "best" {
        return variants.iter().max_by_key(|(h, _)| *h).map(|(_, u)| u.clone());
    }
    let target = max_res.parse::<u32>().unwrap_or(1080);
    variants
        .iter()
        .filter(|(h, _)| *h <= target)
        .max_by_key(|(h, _)| *h)
        .map(|(_, u)| u.clone())
        .or_else(|| variants.iter().min_by_key(|(h, _)| *h).map(|(_, u)| u.clone()))
}

/// Fetch a fresh channel response and resolve a playable Kick HLS media playlist.
pub async fn resolve_stream(
    http: &reqwest::Client,
    slug: &str,
    max_res: &str,
) -> Result<(KickChannel, String), String> {
    let mut channel = fetch_channel(http, slug).await?;
    if !channel.live {
        return Err(format!("{} is offline right now", channel.display_name));
    }
    let master_url = channel
        .playback_url
        .take()
        .ok_or_else(|| "Kick channel has no playback URL".to_string())?;
    let resp = http
        .get(&master_url)
        .header("User-Agent", USER_AGENT)
        .send()
        .await
        .map_err(|e| format!("Could not fetch Kick master playlist: {e}"))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!(
            "Kick master playlist request failed (HTTP {})",
            status.as_u16()
        ));
    }
    if !text.trim_start().starts_with("#EXTM3U") {
        return Err("Unexpected Kick master playlist response".into());
    }
    let variants = parse_master_variants(&text)?;
    let chosen = pick_variant(&variants, max_res)
        .ok_or_else(|| "No playable Kick quality variant found".to_string())?;
    Ok((channel, chosen))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_channel_inputs() {
        assert_eq!(parse_channel_input("xQc").unwrap(), "xqc");
        assert_eq!(parse_channel_input("kick.com/xqc").unwrap(), "xqc");
        assert_eq!(parse_channel_input("https://www.kick.com/xqc/").unwrap(), "xqc");
        assert_eq!(parse_channel_input("https://kick.com/some-name_1?x=1").unwrap(), "some-name_1");
        assert!(parse_channel_input("").is_err());
        assert!(parse_channel_input("bad name").is_err());
        assert!(parse_channel_input("https://youtube.com/@x").is_err());
        assert!(parse_channel_input("https://kick.com/xqc/videos").is_err());
    }

    #[test]
    fn parses_channel_and_search_fixtures() {
        let json = serde_json::json!({
            "id": 668,
            "slug": "xqc",
            "followers_count": 100,
            "playback_url": "https://example.invalid/master.m3u8",
            "livestream": {
                "session_title": "Live title",
                "is_live": true,
                "viewer_count": 1234,
                "categories": [{"name": "Just Chatting"}]
            },
            "user": {"username": "xQc", "profile_pic": "https://example.invalid/a.png"}
        });
        let ch = parse_channel_value(&json).unwrap();
        assert!(ch.live);
        assert_eq!(ch.slug, "xqc");
        assert_eq!(ch.display_name, "xQc");
        assert_eq!(ch.title, "Live title");
        assert_eq!(ch.viewers, 1234);
        assert_eq!(ch.category, "Just Chatting");
        assert_eq!(ch.playback_url.as_deref(), Some("https://example.invalid/master.m3u8"));
        assert!(ch.thumbnail.contains("/channels/668/"));

        let offline = serde_json::json!({"id": 1, "slug": "foo", "livestream": null, "user": {"username": "Foo"}});
        let ch = parse_channel_value(&offline).unwrap();
        assert!(!ch.live);
        assert!(ch.playback_url.is_none());
        assert!(parse_channel_value(&serde_json::json!({"livestream": null})).is_err());

        let live_json = serde_json::json!({"data": [{
            "session_title": "Live title",
            "is_live": true,
            "viewer_count": 321,
            "thumbnail": {"src": "https://example.invalid/thumb.jpg"},
            "channel": {"slug": "XQC", "user": {"username": "xQc"}},
            "categories": [{"name": "Just Chatting"}]
        }]});
        let live = parse_live_list(&live_json).unwrap();
        assert_eq!(live.len(), 1);
        assert_eq!(live[0].slug, "xqc");
        assert_eq!(live[0].display_name, "xQc");
        assert_eq!(live[0].title, "Live title");
        assert_eq!(live[0].viewers, 321);
        assert_eq!(live[0].category, "Just Chatting");
        assert!(live[0].live);
        assert!(parse_live_list(&serde_json::json!({"data": "bad"})).is_err());

        let search = serde_json::json!({"channels": [
            {"id": 1, "slug": "alpha", "isLive": true, "followers_count": 5, "user": {"username": "Alpha"}},
            {"id": 2, "slug": "beta", "isLive": false, "followers_count": 6, "user": {"username": "Beta"}}
        ]});
        let results = parse_search_results(&search).unwrap();
        assert_eq!(results.len(), 2);
        assert!(results[0].live && !results[1].live);
        assert!(results[0].thumbnail.contains("/channels/1/"));
    }

    #[test]
    fn parses_master_and_picks_variant() {
        let master = "#EXTM3U\n\
#EXT-X-STREAM-INF:BANDWIDTH=8805958,RESOLUTION=1920x1080,CODECS=\"avc1.64002A,mp4a.40.2\"\n\
https://example.invalid/1080.m3u8\n\
#EXT-X-STREAM-INF:BANDWIDTH=3422999,RESOLUTION=1280x720,CODECS=\"avc1.4D4020,mp4a.40.2\"\n\
https://example.invalid/720.m3u8\n\
#EXT-X-STREAM-INF:BANDWIDTH=1427999,RESOLUTION=852x480,CODECS=\"avc1.4D401F,mp4a.40.2\"\n\
https://example.invalid/480.m3u8\n";
        let variants = parse_master_variants(master).unwrap();
        assert_eq!(variants.len(), 3);
        assert_eq!(pick_variant(&variants, "720").unwrap(), "https://example.invalid/720.m3u8");
        assert_eq!(pick_variant(&variants, "best").unwrap(), "https://example.invalid/1080.m3u8");
        assert_eq!(pick_variant(&variants, "360").unwrap(), "https://example.invalid/480.m3u8");
        assert!(parse_master_variants("#EXTM3U\n").is_err());
    }

    #[test]
    #[ignore = "requires network access and a live Kick channel"]
    fn live_kick_reqwest_endpoints() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(20))
            .user_agent(USER_AGENT)
            .build()
            .unwrap();
        let live = rt.block_on(fetch_live(&http, 5)).unwrap();
        assert!(!live.is_empty());
        let slug = live[0].slug.clone();
        let ch = rt.block_on(fetch_channel(&http, &slug)).unwrap();
        assert_eq!(ch.slug, slug);
        assert!(ch.live);
        let (_ch, media_url) = rt.block_on(resolve_stream(&http, &slug, "720")).unwrap();
        assert!(media_url.starts_with("https://"));
        let media = rt.block_on(async {
            http.get(&media_url)
                .header("User-Agent", USER_AGENT)
                .send()
                .await
                .unwrap()
                .text()
                .await
                .unwrap()
        });
        assert!(media.starts_with("#EXTM3U"));
        let search = rt.block_on(search(&http, "xqc")).unwrap();
        assert!(!search.is_empty());
        let missing = rt.block_on(fetch_channel(&http, "zzzz_not_a_real_kick_channel_zzzz"));
        assert!(missing.is_err());
    }
}

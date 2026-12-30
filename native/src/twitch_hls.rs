//! Local HLS playlist proxy that removes Twitch ad segments.
//!
//! A small HTTP server on 127.0.0.1 with a random port and path token serves only
//! the rewritten media playlist. mpv still downloads media segments directly from
//! Twitch, so no video data passes through the app.
//!
//! Idea ported from TwitchAdSolutions (MIT); see `THIRD_PARTY_NOTICES.md`.

use chrono::{DateTime, FixedOffset};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{oneshot, Mutex};

const RECENT_LIMIT: usize = 12;

#[derive(Clone, Debug)]
struct OutSegment {
    out_seq: u64,
    map: Option<String>,
    text: String,
}

#[derive(Clone, Debug)]
struct AdRange {
    start: DateTime<FixedOffset>,
    end: DateTime<FixedOffset>,
}

/// Stateful, pure playlist rewriter. Feed it successive upstream media playlists.
#[derive(Default, Debug)]
pub struct RewriteState {
    initialized: bool,
    next_out_seq: u64,
    /// Upstream media sequence number -> our stable output media sequence number.
    mapping: HashMap<u64, u64>,
    /// Most recent real (non-ad) output segments, used during long ad breaks.
    recent: Vec<OutSegment>,
    /// Insert `#EXT-X-DISCONTINUITY` before the next new content segment.
    pending_discontinuity: bool,
    /// Whether any content segment was ever emitted.
    ever_emitted: bool,
}

#[derive(Debug)]
pub struct RewriteOutput {
    pub playlist: String,
    pub ad_active: bool,
    #[allow(dead_code)]
    pub skipped_segments: usize,
}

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
            ',' if !in_quotes => parts.push(std::mem::take(&mut current)),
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

fn parse_date(value: &str) -> Option<DateTime<FixedOffset>> {
    DateTime::parse_from_rfc3339(value.trim()).ok()
}

fn parse_ad_ranges(playlist: &str) -> Vec<AdRange> {
    let mut ranges = Vec::new();
    for raw in playlist.lines() {
        let line = raw.trim();
        let Some(rest) = line.strip_prefix("#EXT-X-DATERANGE:") else {
            continue;
        };
        let attrs = parse_attrs(rest);
        let id = attrs.get("ID").map(String::as_str).unwrap_or("");
        let class = attrs.get("CLASS").map(String::as_str).unwrap_or("");
        let is_ad = id.starts_with("stitched-ad-") || class == "twitch-stitched-ad";
        if !is_ad {
            continue;
        }
        let Some(start) = attrs.get("START-DATE").and_then(|s| parse_date(s)) else {
            continue;
        };
        let end = if let Some(end) = attrs.get("END-DATE").and_then(|s| parse_date(s)) {
            Some(end)
        } else {
            attrs
                .get("DURATION")
                .and_then(|s| s.parse::<f64>().ok())
                .map(|secs| start + chrono::Duration::milliseconds((secs * 1000.0).round() as i64))
        };
        if let Some(end) = end {
            if end > start {
                ranges.push(AdRange { start, end });
            }
        }
    }
    ranges
}

fn parse_duration_from_extinf(line: &str) -> Option<(f64, String)> {
    let rest = line.strip_prefix("#EXTINF:")?;
    match rest.split_once(',') {
        Some((dur, title)) => Some((dur.trim().parse().ok()?, title.trim().to_string())),
        None => Some((rest.trim().parse().ok()?, String::new())),
    }
}

fn is_global_header_tag(line: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "#EXTM3U",
        "#EXT-X-VERSION:",
        "#EXT-X-TARGETDURATION:",
        "#EXT-X-MEDIA-SEQUENCE:",
        "#EXT-X-DISCONTINUITY-SEQUENCE:",
        "#EXT-X-TWITCH-ELAPSED-SECS:",
        "#EXT-X-TWITCH-TOTAL-SECS:",
        "#EXT-X-TWITCH-LIVE-SEQUENCE:",
        "#EXT-X-INDEPENDENT-SEGMENTS",
        "#EXT-X-START:",
        "#EXT-X-SESSION-DATA:",
        "#EXT-X-SESSION-KEY:",
        "#EXT-X-PLAYLIST-TYPE:",
    ];
    PREFIXES.iter().any(|p| line.starts_with(p))
}

fn output_header(version: &str, target_duration: u32, media_sequence: u64) -> String {
    format!(
        "#EXTM3U\n#EXT-X-VERSION:{version}\n#EXT-X-TARGETDURATION:{target_duration}\n#EXT-X-MEDIA-SEQUENCE:{media_sequence}\n"
    )
}

/// Rewrite one upstream Twitch media playlist. The same `RewriteState` must be used
/// for successive polls of the same stream.
pub fn rewrite_media_playlist(
    playlist: &str,
    state: &mut RewriteState,
) -> Result<RewriteOutput, String> {
    let playlist = playlist.strip_prefix('\u{feff}').unwrap_or(playlist);
    if !playlist.trim_start().starts_with("#EXTM3U") {
        return Err("Unexpected Twitch media playlist: missing #EXTM3U".into());
    }
    let media_sequence = playlist
        .lines()
        .find_map(|l| l.trim().strip_prefix("#EXT-X-MEDIA-SEQUENCE:"))
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(0);
    let mut version = playlist
        .lines()
        .find_map(|l| l.trim().strip_prefix("#EXT-X-VERSION:"))
        .map(|v| v.trim().to_string())
        .unwrap_or_else(|| "3".into());
    if version.is_empty() {
        version = "3".into();
    }
    let mut target_duration = playlist
        .lines()
        .find_map(|l| l.trim().strip_prefix("#EXT-X-TARGETDURATION:"))
        .and_then(|v| v.trim().parse::<f64>().ok())
        .map(|v| v.ceil() as u32)
        .unwrap_or(2);
    if !state.initialized {
        state.initialized = true;
        state.next_out_seq = media_sequence;
    }
    let ad_ranges = parse_ad_ranges(playlist);

    let mut tags: Vec<String> = Vec::new();
    let mut current_map: Option<String> = None;
    let mut pending_pdt: Option<DateTime<FixedOffset>> = None;
    let mut current_start: Option<DateTime<FixedOffset>> = None;
    let mut seg_index: u64 = 0;
    let mut skipped_segments = 0usize;
    let mut new_segments: Vec<OutSegment> = Vec::new();
    let mut upstream_discontinuity = false;

    for raw in playlist.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("#EXT-X-TWITCH-PREFETCH:") {
            let _ = rest;
            continue;
        }
        if line.starts_with("#EXT-X-DATERANGE:") {
            continue;
        }
        if line.starts_with("#EXT-X-MAP:") {
            // Applies to every following media segment until another map appears.
            current_map = Some(line.to_string());
            continue;
        }
        if line == "#EXT-X-DISCONTINUITY" {
            upstream_discontinuity = true;
            continue;
        }
        if let Some(rest) = line.strip_prefix("#EXT-X-PROGRAM-DATE-TIME:") {
            if let Some(date) = parse_date(rest) {
                pending_pdt = Some(date);
                current_start = Some(date);
            }
            tags.push(line.to_string());
            continue;
        }
        if line.starts_with('#') {
            if is_global_header_tag(line) {
                continue;
            }
            if line.starts_with("#EXTINF:") {
                if let Some((dur, _)) = parse_duration_from_extinf(line) {
                    target_duration = target_duration.max(dur.ceil() as u32);
                }
            }
            if line != "#EXT-X-ENDLIST" {
                tags.push(line.to_string());
            }
            continue;
        }

        // A segment URL line. Everything collected in `tags` belongs to it.
        let dur = tags
            .iter()
            .rev()
            .find_map(|t| parse_duration_from_extinf(t).map(|(d, _)| d))
            .unwrap_or(0.0);
        let extinf_title = tags
            .iter()
            .rev()
            .find_map(|t| parse_duration_from_extinf(t).map(|(_, title)| title))
            .unwrap_or_default();
        let seg_start = pending_pdt.take().or(current_start);
        if let Some(start) = seg_start {
            current_start = Some(start + chrono::Duration::milliseconds((dur * 1000.0).round() as i64));
        }
        let up_seq = media_sequence + seg_index;
        seg_index += 1;

        let title_ad = extinf_title.to_ascii_lowercase().contains("amazon");
        let date_ad = seg_start.is_some_and(|start| {
            ad_ranges.iter().any(|r| start >= r.start && start < r.end)
        });
        let is_ad = title_ad || date_ad;
        if is_ad {
            skipped_segments += 1;
            state.pending_discontinuity = true;
            tags.clear();
            if upstream_discontinuity {
                upstream_discontinuity = false;
            }
            continue;
        }

        let out_seq = if let Some(&mapped) = state.mapping.get(&up_seq) {
            mapped
        } else {
            let mapped = state.next_out_seq;
            state.next_out_seq += 1;
            state.mapping.insert(up_seq, mapped);
            mapped
        };

        let mut text = String::new();
        if (state.pending_discontinuity || upstream_discontinuity) && state.ever_emitted {
            text.push_str("#EXT-X-DISCONTINUITY\n");
        }
        state.pending_discontinuity = false;
        upstream_discontinuity = false;
        state.ever_emitted = true;
        for tag in tags.drain(..) {
            text.push_str(&tag);
            text.push('\n');
        }
        text.push_str(line);
        text.push('\n');
        new_segments.push(OutSegment {
            out_seq,
            map: current_map.clone(),
            text,
        });
    }

    // Merge newly seen real segments into the bounded recent window.
    if !new_segments.is_empty() {
        for seg in new_segments {
            if let Some(existing) = state.recent.iter_mut().find(|s| s.out_seq == seg.out_seq) {
                *existing = seg;
            } else {
                state.recent.push(seg);
            }
        }
        state.recent.sort_by_key(|s| s.out_seq);
        if state.recent.len() > RECENT_LIMIT {
            let drop_n = state.recent.len() - RECENT_LIMIT;
            state.recent.drain(..drop_n);
        }
    }

    // Drop old mappings to keep the map bounded.
    let keep_from = media_sequence.saturating_sub(200);
    state.mapping.retain(|k, _| *k >= keep_from);

    let first_seq = state
        .recent
        .first()
        .map(|s| s.out_seq)
        .unwrap_or(state.next_out_seq);
    let mut out = output_header(&version, target_duration.max(1), first_seq);
    let mut last_map: Option<&str> = None;
    for seg in &state.recent {
        if let Some(map) = seg.map.as_deref() {
            if last_map != Some(map) {
                out.push_str(map);
                out.push('\n');
                last_map = Some(map);
            }
        }
        out.push_str(&seg.text);
    }
    // Never add #EXT-X-ENDLIST: this is a live stream.
    Ok(RewriteOutput {
        playlist: out,
        ad_active: skipped_segments > 0,
        skipped_segments,
    })
}

fn random_token() -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    use std::sync::atomic::AtomicU64;
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut out = String::with_capacity(32);
    for salt in 0u64..2 {
        let mut h = RandomState::new().build_hasher();
        h.write_u128(nanos);
        h.write_u64(n);
        h.write_u64(salt);
        out.push_str(&format!("{:016x}", h.finish()));
    }
    out
}

/// Running local playlist proxy. Dropping it shuts down the server.
pub struct HlsProxy {
    pub url: String,
    pub ad_active: Arc<AtomicBool>,
    shutdown: Option<oneshot::Sender<()>>,
}

impl Drop for HlsProxy {
    fn drop(&mut self) {
        self.ad_active.store(false, Ordering::Relaxed);
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
    }
}

async fn write_http(stream: &mut tokio::net::TcpStream, status: &str, content_type: &str, body: &str) {
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(header.as_bytes()).await;
    let _ = stream.write_all(body.as_bytes()).await;
    let _ = stream.shutdown().await;
}

async fn handle_connection(
    mut stream: tokio::net::TcpStream,
    expected_path: String,
    upstream: String,
    http: reqwest::Client,
    state: Arc<Mutex<RewriteState>>,
    ad_active: Arc<AtomicBool>,
) {
    let mut buf = Vec::with_capacity(1024);
    let mut tmp = [0u8; 1024];
    let read_ok = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match stream.read(&mut tmp).await {
                Ok(0) => return false,
                Ok(n) => {
                    buf.extend_from_slice(&tmp[..n]);
                    if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                        return true;
                    }
                    if buf.len() > 16 * 1024 {
                        return false;
                    }
                }
                Err(_) => return false,
            }
        }
    })
    .await
    .unwrap_or(false);
    if !read_ok {
        return;
    }
    let request = String::from_utf8_lossy(&buf);
    let mut parts = request.lines().next().unwrap_or("").split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("");
    let path = target.split('?').next().unwrap_or("");
    if method != "GET" || path != expected_path {
        write_http(&mut stream, "404 Not Found", "text/plain", "Not found").await;
        return;
    }
    let resp = match http
        .get(&upstream)
        .header("User-Agent", "Mozilla/5.0")
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            write_http(
                &mut stream,
                "502 Bad Gateway",
                "text/plain",
                &format!("Upstream fetch failed: {e}"),
            )
            .await;
            return;
        }
    };
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        write_http(
            &mut stream,
            "502 Bad Gateway",
            "text/plain",
            &format!("Upstream returned HTTP {}", status.as_u16()),
        )
        .await;
        return;
    }
    let mut guard = state.lock().await;
    match rewrite_media_playlist(&text, &mut guard) {
        Ok(out) => {
            ad_active.store(out.ad_active, Ordering::Relaxed);
            write_http(
                &mut stream,
                "200 OK",
                "application/vnd.apple.mpegurl",
                &out.playlist,
            )
            .await;
        }
        Err(e) => {
            write_http(&mut stream, "502 Bad Gateway", "text/plain", &e).await;
        }
    }
}

impl HlsProxy {
    /// Start the local proxy on 127.0.0.1 with a random port and token path.
    pub fn start(
        rt: &tokio::runtime::Handle,
        http: reqwest::Client,
        upstream: String,
    ) -> Result<Self, String> {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0))
            .map_err(|e| format!("Could not start local Twitch proxy: {e}"))?;
        let addr: SocketAddr = listener
            .local_addr()
            .map_err(|e| format!("Could not read local proxy address: {e}"))?;
        listener
            .set_nonblocking(true)
            .map_err(|e| format!("Could not configure local proxy: {e}"))?;
        let token = random_token();
        let path = format!("/live/{token}/playlist.m3u8");
        let url = format!("http://127.0.0.1:{}{path}", addr.port());
        let ad_active = Arc::new(AtomicBool::new(false));
        let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();
        let state = Arc::new(Mutex::new(RewriteState::default()));
        let expected_path = path.clone();
        let ad_flag = ad_active.clone();
        rt.spawn(async move {
            let listener = match tokio::net::TcpListener::from_std(listener) {
                Ok(l) => l,
                Err(_) => return,
            };
            loop {
                tokio::select! {
                    _ = &mut shutdown_rx => break,
                    accepted = listener.accept() => {
                        let Ok((stream, _)) = accepted else { continue };
                        let expected_path = expected_path.clone();
                        let upstream = upstream.clone();
                        let http = http.clone();
                        let state = state.clone();
                        let ad_flag = ad_flag.clone();
                        tokio::spawn(async move {
                            handle_connection(stream, expected_path, upstream, http, state, ad_flag).await;
                        });
                    }
                }
            }
        });
        Ok(Self {
            url,
            ad_active,
            shutdown: Some(shutdown_tx),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NO_ADS: &str = include_str!("../tests/fixtures/no_ads.m3u8");
    const NO_ADS_FMP4: &str = include_str!("../tests/fixtures/no_ads_fmp4.m3u8");
    const PREROLL: &str = include_str!("../tests/fixtures/preroll_ads.m3u8");
    const MIDROLL: &str = include_str!("../tests/fixtures/midroll_ads.m3u8");
    const BREAK_CONTENT: &str = include_str!("../tests/fixtures/long_break_content.m3u8");
    const BREAK_ADS_1: &str = include_str!("../tests/fixtures/long_break_ads_1.m3u8");
    const BREAK_ADS_2: &str = include_str!("../tests/fixtures/long_break_ads_2.m3u8");
    const BREAK_RESUME: &str = include_str!("../tests/fixtures/long_break_resume.m3u8");

    fn segment_urls(playlist: &str) -> Vec<String> {
        playlist
            .lines()
            .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
            .map(String::from)
            .collect()
    }

    fn media_sequence(playlist: &str) -> u64 {
        playlist
            .lines()
            .find_map(|l| l.strip_prefix("#EXT-X-MEDIA-SEQUENCE:"))
            .unwrap()
            .parse()
            .unwrap()
    }

    #[test]
    fn local_proxy_serves_rewritten_playlist_and_checks_token_path() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            if let Some(Ok(mut stream)) = listener.incoming().next() {
                let mut buf = [0u8; 2048];
                let _ = stream.read(&mut buf);
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/vnd.apple.mpegurl\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    MIDROLL.len(),
                    MIDROLL
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let proxy = HlsProxy::start(
            rt.handle(),
            http.clone(),
            format!("http://{addr}/upstream.m3u8"),
        )
        .unwrap();
        let (status, body) = rt.block_on(async {
            let resp = http.get(&proxy.url).send().await.unwrap();
            (resp.status(), resp.text().await.unwrap())
        });
        assert!(status.is_success());
        assert!(body.contains("c1.ts"));
        assert!(body.contains("c3.ts"));
        assert!(!body.contains("ad-title.ts"));
        assert!(!body.contains("ad-range.ts"));
        assert!(!body.contains("ENDLIST"));
        assert!(proxy.ad_active.load(Ordering::Relaxed));

        let wrong = proxy.url.replace("/live/", "/wrong/");
        let wrong_status = rt.block_on(async {
            http.get(wrong).send().await.unwrap().status()
        });
        assert_eq!(wrong_status.as_u16(), 404);
    }

    #[test]
    #[ignore = "requires network access and a live Twitch channel"]
    fn live_proxy_serves_rewritten_playlist() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .user_agent("Mozilla/5.0 (compatible; xlite-player/0.1)")
            .build()
            .unwrap();
        let candidates: Vec<String> = ["jynxzi", "tarik", "shroud", "lirik", "xqc"]
            .into_iter()
            .map(String::from)
            .collect();
        let statuses = rt
            .block_on(crate::twitch::fetch_live_statuses(&http, &candidates))
            .unwrap();
        let login = statuses
            .values()
            .find(|s| s.live)
            .map(|s| s.login.clone())
            .expect("no candidate channel is live");
        let resolved = rt.block_on(crate::twitch::resolve_stream(&http, &login)).unwrap();
        let variant = crate::twitch::pick_variant(&resolved.variants, "720", false).unwrap();
        let proxy = HlsProxy::start(rt.handle(), http.clone(), variant.url).unwrap();
        let body = rt.block_on(async {
            let resp = http.get(&proxy.url).send().await.unwrap();
            assert!(resp.status().is_success());
            resp.text().await.unwrap()
        });
        assert!(body.starts_with("#EXTM3U"));
        assert!(body.contains("#EXT-X-MEDIA-SEQUENCE:"));
        assert!(!body.contains("PREFETCH"));
        assert!(!body.contains("ENDLIST"));
        assert!(segment_urls(&body).iter().all(|u| u.starts_with("http")));
        if let Ok(mpv) = std::env::var("TEST_MPV_BIN") {
            // Live HLS has no EOF by design; keep mpv running and make sure it does not exit early.
            let mut child = std::process::Command::new(mpv)
                .args([
                    "--no-config",
                    "--vo=null",
                    "--ao=null",
                    "--msg-level=all=error",
                    "--ytdl=no",
                    &proxy.url,
                ])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap();
            std::thread::sleep(Duration::from_secs(10));
            if let Some(status) = child.try_wait().unwrap() {
                panic!("mpv exited early while playing proxied live HLS: {status}");
            }
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    #[test]
    #[ignore = "long live network/ffmpeg probe (~60s); set TEST_FFMPEG_BIN"]
    fn live_ffmpeg_survives_long_stalled_break_and_resumes() {
        use std::io::{Read, Write};
        use std::sync::atomic::AtomicI64;
        let ffmpeg = std::env::var("TEST_FFMPEG_BIN").expect("set TEST_FFMPEG_BIN");
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_all()
            .build()
            .unwrap();
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .user_agent("Mozilla/5.0 (compatible; xlite-player/0.1)")
            .build()
            .unwrap();
        let candidates: Vec<String> = ["jynxzi", "tarik", "shroud", "lirik", "xqc"]
            .into_iter()
            .map(String::from)
            .collect();
        let statuses = rt
            .block_on(crate::twitch::fetch_live_statuses(&http, &candidates))
            .unwrap();
        let login = statuses
            .values()
            .find(|s| s.live && matches!(s.login.as_str(), "jynxzi" | "tarik"))
            .or_else(|| statuses.values().find(|s| s.live))
            .map(|s| s.login.clone())
            .expect("no live channel");
        let resolved = rt.block_on(crate::twitch::resolve_stream(&http, &login)).unwrap();
        let variant = crate::twitch::pick_variant(&resolved.variants, "720", false).unwrap();
        let live_url = variant.url.clone();
        let p0 = rt
            .block_on(async {
                let resp = http.get(&live_url).send().await.unwrap();
                resp.text().await.unwrap()
            });
        let ad_playlist = p0.replace(",live", ",Amazon");
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mock_addr = listener.local_addr().unwrap();
        let http_mock = http.clone();
        let live_url_mock = live_url.clone();
        let rt_mock = rt.handle().clone();
        std::thread::spawn(move || {
            let mut first: Option<std::time::Instant> = None;
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let now = std::time::Instant::now();
                let first_t = *first.get_or_insert(now);
                let body = if now == first_t {
                    p0.clone()
                } else if now.duration_since(first_t) < Duration::from_secs(32) {
                    ad_playlist.clone()
                } else {
                    rt_mock.block_on(async {
                        http_mock
                            .get(&live_url_mock)
                            .send()
                            .await
                            .unwrap()
                            .text()
                            .await
                            .unwrap()
                    })
                };
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/vnd.apple.mpegurl\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(body.as_bytes());
            }
        });
        let proxy = HlsProxy::start(
            rt.handle(),
            http.clone(),
            format!("http://{mock_addr}/upstream.m3u8"),
        )
        .unwrap();
        let mut child = std::process::Command::new(ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "warning",
                "-re",
                "-i",
                &proxy.url,
                "-t",
                "46",
                "-f",
                "null",
                "-progress",
                "pipe:1",
                "-nostats",
                "-",
            ])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let last = Arc::new(AtomicI64::new(-1));
        let last_reader = last.clone();
        let stdout = child.stdout.take().unwrap();
        std::thread::spawn(move || {
            use std::io::BufRead;
            let reader = std::io::BufReader::new(stdout);
            for line in reader.lines().map_while(Result::ok) {
                if let Some(v) = line.strip_prefix("out_time_us=") {
                    if let Ok(us) = v.trim().parse::<i64>() {
                        last_reader.store(us, Ordering::Relaxed);
                    }
                }
            }
        });
        let start = std::time::Instant::now();
        let mut samples = Vec::new();
        loop {
            std::thread::sleep(Duration::from_secs(1));
            let sec = start.elapsed().as_secs();
            if sec % 3 == 0 {
                samples.push((sec, last.load(Ordering::Relaxed) / 1_000_000));
            }
            if let Some(status) = child.try_wait().unwrap() {
                let out = child.wait_with_output().unwrap();
                let err = String::from_utf8_lossy(&out.stderr);
                panic!("ffmpeg exited early at {sec}s with {status}; progress={:?}; stderr tail:\n{}", samples, err.lines().rev().take(30).collect::<Vec<_>>().join("\n"));
            }
            if sec >= 58 {
                break;
            }
        }
        let _ = child.kill();
        let _ = child.wait();
        eprintln!("ffmpeg progress samples (sec, media_sec): {samples:?}");
        let final_media = last.load(Ordering::Relaxed) / 1_000_000;
        assert!(
            final_media >= 12,
            "ffmpeg did not resume after the stalled break; samples={samples:?}, final={final_media}"
        );
    }

    #[test]
    fn no_ads_fixture_keeps_segments_and_drops_prefetch() {
        let mut state = RewriteState::default();
        let out = rewrite_media_playlist(NO_ADS, &mut state).unwrap();
        assert!(!out.ad_active);
        assert_eq!(out.skipped_segments, 0);
        let urls = segment_urls(&out.playlist);
        assert!(!urls.is_empty());
        assert!(urls.iter().all(|u| u.starts_with("https://segments.invalid/")));
        assert!(!out.playlist.contains("PREFETCH"));
        assert!(!out.playlist.contains("ENDLIST"));
        assert!(!out.playlist.contains("stitched-ad"));
        assert!(media_sequence(&out.playlist) >= 2581);
        assert!(out.playlist.contains("#EXT-X-DISCONTINUITY") == false);

        // Re-writing the same upstream playlist is stable (no sequence jumps).
        let again = rewrite_media_playlist(NO_ADS, &mut state).unwrap();
        assert_eq!(again.playlist, out.playlist);
    }

    #[test]
    fn fmp4_fixture_keeps_init_map_for_every_segment() {
        let mut state = RewriteState::default();
        let out = rewrite_media_playlist(NO_ADS_FMP4, &mut state).unwrap();
        assert!(!out.ad_active);
        let urls = segment_urls(&out.playlist);
        assert!(!urls.is_empty());
        assert!(urls.iter().all(|u| u.ends_with(".mp4")));
        // The init map applies to every following fMP4 segment, so one map is emitted before them.
        assert_eq!(out.playlist.matches("#EXT-X-MAP:").count(), 1);
        let map_pos = out.playlist.find("#EXT-X-MAP:").unwrap();
        assert!(map_pos < out.playlist.find(&urls[0]).unwrap());
        assert!(out.playlist.contains("#EXT-X-VERSION:6"));
        assert!(!out.playlist.contains("PREFETCH"));
        assert!(!out.playlist.contains("ENDLIST"));
    }

    #[test]
    fn preroll_fixture_is_removed_then_content_starts() {
        let mut state = RewriteState::default();
        let out = rewrite_media_playlist(PREROLL, &mut state).unwrap();
        assert!(out.ad_active);
        assert_eq!(out.skipped_segments, 2);
        assert!(segment_urls(&out.playlist).is_empty());
        assert!(!out.playlist.contains("ENDLIST"));

        let content = "#EXTM3U\n\
#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:6\n#EXT-X-MEDIA-SEQUENCE:102\n\
#EXT-X-PROGRAM-DATE-TIME:2026-01-01T00:00:04.000Z\n#EXTINF:2.000,live\nhttps://segments.invalid/preroll/c1.ts\n\
#EXT-X-PROGRAM-DATE-TIME:2026-01-01T00:00:06.000Z\n#EXTINF:2.000,live\nhttps://segments.invalid/preroll/c2.ts\n";
        let out = rewrite_media_playlist(content, &mut state).unwrap();
        assert!(!out.ad_active);
        assert_eq!(media_sequence(&out.playlist), 100);
        let urls = segment_urls(&out.playlist);
        assert_eq!(
            urls,
            vec![
                "https://segments.invalid/preroll/c1.ts",
                "https://segments.invalid/preroll/c2.ts"
            ]
        );
        assert!(!out.playlist.contains("DISCONTINUITY"));
    }

    #[test]
    fn midroll_fixture_removes_title_and_daterange_ads() {
        let mut state = RewriteState::default();
        let out = rewrite_media_playlist(MIDROLL, &mut state).unwrap();
        assert!(out.ad_active);
        assert_eq!(out.skipped_segments, 2);
        let urls = segment_urls(&out.playlist);
        assert_eq!(
            urls,
            vec![
                "https://segments.invalid/midroll/c1.ts",
                "https://segments.invalid/midroll/c2.ts",
                "https://segments.invalid/midroll/c3.ts"
            ]
        );
        assert!(!urls.iter().any(|u| u.contains("ad-")));
        assert_eq!(media_sequence(&out.playlist), 200);
        assert_eq!(out.playlist.matches("#EXT-X-DISCONTINUITY").count(), 1);
        let disc = out.playlist.find("#EXT-X-DISCONTINUITY").unwrap();
        let c3 = out.playlist.find("c3.ts").unwrap();
        let c2 = out.playlist.find("c2.ts").unwrap();
        assert!(c2 < disc && disc < c3);
        assert!(!out.playlist.contains("ENDLIST"));
    }

    #[test]
    fn long_break_fixture_keeps_last_real_segments_and_resumes() {
        let mut state = RewriteState::default();
        rewrite_media_playlist(BREAK_CONTENT, &mut state).unwrap();

        let out1 = rewrite_media_playlist(BREAK_ADS_1, &mut state).unwrap();
        assert!(out1.ad_active);
        assert_eq!(out1.skipped_segments, 4);
        let fallback = segment_urls(&out1.playlist);
        assert_eq!(
            fallback,
            vec![
                "https://segments.invalid/break/k1.ts",
                "https://segments.invalid/break/k2.ts"
            ]
        );
        assert!(!out1.playlist.contains("ENDLIST"));

        let out2 = rewrite_media_playlist(BREAK_ADS_2, &mut state).unwrap();
        assert!(out2.ad_active);
        assert_eq!(segment_urls(&out2.playlist), fallback);
        assert!(!out2.playlist.contains("ENDLIST"));

        let resumed = rewrite_media_playlist(BREAK_RESUME, &mut state).unwrap();
        assert!(!resumed.ad_active);
        let urls = segment_urls(&resumed.playlist);
        assert_eq!(
            urls,
            vec![
                "https://segments.invalid/break/k1.ts",
                "https://segments.invalid/break/k2.ts",
                "https://segments.invalid/break/k3.ts",
                "https://segments.invalid/break/k4.ts"
            ]
        );
        // One discontinuity for the break; k1..k4 keep stable increasing sequence numbers.
        assert_eq!(resumed.playlist.matches("#EXT-X-DISCONTINUITY").count(), 1);
        let disc = resumed.playlist.find("#EXT-X-DISCONTINUITY").unwrap();
        assert!(resumed.playlist.find("k2.ts").unwrap() < disc);
        assert!(disc < resumed.playlist.find("k3.ts").unwrap());
        assert_eq!(media_sequence(&resumed.playlist), 300);
    }
}
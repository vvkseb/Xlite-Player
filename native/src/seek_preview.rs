//! Seek-bar snapshot storyboards shared by YouTube and Twitch.
//!
//! Pure metadata parsing and frame math live here; texture downloads and UI are
//! handled by the player modules.

use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub struct PreviewFrame {
    pub sheet_url: String,
    pub sheet_index: usize,
    pub col: u32,
    pub row: u32,
    pub cols: u32,
    pub rows: u32,
    pub frame: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Storyboard {
    pub width: u32,
    pub height: u32,
    pub total_frames: u32,
    pub cols: u32,
    pub rows: u32,
    pub interval_ms: u64,
    pub sheet_urls: Vec<String>,
}

impl Storyboard {
    /// Map a timestamp in seconds to a crop cell on one of the sprite sheets.
    pub fn frame_at(&self, secs: f64) -> Option<PreviewFrame> {
        if self.interval_ms == 0 || self.total_frames == 0 || self.cols == 0 || self.rows == 0 {
            return None;
        }
        let raw = (secs.max(0.0) * 1000.0) / self.interval_ms as f64;
        let frame = (raw.floor() as u64).min(self.total_frames.saturating_sub(1) as u64) as u32;
        let per_sheet = self.cols.saturating_mul(self.rows).max(1);
        let sheet_index = (frame / per_sheet) as usize;
        let cell = frame % per_sheet;
        let col = cell % self.cols;
        let row = cell / self.cols;
        let sheet_url = self.sheet_urls.get(sheet_index)?.clone();
        Some(PreviewFrame {
            sheet_url,
            sheet_index,
            col,
            row,
            cols: self.cols,
            rows: self.rows,
            frame,
        })
    }
}

/// Parse YouTube's `playerStoryboardSpecRenderer.spec` string.
///
/// Format: `base_url|width#height#count#cols#rows#interval_ms#name#sig|...`
/// URL placeholders: `$L` = level index, `$N` = `M<sheet number>`.
pub fn parse_youtube_spec(spec: &str) -> Option<Storyboard> {
    let mut parts = spec.split('|');
    let base = parts.next()?.trim();
    if base.is_empty() {
        return None;
    }
    let mut best: Option<(usize, u32, Storyboard)> = None;
    for (level_idx, raw) in parts.enumerate() {
        let fields: Vec<&str> = raw.split('#').collect();
        if fields.len() < 6 {
            continue;
        }
        let width = fields[0].trim().parse::<u32>().ok()?;
        let height = fields[1].trim().parse::<u32>().ok()?;
        let total = fields[2].trim().parse::<u32>().ok()?;
        let cols = fields[3].trim().parse::<u32>().ok()?;
        let rows = fields[4].trim().parse::<u32>().ok()?;
        let interval_ms = fields[5].trim().parse::<u64>().ok()?;
        if width == 0 || height == 0 || total == 0 || cols == 0 || rows == 0 || interval_ms == 0 {
            continue;
        }
        let per_sheet = cols.saturating_mul(rows).max(1);
        let sheet_count = total.div_ceil(per_sheet).max(1);
        let mut sheet_urls = Vec::with_capacity(sheet_count as usize);
        for sheet in 0..sheet_count {
            let url = base
                .replace("$L", &level_idx.to_string())
                .replace("$N", &format!("M{sheet}"))
                .replace("$M", &sheet_count.to_string());
            sheet_urls.push(url);
        }
        let sb = Storyboard {
            width,
            height,
            total_frames: total,
            cols,
            rows,
            interval_ms,
            sheet_urls,
        };
        // Prefer the highest-resolution level that has a positive interval.
        if best
            .as_ref()
            .is_none_or(|(_, best_w, _)| width >= *best_w)
        {
            best = Some((level_idx, width, sb));
        }
    }
    best.map(|(_, _, sb)| sb)
}

/// Extract the storyboard spec from a YouTube watch page HTML document.
pub fn parse_youtube_storyboard_from_html(html: &str) -> Option<Storyboard> {
    let marker = "\"playerStoryboardSpecRenderer\":{\"spec\":";
    let start = html.find(marker)? + marker.len();
    let rest = &html[start..];
    if !rest.starts_with('"') {
        return None;
    }
    let bytes = rest.as_bytes();
    let mut escaped = false;
    let mut end = None;
    for (i, &b) in bytes.iter().enumerate().skip(1) {
        if escaped {
            escaped = false;
            continue;
        }
        if b == b'\\' {
            escaped = true;
        } else if b == b'"' {
            end = Some(i);
            break;
        }
    }
    let end = end?;
    let quoted = &rest[..=end];
    let spec: String = serde_json::from_str(quoted).ok()?;
    parse_youtube_spec(&spec)
}

/// Parse Twitch's VOD storyboard info JSON (`<vod>-info.json`).
pub fn parse_twitch_storyboard_info(text: &str, info_url: &str) -> Option<Storyboard> {
    let value: Value = serde_json::from_str(text).ok()?;
    let arr = value.as_array()?;
    let base = info_url.rsplit_once('/').map(|(dir, _)| dir).unwrap_or("");
    let mut best: Option<(u32, Storyboard)> = None;
    for tier in arr {
        let quality = tier.get("quality").and_then(Value::as_str).unwrap_or("");
        let width = tier.get("width").and_then(Value::as_u64)? as u32;
        let height = tier.get("height").and_then(Value::as_u64)? as u32;
        let total = tier.get("count").and_then(Value::as_u64)? as u32;
        let cols = tier.get("cols").and_then(Value::as_u64)? as u32;
        let rows = tier.get("rows").and_then(Value::as_u64)? as u32;
        let interval_secs = tier.get("interval").and_then(Value::as_u64)?;
        let images = tier.get("images").and_then(Value::as_array)?;
        if width == 0 || height == 0 || total == 0 || cols == 0 || rows == 0 || interval_secs == 0 {
            continue;
        }
        let sheet_urls: Vec<String> = images
            .iter()
            .filter_map(Value::as_str)
            .map(|name| format!("{base}/{name}"))
            .collect();
        if sheet_urls.is_empty() {
            continue;
        }
        let sb = Storyboard {
            width,
            height,
            total_frames: total,
            cols,
            rows,
            interval_ms: interval_secs.saturating_mul(1000),
            sheet_urls,
        };
        let is_high = quality.eq_ignore_ascii_case("high");
        if best
            .as_ref()
            .is_none_or(|(_, b)| is_high && width >= b.width || width > b.width)
        {
            best = Some((width, sb));
        }
    }
    best.map(|(_, sb)| sb)
}

#[cfg(test)]
mod tests {
    use super::*;

    const YT_SPEC: &str = "https://i.ytimg.com/sb/UuPoIBXOttw/storyboard3_L$L/$N.jpg?sqp=abc|48#27#100#10#10#0#default#rs$A|89#45#95#10#10#5000#M$M#rs$B|359#180#95#3#3#5000#M$M#rs$C";

    #[test]
    fn youtube_spec_math_and_sheets() {
        let sb = parse_youtube_spec(YT_SPEC).unwrap();
        assert_eq!(sb.width, 359);
        assert_eq!(sb.height, 180);
        assert_eq!(sb.total_frames, 95);
        assert_eq!(sb.cols, 3);
        assert_eq!(sb.rows, 3);
        assert_eq!(sb.interval_ms, 5000);
        assert_eq!(sb.sheet_urls.len(), 11);
        assert_eq!(
            sb.sheet_urls[0],
            "https://i.ytimg.com/sb/UuPoIBXOttw/storyboard3_L2/M0.jpg?sqp=abc"
        );
        let f0 = sb.frame_at(0.0).unwrap();
        assert_eq!((f0.sheet_index, f0.col, f0.row), (0, 0, 0));
        let f = sb.frame_at(4.9).unwrap();
        assert_eq!(f.frame, 0);
        let f = sb.frame_at(5.0).unwrap();
        assert_eq!((f.frame, f.col, f.row), (1, 1, 0));
        let f = sb.frame_at(50_000.0).unwrap();
        assert_eq!(f.frame, 94);
        assert_eq!(f.sheet_index, 10);
    }

    #[test]
    fn extracts_youtube_spec_from_html() {
        let html = r#"junk"playerStoryboardSpecRenderer":{"spec":"https:\/\/i.ytimg.com\/sb\/x\/storyboard3_L$L\/$N.jpg?s=1|48#27#10#5#2#1000#default#r|359#180#10#5#2#1000#M$M#r"}"#;
        let sb = parse_youtube_storyboard_from_html(html).unwrap();
        assert_eq!(sb.width, 359);
        assert_eq!(sb.sheet_urls.len(), 1);
        assert_eq!(sb.interval_ms, 1000);
        assert!(parse_youtube_storyboard_from_html("no storyboard").is_none());
    }

    #[test]
    fn twitch_info_math() {
        let json = r#"[
          {"count":200,"width":160,"rows":40,"images":["1-low-0.jpg"],"interval":69,"quality":"low","cols":5,"height":90},
          {"count":200,"width":220,"rows":10,"images":["1-high-0.jpg","1-high-1.jpg","1-high-2.jpg","1-high-3.jpg"],"interval":69,"quality":"high","cols":5,"height":124}
        ]"#;
        let sb = parse_twitch_storyboard_info(json, "https://cdn.example/storyboards/1-info.json").unwrap();
        assert_eq!(sb.width, 220);
        assert_eq!(sb.total_frames, 200);
        assert_eq!(sb.sheet_urls.len(), 4);
        assert_eq!(sb.sheet_urls[3], "https://cdn.example/storyboards/1-high-3.jpg");
        assert_eq!(sb.interval_ms, 69_000);
        let f = sb.frame_at(69.0).unwrap();
        assert_eq!((f.frame, f.sheet_index, f.col, f.row), (1, 0, 1, 0));
        let f = sb.frame_at(70.0 * 69.0).unwrap();
        assert_eq!(f.sheet_index, 1);
        let f = sb.frame_at(999_999.0).unwrap();
        assert_eq!(f.frame, 199);
        assert_eq!(f.sheet_index, 3);
    }
}

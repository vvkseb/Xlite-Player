# Twitch HLS test fixtures

All URLs are replaced with `*.invalid` placeholders and tokens/signatures are removed.

- `no_ads.m3u8` — real anonymised MPEG-TS media playlist captured on 2026-12-30 from a live Twitch channel (sanitized). It follows the verified format: `EXT-X-DATERANGE`, `EXT-X-PROGRAM-DATE-TIME`, `EXT-X-MEDIA-SEQUENCE`, absolute segment URLs and `EXT-X-TWITCH-PREFETCH` lines.
- `no_ads_fmp4.m3u8` — real anonymised fMP4 media playlist (`EXT-X-VERSION:6`, `EXT-X-MAP`, `.mp4` segments) captured on 2026-12-30 from another live Twitch channel (sanitized).
- `preroll_ads.m3u8`, `midroll_ads.m3u8`, `long_break_*.m3u8` — hand-built fixtures using the same verified Twitch playlist format (`EXTINF,Amazon` titles and `CLASS="twitch-stitched-ad"` / `ID="stitched-ad-..."` date ranges). A four-minute capture across popular live channels on 2026-12-30 did not observe an ad break, so these ad markers are synthetic.

No code or assets were copied from the unlicensed `HyperFinal/Twitch-Retold-*` repository.

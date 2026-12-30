# Xlite Player

A lightweight, single-file native YouTube browser with experimental Twitch and Kick support, built with Rust (`eframe`/`egui` + `wgpu`), embedded `libmpv`, `yt-dlp`, and `Deno`. No WebView2, no Electron, and no browser engine: videos and streams play inside the app.

The UI has a 52 px header, a collapsible icon sidebar (☰ or **Ctrl+B**, 216 px expanded / 64 px collapsed, automatically collapsed under 900 px), a segmented **YouTube | Twitch | Kick** switch, centred search pill, filter chips, shared platform cards, and a player layout with controls, title row and a 340 px Up Next column (moved below under 1000 px).

## Install (Windows)

Download and run `Xlite-Player-Setup-1.0.0.exe` from the Releases page.

- Per-user install, no administrator rights needed: `%LOCALAPPDATA%\Programs\Xlite Player`.
- Includes Xlite Player, `libmpv-2.dll`, README, licence and notices.
- **Internet is required during setup:** setup downloads **yt-dlp 2026.12.12** and **Deno v2.9.10** from their official GitHub releases into `{app}\tools` and verifies their published SHA-256 checksums. If a download or checksum fails, setup offers Retry or Cancel and does not finish with a missing add-on.
- Upgrading keeps an existing `tools\yt-dlp.exe` or `tools\deno.exe` and does not download it again.
- Uninstalling removes the program and `tools` while keeping your data in `%APPDATA%\dev.ytlite.desktop`.
- **Windows SmartScreen warning:** the installer is unsigned, so Windows may show *"Windows protected your PC"*. Click **More info → Run anyway**.
- A Start menu shortcut is created; a desktop shortcut is an optional unchecked task. The finish page offers to launch Xlite Player.

The installed build includes `libmpv-2.dll` and puts `yt-dlp.exe` and `deno.exe` in `tools\` beside `Xlite Player.exe`. No setup dialog appears at startup. If `yt-dlp`, Deno or `libmpv-2.dll` is missing (for example removed by antivirus), Xlite Player shows a short message asking you to run the installer again. Development builds can still use `tools\` beside the exe or tools found on `PATH`.

In **Settings → Installed components**, installed yt-dlp/Deno versions are shown with one **Check for updates** button. It checks GitHub releases only when clicked and offers **Update** (`yt-dlp -U`, `deno upgrade`).

## Features

- **Home feed:** **Recommended** (personalized locally from watch history, bookmarks and subscriptions using YouTube's related-video graph and topic search) and **Subscriptions** (YouTube RSS with `yt-dlp` fallback, max 2 processes at once).
- **In-app player (`libmpv`):** seek bar, **snapshot previews on hover/scrub** (YouTube and Twitch storyboards), volume, speed cycling, fullscreen (`F` or double-click), and an **Up Next** related-videos column with **Autoplay**.
- **YouTube reliability and bot checks:** YouTube first tries the faster `visionos` yt-dlp client, then automatically retries once with the default client if needed. The faster attempt does **not** bypass YouTube's “Sign in to confirm you're not a bot” check; when both attempts fail, the player explains the check with **Retry** and **Open YouTube cookies settings**.
- **Shorts & Live:** dedicated **Shorts** and **Live** views plus **Videos / Live / Shorts** channel tabs. Cards distinguish `● LIVE`, `UPCOMING`, past `STREAM`, `SHORTS`, VOD and clip content.
- **Channel pages:** browse **Videos**, **Live** and **Shorts**, and subscribe/unsubscribe.
- **Search:** load more results, sort, and hide Shorts in regular grids.
- **Recommendation controls:** right-click or `⋮` a Recommended card for **Not interested** or **Don't recommend channel**; restore/reset filters in **Settings**.
- **Google Takeout `subscriptions.csv` import & export (no OAuth/login):**
  1. Open [Google Takeout](https://takeout.google.com/settings/takeout/custom/youtube) and export your YouTube subscriptions.
  2. In Xlite Player → **Subscriptions** → **Import subscriptions.csv**.
  3. Export your local list anytime with **Export CSV**.
- **Resume playback:** watch-later positions are saved locally so long videos resume where you left off.
- **Configurable settings:** max resolution (`720p`–`2160p` / `Best`), buffer cache size (`16` / `24` / `48` / `96` / `Auto` or custom MiB), resume playback, extra `mpv` flags, YouTube cookies, and Twitch ad-filter toggle.
- **Twitch (experimental, no login):** **Live** recommended streams, **Following**, **Videos**, **Clips**, **History** and channel pages with **Live / Videos / Clips** tabs. Live streams, VODs and clips play in the embedded player. No login, OAuth or chat.
- **Kick (experimental, no login):** **Live** grid, channel **search**, local **Following** and **History**. Live Kick streams play in the embedded player using a fresh playback URL on every play. Kick VOD/clip playback is not enabled yet. No login, OAuth or chat.

## Platform notes and risks

- Twitch and Kick use **unofficial endpoints** that can change or block requests at any time. Twitch may require a client-integrity token that a browserless app cannot produce, so anonymous playback could stop working. Kick may be blocked by Cloudflare bot protection; Xlite Player does not use a webview or challenge-bypass code.
- No Twitch or Kick request is made until that platform tab is opened.
- **Twitch ad filtering removes ad segments; it does not replace them.** During an ad break playback pauses/buffers and shows *“Ad break, waiting for the stream”*. It is **not** “ad-free and seamless”. You can turn it off in **Settings → Playback**.
- **Blocking ads and using unofficial endpoints breaks Twitch's Terms of Service, and streamers earn nothing from filtered ads.**
- No Kick ad filter is implemented in this version.
- Twitch channel names and URLs are validated (`[a-z0-9_]`, up to 25 characters). Offline or misspelled channels show a clear message.
- Channel pages, follows, history and settings are stored locally in `data.json`.

## Keyboard Shortcuts

- `/` — Focus search bar
- `Ctrl+B` — Toggle the collapsible sidebar (or use the ☰ button)
- Click thumbnail or title — Play in the in-app player
- `F` / double-click — Fullscreen
- `Space` — Play/pause
- `←` / `→` — Seek −10s / +10s on finite media
- `M` — Mute/unmute
- Right-click or `⋮` — Play, Audio only, Open channel, Copy URL, Bookmark/Follow, Subscribe, Not interested, Remove from history

## Graphics Backend Options

On Windows, Xlite Player defaults to **DirectX 12** (bypassing Vulkan, which can crash on older Intel UHD drivers). Override from the command line or a shortcut target:

- `Xlite Player.exe --gl` — OpenGL (often lower RAM on integrated Intel graphics, e.g. ~138 MB)
- `Xlite Player.exe --dx12` — Force DirectX 12
- `Xlite Player.exe --vulkan` — Opt in to Vulkan

## Build from Source

Requirements: Rust toolchain, Windows, Inno Setup 6 for the installer.

```powershell
cd native
cargo test
cargo build --release
```

Release binary: `native/target/release/xlite-player.exe`.

To build the Windows installer and checksums (requires a clean git tree):

```powershell
powershell -ExecutionPolicy Bypass -File installer\release.ps1 -LibMpv "path\to\libmpv-2.dll"
```

Output: `dist\Xlite-Player-Setup-<version>.exe` and `dist\SHA256SUMS.txt`.

## Data Locations (Windows)

- Subscriptions, history, bookmarks, follows, Twitch/Kick history and settings: `%APPDATA%\dev.ytlite.desktop\data.json`
- Logs and watch-later positions: `%LOCALAPPDATA%\dev.ytlite.desktop\`
- Tools and libraries: `tools\` beside `Xlite Player.exe` (`yt-dlp.exe`, `deno.exe`, and optionally `libmpv-2.dll`); development builds may also find tools on `PATH`.

## Licence

Xlite Player is free software: you can redistribute it and/or modify it under the terms of the **GNU General Public License v3.0**. See [`LICENSE`](LICENSE) and [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md).

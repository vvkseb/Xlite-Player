# Third-Party Licence Notices

Xlite Player is released under the GNU General Public License, version 3 (`GPL-3.0`); see [`LICENSE`](LICENSE). The installer bundles Xlite Player, `libmpv-2.dll`, README, licence, notices and third-party licence texts; it downloads yt-dlp and Deno during setup from their official GitHub releases. The portable/development package may also contain those tools. The exact versions below were read from the binaries.

Full licence texts are in [`LICENSES/`](LICENSES/).

## libmpv / mpv

- **File:** `libmpv-2.dll`
- **Version:** `v0.42.0-269-gafd386480` (Windows file/version metadata)
- **Copyright:** Copyright © 2000–2026 mpv/MPlayer/mplayer2 projects
- **Licence:** GNU General Public License, version 2 or later (`GPL-2.0-or-later`), as stated by the DLL's own version metadata. The DLL also includes FFmpeg libraries such as libavcodec/libavformat, which are distributed under their compatible LGPL/GPL terms.
- **Corresponding source:** mpv source for the exact revision is available at <https://github.com/mpv-player/mpv/tree/afd386480>. FFmpeg source is available at <https://ffmpeg.org/download.html>.
- **Licence text:** [`LICENSES/GPL-2.0.txt`](LICENSES/GPL-2.0.txt)

If you redistribute this package, retain this notice and comply with the GPL source-availability requirements for mpv and any GPL/LGPL libraries linked into this libmpv build.

## yt-dlp

- **File:** `tools/yt-dlp.exe` (downloaded by the Xlite Player installer during setup; not shipped inside the installer payload)
- **Release:** `yt-dlp 2026.12.12` from <https://github.com/yt-dlp/yt-dlp/releases/tag/2026.12.12> (`stable@2026.12.12`, revision `0a046790f`, `win_exe` build reported by `yt-dlp --verbose`).
- **Licence:** The Unlicense for yt-dlp itself. See [`LICENSES/Unlicense-yt-dlp.txt`](LICENSES/Unlicense-yt-dlp.txt).
- **Bundled runtime/libraries reported by the executable:** Python 3.14.11, OpenSSL 3.5.10, Cryptodome 3.24.2, brotli 1.2.1, certifi 2026.11.20, curl_cffi 0.17.0, mutagen 1.48.1, requests 2.34.2, sqlite3 3.50.4, urllib3 2.8.0, websockets 17.4, and yt_dlp_ejs 0.9.0.

### GPL component in yt-dlp.exe

`mutagen` 1.48.1 is bundled by the official `win_exe` build and is licensed under `GPL-2.0-or-later`. Its source is available at <https://github.com/quodlibet/mutagen>. The GPLv2 text is included in [`LICENSES/GPL-2.0.txt`](LICENSES/GPL-2.0.txt).

Other bundled components remain under their respective upstream licences:

- Python 3.14.11 — Python Software Foundation Licence; text in [`LICENSES/Python-3.14.txt`](LICENSES/Python-3.14.txt)
- OpenSSL 3.5.10 — Apache License 2.0
- Cryptodome 3.24.2 — BSD-2-Clause
- brotli 1.2.1 — MIT
- certifi 2026.11.20 — MPL-2.0
- curl_cffi 0.17.0 — MIT
- requests 2.34.2 — Apache License 2.0
- urllib3 2.8.0 — MIT
- websockets 17.4 — BSD-3-Clause
- sqlite3 3.50.4 — public domain
- yt_dlp_ejs 0.9.0 — see the yt-dlp-ejs project licence

## Deno

- **File:** `tools/deno.exe` (ZIP downloaded and extracted by the Xlite Player installer during setup; not shipped inside the installer payload)
- **Release:** `Deno v2.9.10` from <https://github.com/denoland/deno/releases/tag/v2.9.10>; `deno 2.9.10 (stable, release, x86_64-pc-windows-msvc)`; V8 `15.8.62.23-rusty`; TypeScript `6.0.3`.
- **Copyright:** Copyright 2018–2026 the Deno authors.
- **Licence:** MIT. Text in [`LICENSES/MIT-Deno.txt`](LICENSES/MIT-Deno.txt).
- Deno's embedded V8 and TypeScript components retain their own upstream licences (BSD-3-Clause for V8 and Apache-2.0 for TypeScript).

## Twitch endpoint and ad-filtering ideas

Twitch endpoint and HLS ad-filtering behaviour in `native/src/twitch.rs` and `native/src/twitch_hls.rs` is based on ideas ported from:

- **Streamlink** (`src/streamlink/plugins/twitch.py`) — BSD-2-Clause. Copyright (c) Streamlink contributors. <https://github.com/streamlink/streamlink>
- **TwitchAdSolutions** — MIT License. Copyright (c) 2021 pixeltris. <https://github.com/pixeltris/TwitchAdSolutions>

No source code or assets were copied from `HyperFinal/Twitch-Retold-*` (that repository has no source code and no licence).

## Kick

Kick support uses unofficial Kick endpoints described in `native/src/kick.rs`. These endpoints can change or block requests, and use of them may break Kick's terms of service. No third-party Kick library or source code is bundled for this integration.

## Source and licence links

- mpv: <https://github.com/mpv-player/mpv>
- FFmpeg: <https://ffmpeg.org/>
- yt-dlp: <https://github.com/yt-dlp/yt-dlp>
- mutagen: <https://github.com/quodlibet/mutagen>
- Deno: <https://github.com/denoland/deno>
- GNU GPLv2: <https://www.gnu.org/licenses/old-licenses/gpl-2.0.html>

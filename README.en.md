<picture>
  <source media="(prefers-reduced-motion: reduce)" srcset="docs/brand/banner-still.webp">
  <img src="docs/brand/banner.webp" width="100%" alt="Kecks Replay">
</picture>

<p align="center">
  Saves the last seconds of your game. No account, no cloud, no subscription.
</p>

<p align="center">
  <a href="https://github.com/KecksKruemmel/kecks-replay/releases/latest/download/Kecks-Replay-Setup.exe"><img src="docs/brand/dl_blau_en.webp" height="46" alt="Download Kecks Replay"></a>
  <a href="https://discord.gg/bPB3p9ranD"><img src="docs/brand/discord.webp" height="46" alt="Discord"></a>
</p>

<p align="center"><a href="README.md">Deutsch</a> · English</p>

I used Medal before, but all I wanted was the last 30 seconds, not another social network running in the background. So I built the part I actually need.

![The window with all clips](docs/fenster.png)

## How it works

Start a game, that's it. Kecks Replay notices the game and keeps the last seconds in memory. Nothing is written to disk until you press a key.

| Key | |
|---|---|
| `F8` | save a clip |
| `F7` | in-game menu |
| `F9` | start and stop a long recording |
| `F10` | screenshot |

<p align="center"><img src="docs/overlay.png" alt="In-game cards and menu" width="820"></p>

## What it does

* 10 seconds to 5 minutes back, up to 4K and 120 fps
* Your graphics card encodes the video in HEVC, AV1 or H.264
* Separate audio tracks for game, microphone and voice chat
* **CS2:** clips itself when you get 3 or more kills in a round, you can change the number
* Watch, trim, rename and star clips in the app
* Shrinks a clip to under 10 MB for Discord, then just paste it into the chat
* Vertical format for Shorts and TikTok
* Small “Kecks Replay” watermark in the top right, can be turned off in the settings
* 12 themes and six languages, English included

It finds games from Steam, Epic, Xbox, EA, Riot, GOG, Rockstar and Ubisoft, plus Minecraft, Roblox and FiveM. You can add others in the settings.

It records the window with the normal Windows capture API, does not hook into the game and reads no memory. CS2 kills come from Game State Integration, Valve's official interface.

## Install

Run [`Kecks-Replay-Setup.exe`](https://github.com/KecksKruemmel/kecks-replay/releases/latest/download/Kecks-Replay-Setup.exe). It installs for your account only, no admin rights needed. To update, run the new setup. There is also a [portable exe](https://github.com/KecksKruemmel/kecks-replay/releases/latest/download/Kecks-Replay.exe).

The files are not signed, so Windows may warn you the first time. Checksums are in `SHA256SUMS`.

## Good to know

* Voice chat recording is off by default. If you turn it on, tell your friends first.
* If the PC crashes during a long recording in HEVC, that recording is lost. H.264 and AV1 survive up to shortly before the crash.
* Windows 10 always draws a yellow border around captured windows. There the app records the screen and cuts out the game instead. The mouse cursor is missing from those clips, and notifications on top of the game can end up in them.
* I only tested it on Windows 11 with an AMD card (RX 7900 XTX).
* The app never goes online. It only listens on `127.0.0.1:12773` for CS2.

## Build it yourself

```bat
cargo test
cargo build --release -p kecks-replay
cargo build --release -p kecks-replay-setup
```

## License

[MIT](LICENSE)

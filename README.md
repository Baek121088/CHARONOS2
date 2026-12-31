<p align="center"><img src="assets/icon.png" width="84" alt=""></p>

<h1 align="center">CHARONOS 2</h1>

<p align="center">
  <b>Step through a shot frame by frame. Draw on it. Put two takes side by side.</b><br>
  A free, open-source review tool for animators on Windows, written in Rust.
</p>

<p align="center">
  <a href="https://github.com/Baek121088/CHARONOS2/releases/latest"><img alt="download" src="https://img.shields.io/github/v/release/Baek121088/CHARONOS2?label=download&color=5f7c66"></a>
  <img alt="Windows 10/11" src="https://img.shields.io/badge/Windows-10%20%7C%2011-444">
  <a href="LICENSE"><img alt="Apache 2.0 License" src="https://img.shields.io/badge/license-Apache%202.0-444"></a>
  <a href="https://discord.gg/YERpe9RBXU"><img alt="Discord" src="https://img.shields.io/badge/Discord-join-5865F2?logo=discord&logoColor=white"></a>
  <a href="https://www.youtube.com/@BAEK_19nm"><img alt="YouTube" src="https://img.shields.io/badge/YouTube-BAEK__19nm-FF0000?logo=youtube&logoColor=white"></a>
</p>

<p align="center"><b>English</b> · <a href="README.ko.md">한국어</a></p>

![A fox hops across the CHARONOS viewer while notes appear on the frames](docs/images/playing.webp)

<p align="center"><sub>The real program, stepping through a small animation made for this page.</sub></p>

## Why CHARONOS

**Every frame counts.** Step with the arrow keys, loop a range, slow playback down to
0.25×, and see on the timeline which frames carry a drawing.

**Draw right on the shot.** Pencil, arrows, shapes and text stay on the frame you
drew them on until the next drawing. You can also draw outside the picture.

**Onion skin for your drawings.** See the drawings before and after in colour while
you sketch the one between.

**Compare takes on one canvas.** Two or four videos side by side, or all of them
spread over a board. Zoom and draw across them as if they were one picture.

**Hand it over in any format.** MP4 (H.264, H.265, AV1), ProRes, DNxHR, GIF, pictures
and sound, with your markup and frame numbers burnt in if you like.

**It is yours.** Apache 2.0 licence, no account, no tracking. It goes online only to
look for updates and to download videos you ask for.

![The CHARONOS window with a shot, an arc and notes drawn on it](docs/images/editor.webp)

| Compare a rough with the final | Onion skin while you draw |
| --- | --- |
| ![A finished shot next to its pencil rough](docs/images/compare.webp) | ![Three drawings of a fox, the earlier in red and the later in blue](docs/images/onion.webp) |
| **Composition grids** | **Export** |
| ![A golden spiral over the shot](docs/images/grid.webp) | ![The export window with its formats](docs/images/export.webp) |

## Who it is for

| You are | CHARONOS helps you |
| --- | --- |
| **An animator** | check arcs, spacing and timing frame by frame |
| **A lead or director** | draw corrections on the frame they belong to and send them back as a video |
| **A student** | study reference with grids, edges and frame differences |
| **A 2D artist** | rough out drawings over a video with onion skin |

## What is in it

| | |
| --- | --- |
| **Playback** | frame stepping, range loop, 0.25× to 2× speed, sound, full screen, window on top |
| **Markup** | pencil, pen, highlighter, eraser, text, arrow, line, rectangle, circle, box and lasso selection, undo |
| **Notes** | a note or bookmark on any frame |
| **Grids** | 12 guides, among them thirds, golden spiral, perspective and safe area |
| **Analysis** | previous frame overlay, frame difference, edges |
| **Export** | video, GIF, PNG, JPEG, TIFF, WebP, WAV, FLAC, MP3, M4A; playblast; FSR 1 upscaling |
| **Projects** | folders, autosave, and packages that carry their videos |
| **Languages** | 한국어, English, 日本語, 简体中文 |

## Download

**[Get the latest version](https://github.com/Baek121088/CHARONOS2/releases/latest)**

- **`CHARONOS-Setup.exe`** (recommended) installs CHARONOS and lets you choose the
  language and first settings.
- **`Charonos-Player-Windows-x64.zip`** needs no installation: unzip it and start
  `Charonos-Player.exe`.

You need Windows 10 or 11, 64-bit, and OpenGL 2.0 or later.

> [!NOTE]
> CHARONOS 2 is still in development: expect rough edges and keep copies of your work.
> The program is not code-signed, so Windows may ask before it starts.

Coming from [CHARONOS 1](https://github.com/Baek121088/CHARONOS)? Its development has
ended and continues here.

## First review in five steps

1. **Ctrl+O** – open a video, or drop it on the window.
2. **← →** – step through the frames, **Space** to play.
3. **P** – draw on the frame. **A** is the arrow, **T** the text.
4. **Shift+O** – turn on the onion skin.
5. **Ctrl+E** – export it with your markup.

Every shortcut can be changed in the settings (**Ctrl+,**).

<details>
<summary>More shortcuts</summary>

| Key | Does |
| --- | --- |
| Shift+← / Shift+→ | skip several frames |
| Home / End | first or last frame |
| Shift+R | loop the range |
| , / . | previous or next drawing |
| V, P, E, T, A, L, R, C | select, pencil, eraser, text, arrow, line, rectangle, circle |
| H | show or hide the markup |
| K / N | bookmark, note on this frame |
| F / Shift+F / F11 | fit, viewer only, full screen |
| Ctrl+Z / Ctrl+Y | undo, redo |

</details>

## Community

- **[Discord](https://discord.gg/YERpe9RBXU)** – questions, ideas, show your work
- **[YouTube](https://www.youtube.com/@BAEK_19nm)** – videos
- **[Issues](https://github.com/Baek121088/CHARONOS2/issues)** – bugs and requests

## Build from source

Needs [Rust](https://rustup.rs) and the Visual Studio C++ build tools.

```
cargo run --release --locked      # start it
cargo test --release --locked     # tests
```

To make the files of a release, put
[yt-dlp.exe](https://github.com/yt-dlp/yt-dlp/releases) into this folder first:

```
powershell -ExecutionPolicy Bypass -File build.ps1
```

## License

CHARONOS 2 is free and open source under the [Apache License 2.0](LICENSE). The
libraries and fonts it is built with are listed in
[THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt). Releases come with yt-dlp, a
separate program under GPL-3.0 or later ([yt-dlp-LICENSE.txt](yt-dlp-LICENSE.txt)).

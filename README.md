<div align="center">

<h1>
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="brand/logo/motive-horizontal-dark.svg">
  <img src="brand/logo/motive-horizontal.svg" alt="MOTIVE" height="76">
</picture>
</h1>

### Your production. Your machine.

A native production studio for macOS: capture, compose, mix, record and stream with one local engine,<br>
from the app, the command line or your AI agent.

![Status](https://img.shields.io/badge/status-experimental-D9822B)
[![License](https://img.shields.io/github/license/luisfarfan/motive?color=0F967B)](LICENSE)
![Platform](https://img.shields.io/badge/platform-macOS%20·%20Apple%20silicon-0F967B)

[**What it does**](#what-it-does-today) · [**Build it**](#build-it) · [**CLI and MCP**](#one-engine-three-controls) · [**What is verified**](#what-is-verified) · [**Docs**](#documentation)

<picture><source media="(prefers-color-scheme: dark)" srcset="docs/assets/readme/studio-dark.webp"><img src="docs/assets/readme/studio-light.webp" alt="The MOTIVE studio: live preview, scenes, layers, audio mixer and outputs, with a generated demo production" width="100%"></picture>

<sub>The real app with a demo production. The footage was generated for this page. The interface is in Spanish for now.</sub>

</div>

> **MOTIVE is an experimental developer preview.** You build it from source; nothing is published to download. It is not
> a replacement for OBS Studio, and it is not ready for production or for public streaming. [What is verified](#what-is-verified)
> says exactly where it stands.

## See it run

<img src="docs/assets/readme/program.gif" alt="Program output: a countdown fades into a scene with a picture-in-picture, and a lower third slides in and fades out" width="100%">

<sub>A recording made by MOTIVE: a running countdown, a 700 ms fade between scenes, a picture-in-picture and an animated
lower third. The commands came from the CLI. Shown here as a smaller GIF of the 1080p30 file.</sub>

## What it does today

| | |
| --- | --- |
| **Captures** | A window, an app, a display or a camera, through the official OBS modules. Nothing is selected for you. |
| **Composes** | Scenes with reusable sources and layers you drag, resize and order on the canvas, with undo. |
| **Mixes** | Microphone, app or desktop audio, each with gain, mute and real peak and RMS meters. |
| **Animates** | Text, images, video, countdowns, alerts and lower thirds, with fades, slides and scale. |
| **Frames for both shapes** | 16:9 and 9:16 with their own layouts, at 540p, 720p or 1080p and 30 or 60 fps. You produce one at a time. |
| **Records and streams together** | MKV and RTMP run at once with their own encoders. Stopping one leaves the other running. |
| **Uses the hardware** | Apple VideoToolbox H.264 when it is available, x264 when it is not. |
| **Says what failed** | A lost source or device is reported and waits for you. MOTIVE never restarts an output on its own. |

<img src="docs/assets/readme/layouts.webp" alt="The same scene recorded in 16:9 and in 9:16, with a layout for each" width="100%">

<sub>One scene and two layouts: frames from two recordings, 1920 × 1080 and 1080 × 1920.</sub>

## One engine, three controls

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/readme/engine-dark.svg">
  <img src="docs/assets/readme/engine-light.svg" alt="Desktop, CLI and MCP drive one Rust production core, which uses libobs to capture, mix and encode, and writes an MKV recording and an RTMP stream" width="100%">
</picture>

The app owns the production. The CLI and MCP connect to it over a local socket, so a change made by your agent appears in
the window, and the other way round. MCP carries commands and state, never video.

```sh
M=target/Motive.app/Contents/MacOS/motive

$M ctl '{"op":"status"}'
$M ctl '{"op":"configure_transition","transition":{"kind":"fade","duration_ms":700}}'
$M ctl '{"op":"start_output","target":"recording"}'
$M ctl '{"op":"stop_output_target","target":"recording"}'
```

To give an agent the same controls, add MOTIVE to your MCP client with the absolute path of your checkout:

```json
{
  "mcpServers": {
    "motive": {
      "command": "/absolute/path/to/motive/target/Motive.app/Contents/MacOS/motive",
      "args": ["mcp"]
    }
  }
}
```

Agents can never read a stream key or write to a path of their choice. A stream to an outside destination starts only after you
confirm it in the app. The [operating guide](docs/guide.md#one-production-three-controls) lists every command and tool.

## Build it

You need a Mac with Apple silicon, Xcode with the Metal toolchain, Rust, Python 3 and about 4 GB of free space.

```sh
git clone https://github.com/luisfarfan/motive.git
cd motive
python3 scripts/bootstrap.py   # OBS Studio 33.0.1 and SIMDe, pinned and verified, into .deps/
python3 scripts/bundle.py      # builds target/Motive.app
open target/Motive.app
```

Then make a first recording:

1. The built-in pattern is already on the canvas. Add a window or a camera with **Añadir fuente**.
2. Open the settings beside **Audio** to add a microphone or a test tone, and watch the meters.
3. Press **Grabar**. Stop it in **Salidas → Grabación MKV → Detener**. The file is in `var/recordings/`.

The build targets macOS 15 and has been exercised on macOS 27.2 only. Keep the app inside the checkout, because it links to
`.deps/`. Rebuilding can make macOS ask for permissions again; the [guide](docs/guide.md#get-started) explains how to avoid it.

## What is verified

Each result belongs to one binary and one scenario, on one Mac (Apple M5 Pro). Receivers were local unless it says otherwise.

| Checkpoint | Result | Scope |
| --- | --- | --- |
| **C8.2**, Nov 20, 2026 | One hour of a windowed game with its app audio. MKV and RTMP decoded in full, with no unexplained freezes, output drops or clipping | Supports supervised private trials of that scenario |
| **C7**, Nov 19, 2026 | Three one-hour sessions: 1080p60 gaming, 1080p30 podcast and talk. Six files decoded; worst A/V offset 67 ms, worst drift 14.258 ms per hour | **Acceptance blocked.** A light game and a generated guest, local receivers. The first podcast attempt failed and is kept; the talk's RTMP packet count is inconclusive |
| **C7 follow-up** | One private three-minute YouTube trial, with picture and tone confirmed remotely by its owner | One observation; the remote file was not decoded |
| **H17 B10**, Nov 18, 2026 | **Beta not accepted.** A captured external window can freeze when focus changes | Blocks the beta |
| **H22** | Isolated browser overlays work in a laboratory | Not in the app |

**Still blocked:** "personal stream ready", public streaming and distribution. Hourly physical audio and video drift is not
proven, Spaces has one verified round trip, capturing a browser is not verified, the last packets of an output are not always accounted for, and
the app is not notarized.

Failed runs stay on record beside the passes: [H21 acceptance](docs/h21-c8-verification.md) ·
[H17 matrix](docs/h17-production-reliability.md) · [full verification history](docs/verification-history.md).

### Limits by design

8 scenes, 16 sources, 32 layers and 4 videos. One recording and one stream, with no simultaneous multistreaming. The preview
copies frames through the CPU. Imported video plays without its sound.

## Documentation

| | |
| --- | --- |
| **Use it** | [Operating guide](docs/guide.md) · [First supervised stream](docs/h21-first-stream.md) · [Show Control](docs/h14-show-control-contract.md) |
| **Integrate** | [Overlays](docs/h11-overlay-ui-contract.md) · [Audio](docs/h10-audio-ui-contract.md) · [Outputs](docs/h13-output-contract.md) · [Video and audio](docs/h13-video-audio-contract.md) |
| **Understand** | [Architecture](docs/ui-architecture.md) · [Decisions](docs/decisions.md) · [Roadmap](docs/plan.md) · [Verification history](docs/verification-history.md) |

Project notes and decisions are mostly in Spanish.

## Contributing

Start with [AGENTS.md](AGENTS.md) and [the plan](docs/plan.md). `cargo test --locked` checks the code; media changes also need
a decoded recording as evidence, as the [verification history](docs/verification-history.md#verification) describes. Never
commit recordings, device lists or stream keys. If you find a security problem, please do not describe it in a public issue:
contact the maintainer through their GitHub profile first.

## Related projects

[FORJEN](https://github.com/luisfarfan/forjen) holds the code that people and agents write to a standard.
[AEGIS](https://github.com/luisfarfan/aegis) gives agents access to APIs without the keys.
[PRISM UI](https://github.com/luisfarfan/prism-ui) is a design system for native Rust apps; MOTIVE does not use it. Each
stands alone.

## License

[GPL-3.0-or-later](LICENSE). MOTIVE is built on [OBS Studio](https://github.com/obsproject/obs-studio) and
[GPUI Kit](https://github.com/longbridge/gpui-kit), and thanks their communities.
[Third-party notes](docs/third-party.md).

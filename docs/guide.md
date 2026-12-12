# Operating guide

How to build, run and control MOTIVE today. The short version is in the [README](../README.md); what each behaviour was
verified against is in the [verification history](verification-history.md).

## Capabilities and their implementation

| | Capability | Implementation |
|---|---|---|
| 🪟 | Screen capture | Explicit Window, Application-on-display and Display through the official OBS ScreenCaptureKit module |
| 📷 | Camera input | Explicit camera selection through the official OBS AVFoundation module |
| 🎙️ | Global audio mixer | Microphone, controlled tone and explicitly selected application or desktop audio; independent gain/mute, peak/RMS and per-input recovery |
| 🎬 | Independent outputs | Concurrent H.264/AAC MKV + loopback RTMP, separate encoder pairs/profiles, stop, duration, errors and recovery per destination |
| 🎨 | Scene editor | Multiple scenes and reusable sources; layer position, size, visibility and order; editable original overlays |
| 🧩 | Overlay engine | Native text, managed images/video, shapes, widgets and original presets; per-layer fade/slide/scale through GPUI, CLI and MCP |
| ↔️ | Production video | 540p, 720p or 1080p composition at 30/60 FPS, landscape/portrait; independent layouts retain their 960 × 540 / 540 × 960 design coordinates |
| 🔌 | Source recovery | Delivery diagnostics, optional safe-scene Cut, bounded failure handling and explicit idle reconnection |
| 🤖 | Agent control | Local MCP and CLI commands, shared state and structured errors |
| 💾 | Project state | Capture modes and safe-scene policy use v6; v1–v5 retain their contracts and stable scene/source/layer IDs |

## Get started

You need an Apple Silicon Mac, Xcode with the Metal toolchain, Rust/Cargo and Python 3. FFmpeg/ffprobe are needed for the media verification scripts.

The development environment has been exercised on **macOS 27.2**, Apple M5 Pro, Rust 1.99.1 and Python 3.13.15. The binary targets macOS 15.0+, but that entire OS range has **not** been tested. Allow roughly 4 GB for dependencies and build artifacts.

```sh
git clone https://github.com/luisfarfan/motive.git
cd motive
python3 scripts/bootstrap.py
python3 scripts/bundle.py
open target/Motive.app
```

The bootstrap fetches pinned, checksum-verified **OBS Studio 33.0.1** and its full source tree, plus **SIMDe 0.8.2**, into `.deps/`. It does not install global packages. Cargo.lock pins **GPUI Kit 0.10.0** and its **GPUI 0.3.12** dependency.

**Keep this development app in the checkout.** The command above creates an ad-hoc-signed bundle that links to `.deps/` using local paths. H14 also provides a separate [self-contained app builder](h14-portable-app.md), with dependencies and import tools inside the bundle. Local signed builds have run outside the checkout; notarization and testing on another Mac remain open. No installer or release is published. Launch the bundle rather than `cargo run` so the official muxing helper is in the expected location.

Ad-hoc rebuilds change the code identity and can require macOS permissions again. If you already have a local Apple Development identity, use `python3 scripts/bundle.py --sign-identity "YOUR_EXISTING_IDENTITY"` for a stable development identity. The script never creates certificates or changes the keychain. Close Motive before rebuilding.

### Make your first recording

1. Start with the built-in pattern. For an owned capture fixture, open **Mi producción → Abrir ventana controlada**, then select it from **Añadir fuente → Ventana**.
2. Add a window or webcam from **Añadir fuente**. Use the settings icon beside **Audio** to add a physical microphone or **Añadir tono de prueba**. **Consultar aplicaciones y pantallas** lists system-audio choices. Complete normal macOS permissions and select only content you intend to capture.
3. Check the live preview, channel peak/RMS and master meters. Gain applies on fader release; **Silenciar** keeps the input meter visible while removing its contribution to the master. A suspended window capture needs attention: make the selected window visible and check that its actual content advances before starting outputs. Suspension alone does not identify which macOS window-management feature caused it.
4. Click **Grabar**, then open **Salidas → Grabación MKV → Detener → Confirmar**. Wait until that destination finishes; recordings are saved under `var/recordings/`. **Salidas** shows each destination's status, duration and error. **Perfiles de salida** manages recording/streaming encoding settings; prepare the profiles and loopback receiver before using **Transmitir** alongside recording.
5. While idle, set resolution/FPS in **Preferencias y diagnóstico** and switch **16:9 / 9:16**. Use **Mi producción → Guardar proyecto / Restaurar proyecto guardado** for the composition; use **Guardar mixer / Restaurar mixer** in Audio for its separate store.

Window restoration requires a unique application bundle ID and window title; ambiguous or missing matches need an explicit selection. Camera and microphone selections use device UIDs. No capture device is selected automatically at launch. The global Audio Mixer has its own store (`save_audio_mixer` / `load_audio_mixer`): v1 remains supported; system-audio inputs require v2. Project v3/v4/v5 and output profiles v1 remain separate.

Outputs default to **Apple VideoToolbox hardware H.264** when available, with x264 fallback before each output starts. Recording and RTMP use independent H.264/AAC encoder pairs on the same composition and audio mix. Each destination snapshots its selected encoder/bitrate/CBR/keyframe/reordering profile at start. Resolution/FPS belong to the production and can change only while its resources are idle. `video_capabilities`, `output_capabilities`, `output_profiles` and `outputs` report configuration and observed state. See the [canvas/audio contract](h13-video-audio-contract.md) and [output contract](h13-output-contract.md). A 60 FPS composition does not establish 60 FPS capture: the camera currently requests 720p and keeps its own cadence.

### When a source disappears

The core checks source health once per second, and before commands. Audio Mixer inputs isolate a failed capture and keep the remaining mix/output running until explicit `reconnect_audio_input`; inspect `audio_mixer.issues`. The legacy single-input selector retains the controlled-stop policy described below. A missing window/device, revoked permission or stalled microphone data produces a structured issue. If an output is active, Motive requests a controlled stop and retains the reason. **Reconectar** retries the selected visual sources while idle; it never starts recording automatically. A closed window must be opened and selected again.

Silence is distinct from missing audio packets. Camera health also watches actual incoming frames; a static image is not itself a stall. Recovery is tracked per source, so changing audio cannot acknowledge a failed window. See [scene verification](scene-graph-verification.md) for tested behavior and hardware limits.

### Build a composition

Use **Añadir fuente** to add a window, webcam, overlay or existing source. Select a layer on the canvas or in the layer list; drag, resize or edit its numeric transform. The eye toggles visibility and the layer menu changes order. Command+Z / Shift+Command+Z undo and redo compatible transform edits; a concurrent CLI/MCP change invalidates that local history. Removing a layer does not implicitly delete its shared source; release unused sources from **Añadir fuente → Fuentes sin capas** (the shared `remove_source` command).

The modular native studio includes scene naming and Cut/Fade controls, reusable visual sources, exact layer editing, output-profile management, independent output controls, loopback RTMP configuration, and channel gain/mute with real stereo peak/RMS meters. Light/dark appearance and safe guides have a separate local preference file. Gesture previews commit once on release; revision guards preserve newer MCP changes. See [UI evolution verification](ui-evolution-verification.md), [architecture and capability map](ui-architecture.md), and [editor shortcuts](ui-native-verification.md); H13's executed native workflow and remaining limits are recorded in its [acceptance report](h13-native-acceptance.md).

Geometry, layer order and overlay color can change during recording. Scene selection supports official OBS **Cut and Fade** during recording/local RTMP, with target preparation, shared capture resources and explicit cancellation. Graph edits wait for the transition to finish; adding/removing capture resources and directly changing layer visibility require a stopped output. Each orientation has its own transforms. See [H9 contracts and real verification](h9-scene-transitions-verification.md).

H11 extends the core with text, transparent images, rectangles/circles, local video, countdowns, lower thirds and alerts. Original lower-third, starting-soon and BRB presets include both layouts. Source events and per-layer fade/slide/scale run on the native media clock. Layer animations and scene Cut/Fade are mutually exclusive in this increment. Imported video is visual only: its audio and monitoring stay off. Browser/HTML/JavaScript overlays are unavailable pending isolation and lifecycle work. See the [H11 verification report](h11-overlay-verification.md) for measured behavior and open regressions.

## One production, three controls

```text
 Native GPUI interface ─┐
 Local CLI ────────────┼──► Production core ──► libobs ──► Recording / loopback
 MCP stdio adapter ────┘          │                │
                         versioned state      media clock + frames
```

The app owns one engine. CLI and MCP connect to its Unix socket at `var/run/motive.sock` (directory mode `0700`, socket mode `0600`). Commands run on the same main-thread owner. MCP carries control messages and metrics; it does not carry video or drive the media clock.

```sh
./target/debug/motive ctl '{"op":"status"}'
./target/debug/motive ctl '{"op":"devices"}'
./target/debug/motive ctl '{"op":"select_source","window_id":123}'
./target/debug/motive ctl '{"op":"select_camera","id":"CAMERA_UID_FROM_DEVICES"}'
./target/debug/motive ctl '{"op":"select_audio","id":"MICROPHONE_UID_FROM_DEVICES"}'
./target/debug/motive ctl '{"op":"start_recording"}'
./target/debug/motive ctl '{"op":"stop_output"}'
./target/debug/motive ctl '{"op":"reconnect_sources"}'
```

Replace example IDs with values from `devices`. A `null` window ID restores the generated pattern; audio accepts `none`, `tone` or a listed device UID.

The legacy start commands above remain exclusive. Use the H13 destination commands for simultaneous recording and RTMP, after configuring a running, owned loopback receiver:

```sh
./target/debug/motive ctl '{"op":"configure_video","video":{"version":1,"resolution":"full_hd1080","fps":30,"coordinate_space":"design960"}}'
./target/debug/motive ctl '{"op":"configure_stream","endpoint":{"transport":"rtmp","port":19351}}'
./target/debug/motive ctl '{"op":"start_output","target":"recording"}'
./target/debug/motive ctl '{"op":"start_output","target":"streaming"}'
./target/debug/motive ctl '{"op":"outputs"}'
./target/debug/motive ctl '{"op":"stop_output_target","target":"streaming"}'
./target/debug/motive ctl '{"op":"cancel_all_outputs"}'
```

Stopping one destination leaves the other running. Observe each slot's `native_busy: false` before treating it as finished; cancel may wait for a connection worker. `recover_output_target` acknowledges only that destination's failure and never restarts it. Legacy stop/cancel reject two busy outputs with `OUTPUT_TARGET_REQUIRED`. See the [shared contract](h13-output-contract.md) for snapshots, phases and compatibility.

New scene operations use the same core. Read the returned graph to obtain IDs:

```sh
./target/debug/motive ctl '{"op":"add_source","scene_id":"scene-1","name":"Webcam","source":{"kind":"camera","device_id":"CAMERA_UID_FROM_DEVICES"}}'
./target/debug/motive ctl '{"op":"set_transform","scene_id":"scene-1","layer_id":"LAYER_ID_FROM_STATE","variant":"horizontal","transform":{"x":600,"y":48,"width":320,"height":180,"visible":true,"order":2}}'
./target/debug/motive ctl '{"op":"set_overlay_color","source_id":"overlay","color":16739166}'
./target/debug/motive ctl '{"op":"save_project"}'
```

The global Audio Mixer uses the same running core and stays independent of scene Cut/Fade:

```sh
./target/debug/motive ctl '{"op":"add_audio_input","name":"Microphone","source":{"kind":"microphone","device_id":"UID_FROM_DEVICES"}}'
./target/debug/motive ctl '{"op":"add_audio_input","name":"Test tone","source":{"kind":"tone"}}'
./target/debug/motive ctl '{"op":"audio_mixer"}'
./target/debug/motive ctl '{"op":"set_audio_gain","input_id":"ID_FROM_MIXER","gain_db":-12}'
./target/debug/motive ctl '{"op":"set_audio_mute","input_id":"ID_FROM_MIXER","muted":true}'
./target/debug/motive ctl '{"op":"save_audio_mixer"}'
```

Adding the same UID reuses its channel and controls. Gain/mute and individual
recovery work live; adding/removing channels or loading the store requires idle.
Monitoring stays off. Per-input meters are post-fader/pre-manual-mute; the final
mix meter is post-mute and detects saturation before libobs clamps the output.
See the [UI/CLI/MCP contract](h10-audio-ui-contract.md) and
[real audio verification](h10-audio-verification.md).

H13 adds `system_audio_sources` for explicit discovery. Add an application with
`source: {"kind":"system_application","bundle_id":"BUNDLE_ID_FROM_INVENTORY"}`,
or the selectable primary desktop with
`source: {"kind":"system_desktop","display_uuid":"UUID_FROM_INVENTORY"}`.
The same identity reuses its channel. Desktop and application captures cannot
coexist because their audio overlaps. The OBS module requests exclusion of
Motive's own audio; the [controlled B3 exclusion test passes](h14-b3-h13-additional-verification.md), within its recorded display and permission conditions.
Silence with packets is healthy, while `awaiting_audio` reports missing samples. Application
loss remains latched until explicit recovery. See [H13 audio semantics and
limits](h13-video-audio-contract.md).

The H12 GPUI adapter adds **Library → Create / Assets / Presets / Sources** and
a typed inspector with **Content / Live / Animation** tabs. Import files with the
native picker; completion appears only after the core worker confirms its result.
Source properties are shared across scenes; layer transforms remain independent.
See the [H12 integration contract](h12-creative-studio-contract.md) and
[verification report](h12-creative-studio-verification.md) for tested scope
and outstanding acceptance work.

H11 exposes typed overlay definitions and runtime state through that same owner:

```sh
./target/debug/motive ctl '{"op":"overlay_capabilities"}'
./target/debug/motive ctl '{"op":"overlay_state"}'
./target/debug/motive ctl '{"op":"overlay_presets"}'
```

Use the returned IDs and the [overlay integration contract](h11-overlay-ui-contract.md) for complete create/update/event/animation schemas. Import only files explicitly placed in `var/imports`, then pass their basename to `import_asset`; use the returned managed asset ID in definitions. Imports and animations return operation IDs whose terminal state must be observed. GPUI must dispatch these same typed commands; it must not create a second renderer, timer, asset broker or mixer. The [architecture review](h11-architecture-review.md) documents persistence, memory and the same-user security boundary.

H14 connects [Show Control](h14-show-control-contract.md) to the same owner with durable intent, revision receipts, cooldowns and explicit reconciliation. Open **Live Deck** to review and install the original MATCHDAY pack, trigger celebrations/countdowns and change scenes. Save the project and rules separately; restored rules remain disarmed. The [native acceptance report](h14-native-b3-verification.md) separates real rendered results from unconfirmed UI gestures. Optional voice remains an [offline benchmark](h14-voice-offline.md), without live recognition.

Agents control production through CLI/MCP, never by editing project files or automating clicks. Project restoration is explicit after launch with `load_project`.

For an MCP client, use an absolute path to your checkout:

```json
{
  "mcpServers": {
    "motive": {
      "command": "/absolute/path/to/motive/target/debug/motive",
      "args": ["mcp"]
    }
  }
}
```

<details>
<summary><strong>Available MCP tools</strong></summary>

`status` · `devices` · `set_overlay` · `set_variant` · `select_source` · `select_camera` · `select_audio` · `reconnect_sources` · `start_recording` · `stop_output` · `save_project` · `load_project`

`scenes` · `configure_transition` · `cancel_transition` · `create_scene` · `rename_scene` · `remove_scene` · `select_scene` · `add_source` · `remove_source` · `add_layer` · `remove_layer` · `set_transform` · `set_overlay_color` · `reconnect_source` · `snapshot` · `shutdown` · `set_test_window`

`audio_mixer` · `add_audio_input` · `remove_audio_input` · `set_audio_gain` · `set_audio_mute` · `disconnect_audio_input` · `reconnect_audio_input` · `save_audio_mixer` · `load_audio_mixer`

`video_capabilities` · `configure_video` · `system_audio_sources`

`encoders` · `set_encoder`

`output_capabilities` · `output_profiles` · `upsert_output_profile` · `remove_output_profile` · `select_output_profile` · `save_output_profiles` · `load_output_profiles` · `configure_stream` · `preflight_output` · `start_stream` · `recover_output`

`cancel_output` · `request_shutdown` · `credential_status` · `select_stream_credential`

`outputs` · `start_output` · `stop_output_target` · `cancel_output_target` · `recover_output_target` · `cancel_all_outputs`

`overlay_capabilities` · `overlay_state` · `asset_inventory` · `list_assets` · `import_asset` · `remove_asset` · `create_overlay` · `update_overlay` · `overlay_event` · `animate_overlay` · `cancel_overlay_animation` · `overlay_presets` · `instantiate_overlay_preset`

`show_control_status` · `press_show_control` · `cancel_show_control` · `reconcile_show_control` · `save_show_control` · `load_show_control` · `arm_show_control`

`destinations` · `creator_packs` · `memory_diagnostics` · `output_diagnostics`

Responses include the shared PID/revision, source issues and real engine counters. Inputs reject unknown fields. Disconnecting the MCP client leaves the production engine running.

</details>

The API accepts no arbitrary output paths, public stream URLs, shell commands or stream-key values. `configure_stream` accepts only RTMP/RTMPS and an unprivileged port at **127.0.0.1**. `cancel_output` queues safe deferred cancellation (`cancel_pending`) while a handshake finishes; `stop_output` retains its immediate-cancellation guard. Native worker completion is checked through a pinned lifecycle patch to the official OBS output module.

H14 adds a separate [locally approved RTMPS destination registry](h14-destination-contract.md). Host, port and application path are reviewed in GPUI; stream keys enter an AppKit secure sheet and remain in **macOS Keychain**, bound to that destination. Each external start requires a fresh local confirmation; CLI/MCP cannot grant that authority. Private YouTube trials have operator-observed audio/video on [B2](h14-rtmps-b2-verification.md) and the later [C7 follow-up](h21-c7-followup.md), with independent remote decode and numerical remote A/V still unverified. B3 has no external repeat. The [H8 trust limitation](h8-streaming-verification.md) remains historical evidence. The legacy CLI-only `start_local_stream` still sends MPEG-TS to **127.0.0.1:19350**.

Native window close, **Motive → Salir de Motive** and Cmd+Q use the shared shutdown lifecycle. Active production requires confirmation; finalization waits for both output workers and any existing import. The core rejects new work once shutdown is pending or committed while allowing queries. Native tests observed Cmd+Q cancellation, rejection of a stale confirmation and deferred shutdown during an incomplete RTMP handshake. Motive stayed open behind the worker barrier and exited 0.835 seconds after the controlled peer was released. Other native close paths retain their individual coverage in the [acceptance report](h13-native-acceptance.md).

If a forced shutdown leaves a stale socket, first confirm no Motive process remains and `ctl` cannot connect, then remove only `var/run/motive.sock`. Motive never unlinks another running instance's socket.

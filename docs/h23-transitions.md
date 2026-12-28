# H23 — Scene transitions of OBS Studio 33

Motive now offers every transition that OBS Studio 33 ships: Cut, Fade, Slide,
Swipe, Fade to Color, Luma Wipe and Stinger. All of them are libobs's own
sources from the pinned OBS 33.0.1 in `.deps/` (`obs-transitions.plugin`).
Motive draws no transition itself.

## Contract

`configure_transition` takes one object, tagged by `kind`. The CLI, MCP and the
studio send the same command. Every field is required and no other is accepted.

| `kind` | OBS source | Settings |
| --- | --- | --- |
| `cut` | `cut_transition` | `duration_ms`: 0 |
| `fade` | `fade_transition` | `duration_ms` |
| `slide` | `slide_transition` | `duration_ms`, `direction` |
| `swipe` | `swipe_transition` | `duration_ms`, `direction`, `swipe_in` |
| `fade_to_color` | `fade_to_color_transition` | `duration_ms`, `color` (0xRRGGBB as an integer), `switch_point` (1–99 %) |
| `luma_wipe` | `wipe_transition` | `duration_ms`, `image`, `invert`, `softness` (0–100 %) |
| `stinger` | `obs_stinger_transition` | `asset_id`, `transition_point_ms` |

- `duration_ms` is 100–5000, the H9 limit.
- `direction` is `left`, `right`, `up` or `down`.
- `image` is one of the 34 luma wipes in the OBS bundle, by file name without
  `.png`. A unit test compares the list with the pinned `wipes.json`. A path is
  never accepted.
- `transition_point_ms` must fall inside the video.

```sh
motive ctl '{"op":"configure_transition","transition":{"kind":"slide","duration_ms":500,"direction":"left"}}'
```

`status` reports the settings in `transition_configuration` and the operation
in `transition` (kind, phase, progress, effective duration, error).

Errors: `INVALID_TRANSITION`, `ASSET_UNAVAILABLE`, `STINGER_NOT_READY`,
`TRANSITION_NOT_READY`, `TRANSITION_UNAVAILABLE`, `TRANSITION_BUSY`. A rejected
command leaves the previous configuration in force. A wrong type or a missing
field is rejected earlier, by the protocol, as `INVALID_ARGUMENT`.

In the studio the picker is in the scenes panel ("Escenas y transiciones"),
where the Cut/Fade buttons were. It edits a draft and shows only the settings of
the chosen kind. "Aplicar transición" sends one command.

## Decisions

1. **A fresh source for each change of settings.** OBS applies an update on the
   next video tick, and a stinger replaces its media source inside that update.
   Motive creates a new source, waits until it is ready and only then swaps it
   for the old one, with the official swap calls when it is on air. The command
   waits normally two video ticks; the limit is 500 ms, or 2 s for a stinger.
   Rendering and encoding run on other threads and continue.
2. **A stinger has no duration setting.** It lasts as long as its video plus the
   fixed 250 ms that OBS adds. `status` reports that total.
3. **A stinger plays without sound.** Motive's program audio has one owner, the
   mixer, and overlay videos already play muted.
4. **A cancelled stinger is replaced by a new source.** Cancelling uses
   `obs_transition_set`, which does not stop the stinger's internal media, so its
   next start would be skipped. The verifier covers this case.
5. **Importing a video keeps its `alpha_mode` tag.** The asset store dropped it
   when repackaging. OBS picks its transparent VP8/VP9 decoder from that tag
   alone, so a transparent stinger covered the program completely.
   Videos imported before this change must be imported again.
6. **The configured stinger's video cannot be removed** (`ASSET_IN_USE`).
7. **The configuration belongs to the session**, as in H9. It is not saved in
   the project and returns to Cut when Motive reopens.
8. **`switch_point` excludes 0 and 100**, where the OBS shader divides by zero.

## Not done

- **Move.** OBS has no such transition; it comes from a third-party plugin that
  is not in the repo. It would need to match the items of both scenes and
  interpolate their position, size and crop.
- **Stinger sound, audio fade style and track matte**, for decision 3 and to keep
  one video per stinger.
- **ProRes stingers.** The asset store admits H.264, VP8 and VP9, up to 1080p60,
  60 s and 64 MB. Transparency therefore needs WebM VP8/VP9.
- **Live Deck** actions still choose only Cut or Fade. They have their own type
  and, as before, replace the session's configuration.

## Evidence

December 28, 2026, Apple M1 Pro, macOS 26.6. `scripts/verify_h23_transitions.py`
starts its own debug build with its own data and socket under this checkout, and
stops only that process. It uses the built-in pattern, shapes and a stinger drawn
with ffmpeg. It needs no capture, microphone or camera permission and takes about
one minute:

```sh
RUSTUP_TOOLCHAIN=1.99.1 cargo build --locked
/opt/homebrew/bin/python3 scripts/verify_h23_transitions.py
```

It records one MKV per kind, going from scene A to B and back inside the same
recording. Each file is decoded completely with `ffmpeg -xerror` without any
message, `ffprobe` counts the same number of frames, and no gap between frames
exceeds 34 ms at 30 fps.

| MKV | Frames | Frames in transition A→B / B→A | Seen in the decoded frames |
| --- | --- | --- | --- |
| cut | 63 | 0 / 0 | No mixed frame |
| fade, 800 ms | 112 | 20 / 21 | The colour of a fixed point rises steadily from A to B |
| slide, left, 800 ms | 116 | 20 / 19 | The block of scene B travels from x=950 to x=744 |
| swipe, up, 800 ms | 119 | 19 / 19 | A leaves upwards; the block of B does not move |
| fade_to_color, 1000 ms | 124 | 25 / 26 | The whole picture is the chosen blue around 46 % |
| luma_wipe, iris, 1000 ms | 126 | 25 / 26 | B at the centre with A still at the corners, 19 frames |
| stinger, 1008 ms video | 142 | 22 / 23 | The band crosses over A, covers the picture, then uncovers B |

The first and last frames of an eased transition look like the scene itself, so
the counts are a little lower than the configured time.

The same run checked, in real recordings:

- Stinger sound: its own 3 kHz tone is at −18 dB in the clip and −66.2 dB in the
  recording, the same level as the recording without a stinger.
- Cancelling a swipe and a stinger while recording returns to scene A, the
  recording continues, and the next stinger plays completely.
- During a transition, a graph edit, another scene and new settings get
  `TRANSITION_BUSY`; an old cancellation gets `TRANSITION_OPERATION_MISMATCH`.
- Slide, Swipe, Fade to Color, Luma Wipe and Stinger on a loopback RTMP stream to
  a local ffmpeg receiver: 278 frames received, all five changes visible.
- No skipped or dropped output frames and a clean exit. libobs counted 7 lagged
  render frames out of 1494 in this run and 0 in the previous one; other builds
  were running on the Mac. The cause was not investigated.

`cargo test --locked`: 146 passed. Recordings, frames and `report.json` stay in
the ignored `var/` folder.

## Not verified

- **The picker on screen.** The Mac was locked during this work, and macOS then
  neither redraws the window nor delivers clicks. Unit tests cover the conversion
  of the form to the command for every kind. Its layout, in particular the list
  of 34 wipes, has not been looked at.
- Transitions into camera, window or screen sources: they need capture
  permission. The preparation step they use is the one from H9.
- A real streaming platform, and long sessions with repeated stingers.

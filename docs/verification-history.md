# Verification history

This is the detailed record that used to sit in the [README](../README.md), moved here on December 11, 2026
with its wording unchanged, except where a link pointed to a file that is not published. It keeps every result, defect and limit as it was written at each checkpoint. A result holds only
for the binary and the scenario it names; “historical” means a later checkpoint exists, not that a defect was closed.

## Checkpoints, newest first

**H21/C8.2 — November 20, 2026:** the [reliability investigation](h21-c8-verification.md)
fixes a confirmed false loss of application audio when macOS's app catalog entry
vanishes while the admitted process remains alive. C8.2 checks OS process identity
for application video as well. Capture, audio, project and output regressions pass
on the signed candidate, including two real fullscreen fallback/return cycles.
The output verifier now waits for actual tone samples and propagates internal
matrix failures; the failed first case is retained alongside its explicit recheck.
C8.1 completed a fully decoded one-hour Window game session. C8.2 completed its
own Application game hour with full MKV/RTMP decode, no unexplained freezes,
output drops or clipping observed. This supports supervised trials of that
windowed game and application-audio scenario on the stable integrated display.
The final cleanup also caught and corrected an old vertical verifier that left
its generated project saved; the original bytes and permissions are restored.
The two interrupted C8 runs and the original physical/Spaces results retain
their exact binary bindings. **PERSONAL STREAM READY remains blocked** by
physical A/V calibration and unvalidated personal scenarios.
[Root causes and limits](h21-c8-root-cause.md),
[physical measurement protocol](h21-c8-physical-calibration.md),
[curated evidence](evidence/h21/c8-results.json).

**Historical H21/C7 report — November 19, 2026:** [C7](h21-c7-verification.md)
completes **three one-hour sessions**: Gaming 1080p60, Podcast and Charlas 1080p30.
All six MKV/loopback recordings pass full decode, cadence and application-reference
A/V checks (worst measured offset 67 ms; worst drift 14.258 ms/hour). C7 separates
admitted-window identity from picker filters and retains C6's safe fallback after
an explicit healthy return. Build, integration, project v1–v6 and shared UI/CLI/MCP
checks were repeated on this candidate. The 1,584 regular bundle files match the
build manifest and its signature verifies; temporary settings and user stores
are restored, with all H21 test processes and sleep assertions closed.

**C7 acceptance remains blocked.** Physical camera/microphone hourly
drift is unproven, Spaces and browser capture remain unverified, safe live SCK
reconstruction is restricted, and terminal packet delivery is partial (Charlas
RTMP accounting is inconclusive). Gaming used an instrumented lightweight real
Arkanoid game; Podcast used an owned generated guest application. The first C7
Podcast attempt failed on SCK suspension during a desktop animation; that failure
and all C4–C6 evidence remain. Those three sessions used local receivers; no public release was made.
See the [final acceptance matrix](h21-personal-streaming.md),
[evidence index](evidence/h21/results.json) and
[first stream guide](h21-first-stream.md).

The [supervised follow-up](h21-c7-followup.md) adds another complete Podcast
hour with real beginning/middle/end hand contacts, plus an authorized three-minute
private YouTube trial whose identifier, motion and tone the owner confirmed
remotely. Both hourly files and the private trial MKV decode completely. Physical
drift remains PARTIAL because measurement uncertainty exceeds the 40 ms/hour
budget; the repeated hour retains one clipped microphone block. That C7 follow-up
still lacked an observed Spaces roundtrip. The unchanged bundle and final cleanup pass again.

**H22 Browser Host laboratory:** native cold replacement, per-generation frame
accounting, an authenticated bounded BGRA channel and an isolated OBS adapter
prepare the H23 handoff. **This does not enable browser overlays in Production.**
Production Keychain and third-party confinement remain blocked. Capacity and
continuity results apply only to the exact owned CEF workloads and binaries;
they do not establish game or streaming performance. See the
[H22 acceptance report](../web-host-lab/docs/h22-readiness.md) and
[H23 handoff](../web-host-lab/docs/h22-h23-handoff.md).

**Historical H17 checkpoint — November 18, 2026:** H17 has a local release-mode portable B10 candidate; **the beta is not accepted**. H17 fixes unsafe capture admission, stale scene-item references, same-session Show Control reconciliation and observed accessibility feedback defects. B10 rejects a recreated window with zero dimensions, then passes explicit reselection and decoded visual progress in a controlled dual-output run. The external-window focus freeze remains a blocking failure. Output tail delivery, broader recovery, the historical audio-identity failure and distribution gates remain open. GPUI Fast was measured and stays off by default. See the [H17 acceptance matrix](h17-production-reliability.md) and [portable candidate](h17-portable-beta.md). Each result identifies its tested binary; the [B6 checkpoint](h15-resume-verification.md), [H14 results](h14-beta-verification.md) and [H13 results](h13-evidence-index.md) retain their original evidence and limits.

## Verification

We record what ran on real hardware and keep limitations explicit. Build success is not evidence of working media capture.

```sh
cargo test --locked
cargo clippy --locked -- -D warnings
cargo fmt -- --check
python3 scripts/verify_control.py
python3 scripts/verify.py
python3 scripts/verify_scenes.py --camera-id 'YOUR_CAMERA_UID'
python3 scripts/verify_output_recovery.py
python3 scripts/verify_vt_stop.py
python3 scripts/verify_rtmp.py
python3 scripts/verify_rtmps.py
python3 scripts/verify_connect_stop.py
python3 scripts/verify_h8_lifecycle.py
python3 scripts/verify_h8_keychain.py
python3 scripts/verify_profiles_restart.py
```

The integration scripts require the app to be open and idle. `verify.py` also requires the owned test window and normal screen-capture permission. It validates decoded video/audio, source pixels outside the overlay, overlay motion, portrait layout and a loopback receiver. It records for at least 65 seconds.

On portable B3 (`797b9722…04549dc`), **23/23 selected H1–H12 suites pass** with fresh primary reports, zero child exit status, confirmed cleanup and restored stores. The [consolidated audit](h14-b3-regressions-verification.md) verifies hashes and compiled-source identity across three selected runs. It retains the initial scenes path failure and excludes the first H1 take, whose intended tone playback was not established. Neither correction changed B3 or relaxed media checks. These passes do not cover every GPUI workflow or a memory budget; H12's final settling RSS median remains 858.45 MiB. Additional H13 tests have their own results below.

The [additional H13 audit on B3](h14-b3-h13-additional-verification.md) verifies 32 retained original/copy pairs across **nine invocations: 6 PASS, 1 FAIL and 2 INCONCLUSIVE**. Import during shutdown, seven video configurations, four output scenarios, standalone microphone/system mixing, A/V and self-audio exclusion pass. Both shutdown-queue attempts remain inconclusive after TIMEOUT; their owners exited without new recordings. The seven-stage audio sequence remains **FAIL** despite six partial subtrial `ok=true` values. Its failure audit (`var/evidence/h14-system-audio-b3-failure-audit-01/findings.md`, kept locally, not published) locates `APPLICATION_UNAVAILABLE` during tone resumption while the fixture continued producing audio for at least another 16.73 seconds. The exact identity-check condition is unknown; the subtrial checks do not establish continuous application audio. The standalone microphone pass does not replace this failure. The [final native GPUI take](h14-native-b3-verification.md) independently verifies destination recovery, two recorded celebrations, project/mixer restoration and Finder reveal; it retains the unconfirmed rules-save gesture and collector shutdown race.

The [B3 1080p60 lifecycle and 1800.07-second dual-output soak](h14-memory-b3-soak-verification.md) completed with 108057 decoded MKV frames and 108028 locally received RTMP frames. Both full files pass their format, cadence, pixel-freshness and PCM checks. Median CPU was 52.72% of one core; maximum sampled footprint was 1277.03 MiB. The report retains 39 video skips, one lagged render, a visual pause up to 0.601 s and an over-budget memory RPC p95 of 50.88 ms. A later framing analysis locates one missing retained tail video packet per output after stop; it does not establish complete delivery or resolve the encoder-to-observer difference. The original inconclusive analysis is preserved. A/V alignment, allocation ownership and absence of leaks are not established.

[Real GPUI concurrency on B3](h14-ui-concurrency-b3-verification.md) is **PASS for custom3000**: a gain edit during the native animation leaves the job awaiting reconciliation, with no counter increment or replay observed. **Stock450 remains NOT_OBSERVED** because its edit arrived after the animation. All four files decode completely and measure a 12.009–12.014 dB gain step without clipping or interior 100 ms silence. The strict custom geometry check remains **FAIL** for four one-pixel mask-height decreases; its threshold-sensitivity analysis does not turn that result into a pass. Historical failures and these separate scopes remain visible; H14 is not accepted.

H12 has 55 passing Rust tests, clean Clippy and real native workflows decoded from recording and RTMP. The five open H11 regression groups pass on the exact integrated baseline; all 22 suites also pass on their latest H12 runs. Original failures remain preserved, including an intermittent two-frame render-lag failure before the passing final ABBA run. Follow [H12 reproduction and evidence](h12-creative-studio-verification.md) for hashes, CPU/RSS, media and limits. Historical [H11 evidence](h11-overlay-verification.md) is unchanged. Never run physical suites simultaneously in different worktrees.

The historical H13 bundle G (`d9b8d702…e0e2d93`) has 71 passing Rust tests, clean Clippy/format and **23/23 distinct H1–H12 suites passing in their latest runs**. H10 uses [isolated measurement references](h13-h10-metrology.md) and new real recordings; earlier failures and failed manifests remain preserved. The [evidence index](h13-evidence-index.md) maps each result to its bundle and report.

On G, all seven canvas cases and seven system-audio stages pass. Dual outputs pass **4/4 scenarios and 12/12 media**, including independent recovery; two intentionally partial files are distinguished from the ten complete files. Visible A/V passes with seven pulse pairs, median audio−video **+24.27 ms** and a **33 ms range**. This measures end-to-end alignment, not zero latency. H8 shutdown gates and closure during an active import also pass. See [H13 verification](h13-production-verification.md).

Native GPUI production and more than 30 minutes of concurrent recording/RTMP have now been executed. All eight files pass full decoding and strict video cadence checks (maximum interval 34 ms); this is not an overall acceptance pass. The structural analyzer retains seven functional/integrity PASS results, one intentional partial RTMP file as INCONCLUSIVE, and an observed handshake attempt without a media file. The visual review (`var/evidence/h13-native-visual-extract-1794944740966518000/visual-review.md`, kept locally, not published) confirms Cut/Fade, live lower-third edits and countdown controls in both outputs, while retaining two failures: the alert was partly covered by the window, and the window counter stopped advancing in late REC3 samples. The late freeze coincides with window occlusion while the fixture's draw and audio counters keep advancing; its cause remains INCONCLUSIVE.

The separate compact visual revalidation (`var/evidence/h13-native-visual-extract-1794946829324892000/visual-review.md`, kept locally, not published) passes alert legibility after moving its layer to order 3 through GPUI. Window continuity still fails: all 11 periodic samples repeat counter `193356288`. Its two files have functional and strict-cadence PASS results (`var/evidence/h13-native-analysis-1794946801711114000/report.json`, kept locally, not published), while coverage remains INCONCLUSIVE. Terminal accounting is also unresolved: compact RTMP decodes 5027 frames against 5028 reported by the output; MKV matches at 13880. Successful decoding and zero reported drops do not establish delivery of every final frame. See the [native acceptance report](h13-native-acceptance.md) and [production report](h13-production-verification.md).

**H13 remains in progress with partial acceptance.** The latest [self-audio exclusion test passes on the same bundle G](h13-system-audio-exclusion-final.md): −123.174221 dB relative suppression against the unchanged <−45 dB gate, after a controlled floor test passed. The original G failure and its inconclusive attribution remain archived; no code or checker threshold changed, and the near-numerical-floor result is not a universal attenuation guarantee. A directed memory probe observes active malloc allocations returning near baseline while pages remain resident: after releasing the videos and waiting 20 seconds, median RSS is 1141.38 MiB versus 178.41 MiB initially. This is no memory-budget pass or proof about leaks; [memory and encoder-tail measurements](h13-encoder-tail-investigation.md) retain the limits and nonuniform final video intervals from earlier runs.

See [H1 verification](h1-verification.md) and [scene-graph verification](scene-graph-verification.md) for device tests, recovery behavior, prerequisites and evidence. The output-recovery test deliberately terminates only Motive's own mux helper. Captures, device inventories and runtime logs stay under ignored `var/`; they are not published with this repository.

## Direction and boundaries

- **Now:** portable B3 has 23/23 H1–H12 regression passes, nine additional H13 invocations (6 PASS, 1 FAIL, 2 INCONCLUSIVE), a complete 30-minute dual-output soak and real Show Control/GPUI evidence. The final native workflow and its three media files have been analyzed. Custom3000 concurrency passes; stock450 remains unobserved and the strict custom geometry failure is retained. The beta is not accepted.
- **Next:** investigate application-audio and capture/cadence failures, resolve shutdown-queue coverage, output accounting and memory limits, and complete portability, accessibility and removable-device recovery checks. Private RTMPS has operator observations on B2 and C7; independent remote decoded delivery and a B3 external repeat remain unverified.
- **Later:** isolated browser overlays, richer typography/effects, a notarized distributable release and simultaneous variants. No release or public broadcast is authorized by these local tests.

The preview copies new BGRA frames through CPU memory into GPUI; it is not zero-copy. The core supports up to 8 scenes, 16 visual sources, 32 layers and 4 video sources, with one active canvas, one MKV destination and one RTMP destination. It does not provide multiple streaming destinations or simultaneous canvas variants. The 256 MiB visual allocation estimate is not an RSS cap: hidden decoders and resource-replacement peaks still consume memory. There are no cloud services, payments or marketplace features.

Competitive research prioritizes official documentation, open-source code and observable behavior. REA is optional research tooling, **never a product dependency**. Motive's design and implementation are independent; no proprietary Meld code, assets or designs are included.

# Desktop UI performance

These tables describe the original Aqua build. The [optimized comparison](https://github.com/artisanstreet/aqua/pull/137) includes [12 charts](https://github.com/artisanstreet/aqua/blob/79f8d4fb08046310e19a5190f3fb17f755d274f3/charts/desktop-ui-performance.pdf) and a separate experiment that alternates the original and optimized builds.

Across 225 measured launches on a shared WSL2 host with software rendering, Aqua used the least memory at 60 Hz. Its process tree used 80.6 MiB idle and 89.5 MiB under sustained input. Aqua displayed 43.6 updates/s and spent an estimated 29.9 CPU ms per displayed change. Rune displayed 56.0 updates/s at 6.7 CPU ms per change and had the fastest warm startup (139.0 ms) and click response (16.5 ms).

At 120 Hz, Electron showed the most updates at 99.8/s. Tauri had the smallest shipped payload at 6.63 MiB and depended on system WebKitGTK. These results describe one service monitor with frequent grid and text updates.

[View all five charts as a PDF](https://github.com/artisanstreet/aqua/blob/9f9d5baf1f8b48537c4f7f31a5780543434270c7/suite/charts/desktop-ui-performance.pdf)

## Startup at 60 Hz

Startup ends when the display first shows the complete monitor. Both modes start new processes. The new-profile trials reset each program’s XDG configuration, data and cache directories for every launch. The OS page cache stays warm.

![Median startup for warm and new profiles at 60 Hz and total shipped MiB](https://raw.githubusercontent.com/artisanstreet/aqua/9f9d5baf1f8b48537c4f7f31a5780543434270c7/suite/charts/startup.png)

| Program | New profile ms | Warm profile ms | New minus warm ms | Warm faster in 15 pairs |
|---|---:|---:|---:|---:|
| Aqua | 318.3 (230.3–456.2) | 229.3 (162.0–328.4) | 82.8 | 12 |
| Rune | 162.4 (120.0–248.8) | 139.0 (105.9–212.9) | 33.7 | 8 |
| GPUI | 663.4 (522.7–736.7) | 389.2 (318.1–516.6) | 188.3 | 12 |
| Electron | 1271.1 (1004.7–1986.8) | 584.3 (380.1–865.4) | 701.2 | 13 |
| Tauri | 866.1 (734.0–1219.0) | 912.4 (621.0–996.5) | 146.0 | 10 |

Parentheses show the middle 50% of launches. For each program in each round, the runner measures a new profile and a warm profile within the same group of three launches. The difference column takes the median of the 15 differences within pairs. For example, Tauri started faster with a warm profile in 10 pairs even though its overall warm median was higher.

Startup checks for text in every label region. Text spacing can still change later. Rune’s first presentations in warm 60 Hz rounds 7 and 15 had different text spacing. Both showed all expected fields and matched each other byte for byte. Compare the [first presentation](https://raw.githubusercontent.com/artisanstreet/aqua/913eaa4e4f23f9f861da8c476afa746e4326f555/suite/observations/rune-60-7-initial.png) with the [final sample](https://raw.githubusercontent.com/artisanstreet/aqua/913eaa4e4f23f9f861da8c476afa746e4326f555/suite/observations/rune-60-7-final.png). Both trials count. Omitting the two would leave the median warm startup at 139.0 ms.

## Memory, CPU and shipped size

![Idle and active proportional memory, active CPU as a percentage of one core and estimated CPU time per visible update](https://raw.githubusercontent.com/artisanstreet/aqua/9f9d5baf1f8b48537c4f7f31a5780543434270c7/suite/charts/resources.png)

With warm profiles at 60 Hz, Aqua used less idle memory than Rune in all 15 rounds. Under sustained input, Aqua used less in 10 rounds, and the difference between their medians narrowed from 12.6 MiB to 3.8 MiB. Aqua’s median CPU time per visible update was 4.4 times Rune’s. This estimate includes work on samples that never reached the display individually.

| Program | Idle PSS MiB | Idle CPU % | Shipped MiB | tar.gz MiB |
|---|---:|---:|---:|---:|
| Aqua | 80.6 | 0.00 | 22.92 | 10.01 |
| Rune | 93.2 | 0.07 | 48.44 | 20.27 |
| GPUI | 112.8 | 0.01 | 26.17 | 10.03 |
| Electron | 247.8 | 0.02 | 274.08 | 118.29 |
| Tauri | 318.0 | 0.02 | 6.63 | 2.25 |

Sizes exclude system libraries, including Tauri’s WebKitGTK. Electron ships Chromium with the program. Idle memory uses proportional set size (PSS) across the program tree with a reused profile at 60 Hz.

## Click latency in milliseconds

The runner waits for each response before sending the next click. Commit measures how long it takes the program to submit an updated surface. Display includes the wait for presentation. Both start at button release. Each column pools 240 clicks per program at that display rate with a warm profile.

![Time from button release to frame submission and to display at 60 Hz, with the 95th percentile of display time](https://raw.githubusercontent.com/artisanstreet/aqua/9f9d5baf1f8b48537c4f7f31a5780543434270c7/suite/charts/response.png)

At 60 Hz, Aqua took a median 21.8 ms to submit the frame and Rune took 5.9 ms. After submission, the median waits for display were similar at 9.4 ms and 9.6 ms. Those waits come from subtracting the two timestamps for each click before taking the median. Profiling Aqua from input handling through frame submission would help identify which operations account for the gap.

| Program | 60 Hz commit | 60 Hz display | 60 Hz P95 display | 120 Hz commit | 120 Hz display | 120 Hz P95 display |
|---|---:|---:|---:|---:|---:|---:|
| Aqua | 21.8 | 30.9 | 60.2 | 24.4 | 30.4 | 57.6 |
| Rune | 5.9 | 16.5 | 29.5 | 6.2 | 12.5 | 25.6 |
| GPUI | 26.1 | 34.5 | 61.0 | 22.0 | 28.8 | 49.4 |
| Electron | 12.1 | 23.8 | 35.3 | 10.5 | 15.6 | 29.2 |
| Tauri | 26.4 | 36.4 | 56.6 | 26.2 | 32.1 | 70.5 |

## Sustained updates

Each click advances all 16 services by one sample. Updates/s counts distinct samples that reached the display, including time spent finishing queued work. Skipped % counts samples that never appeared individually. The last update measures the delay between the final release and its visible result.

![Distinct updates shown per second at 60 and 120 Hz, with all 15 trials and their middle 50%](https://raw.githubusercontent.com/artisanstreet/aqua/9f9d5baf1f8b48537c4f7f31a5780543434270c7/suite/charts/throughput.png)

With warm profiles, Rune displayed more distinct updates than Aqua in every 60 Hz round. Electron and Rune had similar medians at 60 Hz, with Electron ahead in seven of 15 rounds. At 120 Hz, Electron led all five programs in 12 of 15 rounds.

### 60 Hz with 180 clicks and a warm profile

| Program | Updates/s | Middle 50% | Skipped % | Last update ms, median / max | Active PSS MiB | CPU % |
|---|---:|---:|---:|---:|---:|---:|
| Aqua | 43.6 | 39.4–47.7 | 26.7 | 43.3 / 85.9 | 89.5 | 124.8 |
| Rune | 56.0 | 52.1–57.9 | 6.7 | 27.5 / 60.6 | 93.4 | 37.7 |
| GPUI | 54.1 | 50.7–58.3 | 9.4 | 29.6 / 61.5 | 117.6 | 54.3 |
| Electron | 56.4 | 54.0–57.7 | 5.6 | 36.7 / 42.7 | 285.6 | 57.8 |
| Tauri | 51.3 | 44.4–56.9 | 13.9 | 47.8 / 543.1 | 330.0 | 128.7 |

### 120 Hz with 360 clicks and a warm profile

| Program | Updates/s | Middle 50% | Skipped % | Last update ms, median / max | Active PSS MiB | CPU % |
|---|---:|---:|---:|---:|---:|---:|
| Aqua | 51.6 | 45.1–65.8 | 56.4 | 31.8 / 71.1 | 93.6 | 153.0 |
| Rune | 70.8 | 62.5–90.7 | 40.8 | 19.5 / 45.5 | 93.7 | 54.1 |
| GPUI | 66.7 | 54.7–89.0 | 44.2 | 29.1 / 44.5 | 118.1 | 65.2 |
| Electron | 99.8 | 96.6–107.3 | 16.7 | 20.7 / 404.3 | 307.6 | 87.4 |
| Tauri | 58.1 | 47.4–61.0 | 48.3 | 44.6 / 2571.4 | 329.6 | 154.4 |

Tauri’s last update took over a second in five of its 15 runs at 120 Hz. Its median of 44.6 ms hides those delays. The slowest response took 2.57 seconds.

![Time to show the final update after 360 clicks. Five Tauri runs exceeded one second.](https://raw.githubusercontent.com/artisanstreet/aqua/9f9d5baf1f8b48537c4f7f31a5780543434270c7/suite/charts/last-update.png)

### Process and memory costs

100% CPU means one fully occupied logical core. The table shows process counts at the end of the stream and the median sampled peak PSS. CPU ms/update estimates the total processor time spent per displayed change, including input handling and work on skipped samples. Each trial divides its active CPU percentage by its updates per second and multiplies by ten.

| Program | Processes at 60 / 120 Hz | Peak PSS at 60 Hz, MiB | Peak PSS at 120 Hz, MiB | CPU ms/update at 60 Hz | CPU ms/update at 120 Hz |
|---|---:|---:|---:|---:|---:|
| Aqua | 1 / 1 | 90.3 | 94.3 | 29.9 | 30.3 |
| Rune | 1 / 1 | 94.3 | 96.0 | 6.7 | 7.3 |
| GPUI | 1 / 1 | 117.9 | 118.4 | 10.4 | 9.8 |
| Electron | 7 / 7 | 306.8 | 348.3 | 10.4 | 8.8 |
| Tauri | 3 / 3 | 333.1 | 332.4 | 25.5 | 27.7 |

### Frame spacing and host load

The gap columns show the 95th percentile of time between distinct displayed updates. The late columns give the proportion of compositor wakeups that missed their deadlines by over 2 ms across each run. These include periods outside the sustained test. Across the 225 measured launches, 5.2% of wakeups were late. The highest rate in a single trial was 23.8%. Small differences such as the 0.4 updates/s between Electron and Rune at 60 Hz fall within the observed variation.

| Program | 60 Hz gap P95 ms | 120 Hz gap P95 ms | 60 Hz late % | 120 Hz late % | New profile late % |
|---|---:|---:|---:|---:|---:|
| Aqua | 50.0 | 33.3 | 6.27 | 6.21 | 5.02 |
| Rune | 32.8 | 25.5 | 4.97 | 5.07 | 5.94 |
| GPUI | 33.3 | 25.0 | 5.26 | 5.41 | 5.83 |
| Electron | 30.4 | 16.8 | 5.69 | 3.78 | 4.75 |
| Tauri | 33.7 | 35.0 | 4.50 | 5.17 | 5.16 |

## Environment

Measured on 14 December 2026 with an AMD Ryzen 7 9800X3D, 16 logical CPUs, Ubuntu 24.04 under WSL2, kernel 6.18.58.1 and Rust 1.100.0. The display uses Pixman. The programs requested software OpenGL and Vulkan with Mesa 25.2.8 and llvmpipe. These figures describe this workload on a CPU-rendered desktop. Other jobs were running on the host. A GPU-accelerated desktop or a quieter host can produce different results.

Aqua uses the source at [1fe94aa](https://github.com/artisanstreet/aqua/commit/1fe94aa32aba1417fa022554c25eec1fb89cd0f6). [Rune](https://github.com/anomalyco/rune/tree/757067e9de7f1f176fe6e4bb83c684444b0f804d) uses its upstream dependency patches with implicit animations disabled for immediate updates. [GPUI](https://crates.io/crates/gpui/0.3.0) uses Zed’s 0.3.0 release. Electron 45.7.0 and Tauri 2.13.1 with WebKitGTK 2.52.6 share the same local DOM implementation. The driver uses [Fakeland](https://github.com/zortax/fakeland/tree/e374fc0ad1190f081cddf498bbe8fe96fdb94902). Each program builds separately to avoid feature unification across frameworks.

## How the runner measures performance

The runner opens a private 1024 × 720 Wayland display for each launch. The five programs request DejaVu Sans and render the same service monitor with a **Next sample** button, a 16 × 48 grid, two numeric columns and a sample counter. The runner warms up each condition once per program. It then runs each program’s three conditions back to back. Over 15 rounds, each program and condition occupies every combination of the five program positions and the three condition positions exactly once. Video recording stays off.

- **Startup** starts just before launch, after the desktop settings portal responds. A presentation must have the expected colors in all 768 cells, blocks, legend and button, plus text in each label region.
- **Input** uses pointer presses and releases on the Next sample button. The latency test spaces clicks by at least one seventh of a second and rejects overlapping responses. The sustained test sends three seconds of clicks at the display rate. Its denominator is the longer of three seconds and the time from first press to last presentation.
- **Frame checks** identify each sample by the colors of 48 cells in the top row. Timing uses the observed presentation event, even when a scheduled refresh arrived late. The runner rejects lost captures, missing clicks, inconsistent timestamps and an incorrect final sample. It checks the full scene again after each phase.
- **Resources** cover the program and its descendants. After an 800 ms settling period, the runner samples two seconds of idle time. Active sampling spans the first sustained click through the final presentation. The interval is 100 ms. CPU uses the first and last process counters inside each window. PSS divides shared pages among the processes using them. The raw data also includes summed RSS, swap and thread counts.
- **Shipped bytes** cover stripped release executables with embedded assets for the Rust programs and the full staged runtime with program files for Electron. Compressed sizes use sorted GNU tar archives with normalized ownership and timestamps, then gzip level 6.

The tables show medians across trials unless indicated. The middle 50% spans the 25th to 75th percentiles. Click and frame-gap percentiles pool individual observations. The measurements include scheduling delays on this shared host.

## Recorded runs

All three sets use [the same driver](https://github.com/artisanstreet/aqua/tree/6cdd456ce893206630b2d3e2938fda7b6c286937/tools/ui-bench). Each has 75 measured launches. The complete suite recorded 3,600 isolated responses and 40,021 distinct displayed samples from 54,000 sustained clicks. The JSON includes the order, settings, exact payload sizes and per-trial measurements. Press, release and presentation times are relative to the first press in each phase. Latencies are relative to the release that produced the visible sample.

| Run | Measurements |
|---|---|
| 60 Hz, reused profile | [Full report](https://github.com/artisanstreet/aqua/blob/913eaa4e4f23f9f861da8c476afa746e4326f555/suite/warm-60/report.md) · [Raw JSON](https://raw.githubusercontent.com/artisanstreet/aqua/913eaa4e4f23f9f861da8c476afa746e4326f555/suite/warm-60/measurements.json) |
| 120 Hz, reused profile | [Full report](https://github.com/artisanstreet/aqua/blob/913eaa4e4f23f9f861da8c476afa746e4326f555/suite/warm-120/report.md) · [Raw JSON](https://raw.githubusercontent.com/artisanstreet/aqua/913eaa4e4f23f9f861da8c476afa746e4326f555/suite/warm-120/measurements.json) |
| 60 Hz, new profile | [Full report](https://github.com/artisanstreet/aqua/blob/913eaa4e4f23f9f861da8c476afa746e4326f555/suite/fresh-60/report.md) · [Raw JSON](https://raw.githubusercontent.com/artisanstreet/aqua/913eaa4e4f23f9f861da8c476afa746e4326f555/suite/fresh-60/measurements.json) |

See the [combined report](https://github.com/artisanstreet/aqua/blob/913eaa4e4f23f9f861da8c476afa746e4326f555/suite/report.md) and [SHA-256 checksums](https://raw.githubusercontent.com/artisanstreet/aqua/913eaa4e4f23f9f861da8c476afa746e4326f555/suite/artifacts.sha256). Rerunning the locked build in the same workspace preserved all 80 file hashes, including the driver.

Separate batches ran before the interleaved suite on the same shared host. They are available separately for [warm 60 Hz](https://github.com/artisanstreet/aqua/blob/72751d278d5b95214efb2aceab58e9fe9d751ff1/linux-60/report.md), [warm 120 Hz](https://github.com/artisanstreet/aqua/blob/72751d278d5b95214efb2aceab58e9fe9d751ff1/linux-120/report.md) and [new profiles at 60 Hz](https://github.com/artisanstreet/aqua/blob/72751d278d5b95214efb2aceab58e9fe9d751ff1/fresh-60/report.md). An [earlier 60 Hz run](https://github.com/artisanstreet/aqua/blob/4b52eb42edc878b98076763b99eb911b1f4b4a4c/linux-60/report.md) used the same five program binaries. The driver subsequently changed to keep capture open through the refresh after the final presentation. The tables above use only the interleaved suite with that fix.

## Reproduce

Run from a non-root Linux session with the Aqua build dependencies, WebKitGTK 4.1, libxdo, PipeWire development headers, a Wayland-capable Mesa installation, DejaVu Sans, D-Bus, the GTK desktop portal, gdbus, Rust, Node, pnpm, just, rsync, GNU tar and gzip. The recorded build used Rust 1.100.0, Node 24.18.0 and pnpm 11.13.0. FFmpeg is optional for warmup recordings.

```sh
cd tools/ui-bench
just build
just test
target/release/ui-bench --software --suite --trials 15 --out results/suite
```

The suite writes `results/suite/report.md` and a directory per condition. For a single condition, replace `--suite` with `--hz 60` or `--hz 120`. Add `--fresh-profile` for new XDG directories on every launch. The OS file cache stays warm. `--record` saves each unscored warmup as an MP4. `--frameworks aqua,rune` selects a subset. Each run writes `report.md` and `measurements.json`, plus screenshots, timings and stderr for each launch.

### Repeating the 240 Hz test

At high refresh rates Fakeland can read the next buffer before it finishes a queued capture. The runner rejects that sample when its release falls after the recorded commit. The optional build reads the same row of pixels at presentation, before the next buffer can replace it. This keeps the timestamp checks, scoring and all five program binaries unchanged.

After `just build`, run the following from `tools/ui-bench` with Cargo 1.97 or later, Bash, Git, jq and GNU patch. The recipe extracts the locked Fakeland source into `target/presentation` and builds and tests a second controller there. It leaves the Cargo checkout and original lockfile intact.

```sh
just build-presentation
target/presentation/release/ui-bench --software --hz 240 --trials 5 --out results/warm-240
```

The new reports record the capture mode. Keep synchronous and deferred results separate. The [supplemental 240 Hz comparison](https://github.com/artisanstreet/aqua/pull/137) used three independently warmed groups of five trials per program. Its [build record](https://github.com/artisanstreet/aqua/blob/79f8d4fb08046310e19a5190f3fb17f755d274f3/data/provenance.json) pins the original controller revision and capture change.

Each report estimates CPU milliseconds per visible change within each trial, then takes the median. The deadline table pools sustained requests and counts the fraction visible within one and two refresh periods after release. Skipped updates stay in the denominator.

# Desktop UI performance

## Mac mini results for 16 December 2026

At **144 clicks per second**, Aqua showed **all 6,048 requested changes** in the service monitor. The other four apps also reached the correct final state in each run. Some intermediate changes never appeared as distinct updates.

![Distinct changes shown out of 6,048 at 144 clicks per second](https://raw.githubusercontent.com/artisanstreet/aqua/a82638600dc8b9906d6a8127d8d2c798772403f0/charts/wide/01-changes.png)

[Download the chart pack](https://raw.githubusercontent.com/artisanstreet/aqua/a82638600dc8b9906d6a8127d8d2c798772403f0/aqua-m6.zip) · [16:9 slides](https://raw.githubusercontent.com/artisanstreet/aqua/a82638600dc8b9906d6a8127d8d2c798772403f0/charts/aqua-wide.pdf) · [4:5 social cards](https://raw.githubusercontent.com/artisanstreet/aqua/a82638600dc8b9906d6a8127d8d2c798772403f0/charts/aqua-social.pdf) · [Results CSV](https://raw.githubusercontent.com/artisanstreet/aqua/a82638600dc8b9906d6a8127d8d2c798772403f0/raw/overview.csv)

Each client drew the same 1024 × 720 window with 768 cells, 57 labels and one button. We tested [Aqua 87589c84](https://github.com/artisanstreet/aqua/commit/87589c8483056d31bc19ab62ee9993a7832be191) on an Apple M6 Mac mini with 16 GiB of memory, macOS 27.2.1 and a 144 Hz display at 2× scale. All 25 warmups and 350 scored launches succeeded without retries.

| Client | Changes shown out of 6,048 | Updates/s ↑ | Single click (ms) ↓ | CPU (% of one core) ↓ | Active memory (MiB) ↓ |
|---|---:|---:|---:|---:|---:|
| Aqua | 6,048 | 143.5 | 14.8 | 41.6 | 107.6 |
| GPUI | 5,660 | 138.0 | 17.7 | 48.2 | 92.6 |
| Electron | 5,586 | 136.8 | 21.3 | 74.5 | 212.2 |
| Tauri | 3,031 | 71.7 | 25.7 | 69.3 | 140.2 |
| Rune | 2,325 | 52.1 | 34.7 | 44.5 | 112.7 |

The counts total 14 three-second runs of 432 clicks each. The rate uses the longer of three seconds and the time from the first release until the final change appears. That last change can take the rate below 144 updates/s even when every change appears. Aqua led GPUI in 13 of 14 paired rounds and ranged from 143.3 to 143.7 updates/s.

The other columns show medians. The single-click result pools 448 isolated clicks per app and measures release to the ScreenCaptureKit presentation timestamp. It excludes hardware input and panel scanout. CPU and memory include helpers and come from separate runs at 144 clicks/s. GPUI used the least active memory. Rune opened its window first on median and Tauri shipped the smallest app. These results describe this workload on one machine.

[All metrics](https://raw.githubusercontent.com/artisanstreet/aqua/a82638600dc8b9906d6a8127d8d2c798772403f0/charts/wide/04-results.png) · [Per-launch data](https://raw.githubusercontent.com/artisanstreet/aqua/a82638600dc8b9906d6a8127d8d2c798772403f0/raw/rounds.csv) · [Distributions](https://raw.githubusercontent.com/artisanstreet/aqua/a82638600dc8b9906d6a8127d8d2c798772403f0/raw/summary.csv) · [Raw trials](https://raw.githubusercontent.com/artisanstreet/aqua/a82638600dc8b9906d6a8127d8d2c798772403f0/raw/trials.jsonl.gz) · [Build and run details](https://raw.githubusercontent.com/artisanstreet/aqua/a82638600dc8b9906d6a8127d8d2c798772403f0/raw/method.json) · [Reproduce on macOS](#reproduce-on-macos)

### Where GPUI used fewer resources

These follow-up tests used the same Mac, GPUI 0.3.0 and temporary variants of Aqua 87589c84. The table above and the promo charts use the original builds. The [diagnostic trials](https://raw.githubusercontent.com/artisanstreet/aqua/f5e4a69b5d2b597a78deaec8d9870cd2956bc371/diagnostics/trials.csv) identify each experiment and include its warmup as round zero. Medians below exclude warmups unless specified.

#### Binary size

Both release executables were stripped. GPUI shipped 8,443,152 bytes and Aqua 11,918,608. The Mach-O machine code section alone was 5,544,872 versus 8,657,576 bytes.

The Apple linker traced a live path from Aqua's window draw through [managed images](../../crates/aqua/src/images/application.rs) to the [playback worker](../../crates/aqua/src/images/playback/workers.rs), animated AVIF and rav1d. The grid uses no images, but a running view can request an animation. GPUI's executable contained no rav1d symbols. In a size-only build, disconnecting the worker from frame decoding reduced Aqua to **9,931,984 bytes**. That accounts for **57% of the gap**. This variant cannot play streamed animations.

The [link map totals by crate](https://raw.githubusercontent.com/artisanstreet/aqua/f5e4a69b5d2b597a78deaec8d9870cd2956bc371/diagnostics/link-map.csv) show 1,248,200 fewer bytes from rav1d, 302,317 from aqua-media and 241,349 from oxideav-heif in the disconnected build (`noplay`). The remaining 1.42 MiB reflects many differences. For example, that build still linked 5.23 MiB of Aqua crates versus 2.48 MiB of GPUI crates, excluding the benchmark clients. GPUI linked more regex and SVG parsing code. These are live symbol sizes. File sizes also include alignment and Mach-O metadata.

#### Active memory

GPUI writes glyph pixels directly into CPU-accessible Metal textures in [metal_atlas.rs](https://docs.rs/crate/gpui_platform_apple/0.3.0/source/src/metal_atlas.rs). Aqua [clears a private texture and stages updates through a Metal blit encoder](../../crates/aqua-gpu-metal/src/scene/persistent.rs). A blit copies pixels from an upload buffer into the texture. In the first 12 traced command buffer commits Aqua created 11 blit encoders and GPUI created none.

We changed one step at a time for Aqua's single-channel glyph texture. Each row gives the median of **three** [vmmap snapshots](https://raw.githubusercontent.com/artisanstreet/aqua/f5e4a69b5d2b597a78deaec8d9870cd2956bc371/diagnostics/snapshots.csv) including warmup, taken during separate 144 clicks/s launches in the `factor` experiment. The column measures dirty memory in macOS's “owned unmapped (graphics)” category. It excludes the display surfaces and the application heap.

| Variant | Storage | Clear | Upload | Graphics MiB |
|---|---|---|---|---:|
| control | Private | GPU | Blit | 43.8 |
| shared | Shared | GPU | Blit | 43.5 |
| clear | Shared | CPU | Blit | 39.5 |
| cpu | Shared | CPU | Direct write | 29.5 |

GPUI measured 29.8 MiB in both separate `full` snapshots. The difference varied with each launch. There was no single extra 16 MiB texture. Aqua used a 512 × 512 glyph texture and two drawable slots. GPUI used 1024 × 1024 and three slots. Giving Aqua a third slot increased its surface memory.

The `confirm` experiment ran without vmmap. Each cell is the median process footprint over three scored launches, in MiB.

| Clicks/s | Aqua control | Aqua direct writes | GPUI |
|---|---:|---:|---:|
| 60 | 107.3 | 95.7 | 97.3 |
| 144 | 107.8 | 96.3 | 92.7 |

The direct-write variant showed all 432 changes in the scored 144 clicks/s display check. A production implementation would need to synchronize writes with in-flight reads, especially when reusing atlas regions. The experiment only tested this workload.

The [heap comparison](https://raw.githubusercontent.com/artisanstreet/aqua/f5e4a69b5d2b597a78deaec8d9870cd2956bc371/diagnostics/heap.csv) also found a cost to retaining each cell's background binding. Aqua [creates a derived value for each cell](aqua/src/main.rs). GPUI [rebuilds the cells from a sample counter](gpui/src/main.rs) and clears its element arena after drawing. Across two launches per condition, fixing Aqua's cell colors at their initial values reduced live allocations by about 10,000 and live bytes by 1.20 MiB. With the full initial grid, Aqua held 14.64 MiB of live allocations and GPUI 12.08 MiB. Removing the cells left 10.19 and 8.63 MiB respectively. These are settled heap measurements. They cannot be added to active process footprint.

#### Startup and idle CPU

GPUI mapped its window first in 9 of 14 original pairs and 16 of 24 additional unmodified pairs. In the latter test the medians were 280.2 ms for GPUI and 287.4 ms for Aqua. The paired differences ranged from Aqua leading by 23.1 ms to trailing by 50.5 ms. The timer stops when macOS lists an onscreen window of the requested size.

Aqua called `makeKeyAndOrderFront` before AppKit finished launching. GPUI called it afterward. In ten paired Aqua launches, deferring that call until after launch changed the median from 275.6 to 275.2 ms and won five pairs. This timing difference does not establish a startup bottleneck. The first observed grid in the original 144 clicks/s test appeared at 319.9 ms for Aqua and 410.0 ms for GPUI, including capture setup.

The original idle CPU gap was about **0.4 ms of CPU time over eight seconds**. In [three longer pairs](https://raw.githubusercontent.com/artisanstreet/aqua/f5e4a69b5d2b597a78deaec8d9870cd2956bc371/diagnostics/idle.csv), Aqua shed 8–10 threads while GPUI shed two during the original idle interval. Process CPU time in samples where the thread count fell totaled 0.58–0.68 ms for Aqua and 0.25–0.31 ms for GPUI. The difference is consistent with worker cleanup. The counters cannot identify the exact work done by each exiting thread.

A separate cost appeared after the published idle interval. Aqua's [visible-window trim](../../crates/aqua-transport/src/trim.rs) [requests a frame](../../crates/aqua/src/render/host.rs) after ten seconds. The second drawable arrived 10.005–10.009 seconds after the first in all three scored launches. Moving the trim to four seconds moved the second drawable to 4.006 seconds. GPUI drew twice during startup and stayed quiet afterward. Over 12.5 seconds the median CPU times were 12.22 ms for Aqua and 1.89 ms for GPUI.

## Earlier Apple silicon results for 15 December 2026

The 15 December 2026 run used an Apple M6 Mac mini with 16 GiB of memory, a 12-core GPU and macOS 27.2.1. The display stayed at 144 Hz and 2× scale. The driver sends 60 or 144 clicks per second. Each client draws the same 1024 × 720 service monitor, with 16 rows of 48 cells, 57 labels and a button.

Aqua showed **142.6 distinct updates/s** at 144 clicks/s. Electron showed 134.9 and GPUI 130.7. Aqua beat each of them in 12 of 14 paired rounds.

Electron had less delay between release and the corresponding visible change in all 14 rounds. Its median delay was 14.3 ms versus Aqua’s 17.7 ms. Rune opened its window fastest at 251.2 ms. At 144 clicks/s, GPUI used the least CPU at 45.9% of a core and the least memory at 92.1 MiB. Tauri shipped 6.05 MiB and used system WebKit.

[All 12 charts](https://github.com/artisanstreet/aqua/blob/bba50ba4928be7b8b1e4e5d51588ae0091615689/charts/apple-m6-ui.pdf) · [Download the measurements](https://raw.githubusercontent.com/artisanstreet/aqua/bba50ba4928be7b8b1e4e5d51588ae0091615689/measurements.zip) · [Per-launch CSV](https://github.com/artisanstreet/aqua/blob/bba50ba4928be7b8b1e4e5d51588ae0091615689/raw/rounds.csv) · [Metric summaries](https://github.com/artisanstreet/aqua/blob/bba50ba4928be7b8b1e4e5d51588ae0091615689/raw/summary.csv) · [Paired comparisons](https://github.com/artisanstreet/aqua/blob/bba50ba4928be7b8b1e4e5d51588ae0091615689/raw/pairs.csv) · [Full evidence](https://github.com/artisanstreet/aqua/tree/bba50ba4928be7b8b1e4e5d51588ae0091615689/)

![Median performance and shipped size for the five Mac clients](https://raw.githubusercontent.com/artisanstreet/aqua/bba50ba4928be7b8b1e4e5d51588ae0091615689/charts/overview.png)

| Client | Window ms | Click ms | Updates/s at 60 | Updates/s at 144 | Idle MiB | Active MiB | Shipped MiB |
|---|---:|---:|---:|---:|---:|---:|---:|
| Aqua | 275.0 | 14.4 | 60.0 | 142.6 | 51.2 | 111.3 | 13.13 |
| Rune | 251.2 | 33.5 | 48.3 | 51.4 | 54.3 | 112.2 | 35.08 |
| GPUI | 264.6 | 15.8 | 60.0 | 130.7 | 52.6 | 92.1 | 8.05 |
| Electron | 367.8 | 20.1 | 59.6 | 134.9 | 98.5 | 211.1 | 257.81 |
| Tauri | 304.6 | 22.7 | 54.0 | 71.8 | 71.9 | 140.2 | 6.05 |

Window time ends at the first matching onscreen window. Click time uses isolated inputs. Idle memory uses the final 20 readings. Active memory uses 144 clicks/s. Values are medians except file sizes.

### How to read the results

The driver ran 490 scored launches across seven programs after 35 warmups. The five current clients completed all 350 launches. The two earlier Aqua builds accounted for all 21 scored failures. No launch was retried. Round zero warms each condition separately. Program and condition order rotate. Every scored condition starts a fresh process with existing OS caches. Each number describes this application, machine and input pattern.

**Window and click timing.** A stock launch ends its startup timer when macOS lists the window onscreen. The first observed grid comes from a separate launch with the observer enabled. Its timestamp includes observer startup and gives an upper bound on time to content. Subtracting these values cannot isolate render time. The 16 separate clicks per display run yield 448 observations per current client across the two input rates.

| Client | Window median ms | Slowest window ms | First captured grid ms | Click p50 ms | Click p95 ms | Slowest click ms |
|---|---:|---:|---:|---:|---:|---:|
| Aqua | 275.0 | 297.7 | 409.4 | 14.4 | 20.8 | 31.6 |
| Rune | 251.2 | 295.3 | 386.3 | 33.5 | 41.2 | 45.9 |
| GPUI | 264.6 | 285.8 | 402.6 | 15.8 | 19.0 | 25.1 |
| Electron | 367.8 | 419.3 | 499.7 | 20.1 | 25.3 | 27.0 |
| Tauri | 304.6 | 345.6 | 437.4 | 22.7 | 28.8 | 31.6 |

**Sustained input.** For three seconds the driver posts 180 or 432 clicks through each app’s event queue. It times from immediately before the controller sends the release to the [ScreenCaptureKit display timestamp](https://developer.apple.com/documentation/screencapturekit/scstreamframeinfo/displaytime) for the matching grid. This is a window server measurement. It excludes physical hardware input and panel scanout. The observer sees only the client window. It can miss intermediate states.

The runner checks the center color of every cell and looks for foreground pixels in each text region and the button. It checks text presence without recognizing the characters. A repeated grid counts once. The update rate is the number of distinct verified changes divided by the longer of three seconds and the elapsed time to the final state. A skipped intermediate update can reflect coalescing. A stale final state is a failed trial.

| Client | 144/s middle half | Seen states | Stream delay ms | Within 13.89 ms | Gap p99 ms | Longest gap ms |
|---|---:|---:|---:|---:|---:|---:|
| Aqua | 141.8–143.1 | 99.5% | 17.7 | 0.8% | 9.5 | 16.5 |
| Rune | 49.1–54.2 | 35.9% | 19.9 | 1.5% | 25.7 | 30.3 |
| GPUI | 126.1–142.8 | 91.3% | 17.7 | 4.7% | 15.1 | 23.5 |
| Electron | 133.5–138.1 | 94.0% | 14.3 | 39.4% | 14.3 | 22.6 |
| Tauri | 71.7–71.9 | 50.2% | 19.1 | 0.0% | 21.0 | 30.0 |

The table reports the median share of states seen in each round. Within two display periods, the observer saw 39.4% for Electron and 0.8% for Aqua. By the fourth it was 94.0% and 99.5% respectively. Across all 14 streams, Aqua showed 6,009 of 6,048 requested states, Electron showed 5,661 and GPUI showed 5,553.

The middle half covers the 25th to 75th percentiles of the update rate. Stream delay includes only states that appeared. For a single click, Aqua led on the median at 14.4 ms and GPUI led at the 95th percentile at 19.0 ms. The deadline percentage counts all 432 requests, including skipped states. At 144 Hz, two periods take 13.89 ms. The gap p99 is the median of each run’s 99th percentile between consecutive visible changes. The longest gap is the worst single interval.

![Percentage of requested states visible at each time after release](https://raw.githubusercontent.com/artisanstreet/aqua/bba50ba4928be7b8b1e4e5d51588ae0091615689/charts/deadlines.png)

**Resources and size.** Idle counters run for eight seconds after an 800 ms settling period and helper discovery. Active CPU and memory use a separate three-second input stream with capture deferred until sampling is complete. The active run must still reach the correct final state. We sample [process CPU time and physical footprint](https://github.com/apple-oss-distributions/xnu/blob/main/osfmk/kern/bsd_kern.c) roughly every 100 ms, including descendants and the newly created WebKit GPU, networking and web content processes for Tauri. Membership must stay constant. A matching GPU client appeared in 282 of 282 completed stock and resource measurements. The registry confirms a connection. It supplies no per-app GPU energy, utilization or private graphics memory in this run.

| Client | Idle CPU | CPU at 60/s | CPU at 144/s | CPU ms/change at 60/s | CPU ms/change at 144/s | Peak MiB at 144/s |
|---|---:|---:|---:|---:|---:|---:|
| Aqua | 0.020% | 22.3% | 53.2% | 3.72 | 3.72 | 118.7 |
| Rune | 0.029% | 45.9% | 46.2% | 9.47 | 8.87 | 113.5 |
| GPUI | 0.016% | 25.1% | 45.9% | 4.19 | 3.49 | 94.8 |
| Electron | 0.097% | 55.5% | 74.2% | 9.34 | 5.40 | 212.9 |
| Tauri | 0.163% | 55.1% | 70.0% | 10.17 | 9.75 | 144.9 |

100% CPU represents one occupied core. The CPU cost per change pairs CPU milliseconds per second from a resource run with the visible rate from its display run in that round. Peak memory is the median of each run’s highest sample. Shipped size counts stripped Rust release binaries with embedded assets and Electron’s staged runtime with application files. It excludes system libraries. Tauri uses the WebKit installation supplied by macOS.

### What changed in Aqua

Revised Aqua reached the requested final grid in 28 of 28 high-rate launches. The original reached it in 16 of 28 and the earlier PR in 19 of 28. At 60 clicks/s, CPU use fell from 54.9% to 22.3% of a core while both showed about 60 updates/s. The median paired reduction was 59.4%. Against the earlier PR, the revised code used less CPU in all 14 rounds at 60 clicks/s and more CPU in all nine completed pairs at 144 clicks/s. It displayed a larger share of the high-rate stream in every round.

| Aqua build | States seen at 144/s | Display passed | Resources passed | CPU at 60/s | CPU at 144/s | Shipped MiB |
|---|---:|---:|---:|---:|---:|---:|
| Original Aqua [`13db587`](https://github.com/artisanstreet/aqua/commit/13db587ae26f0c3fc07a8f246485f913cc041168) | 67.6% | 9/14 | 7/14 | 54.9% | 73.7% | 16.08 |
| Earlier PR [`9d8cb9a`](https://github.com/artisanstreet/aqua/commit/9d8cb9a85d077adb39692ff7ae5f5189e19c83ee) | 67.5% | 10/14 | 9/14 | 25.6% | 47.6% | 13.13 |
| Revised Aqua [`fecda8d`](https://github.com/artisanstreet/aqua/commit/fecda8dddb88f0fb35554266f09b099c7c3d3c67) | 99.5% | 14/14 | 14/14 | 22.3% | 53.2% | 13.13 |

![Each high-rate Aqua trial, grid coverage, 60-click CPU and program size](https://raw.githubusercontent.com/artisanstreet/aqua/bba50ba4928be7b8b1e4e5d51588ae0091615689/charts/changes.png)

The observer missed the final grid in 21 scored launches and one warmup. AppKit received the expected mouse events in order. In the high-rate timeouts, the last observed sample was one behind even after the eight-second wait. The [failure log](https://raw.githubusercontent.com/artisanstreet/aqua/bba50ba4928be7b8b1e4e5d51588ae0091615689/raw/failures.jsonl) and [preserved captures](https://github.com/artisanstreet/aqua/tree/bba50ba4928be7b8b1e4e5d51588ae0091615689/raw/failures) keep those runs visible. For coverage, the failed display captures were decoded against the same 768-cell reference. Time, CPU and throughput summaries use only completed runs.

Aqua’s median time to an onscreen window fell from 282.5 ms to 275.0 ms. The revised build opened faster in 9 of 14 rounds. That advantage was less consistent than the reduction in CPU at 60 clicks/s, which held in all 14 rounds.

The [production PR](https://github.com/artisanstreet/aqua/pull/137) keeps pending work until Metal provides a drawable and wakes the renderer when the drawable returns. It also avoids delaying input after an idle turn, reuses scene handles, removes redundant scene walks and starts Core Text discovery while a text window opens. The benchmark client is identical across the three builds. In a separate recording, the [initial frame and 12 updates](https://raw.githubusercontent.com/artisanstreet/aqua/bba50ba4928be7b8b1e4e5d51588ae0091615689/raw/recordings/rgba.csv) matched pixel for pixel.

### Checks outside the service monitor

A separate [scrolling test](https://github.com/artisanstreet/aqua/blob/fecda8dddb88f0fb35554266f09b099c7c3d3c67/crates/aqua-runtime/tests/collection_scroll_build.rs) builds 600 frames of a virtualized transcript. The test is unchanged across all three revisions. Across 30 matched rounds, revised Aqua reduced total frame construction time by 8.2% on the Mac and 7.5% on the Ryzen 7 9800X3D under WSL2. The revised build was faster in 30 of 30 Mac runs and 24 of 30 WSL2 runs. Each percentage is the median saving within a pair. The 99th percentile improved in 29 of 30 pairs on the Mac and 17 on WSL2. [Scroll measurements](https://raw.githubusercontent.com/artisanstreet/aqua/bba50ba4928be7b8b1e4e5d51588ae0091615689/raw/scroll.json)

![Relative time saved during transcript scrolling on both machines](https://raw.githubusercontent.com/artisanstreet/aqua/bba50ba4928be7b8b1e4e5d51588ae0091615689/charts/scroll.png)

In Aqua’s existing [5,000-message test](https://github.com/artisanstreet/aqua/blob/fecda8dddb88f0fb35554266f09b099c7c3d3c67/crates/aqua/tests/perf_scene.rs), the median time saved when resizing was 48.6% (12 of 12 pairs faster) on the Mac and 43.7% (12 of 12 pairs faster) on WSL2. On the Mac, appending text took 13.4% less time in the median pair and was faster in all 12 pairs. Building the full transcript for the first time took about 1.57 seconds on both revisions. These tests measure CPU work and exclude the window and GPU.

In the resize phase, average allocation calls per step fell from 13,579 to 31 on both hosts. This measures how often the allocator ran. The memory footprint measurements come from the separate native window runs.

The tests also include first builds, idle frames and streaming text at 100, 1,000 and 5,000 messages. [Mac results](https://raw.githubusercontent.com/artisanstreet/aqua/bba50ba4928be7b8b1e4e5d51588ae0091615689/raw/transcript-mac.json) and [WSL2 results](https://raw.githubusercontent.com/artisanstreet/aqua/bba50ba4928be7b8b1e4e5d51588ae0091615689/raw/transcript.json) include all sizes.

The WSL2 host was shared. An initial WSL2 scroll build produced identical binaries due to a shared Cargo target directory. I discarded that attempt, rebuilt in separate directories and checked distinct executable hashes before timing.

![Frame build times and allocation counts for 5,000 messages](https://raw.githubusercontent.com/artisanstreet/aqua/bba50ba4928be7b8b1e4e5d51588ae0091615689/charts/transcript.png)

### Revisions and records

The run used [benchmark sources at 4b90d8c](https://github.com/artisanstreet/aqua/tree/4b90d8c0510730bd1a3479d82c77ac3d3779dc79/tools/ui-bench), [Rune at 757067e](https://github.com/anomalyco/rune/commit/757067e9de7f1f176fe6e4bb83c684444b0f804d), GPUI 0.3.0, Electron 45.7.0 and Tauri 2.13.1. The [hardware report](https://raw.githubusercontent.com/artisanstreet/aqua/bba50ba4928be7b8b1e4e5d51588ae0091615689/raw/hardware.txt), [environment](https://raw.githubusercontent.com/artisanstreet/aqua/bba50ba4928be7b8b1e4e5d51588ae0091615689/raw/environment.json), [binary hashes](https://raw.githubusercontent.com/artisanstreet/aqua/bba50ba4928be7b8b1e4e5d51588ae0091615689/raw/build.sha256), [measurement definitions](https://raw.githubusercontent.com/artisanstreet/aqua/bba50ba4928be7b8b1e4e5d51588ae0091615689/raw/method.json), [validation counts](https://raw.githubusercontent.com/artisanstreet/aqua/bba50ba4928be7b8b1e4e5d51588ae0091615689/raw/audit.json) and [compressed trial log](https://raw.githubusercontent.com/artisanstreet/aqua/bba50ba4928be7b8b1e4e5d51588ae0091615689/raw/trials.jsonl.gz) are pinned to the same run. The logs confirm 87,920 matching presses and releases across the five current clients.

### Reproduce on macOS

Use a logged-in Mac desktop with an active 144 Hz display, the project’s Apple build dependencies, Xcode, the Metal toolchain, Rust, Node, pnpm and just. For the measured build, the LunarG SDK provides DXC and SPIRV-Cross. The same variables appear in the repository’s macOS CI configuration. Close other WebKit applications if the driver cannot uniquely attribute a new helper. Use a new output directory each time.

The following commands build the five clients in the current checkout. Run them from the repository root. The Aqua version will be the one in that checkout.

```sh
sdk="$HOME/VulkanSDK/1.4.363.1/macOS"
export PATH="$sdk/bin:$PATH"
export AQUA_DXC_SPIRV="$sdk/bin/dxc"
export AQUA_DXCOMPILER="$sdk/lib/libdxcompiler.dylib"
export AQUA_SPIRV_CROSS_C="$sdk/lib/libspirv-cross-c-shared.dylib"
cd tools/ui-bench
just build-macos
caffeinate -di target/release/ui-bench-macos --trials 14 --rates 60,144 --seconds 3 --clicks 16 --idle-ms 8000 --out results/mac-five
```

To repeat the seven-program comparison, keep the same environment and return to the repository root. Use Bash in a full clone with the Aqua repository as `origin`. These commands fetch both PRs and assemble separate source trees so that Cargo cannot reuse an executable from another revision.

```bash
set -euo pipefail
git fetch origin refs/pull/135/head refs/pull/137/head
work=$(mktemp -d)
for pair in aqua=fecda8d baseline=13db587 previous=9d8cb9a; do
    root="$work/${pair%=*}"
    mkdir -p "$root"
    git archive "${pair#*=}" | tar -xf - -C "$root"
    git archive 4b90d8c tools/ui-bench | tar -xf - -C "$root"
done
cd "$work/aqua/tools/ui-bench"
just build-macos
suite="$PWD"
frameworks=-Wl,-framework,ScreenCaptureKit,-framework,CoreMedia,-framework,CoreVideo,-framework,ImageIO,-framework,Cocoa,-framework,CoreGraphics
for version in baseline previous; do
    (
        cd "$work/$version/tools/ui-bench"
        export CARGO_TARGET_DIR="$PWD/target"
        cargo build --release --locked -p aqua-bench
        cp -p target/release/aqua-bench "$suite/target/mac/stock/$version-bench"
        cargo rustc --release --locked -p aqua-bench -- -C "link-arg=$suite/target/mac/capture.o" -C "link-arg=$frameworks"
        cp -p target/release/aqua-bench "$suite/target/mac/capture/$version-bench"
    )
done
shasum -a 256 target/mac/{stock,capture}/{aqua,baseline,previous}-bench
caffeinate -di target/release/ui-bench-macos --programs aqua,rune,gpui,electron,tauri,baseline,previous --passes stock,display,resources --rates 60,144 --trials 14 --seconds 3 --clicks 16 --idle-ms 8000 --out results/apple-m6
```

The driver records successful scored launches in `trials.jsonl`, per-launch records in the matching subdirectories and exceptions in `failures.jsonl`, including round zero. It exits with an error after completing the schedule if any launch failed. Preserve those rows. To capture an unscored sequence, run the same executable with `--passes record --rates 144 --seconds 2` and a fresh `--out` directory.

The CPU controls use the same separate source trees. Run these tests from each tree’s root using separate target directories. For scrolling, run all six orders of the three Aqua revisions five times each. For the scene test, alternate the original and revised builds across 12 matched rounds. Start with a warmup for each executable and omit the warmup from summaries.

```sh
export CARGO_TARGET_DIR="$PWD/target"
cargo test --release --locked -p aqua-runtime --test collection_scroll_build -- --ignored --nocapture --exact collection_scroll_build_report
cargo test --release --locked -p aqua --test perf_scene -- --ignored --nocapture --exact perf_scene_report
```

Use the times emitted by the tests. These exclude Cargo and build time. For the recorded runs, we compiled each test once, checked the hashes and ran the test executables directly. The JSON files record the commands and run order.

## Earlier Linux measurements with software rendering

These tables describe the original Aqua build. The [optimized comparison](https://github.com/artisanstreet/aqua/pull/137) includes [12 charts](https://github.com/artisanstreet/aqua/blob/79f8d4fb08046310e19a5190f3fb17f755d274f3/charts/desktop-ui-performance.pdf) and a separate experiment that alternates the original and optimized builds.

Across 225 measured launches on a shared WSL2 host with software rendering, Aqua used the least memory at 60 Hz. Its process tree used 80.6 MiB idle and 89.5 MiB under sustained input. Aqua displayed 43.6 updates/s and spent an estimated 29.9 CPU ms per displayed change. Rune displayed 56.0 updates/s at 6.7 CPU ms per change and had the fastest warm startup (139.0 ms) and click response (16.5 ms).

At 120 Hz, Electron showed the most updates at 99.8/s. Tauri had the smallest shipped payload at 6.63 MiB and depended on system WebKitGTK. These results describe one service monitor with frequent grid and text updates.

[View all five charts as a PDF](https://github.com/artisanstreet/aqua/blob/9f9d5baf1f8b48537c4f7f31a5780543434270c7/suite/charts/desktop-ui-performance.pdf)

### Startup at 60 Hz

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

### Memory, CPU and shipped size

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

### Click latency in milliseconds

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

### Sustained updates

Each click advances all 16 services by one sample. Updates/s counts distinct samples that reached the display, including time spent finishing queued work. Skipped % counts samples that never appeared individually. The last update measures the delay between the final release and its visible result.

![Distinct updates shown per second at 60 and 120 Hz, with all 15 trials and their middle 50%](https://raw.githubusercontent.com/artisanstreet/aqua/9f9d5baf1f8b48537c4f7f31a5780543434270c7/suite/charts/throughput.png)

With warm profiles, Rune displayed more distinct updates than Aqua in every 60 Hz round. Electron and Rune had similar medians at 60 Hz, with Electron ahead in seven of 15 rounds. At 120 Hz, Electron led all five programs in 12 of 15 rounds.

#### 60 Hz with 180 clicks and a warm profile

| Program | Updates/s | Middle 50% | Skipped % | Last update ms, median / max | Active PSS MiB | CPU % |
|---|---:|---:|---:|---:|---:|---:|
| Aqua | 43.6 | 39.4–47.7 | 26.7 | 43.3 / 85.9 | 89.5 | 124.8 |
| Rune | 56.0 | 52.1–57.9 | 6.7 | 27.5 / 60.6 | 93.4 | 37.7 |
| GPUI | 54.1 | 50.7–58.3 | 9.4 | 29.6 / 61.5 | 117.6 | 54.3 |
| Electron | 56.4 | 54.0–57.7 | 5.6 | 36.7 / 42.7 | 285.6 | 57.8 |
| Tauri | 51.3 | 44.4–56.9 | 13.9 | 47.8 / 543.1 | 330.0 | 128.7 |

#### 120 Hz with 360 clicks and a warm profile

| Program | Updates/s | Middle 50% | Skipped % | Last update ms, median / max | Active PSS MiB | CPU % |
|---|---:|---:|---:|---:|---:|---:|
| Aqua | 51.6 | 45.1–65.8 | 56.4 | 31.8 / 71.1 | 93.6 | 153.0 |
| Rune | 70.8 | 62.5–90.7 | 40.8 | 19.5 / 45.5 | 93.7 | 54.1 |
| GPUI | 66.7 | 54.7–89.0 | 44.2 | 29.1 / 44.5 | 118.1 | 65.2 |
| Electron | 99.8 | 96.6–107.3 | 16.7 | 20.7 / 404.3 | 307.6 | 87.4 |
| Tauri | 58.1 | 47.4–61.0 | 48.3 | 44.6 / 2571.4 | 329.6 | 154.4 |

Tauri’s last update took over a second in five of its 15 runs at 120 Hz. Its median of 44.6 ms hides those delays. The slowest response took 2.57 seconds.

![Time to show the final update after 360 clicks. Five Tauri runs exceeded one second.](https://raw.githubusercontent.com/artisanstreet/aqua/9f9d5baf1f8b48537c4f7f31a5780543434270c7/suite/charts/last-update.png)

#### Process and memory costs

100% CPU means one fully occupied logical core. The table shows process counts at the end of the stream and the median sampled peak PSS. CPU ms/update estimates the total processor time spent per displayed change, including input handling and work on skipped samples. Each trial divides its active CPU percentage by its updates per second and multiplies by ten.

| Program | Processes at 60 / 120 Hz | Peak PSS at 60 Hz, MiB | Peak PSS at 120 Hz, MiB | CPU ms/update at 60 Hz | CPU ms/update at 120 Hz |
|---|---:|---:|---:|---:|---:|
| Aqua | 1 / 1 | 90.3 | 94.3 | 29.9 | 30.3 |
| Rune | 1 / 1 | 94.3 | 96.0 | 6.7 | 7.3 |
| GPUI | 1 / 1 | 117.9 | 118.4 | 10.4 | 9.8 |
| Electron | 7 / 7 | 306.8 | 348.3 | 10.4 | 8.8 |
| Tauri | 3 / 3 | 333.1 | 332.4 | 25.5 | 27.7 |

#### Frame spacing and host load

The gap columns show the 95th percentile of time between distinct displayed updates. The late columns give the proportion of compositor wakeups that missed their deadlines by over 2 ms across each run. These include periods outside the sustained test. Across the 225 measured launches, 5.2% of wakeups were late. The highest rate in a single trial was 23.8%. Small differences such as the 0.4 updates/s between Electron and Rune at 60 Hz fall within the observed variation.

| Program | 60 Hz gap P95 ms | 120 Hz gap P95 ms | 60 Hz late % | 120 Hz late % | New profile late % |
|---|---:|---:|---:|---:|---:|
| Aqua | 50.0 | 33.3 | 6.27 | 6.21 | 5.02 |
| Rune | 32.8 | 25.5 | 4.97 | 5.07 | 5.94 |
| GPUI | 33.3 | 25.0 | 5.26 | 5.41 | 5.83 |
| Electron | 30.4 | 16.8 | 5.69 | 3.78 | 4.75 |
| Tauri | 33.7 | 35.0 | 4.50 | 5.17 | 5.16 |

### Environment

Measured on 14 December 2026 with an AMD Ryzen 7 9800X3D, 16 logical CPUs, Ubuntu 24.04 under WSL2, kernel 6.18.58.1 and Rust 1.100.0. The display uses Pixman. The programs requested software OpenGL and Vulkan with Mesa 25.2.8 and llvmpipe. These figures describe this workload on a CPU-rendered desktop. Other jobs were running on the host. A GPU-accelerated desktop or a quieter host can produce different results.

Aqua uses the source at [1fe94aa](https://github.com/artisanstreet/aqua/commit/1fe94aa32aba1417fa022554c25eec1fb89cd0f6). [Rune](https://github.com/anomalyco/rune/tree/757067e9de7f1f176fe6e4bb83c684444b0f804d) uses its upstream dependency patches with implicit animations disabled for immediate updates. [GPUI](https://crates.io/crates/gpui/0.3.0) uses Zed’s 0.3.0 release. Electron 45.7.0 and Tauri 2.13.1 with WebKitGTK 2.52.6 share the same local DOM implementation. The driver uses [Fakeland](https://github.com/zortax/fakeland/tree/e374fc0ad1190f081cddf498bbe8fe96fdb94902). Each program builds separately to avoid feature unification across frameworks.

### How the runner measures performance

The runner opens a private 1024 × 720 Wayland display for each launch. The five programs request DejaVu Sans and render the same service monitor with a **Next sample** button, a 16 × 48 grid, two numeric columns and a sample counter. The runner warms up each condition once per program. It then runs each program’s three conditions back to back. Over 15 rounds, each program and condition occupies every combination of the five program positions and the three condition positions exactly once. Video recording stays off.

- **Startup** starts just before launch, after the desktop settings portal responds. A presentation must have the expected colors in all 768 cells, blocks, legend and button, plus text in each label region.
- **Input** uses pointer presses and releases on the Next sample button. The latency test spaces clicks by at least one seventh of a second and rejects overlapping responses. The sustained test sends three seconds of clicks at the display rate. Its denominator is the longer of three seconds and the time from first press to last presentation.
- **Frame checks** identify each sample by the colors of 48 cells in the top row. Timing uses the observed presentation event, even when a scheduled refresh arrived late. The runner rejects lost captures, missing clicks, inconsistent timestamps and an incorrect final sample. It checks the full scene again after each phase.
- **Resources** cover the program and its descendants. After an 800 ms settling period, the runner samples two seconds of idle time. Active sampling spans the first sustained click through the final presentation. The interval is 100 ms. CPU uses the first and last process counters inside each window. PSS divides shared pages among the processes using them. The raw data also includes summed RSS, swap and thread counts.
- **Shipped bytes** cover stripped release executables with embedded assets for the Rust programs and the full staged runtime with program files for Electron. Compressed sizes use sorted GNU tar archives with normalized ownership and timestamps, then gzip level 6.

The tables show medians across trials unless indicated. The middle 50% spans the 25th to 75th percentiles. Click and frame-gap percentiles pool individual observations. The measurements include scheduling delays on this shared host.

### Recorded runs

All three sets use [the same driver](https://github.com/artisanstreet/aqua/tree/6cdd456ce893206630b2d3e2938fda7b6c286937/tools/ui-bench). Each has 75 measured launches. The complete suite recorded 3,600 isolated responses and 40,021 distinct displayed samples from 54,000 sustained clicks. The JSON includes the order, settings, exact payload sizes and per-trial measurements. Press, release and presentation times are relative to the first press in each phase. Latencies are relative to the release that produced the visible sample.

| Run | Measurements |
|---|---|
| 60 Hz, reused profile | [Full report](https://github.com/artisanstreet/aqua/blob/913eaa4e4f23f9f861da8c476afa746e4326f555/suite/warm-60/report.md) · [Raw JSON](https://raw.githubusercontent.com/artisanstreet/aqua/913eaa4e4f23f9f861da8c476afa746e4326f555/suite/warm-60/measurements.json) |
| 120 Hz, reused profile | [Full report](https://github.com/artisanstreet/aqua/blob/913eaa4e4f23f9f861da8c476afa746e4326f555/suite/warm-120/report.md) · [Raw JSON](https://raw.githubusercontent.com/artisanstreet/aqua/913eaa4e4f23f9f861da8c476afa746e4326f555/suite/warm-120/measurements.json) |
| 60 Hz, new profile | [Full report](https://github.com/artisanstreet/aqua/blob/913eaa4e4f23f9f861da8c476afa746e4326f555/suite/fresh-60/report.md) · [Raw JSON](https://raw.githubusercontent.com/artisanstreet/aqua/913eaa4e4f23f9f861da8c476afa746e4326f555/suite/fresh-60/measurements.json) |

See the [combined report](https://github.com/artisanstreet/aqua/blob/913eaa4e4f23f9f861da8c476afa746e4326f555/suite/report.md) and [SHA-256 checksums](https://raw.githubusercontent.com/artisanstreet/aqua/913eaa4e4f23f9f861da8c476afa746e4326f555/suite/artifacts.sha256). Rerunning the locked build in the same workspace preserved all 80 file hashes, including the driver.

Separate batches ran before the interleaved suite on the same shared host. They are available separately for [warm 60 Hz](https://github.com/artisanstreet/aqua/blob/72751d278d5b95214efb2aceab58e9fe9d751ff1/linux-60/report.md), [warm 120 Hz](https://github.com/artisanstreet/aqua/blob/72751d278d5b95214efb2aceab58e9fe9d751ff1/linux-120/report.md) and [new profiles at 60 Hz](https://github.com/artisanstreet/aqua/blob/72751d278d5b95214efb2aceab58e9fe9d751ff1/fresh-60/report.md). An [earlier 60 Hz run](https://github.com/artisanstreet/aqua/blob/4b52eb42edc878b98076763b99eb911b1f4b4a4c/linux-60/report.md) used the same five program binaries. The driver subsequently changed to keep capture open through the refresh after the final presentation. The tables above use only the interleaved suite with that fix.

### Reproduce

Run from a non-root Linux session with the Aqua build dependencies, WebKitGTK 4.1, libxdo, PipeWire development headers, a Wayland-capable Mesa installation, DejaVu Sans, D-Bus, the GTK desktop portal, gdbus, Rust, Node, pnpm, just, rsync, GNU tar and gzip. The recorded build used Rust 1.100.0, Node 24.18.0 and pnpm 11.13.0. FFmpeg is optional for warmup recordings.

```sh
cd tools/ui-bench
just build
just test
target/release/ui-bench --software --suite --trials 15 --out results/suite
```

The suite writes `results/suite/report.md` and a directory per condition. For a single condition, replace `--suite` with `--hz 60` or `--hz 120`. Add `--fresh-profile` for new XDG directories on every launch. The OS file cache stays warm. `--record` saves each unscored warmup as an MP4. `--frameworks aqua,rune` selects a subset. Each run writes `report.md` and `measurements.json`, plus screenshots, timings and stderr for each launch.

#### Repeating the 240 Hz test

At high refresh rates Fakeland can read the next buffer before it finishes a queued capture. The runner rejects that sample when its release falls after the recorded commit. The optional build reads the same row of pixels at presentation, before the next buffer can replace it. This keeps the timestamp checks, scoring and all five program binaries unchanged.

After `just build`, run the following from `tools/ui-bench` with Cargo 1.97 or later, Bash, Git, jq and GNU patch. The recipe extracts the locked Fakeland source into `target/presentation` and builds and tests a second controller there. It leaves the Cargo checkout and original lockfile intact.

```sh
just build-presentation
target/presentation/release/ui-bench --software --hz 240 --trials 5 --out results/warm-240
```

The new reports record the capture mode. Keep synchronous and deferred results separate. The [supplemental 240 Hz comparison](https://github.com/artisanstreet/aqua/pull/137) used three independently warmed groups of five trials per program. Its [build record](https://github.com/artisanstreet/aqua/blob/79f8d4fb08046310e19a5190f3fb17f755d274f3/data/provenance.json) pins the original controller revision and capture change.

Each report estimates CPU milliseconds per visible change within each trial, then takes the median. The deadline table pools sustained requests and counts the fraction visible within one and two refresh periods after release. Skipped updates stay in the denominator.

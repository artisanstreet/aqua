# Desktop UI benchmark

Each framework gets one warmup and 10 measured launches. Each run renders a 1024 × 720 service monitor on a 60 Hz virtual display. A click advances 16 rows of 48 cells and updates their request rates, latencies and the sample counter.

| Framework | Startup ms | Idle PSS MiB | Active PSS MiB | Idle CPU % | Active CPU % | Updates/s | Shipped MiB | .tar.gz MiB |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Aqua | 429.3 | 87.1 | 95.7 | 0.01 | 132.8 | 49.6 | 22.92 | 10.01 |
| Rune | 179.9 | 97.8 | 99.0 | 0.10 | 37.1 | 57.2 | 48.44 | 20.27 |
| GPUI | 365.5 | 119.3 | 126.5 | 0.01 | 53.7 | 55.2 | 26.17 | 10.03 |
| Electron | 833.0 | 253.5 | 286.9 | 0.03 | 52.4 | 57.2 | 274.08 | 118.29 |
| Tauri | 792.5 | 326.2 | 333.6 | 0.02 | 118.3 | 49.3 | 6.63 | 2.25 |

| Framework | P95 startup ms | Click to commit ms | Click to display ms | P95 click ms | P95 frame gap ms | Final update ms | Skipped % | Late wakes % |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Aqua | 722.7 | 22.52 | 32.60 | 48.35 | 34.07 | 39.2 | 16.7 | 4.04 |
| Rune | 236.5 | 6.10 | 16.29 | 24.61 | 20.76 | 22.5 | 4.4 | 2.71 |
| GPUI | 607.4 | 27.30 | 35.37 | 47.42 | 33.27 | 30.2 | 7.5 | 3.12 |
| Electron | 1195.2 | 11.05 | 22.08 | 33.73 | 29.16 | 30.8 | 4.2 | 3.74 |
| Tauri | 1175.8 | 28.44 | 37.76 | 53.15 | 33.46 | 48.7 | 16.7 | 4.56 |

Measured on AMD Ryzen 7 9800X3D 8-Core Processor with Linux 6.18.58.1-microsoft-standard-WSL2 x86_64 GNU/Linux and rustc 1.100.0 (0ef1bc386 2026-11-09).

The compositor uses Pixman. Clients request software rendering for OpenGL and Vulkan.

After the desktop settings portal responds, startup runs from process launch to the first presentation with verified content. Each framework reuses its own XDG config, data and cache directories after warmup. Each round starts new processes and rotates which framework starts first.

Each trial idles for 2000 ms and measures 16 individual clicks. Each response must appear before the next click. The sustained test then sends 60 clicks per second for 3 seconds. Latency begins at button release. Updates/s counts distinct displayed samples and includes time to drain queued work. Final update measures the delay from the last release to its displayed result. Skipped updates never appeared as distinct frames. Late wakes measure how often the compositor missed a deadline by over 2 ms.

The tables show trial medians, pooled click and frame percentiles, and the fraction of all late wakes. Every 100 ms the runner samples the program and its descendants. Proportional set size (PSS) divides each shared page among processes using it. CPU uses 100% per logical core. Sizes cover files shipped with the program, including Electron’s runtime and excluding system libraries such as WebKitGTK. The JSON includes per-frame timings, summed RSS, peak memory, swap and process counts.

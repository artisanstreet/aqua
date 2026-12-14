# Desktop UI benchmark

Each framework gets one warmup and 10 measured launches. Each run renders a 1024 × 720 service monitor on a 60 Hz virtual display. A click advances 16 rows of 48 cells and updates their request rates, latencies and the sample counter.

| Framework | Startup ms | Idle PSS MiB | Active PSS MiB | Idle CPU % | Active CPU % | Updates/s | Shipped MiB | .tar.gz MiB |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Aqua | 261.4 | 118.3 | 125.7 | 0.00 | 160.0 | 53.6 | 22.92 | 10.01 |
| Rune | 108.4 | 134.1 | 134.8 | 0.10 | 34.7 | 56.1 | 48.44 | 20.27 |
| GPUI | 432.8 | 154.0 | 159.3 | 0.01 | 56.6 | 58.5 | 26.17 | 10.03 |
| Electron | 759.5 | 293.4 | 329.4 | 0.02 | 47.7 | 59.1 | 274.08 | 118.29 |
| Tauri | 748.6 | 355.7 | 367.2 | 0.28 | 131.1 | 56.8 | 6.63 | 2.25 |

| Framework | P95 startup ms | Click to commit ms | Click to display ms | P95 click ms | P95 frame gap ms | Final update ms | Skipped % | Late wakes % |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Aqua | 354.5 | 15.58 | 27.12 | 50.69 | 33.34 | 27.0 | 10.3 | 2.60 |
| Rune | 186.7 | 4.17 | 14.23 | 22.48 | 29.40 | 26.8 | 6.1 | 3.00 |
| GPUI | 1843.4 | 20.31 | 31.55 | 58.50 | 17.75 | 21.0 | 2.5 | 2.46 |
| Electron | 2185.3 | 11.31 | 24.74 | 33.12 | 18.94 | 29.4 | 1.1 | 3.40 |
| Tauri | 977.4 | 23.88 | 35.83 | 58.08 | 33.07 | 50.3 | 3.6 | 3.54 |

Measured on AMD Ryzen 7 9800X3D 8-Core Processor with Linux 6.18.58.1-microsoft-standard-WSL2 x86_64 GNU/Linux and rustc 1.100.0 (0ef1bc386 2026-11-09).

The compositor uses Pixman. Clients request software rendering for OpenGL and Vulkan.

After the desktop settings portal responds, startup runs from process launch to the first presentation with verified content. Every launch gets new XDG config, data and cache directories. The system file cache stays warm. Each round starts new processes and rotates which framework starts first.

Each trial idles for 2000 ms and measures 16 individual clicks. Each response must appear before the next click. The sustained test then sends 60 clicks per second for 3 seconds. Latency begins at button release. Updates/s counts distinct displayed samples and includes time to drain queued work. Final update measures the delay from the last release to its displayed result. Skipped updates never appeared as distinct frames. Late wakes measure how often the compositor missed a deadline by over 2 ms.

The tables show trial medians, pooled click and frame percentiles, and the fraction of all late wakes. Every 100 ms the runner samples the program and its descendants. Proportional set size (PSS) divides each shared page among processes using it. CPU uses 100% per logical core. Sizes cover files shipped with the program, including Electron’s runtime and excluding system libraries such as WebKitGTK. The JSON includes per-frame timings, summed RSS, peak memory, swap and process counts.

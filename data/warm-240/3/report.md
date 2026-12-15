# Desktop UI benchmark

Each framework gets one warmup and 5 measured launches. Each run renders a 1024 × 720 service monitor on a 240 Hz virtual display. A click advances 16 rows of 48 cells and updates their request rates, latencies and the sample counter.

| Framework | Startup ms | Idle PSS MiB | Active PSS MiB | Idle CPU % | Active CPU % | Updates/s | Shipped MiB | .tar.gz MiB |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Aqua | 39.1 | 23.8 | 27.5 | 0.00 | 40.6 | 239.3 | 18.88 | 8.50 |
| Rune | 64.2 | 102.1 | 105.8 | 0.10 | 65.8 | 114.4 | 48.44 | 20.27 |
| GPUI | 172.8 | 143.5 | 149.0 | 0.01 | 125.6 | 156.3 | 26.17 | 10.03 |
| Electron | 188.9 | 277.1 | 380.9 | 0.02 | 136.1 | 228.3 | 274.08 | 118.29 |
| Tauri | 355.0 | 345.9 | 357.5 | 0.01 | 179.7 | 62.2 | 6.63 | 2.25 |

| Framework | P95 startup ms | Click to commit ms | Click to display ms | P95 click ms | P95 frame gap ms | Final update ms | Skipped % | Late wakes % |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Aqua | 43.4 | 3.02 | 6.77 | 10.11 | 4.24 | 5.4 | 0.3 | 0.30 |
| Rune | 81.7 | 3.77 | 7.18 | 13.94 | 12.41 | 9.7 | 52.2 | 0.45 |
| GPUI | 206.9 | 9.86 | 14.62 | 16.70 | 8.34 | 11.5 | 34.9 | 0.05 |
| Electron | 315.7 | 5.88 | 9.30 | 14.16 | 8.08 | 8.5 | 4.7 | 0.14 |
| Tauri | 428.2 | 21.59 | 24.88 | 32.46 | 20.83 | 25.0 | 73.9 | 0.30 |

Measured on AMD Ryzen 7 9800X3D 8-Core Processor with Linux 6.18.58.1-microsoft-standard-WSL2 x86_64 GNU/Linux and rustc 1.100.0 (0ef1bc386 2026-11-09).

The compositor uses Pixman. Clients request software rendering for OpenGL and Vulkan.

After the desktop settings portal responds, startup runs from process launch to the first presentation with verified content. Each framework reuses its own XDG config, data and cache directories after warmup. Each round starts new processes and rotates which framework starts first.

Each trial idles for 2000 ms and measures 16 individual clicks. Each response must appear before the next click. The sustained test then sends 240 clicks per second for 3 seconds. Latency begins at button release. Updates/s counts distinct displayed samples and includes time to drain queued work. Final update measures the delay from the last release to its displayed result. Skipped updates never appeared as distinct frames. Late wakes measure how often the compositor missed a deadline by over 2 ms.

The tables show trial medians, pooled click and frame percentiles, and the fraction of all late wakes. Every 100 ms the runner samples the program and its descendants. Proportional set size (PSS) divides each shared page among processes using it. CPU uses 100% per logical core. Sizes cover files shipped with the program, including Electron’s runtime and excluding system libraries such as WebKitGTK. The JSON includes per-frame timings, summed RSS, peak memory, swap and process counts.

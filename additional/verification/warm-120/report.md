# Desktop UI benchmark

Each framework gets one warmup and 5 measured launches. Each run renders a 1024 × 720 service monitor on a 120 Hz virtual display. A click advances 16 rows of 48 cells and updates their request rates, latencies and the sample counter.

Each program runs all three conditions in succession. Every round rotates the program order and the order of conditions. The JSON launch numbers give the overall sequence across all three reports.

| Framework | Startup ms | Idle PSS MiB | Active PSS MiB | Idle CPU % | Active CPU % | Updates/s | Shipped MiB | .tar.gz MiB |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Aqua | 35.8 | 23.9 | 26.5 | 0.00 | 29.4 | 119.7 | 18.88 | 8.50 |
| Rune | 63.7 | 99.2 | 101.0 | 0.09 | 62.6 | 119.0 | 48.44 | 20.27 |
| GPUI | 189.8 | 135.0 | 140.5 | 0.01 | 104.1 | 119.3 | 26.17 | 10.03 |
| Electron | 208.7 | 254.7 | 314.6 | 0.02 | 76.3 | 119.8 | 274.08 | 118.29 |
| Tauri | 351.5 | 340.2 | 351.7 | 0.01 | 165.6 | 62.1 | 6.63 | 2.25 |

| Framework | P95 startup ms | Click to commit ms | Click to display ms | P95 click ms | P95 frame gap ms | Final update ms | Skipped % | Late wakes % |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Aqua | 40.4 | 2.83 | 8.21 | 12.08 | 8.35 | 7.8 | 0.3 | 0.05 |
| Rune | 69.7 | 3.54 | 9.18 | 13.50 | 8.34 | 9.3 | 0.8 | 0.07 |
| GPUI | 204.0 | 12.38 | 16.63 | 20.92 | 8.34 | 9.8 | 0.6 | 0.06 |
| Electron | 213.3 | 7.85 | 13.19 | 16.91 | 8.34 | 14.3 | 0.0 | 0.03 |
| Tauri | 369.8 | 21.46 | 26.16 | 32.00 | 16.69 | 17.8 | 48.1 | 0.03 |

Measured on AMD Ryzen 7 9800X3D 8-Core Processor with Linux 6.18.58.1-microsoft-standard-WSL2 x86_64 GNU/Linux and rustc 1.100.0 (0ef1bc386 2026-11-09).

The compositor uses Pixman. Clients request software rendering for OpenGL and Vulkan.

After the desktop settings portal responds, startup runs from process launch to the first presentation with verified content. Each framework reuses its own XDG config, data and cache directories after warmup. Each round starts new processes and rotates which framework starts first.

Each trial idles for 2000 ms and measures 16 individual clicks. Each response must appear before the next click. The sustained test then sends 120 clicks per second for 3 seconds. Latency begins at button release. Updates/s counts distinct displayed samples and includes time to drain queued work. Final update measures the delay from the last release to its displayed result. Skipped updates never appeared as distinct frames. Late wakes measure how often the compositor missed a deadline by over 2 ms.

The tables show trial medians, pooled click and frame percentiles, and the fraction of all late wakes. Every 100 ms the runner samples the program and its descendants. Proportional set size (PSS) divides each shared page among processes using it. CPU uses 100% per logical core. Sizes cover files shipped with the program, including Electron’s runtime and excluding system libraries such as WebKitGTK. The JSON includes per-frame timings, summed RSS, peak memory, swap and process counts.

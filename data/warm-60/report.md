# Desktop UI benchmark

Each framework gets one warmup and 15 measured launches. Each run renders a 1024 × 720 service monitor on a 60 Hz virtual display. A click advances 16 rows of 48 cells and updates their request rates, latencies and the sample counter.

Each program runs all three conditions in succession. Every round rotates the program order and the order of conditions. The JSON launch numbers give the overall sequence across all three reports.

| Framework | Startup ms | Idle PSS MiB | Active PSS MiB | Idle CPU % | Active CPU % | Updates/s | Shipped MiB | .tar.gz MiB |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Aqua | 54.8 | 23.7 | 25.4 | 0.00 | 22.3 | 60.0 | 18.88 | 8.50 |
| Rune | 82.4 | 101.5 | 102.3 | 0.09 | 37.2 | 59.3 | 48.44 | 20.27 |
| GPUI | 275.9 | 122.0 | 127.8 | 0.01 | 56.4 | 58.0 | 26.17 | 10.03 |
| Electron | 338.7 | 257.2 | 292.4 | 0.02 | 47.7 | 58.7 | 274.08 | 118.29 |
| Tauri | 497.2 | 329.2 | 340.3 | 0.01 | 137.1 | 57.4 | 6.63 | 2.25 |

| Framework | P95 startup ms | Click to commit ms | Click to display ms | P95 click ms | P95 frame gap ms | Final update ms | Skipped % | Late wakes % |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Aqua | 201.2 | 3.40 | 13.45 | 21.57 | 18.65 | 17.7 | 0.0 | 2.42 |
| Rune | 399.9 | 4.56 | 15.22 | 25.62 | 17.87 | 19.9 | 1.1 | 1.96 |
| GPUI | 455.9 | 21.83 | 32.48 | 47.70 | 31.02 | 24.3 | 2.8 | 1.89 |
| Electron | 547.6 | 12.12 | 24.30 | 33.62 | 19.67 | 30.9 | 1.7 | 2.20 |
| Tauri | 839.3 | 22.57 | 32.16 | 52.25 | 33.29 | 48.9 | 3.9 | 2.27 |

Measured on AMD Ryzen 7 9800X3D 8-Core Processor with Linux 6.18.58.1-microsoft-standard-WSL2 x86_64 GNU/Linux and rustc 1.100.0 (0ef1bc386 2026-11-09).

The compositor uses Pixman. Clients request software rendering for OpenGL and Vulkan.

After the desktop settings portal responds, startup runs from process launch to the first presentation with verified content. Each framework reuses its own XDG config, data and cache directories after warmup. Each round starts new processes and rotates which framework starts first.

Each trial idles for 2000 ms and measures 16 individual clicks. Each response must appear before the next click. The sustained test then sends 60 clicks per second for 3 seconds. Latency begins at button release. Updates/s counts distinct displayed samples and includes time to drain queued work. Final update measures the delay from the last release to its displayed result. Skipped updates never appeared as distinct frames. Late wakes measure how often the compositor missed a deadline by over 2 ms.

The tables show trial medians, pooled click and frame percentiles, and the fraction of all late wakes. Every 100 ms the runner samples the program and its descendants. Proportional set size (PSS) divides each shared page among processes using it. CPU uses 100% per logical core. Sizes cover files shipped with the program, including Electron’s runtime and excluding system libraries such as WebKitGTK. The JSON includes per-frame timings, summed RSS, peak memory, swap and process counts.

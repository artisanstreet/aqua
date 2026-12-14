# Desktop UI benchmark

Each framework gets one warmup and 15 measured launches. Each run renders a 1024 × 720 service monitor on a 120 Hz virtual display. A click advances 16 rows of 48 cells and updates their request rates, latencies and the sample counter.

Each program runs all three conditions in succession. Every round rotates the program order and the order of conditions. The JSON launch numbers give the overall sequence across all three reports.

| Framework | Startup ms | Idle PSS MiB | Active PSS MiB | Idle CPU % | Active CPU % | Updates/s | Shipped MiB | .tar.gz MiB |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Aqua | 306.9 | 83.0 | 93.6 | 0.00 | 153.0 | 51.6 | 22.92 | 10.01 |
| Rune | 143.6 | 92.6 | 93.7 | 0.10 | 54.1 | 70.8 | 48.44 | 20.27 |
| GPUI | 328.1 | 113.1 | 118.1 | 0.01 | 65.2 | 66.7 | 26.17 | 10.03 |
| Electron | 626.2 | 246.7 | 307.6 | 0.03 | 87.4 | 99.8 | 274.08 | 118.29 |
| Tauri | 770.5 | 318.9 | 329.6 | 0.01 | 154.4 | 58.1 | 6.63 | 2.25 |

| Framework | P95 startup ms | Click to commit ms | Click to display ms | P95 click ms | P95 frame gap ms | Final update ms | Skipped % | Late wakes % |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Aqua | 776.4 | 24.39 | 30.45 | 57.60 | 33.33 | 31.8 | 56.4 | 6.21 |
| Rune | 319.1 | 6.16 | 12.48 | 25.59 | 25.53 | 19.5 | 40.8 | 5.07 |
| GPUI | 536.4 | 21.98 | 28.84 | 49.43 | 25.04 | 29.1 | 44.2 | 5.41 |
| Electron | 1963.4 | 10.47 | 15.61 | 29.23 | 16.78 | 20.7 | 16.7 | 3.78 |
| Tauri | 1729.1 | 26.17 | 32.06 | 70.45 | 35.05 | 44.6 | 48.3 | 5.17 |

Measured on AMD Ryzen 7 9800X3D 8-Core Processor with Linux 6.18.58.1-microsoft-standard-WSL2 x86_64 GNU/Linux and rustc 1.100.0 (0ef1bc386 2026-11-09).

The compositor uses Pixman. Clients request software rendering for OpenGL and Vulkan.

After the desktop settings portal responds, startup runs from process launch to the first presentation with verified content. Each framework reuses its own XDG config, data and cache directories after warmup. Each round starts new processes and rotates which framework starts first.

Each trial idles for 2000 ms and measures 16 individual clicks. Each response must appear before the next click. The sustained test then sends 120 clicks per second for 3 seconds. Latency begins at button release. Updates/s counts distinct displayed samples and includes time to drain queued work. Final update measures the delay from the last release to its displayed result. Skipped updates never appeared as distinct frames. Late wakes measure how often the compositor missed a deadline by over 2 ms.

The tables show trial medians, pooled click and frame percentiles, and the fraction of all late wakes. Every 100 ms the runner samples the program and its descendants. Proportional set size (PSS) divides each shared page among processes using it. CPU uses 100% per logical core. Sizes cover files shipped with the program, including Electron’s runtime and excluding system libraries such as WebKitGTK. The JSON includes per-frame timings, summed RSS, peak memory, swap and process counts.

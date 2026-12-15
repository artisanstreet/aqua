# Desktop UI benchmark

Each framework gets one warmup and 15 measured launches. Each run renders a 1024 × 720 service monitor on a 120 Hz virtual display. A click advances 16 rows of 48 cells and updates their request rates, latencies and the sample counter.

Each program runs all three conditions in succession. Every round rotates the program order and the order of conditions. The JSON launch numbers give the overall sequence across all three reports.

| Framework | Startup ms | Idle PSS MiB | Active PSS MiB | Idle CPU % | Active CPU % | Updates/s | Shipped MiB | .tar.gz MiB |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Aqua | 51.7 | 23.8 | 26.1 | 0.00 | 37.2 | 109.0 | 18.88 | 8.50 |
| Rune | 83.9 | 101.2 | 102.8 | 0.09 | 59.5 | 90.1 | 48.44 | 20.27 |
| GPUI | 262.6 | 121.8 | 126.9 | 0.01 | 88.7 | 89.9 | 26.17 | 10.03 |
| Electron | 222.7 | 255.6 | 316.1 | 0.02 | 82.8 | 114.9 | 274.08 | 118.29 |
| Tauri | 421.8 | 329.9 | 341.7 | 0.01 | 154.5 | 60.5 | 6.63 | 2.25 |

| Framework | P95 startup ms | Click to commit ms | Click to display ms | P95 click ms | P95 frame gap ms | Final update ms | Skipped % | Late wakes % |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Aqua | 233.4 | 3.48 | 9.36 | 15.15 | 16.67 | 8.6 | 9.2 | 2.68 |
| Rune | 177.5 | 4.94 | 11.18 | 18.78 | 17.09 | 16.4 | 24.7 | 1.94 |
| GPUI | 490.7 | 16.22 | 19.86 | 38.37 | 22.40 | 14.3 | 25.0 | 2.33 |
| Electron | 812.2 | 9.34 | 14.75 | 23.98 | 16.67 | 17.8 | 4.2 | 2.09 |
| Tauri | 789.1 | 22.76 | 27.98 | 46.75 | 33.25 | 69.7 | 48.1 | 2.59 |

Measured on AMD Ryzen 7 9800X3D 8-Core Processor with Linux 6.18.58.1-microsoft-standard-WSL2 x86_64 GNU/Linux and rustc 1.100.0 (0ef1bc386 2026-11-09).

The compositor uses Pixman. Clients request software rendering for OpenGL and Vulkan.

After the desktop settings portal responds, startup runs from process launch to the first presentation with verified content. Each framework reuses its own XDG config, data and cache directories after warmup. Each round starts new processes and rotates which framework starts first.

Each trial idles for 2000 ms and measures 16 individual clicks. Each response must appear before the next click. The sustained test then sends 120 clicks per second for 3 seconds. Latency begins at button release. Updates/s counts distinct displayed samples and includes time to drain queued work. Final update measures the delay from the last release to its displayed result. Skipped updates never appeared as distinct frames. Late wakes measure how often the compositor missed a deadline by over 2 ms.

The tables show trial medians, pooled click and frame percentiles, and the fraction of all late wakes. Every 100 ms the runner samples the program and its descendants. Proportional set size (PSS) divides each shared page among processes using it. CPU uses 100% per logical core. Sizes cover files shipped with the program, including Electron’s runtime and excluding system libraries such as WebKitGTK. The JSON includes per-frame timings, summed RSS, peak memory, swap and process counts.

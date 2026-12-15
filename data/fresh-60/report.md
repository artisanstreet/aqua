# Desktop UI benchmark

Each framework gets one warmup and 15 measured launches. Each run renders a 1024 × 720 service monitor on a 60 Hz virtual display. A click advances 16 rows of 48 cells and updates their request rates, latencies and the sample counter.

Each program runs all three conditions in succession. Every round rotates the program order and the order of conditions. The JSON launch numbers give the overall sequence across all three reports.

| Framework | Startup ms | Idle PSS MiB | Active PSS MiB | Idle CPU % | Active CPU % | Updates/s | Shipped MiB | .tar.gz MiB |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Aqua | 61.2 | 23.7 | 25.3 | 0.00 | 19.8 | 59.9 | 18.88 | 8.50 |
| Rune | 89.6 | 112.5 | 113.4 | 0.10 | 38.4 | 59.8 | 48.44 | 20.27 |
| GPUI | 514.0 | 132.4 | 137.8 | 0.01 | 58.9 | 56.9 | 26.17 | 10.03 |
| Electron | 755.7 | 270.8 | 307.4 | 0.02 | 52.4 | 59.5 | 274.08 | 118.29 |
| Tauri | 677.2 | 339.7 | 352.0 | 0.33 | 133.7 | 58.3 | 6.63 | 2.25 |

| Framework | P95 startup ms | Click to commit ms | Click to display ms | P95 click ms | P95 frame gap ms | Final update ms | Skipped % | Late wakes % |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Aqua | 222.9 | 3.46 | 13.61 | 22.50 | 17.44 | 12.7 | 0.0 | 2.01 |
| Rune | 196.5 | 4.50 | 14.28 | 23.16 | 17.63 | 21.5 | 0.0 | 2.00 |
| GPUI | 974.3 | 22.60 | 33.67 | 59.39 | 33.29 | 25.2 | 5.0 | 2.58 |
| Electron | 1214.2 | 12.53 | 24.94 | 33.18 | 18.44 | 30.5 | 0.6 | 2.34 |
| Tauri | 1314.2 | 22.52 | 32.74 | 48.66 | 33.00 | 41.1 | 2.2 | 1.99 |

Measured on AMD Ryzen 7 9800X3D 8-Core Processor with Linux 6.18.58.1-microsoft-standard-WSL2 x86_64 GNU/Linux and rustc 1.100.0 (0ef1bc386 2026-11-09).

The compositor uses Pixman. Clients request software rendering for OpenGL and Vulkan.

After the desktop settings portal responds, startup runs from process launch to the first presentation with verified content. Every launch gets new XDG config, data and cache directories. The system file cache stays warm. Each round starts new processes and rotates which framework starts first.

Each trial idles for 2000 ms and measures 16 individual clicks. Each response must appear before the next click. The sustained test then sends 60 clicks per second for 3 seconds. Latency begins at button release. Updates/s counts distinct displayed samples and includes time to drain queued work. Final update measures the delay from the last release to its displayed result. Skipped updates never appeared as distinct frames. Late wakes measure how often the compositor missed a deadline by over 2 ms.

The tables show trial medians, pooled click and frame percentiles, and the fraction of all late wakes. Every 100 ms the runner samples the program and its descendants. Proportional set size (PSS) divides each shared page among processes using it. CPU uses 100% per logical core. Sizes cover files shipped with the program, including Electron’s runtime and excluding system libraries such as WebKitGTK. The JSON includes per-frame timings, summed RSS, peak memory, swap and process counts.

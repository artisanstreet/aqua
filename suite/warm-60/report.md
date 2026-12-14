# Desktop UI benchmark

Each framework gets one warmup and 15 measured launches. Each run renders a 1024 × 720 service monitor on a 60 Hz virtual display. A click advances 16 rows of 48 cells and updates their request rates, latencies and the sample counter.

Each program runs all three conditions in succession. Every round rotates the program order and the order of conditions. The JSON launch numbers give the overall sequence across all three reports.

| Framework | Startup ms | Idle PSS MiB | Active PSS MiB | Idle CPU % | Active CPU % | Updates/s | Shipped MiB | .tar.gz MiB |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Aqua | 229.3 | 80.6 | 89.5 | 0.00 | 124.8 | 43.6 | 22.92 | 10.01 |
| Rune | 139.0 | 93.2 | 93.4 | 0.07 | 37.7 | 56.0 | 48.44 | 20.27 |
| GPUI | 389.2 | 112.8 | 117.6 | 0.01 | 54.3 | 54.1 | 26.17 | 10.03 |
| Electron | 584.3 | 247.8 | 285.6 | 0.02 | 57.8 | 56.4 | 274.08 | 118.29 |
| Tauri | 912.4 | 318.0 | 330.0 | 0.02 | 128.7 | 51.3 | 6.63 | 2.25 |

| Framework | P95 startup ms | Click to commit ms | Click to display ms | P95 click ms | P95 frame gap ms | Final update ms | Skipped % | Late wakes % |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Aqua | 550.5 | 21.81 | 30.90 | 60.18 | 49.97 | 43.3 | 26.7 | 6.27 |
| Rune | 466.9 | 5.86 | 16.52 | 29.50 | 32.78 | 27.5 | 6.7 | 4.97 |
| GPUI | 853.6 | 26.10 | 34.47 | 61.00 | 33.33 | 29.6 | 9.4 | 5.26 |
| Electron | 1780.5 | 12.11 | 23.83 | 35.28 | 30.38 | 36.7 | 5.6 | 5.69 |
| Tauri | 1359.9 | 26.41 | 36.38 | 56.61 | 33.70 | 47.8 | 13.9 | 4.50 |

Measured on AMD Ryzen 7 9800X3D 8-Core Processor with Linux 6.18.58.1-microsoft-standard-WSL2 x86_64 GNU/Linux and rustc 1.100.0 (0ef1bc386 2026-11-09).

The compositor uses Pixman. Clients request software rendering for OpenGL and Vulkan.

After the desktop settings portal responds, startup runs from process launch to the first presentation with verified content. Each framework reuses its own XDG config, data and cache directories after warmup. Each round starts new processes and rotates which framework starts first.

Each trial idles for 2000 ms and measures 16 individual clicks. Each response must appear before the next click. The sustained test then sends 60 clicks per second for 3 seconds. Latency begins at button release. Updates/s counts distinct displayed samples and includes time to drain queued work. Final update measures the delay from the last release to its displayed result. Skipped updates never appeared as distinct frames. Late wakes measure how often the compositor missed a deadline by over 2 ms.

The tables show trial medians, pooled click and frame percentiles, and the fraction of all late wakes. Every 100 ms the runner samples the program and its descendants. Proportional set size (PSS) divides each shared page among processes using it. CPU uses 100% per logical core. Sizes cover files shipped with the program, including Electron’s runtime and excluding system libraries such as WebKitGTK. The JSON includes per-frame timings, summed RSS, peak memory, swap and process counts.

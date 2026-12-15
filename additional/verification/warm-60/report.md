# Desktop UI benchmark

Each framework gets one warmup and 5 measured launches. Each run renders a 1024 × 720 service monitor on a 60 Hz virtual display. A click advances 16 rows of 48 cells and updates their request rates, latencies and the sample counter.

Each program runs all three conditions in succession. Every round rotates the program order and the order of conditions. The JSON launch numbers give the overall sequence across all three reports.

| Framework | Startup ms | Idle PSS MiB | Active PSS MiB | Idle CPU % | Active CPU % | Updates/s | Shipped MiB | .tar.gz MiB |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Aqua | 53.3 | 23.8 | 25.5 | 0.00 | 17.6 | 60.0 | 18.88 | 8.50 |
| Rune | 64.8 | 114.6 | 99.9 | 0.07 | 35.1 | 60.0 | 48.44 | 20.27 |
| GPUI | 163.9 | 119.8 | 125.5 | 0.01 | 56.5 | 59.6 | 26.17 | 10.03 |
| Electron | 215.0 | 255.1 | 294.7 | 0.02 | 45.5 | 59.7 | 274.08 | 118.29 |
| Tauri | 364.2 | 339.4 | 350.6 | 0.01 | 140.1 | 59.6 | 6.63 | 2.25 |

| Framework | P95 startup ms | Click to commit ms | Click to display ms | P95 click ms | P95 frame gap ms | Final update ms | Skipped % | Late wakes % |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Aqua | 69.6 | 2.54 | 11.08 | 18.67 | 16.68 | 16.6 | 0.0 | 0.14 |
| Rune | 74.0 | 3.25 | 12.78 | 19.87 | 16.67 | 18.5 | 0.0 | 0.04 |
| GPUI | 211.0 | 15.67 | 28.21 | 35.46 | 16.67 | 18.8 | 0.6 | 0.12 |
| Electron | 223.7 | 12.66 | 25.74 | 32.75 | 16.70 | 31.4 | 0.0 | 0.04 |
| Tauri | 371.0 | 20.98 | 27.33 | 38.58 | 16.67 | 34.5 | 0.0 | 0.00 |

Measured on AMD Ryzen 7 9800X3D 8-Core Processor with Linux 6.18.58.1-microsoft-standard-WSL2 x86_64 GNU/Linux and rustc 1.100.0 (0ef1bc386 2026-11-09).

The compositor uses Pixman. Clients request software rendering for OpenGL and Vulkan.

After the desktop settings portal responds, startup runs from process launch to the first presentation with verified content. Each framework reuses its own XDG config, data and cache directories after warmup. Each round starts new processes and rotates which framework starts first.

Each trial idles for 2000 ms and measures 16 individual clicks. Each response must appear before the next click. The sustained test then sends 60 clicks per second for 3 seconds. Latency begins at button release. Updates/s counts distinct displayed samples and includes time to drain queued work. Final update measures the delay from the last release to its displayed result. Skipped updates never appeared as distinct frames. Late wakes measure how often the compositor missed a deadline by over 2 ms.

The tables show trial medians, pooled click and frame percentiles, and the fraction of all late wakes. Every 100 ms the runner samples the program and its descendants. Proportional set size (PSS) divides each shared page among processes using it. CPU uses 100% per logical core. Sizes cover files shipped with the program, including Electron’s runtime and excluding system libraries such as WebKitGTK. The JSON includes per-frame timings, summed RSS, peak memory, swap and process counts.

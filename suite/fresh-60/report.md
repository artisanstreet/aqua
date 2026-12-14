# Desktop UI benchmark

Each framework gets one warmup and 15 measured launches. Each run renders a 1024 × 720 service monitor on a 60 Hz virtual display. A click advances 16 rows of 48 cells and updates their request rates, latencies and the sample counter.

Each program runs all three conditions in succession. Every round rotates the program order and the order of conditions. The JSON launch numbers give the overall sequence across all three reports.

| Framework | Startup ms | Idle PSS MiB | Active PSS MiB | Idle CPU % | Active CPU % | Updates/s | Shipped MiB | .tar.gz MiB |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Aqua | 318.3 | 91.0 | 98.8 | 0.00 | 136.0 | 44.1 | 22.92 | 10.01 |
| Rune | 162.4 | 102.7 | 103.2 | 0.10 | 38.4 | 55.5 | 48.44 | 20.27 |
| GPUI | 663.4 | 123.2 | 126.9 | 0.01 | 56.3 | 56.4 | 26.17 | 10.03 |
| Electron | 1271.1 | 261.5 | 298.0 | 0.02 | 54.1 | 55.7 | 274.08 | 118.29 |
| Tauri | 866.1 | 329.2 | 339.9 | 0.37 | 128.5 | 49.8 | 6.63 | 2.25 |

| Framework | P95 startup ms | Click to commit ms | Click to display ms | P95 click ms | P95 frame gap ms | Final update ms | Skipped % | Late wakes % |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Aqua | 598.6 | 21.81 | 31.99 | 54.72 | 36.86 | 42.8 | 26.1 | 5.02 |
| Rune | 364.4 | 6.86 | 17.88 | 34.07 | 33.33 | 23.4 | 6.7 | 5.94 |
| GPUI | 1633.6 | 24.38 | 34.62 | 64.47 | 33.33 | 26.8 | 5.6 | 5.83 |
| Electron | 2349.9 | 12.04 | 23.72 | 36.99 | 30.78 | 37.1 | 6.7 | 4.75 |
| Tauri | 2102.7 | 26.74 | 37.25 | 73.23 | 34.02 | 43.3 | 16.1 | 5.16 |

Measured on AMD Ryzen 7 9800X3D 8-Core Processor with Linux 6.18.58.1-microsoft-standard-WSL2 x86_64 GNU/Linux and rustc 1.100.0 (0ef1bc386 2026-11-09).

The compositor uses Pixman. Clients request software rendering for OpenGL and Vulkan.

After the desktop settings portal responds, startup runs from process launch to the first presentation with verified content. Every launch gets new XDG config, data and cache directories. The system file cache stays warm. Each round starts new processes and rotates which framework starts first.

Each trial idles for 2000 ms and measures 16 individual clicks. Each response must appear before the next click. The sustained test then sends 60 clicks per second for 3 seconds. Latency begins at button release. Updates/s counts distinct displayed samples and includes time to drain queued work. Final update measures the delay from the last release to its displayed result. Skipped updates never appeared as distinct frames. Late wakes measure how often the compositor missed a deadline by over 2 ms.

The tables show trial medians, pooled click and frame percentiles, and the fraction of all late wakes. Every 100 ms the runner samples the program and its descendants. Proportional set size (PSS) divides each shared page among processes using it. CPU uses 100% per logical core. Sizes cover files shipped with the program, including Electron’s runtime and excluding system libraries such as WebKitGTK. The JSON includes per-frame timings, summed RSS, peak memory, swap and process counts.

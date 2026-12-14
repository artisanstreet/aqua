# Desktop UI benchmark

Each framework gets one warmup and 10 measured launches. Each run renders a 1024 × 720 service monitor on a 60 Hz virtual display. A click advances 16 rows of 48 cells and updates their request rates, latencies and the sample counter.

| Framework | Startup ms | Idle PSS MiB | Active PSS MiB | Idle CPU % | Active CPU % | Updates/s | Shipped MiB | .tar.gz MiB |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Aqua | 205.2 | 88.6 | 97.7 | 0.00 | 162.0 | 51.8 | 22.92 | 10.01 |
| Rune | 103.0 | 102.6 | 102.7 | 0.10 | 39.0 | 59.3 | 48.44 | 20.27 |
| GPUI | 271.4 | 121.8 | 127.8 | 0.01 | 60.5 | 58.1 | 26.17 | 10.03 |
| Electron | 562.7 | 254.7 | 291.0 | 0.03 | 53.9 | 58.4 | 274.08 | 118.29 |
| Tauri | 729.4 | 331.5 | 343.3 | 0.01 | 131.0 | 56.4 | 6.63 | 2.25 |

| Framework | P95 startup ms | Click to commit ms | Click to display ms | P95 click ms | P95 frame gap ms | Final update ms | Skipped % | Late wakes % |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Aqua | 371.7 | 20.05 | 30.38 | 47.50 | 33.35 | 35.6 | 13.3 | 2.38 |
| Rune | 270.4 | 5.64 | 16.57 | 27.96 | 17.38 | 21.3 | 1.1 | 2.31 |
| GPUI | 382.9 | 23.84 | 33.28 | 45.84 | 18.36 | 29.2 | 2.8 | 1.77 |
| Electron | 1183.9 | 11.56 | 23.30 | 35.22 | 19.70 | 37.3 | 2.2 | 3.46 |
| Tauri | 1038.7 | 26.58 | 36.76 | 59.06 | 33.10 | 54.0 | 5.0 | 2.87 |

Measured on AMD Ryzen 7 9800X3D 8-Core Processor with Linux 6.18.58.1-microsoft-standard-WSL2 x86_64 GNU/Linux and rustc 1.100.0 (0ef1bc386 2026-11-09).

The compositor uses Pixman. Clients request software rendering for OpenGL and Vulkan.

After the desktop settings portal responds, startup runs from process launch to the first presentation with verified content. Each framework reuses its own XDG config, data and cache directories after warmup. Each round starts new processes and rotates which framework starts first.

Each trial idles for 2000 ms and measures 16 individual clicks. Each response must appear before the next click. The sustained test then sends 60 clicks per second for 3 seconds. Latency begins at button release. Updates/s counts distinct displayed samples and includes time to drain queued work. Final update measures the delay from the last release to its displayed result. Skipped updates never appeared as distinct frames. Late wakes measure how often the compositor missed a deadline by over 2 ms.

The tables show trial medians, pooled click and frame percentiles, and the fraction of all late wakes. Every 100 ms the runner samples the program and its descendants. Proportional set size (PSS) divides each shared page among processes using it. CPU uses 100% per logical core. Sizes cover files shipped with the program, including Electron’s runtime and excluding system libraries such as WebKitGTK. The JSON includes per-frame timings, summed RSS, peak memory, swap and process counts.

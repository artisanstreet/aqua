# Desktop UI benchmark

Each framework gets one warmup and 5 measured launches. Each run renders a 1024 × 720 service monitor on a 240 Hz virtual display. A click advances 16 rows of 48 cells and updates their request rates, latencies and the sample counter.

| Framework | Startup ms | Idle PSS MiB | Active PSS MiB | Idle CPU % | Active CPU % | Updates/s | Shipped MiB | .tar.gz MiB |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Aqua | 35.2 | 24.1 | 27.7 | 0.00 | 38.7 | 218.7 | 18.88 | 8.50 |
| Rune | 57.9 | 122.8 | 126.7 | 0.07 | 62.3 | 120.8 | 48.44 | 20.27 |
| GPUI | 170.2 | 143.7 | 149.3 | 0.01 | 129.6 | 159.5 | 26.17 | 10.03 |
| Electron | 185.8 | 277.9 | 382.3 | 0.02 | 123.0 | 239.0 | 274.08 | 118.29 |
| Tauri | 332.1 | 345.6 | 357.4 | 0.01 | 178.2 | 62.3 | 6.63 | 2.25 |

| Framework | P95 startup ms | Click to commit ms | Click to display ms | P95 click ms | P95 frame gap ms | Final update ms | Skipped % | Late wakes % |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Aqua | 52.5 | 2.39 | 5.82 | 8.57 | 8.33 | 3.0 | 8.9 | 0.42 |
| Rune | 84.5 | 2.85 | 6.27 | 8.10 | 8.34 | 10.4 | 49.6 | 0.06 |
| GPUI | 195.9 | 10.14 | 14.79 | 19.41 | 8.34 | 11.3 | 33.5 | 0.06 |
| Electron | 226.8 | 6.04 | 9.75 | 15.30 | 5.57 | 9.8 | 0.3 | 0.84 |
| Tauri | 413.1 | 21.51 | 24.96 | 28.00 | 20.83 | 22.9 | 73.9 | 0.46 |

Measured on AMD Ryzen 7 9800X3D 8-Core Processor with Linux 6.18.58.1-microsoft-standard-WSL2 x86_64 GNU/Linux and rustc 1.100.0 (0ef1bc386 2026-11-09).

The compositor uses Pixman. Clients request software rendering for OpenGL and Vulkan.

After the desktop settings portal responds, startup runs from process launch to the first presentation with verified content. Each framework reuses its own XDG config, data and cache directories after warmup. Each round starts new processes and rotates which framework starts first.

Each trial idles for 2000 ms and measures 16 individual clicks. Each response must appear before the next click. The sustained test then sends 240 clicks per second for 3 seconds. Latency begins at button release. Updates/s counts distinct displayed samples and includes time to drain queued work. Final update measures the delay from the last release to its displayed result. Skipped updates never appeared as distinct frames. Late wakes measure how often the compositor missed a deadline by over 2 ms.

The tables show trial medians, pooled click and frame percentiles, and the fraction of all late wakes. Every 100 ms the runner samples the program and its descendants. Proportional set size (PSS) divides each shared page among processes using it. CPU uses 100% per logical core. Sizes cover files shipped with the program, including Electron’s runtime and excluding system libraries such as WebKitGTK. The JSON includes per-frame timings, summed RSS, peak memory, swap and process counts.

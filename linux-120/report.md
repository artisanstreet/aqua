# Desktop UI benchmark

Each framework gets one warmup and 10 measured launches. Each run renders a 1024 × 720 service monitor on a 120 Hz virtual display. A click advances 16 rows of 48 cells and updates their request rates, latencies and the sample counter.

| Framework | Startup ms | Idle PSS MiB | Active PSS MiB | Idle CPU % | Active CPU % | Updates/s | Shipped MiB | .tar.gz MiB |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Aqua | 194.5 | 79.9 | 90.2 | 0.00 | 159.8 | 58.0 | 22.92 | 10.01 |
| Rune | 131.5 | 94.9 | 97.0 | 0.10 | 56.8 | 84.4 | 48.44 | 20.27 |
| GPUI | 361.6 | 115.8 | 120.2 | 0.01 | 60.6 | 65.2 | 26.17 | 10.03 |
| Electron | 396.8 | 248.9 | 310.4 | 0.02 | 85.3 | 104.0 | 274.08 | 118.29 |
| Tauri | 703.8 | 322.5 | 333.0 | 0.01 | 147.3 | 54.8 | 6.63 | 2.25 |

| Framework | P95 startup ms | Click to commit ms | Click to display ms | P95 click ms | P95 frame gap ms | Final update ms | Skipped % | Late wakes % |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Aqua | 384.7 | 20.79 | 26.58 | 38.11 | 29.97 | 39.7 | 51.2 | 3.61 |
| Rune | 166.3 | 5.70 | 11.55 | 17.01 | 17.86 | 16.2 | 29.4 | 2.43 |
| GPUI | 484.2 | 21.51 | 28.76 | 38.59 | 24.97 | 25.9 | 45.6 | 3.13 |
| Electron | 1258.6 | 10.01 | 15.83 | 22.83 | 16.67 | 19.4 | 13.2 | 2.47 |
| Tauri | 982.5 | 27.87 | 33.69 | 48.45 | 33.33 | 659.5 | 46.1 | 4.30 |

Measured on AMD Ryzen 7 9800X3D 8-Core Processor with Linux 6.18.58.1-microsoft-standard-WSL2 x86_64 GNU/Linux and rustc 1.100.0 (0ef1bc386 2026-11-09).

The compositor uses Pixman. Clients request software rendering for OpenGL and Vulkan.

After the desktop settings portal responds, startup runs from process launch to the first presentation with verified content. Each framework reuses its own XDG config, data and cache directories after warmup. Each round starts new processes and rotates which framework starts first.

Each trial idles for 2000 ms and measures 16 individual clicks. Each response must appear before the next click. The sustained test then sends 120 clicks per second for 3 seconds. Latency begins at button release. Updates/s counts distinct displayed samples and includes time to drain queued work. Final update measures the delay from the last release to its displayed result. Skipped updates never appeared as distinct frames. Late wakes measure how often the compositor missed a deadline by over 2 ms.

The tables show trial medians, pooled click and frame percentiles, and the fraction of all late wakes. Every 100 ms the runner samples the program and its descendants. Proportional set size (PSS) divides each shared page among processes using it. CPU uses 100% per logical core. Sizes cover files shipped with the program, including Electron’s runtime and excluding system libraries such as WebKitGTK. The JSON includes per-frame timings, summed RSS, peak memory, swap and process counts.

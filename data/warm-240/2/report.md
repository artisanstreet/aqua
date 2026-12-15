# Desktop UI benchmark

Each framework gets one warmup and 5 measured launches. Each run renders a 1024 × 720 service monitor on a 240 Hz virtual display. A click advances 16 rows of 48 cells and updates their request rates, latencies and the sample counter.

| Framework | Startup ms | Idle PSS MiB | Active PSS MiB | Idle CPU % | Active CPU % | Updates/s | Shipped MiB | .tar.gz MiB |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Aqua | 40.1 | 24.0 | 27.3 | 0.00 | 46.8 | 214.7 | 18.88 | 8.50 |
| Rune | 81.5 | 100.7 | 105.3 | 0.08 | 72.6 | 95.5 | 48.44 | 20.27 |
| GPUI | 203.8 | 143.5 | 148.9 | 0.01 | 108.5 | 119.9 | 26.17 | 10.03 |
| Electron | 210.5 | 277.8 | 385.2 | 0.02 | 132.3 | 222.0 | 274.08 | 118.29 |
| Tauri | 418.5 | 345.5 | 357.5 | 0.01 | 196.4 | 61.2 | 6.63 | 2.25 |

| Framework | P95 startup ms | Click to commit ms | Click to display ms | P95 click ms | P95 frame gap ms | Final update ms | Skipped % | Late wakes % |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Aqua | 60.8 | 3.02 | 6.73 | 11.42 | 8.33 | 6.1 | 10.6 | 2.90 |
| Rune | 101.0 | 4.07 | 7.50 | 20.78 | 17.61 | 13.1 | 60.1 | 2.37 |
| GPUI | 270.3 | 10.55 | 14.99 | 18.60 | 8.34 | 14.6 | 50.0 | 0.29 |
| Electron | 220.0 | 6.23 | 10.04 | 17.33 | 8.33 | 11.5 | 7.2 | 1.08 |
| Tauri | 457.5 | 21.78 | 24.89 | 47.58 | 25.01 | 26.0 | 74.0 | 1.94 |

Measured on AMD Ryzen 7 9800X3D 8-Core Processor with Linux 6.18.58.1-microsoft-standard-WSL2 x86_64 GNU/Linux and rustc 1.100.0 (0ef1bc386 2026-11-09).

The compositor uses Pixman. Clients request software rendering for OpenGL and Vulkan.

After the desktop settings portal responds, startup runs from process launch to the first presentation with verified content. Each framework reuses its own XDG config, data and cache directories after warmup. Each round starts new processes and rotates which framework starts first.

Each trial idles for 2000 ms and measures 16 individual clicks. Each response must appear before the next click. The sustained test then sends 240 clicks per second for 3 seconds. Latency begins at button release. Updates/s counts distinct displayed samples and includes time to drain queued work. Final update measures the delay from the last release to its displayed result. Skipped updates never appeared as distinct frames. Late wakes measure how often the compositor missed a deadline by over 2 ms.

The tables show trial medians, pooled click and frame percentiles, and the fraction of all late wakes. Every 100 ms the runner samples the program and its descendants. Proportional set size (PSS) divides each shared page among processes using it. CPU uses 100% per logical core. Sizes cover files shipped with the program, including Electron’s runtime and excluding system libraries such as WebKitGTK. The JSON includes per-frame timings, summed RSS, peak memory, swap and process counts.

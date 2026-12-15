# Desktop UI benchmark

Each framework gets one warmup and 3 measured launches. Each run renders a 1024 × 720 service monitor on a 60 Hz virtual display. A click advances 16 rows of 48 cells and updates their request rates, latencies and the sample counter.

Each program runs all three conditions in succession. Every round rotates the program order and the order of conditions. The JSON launch numbers give the overall sequence across all three reports.

| Framework | Startup ms | Idle PSS MiB | Active PSS MiB | Idle CPU % | Active CPU % | Updates/s | Shipped MiB | .tar.gz MiB |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Aqua | 209.1 | 117.4 | 125.1 | 0.00 | 163.8 | 58.7 | 22.93 | 10.01 |

| Framework | P95 startup ms | Click to commit ms | Click to display ms | P95 click ms | P95 frame gap ms | Final update ms | Skipped % | Late wakes % |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Aqua | 227.8 | 11.45 | 22.18 | 32.01 | 16.68 | 16.6 | 2.2 | 0.06 |

Measured on AMD Ryzen 7 9800X3D 8-Core Processor with Linux 6.18.58.1-microsoft-standard-WSL2 x86_64 GNU/Linux and rustc 1.100.0 (0ef1bc386 2026-11-09).

The compositor uses Pixman. Clients request software rendering for OpenGL and Vulkan.

After the desktop settings portal responds, startup runs from process launch to the first presentation with verified content. Every launch gets new XDG config, data and cache directories. The system file cache stays warm. Each round starts new processes and rotates which framework starts first.

Each trial idles for 2000 ms and measures 16 individual clicks. Each response must appear before the next click. The sustained test then sends 60 clicks per second for 3 seconds. Latency begins at button release. Updates/s counts distinct displayed samples and includes time to drain queued work. Final update measures the delay from the last release to its displayed result. Skipped updates never appeared as distinct frames. Late wakes measure how often the compositor missed a deadline by over 2 ms.

The tables show trial medians, pooled click and frame percentiles, and the fraction of all late wakes. Every 100 ms the runner samples the program and its descendants. Proportional set size (PSS) divides each shared page among processes using it. CPU uses 100% per logical core. Sizes cover files shipped with the program, including Electron’s runtime and excluding system libraries such as WebKitGTK. The JSON includes per-frame timings, summed RSS, peak memory, swap and process counts.

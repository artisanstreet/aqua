# Desktop UI comparison

Each program gets 15 measured launches per condition. The three conditions run consecutively for each program. The order of programs and conditions rotates. Values show the median and the middle 50% of trials. Startup uses a 60 Hz display. Updates/s counts distinct displayed samples and includes time to finish queued work.

| Program | New profile ms | Warm profile ms | 60 Hz updates/s | 120 Hz updates/s | Shipped MiB |
|---|---:|---:|---:|---:|---:|
| Aqua | 318.3 (230.3–456.2) | 229.3 (162.0–328.4) | 43.6 (39.4–47.7) | 51.6 (45.1–65.8) | 22.92 |
| Rune | 162.4 (120.0–248.8) | 139.0 (105.9–212.9) | 56.0 (52.1–57.9) | 70.8 (62.5–90.7) | 48.44 |
| GPUI | 663.4 (522.7–736.7) | 389.2 (318.1–516.6) | 54.1 (50.7–58.3) | 66.7 (54.7–89.0) | 26.17 |
| Electron | 1271.1 (1004.7–1986.8) | 584.3 (380.1–865.4) | 56.4 (54.0–57.7) | 99.8 (96.6–107.3) | 274.08 |
| Tauri | 866.1 (734.0–1219.0) | 912.4 (621.0–996.5) | 51.3 (44.4–56.9) | 58.1 (47.4–61.0) | 6.63 |

Shipped size includes Electron’s runtime and excludes system libraries such as WebKitGTK. Each detailed report includes input latency, frame pacing, CPU, proportional memory and compressed sizes.

- [60 Hz, warm profile](warm-60/report.md) · [Raw JSON](warm-60/measurements.json)
- [120 Hz, warm profile](warm-120/report.md) · [Raw JSON](warm-120/measurements.json)
- [60 Hz, new profile](fresh-60/report.md) · [Raw JSON](fresh-60/measurements.json)

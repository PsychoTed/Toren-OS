# Wallpaper glass and 4K composition

## Guest timings

QEMU 10.0.13 TCG, x86_64, CPU max, two virtual CPUs, 1 GiB RAM, 3840 × 2160 at
100% scale. The bundled wallpaper, Night palette and medium blur were active.
Times below are **median / nearest-rank p95 in milliseconds** from the guest
monotonic clock. For each configuration the fixture discards the first redraw and
times five more. With five samples the reported p95 is the slowest sample.

Building the glass cache took **254.25 / 280.74 ms** across six cold builds.
This includes mapping, downscaling, filtering and finding channel bounds. A 960 × 540
BGRX image takes 2,073,600 bytes. The one-line scratch space adds 3,840 bytes.
Together they occupy one 2,080,768-byte page-rounded mapping (1.984 MiB), including
during construction. It is released on disable and before a strength change.
The wallpaper decoder and existing compositor buffers are outside this figure.

A full **F11** repaint measured **1,563.30 / 1,621.12 ms** with glass off and
**1,414.29 / 1,488.07 ms** with glass selected. F11 hides panels and frames in both
runs. These results show substantial timing variation in emulation. They do not
establish a speedup or predict performance on the Surface Pro 2.

For the desktop cases a 3200 × 1760 terminal leaves all four corners visible.
The frame column includes the exterior stroke, lining, corner coverage and optional
shadow, timed inside the full repaint. The desktop column includes staging and
publication. The panel case damages the full-width top 40 logical rows plus the
compositor's normal damage margin. The glass cache is warm for all timed repaints.

| Glass | Radius | Shadow | Frame (ms) | Desktop (ms) | Panel (ms) |
| --- | ---: | --- | ---: | ---: | ---: |
| off | 0 | off | 2.48 / 3.02 | 891.70 / 1098.48 | 21.97 / 34.22 |
| off | 0 | on | 17.63 / 28.15 | 264.08 / 968.22 | 11.54 / 17.92 |
| off | 8 | off | 7.04 / 8.68 | 333.59 / 410.63 | 8.67 / 15.06 |
| off | 8 | on | 22.95 / 25.02 | 929.42 / 1058.82 | 32.73 / 67.60 |
| off | 16 | off | 7.82 / 9.46 | 862.36 / 1122.72 | 20.29 / 22.64 |
| off | 16 | on | 33.74 / 50.53 | 1039.36 / 1140.56 | 40.80 / 72.36 |
| wallpaper | 0 | off | 6.10 / 6.98 | 1391.98 / 1560.25 | 35.70 / 75.01 |
| wallpaper | 0 | on | 30.25 / 40.93 | 1151.05 / 1336.75 | 39.71 / 52.33 |
| wallpaper | 8 | off | 9.00 / 11.49 | 1288.02 / 1423.76 | 30.19 / 34.95 |
| wallpaper | 8 | on | 39.92 / 44.05 | 1250.86 / 1446.70 | 30.44 / 48.66 |
| wallpaper | 16 | off | 11.74 / 16.25 | 461.08 / 998.80 | 29.57 / 31.76 |
| wallpaper | 16 | on | 32.28 / 38.27 | 1052.85 / 1067.91 | 40.23 / 45.03 |

The cache build and shadow times warrant hardware profiling before merge.
See [GUI-148](https://github.com/PsychoTed/Toren-OS/issues/610),
[GUI-149](https://github.com/PsychoTed/Toren-OS/issues/611) and the existing
[full-screen copy issue](https://github.com/PsychoTed/Toren-OS/issues/587).

## Reproduce

Run from the repository root with the usual ISO dependencies and QEMU installed.
Only the timing image enables F7 and the enlarged initial window.

```sh
mkdir -p build
sed 's|^    path: boot():/boot/kernel$|&\n    resolution: 3840x2160x32|' limine.conf > build/limine-4k.conf
make iso ISO=build/bench4.iso LIMINE_CONFIG=build/limine-4k.conf USER_FEATURES=gui-control-server/test-glass
python3 user/bench-glass.py build/bench4.iso
```

The timing log uses case number 1000 plus 100 for wallpaper glass, twice the
logical radius and one for shadow. The blur line instead reports mapped bytes.

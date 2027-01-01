#!/bin/sh
# SPDX-License-Identifier: MIT OR Apache-2.0
# Run from the repository root with ImageMagick 6. Keep OS builds hermetic.
set -eu
convert assets/logo/logo.png -gravity center -crop 1024x1024+0+0 +repage \
    -alpha extract -resize 240x240 -depth 8 GRAY:assets/logo/panel-logo.alpha
# The logo in its own colours, for the picture while Toren starts (user/unlock).
convert assets/logo/logo.png -gravity center -crop 1024x1024+0+0 +repage \
    -resize 400x400 -strip -depth 8 PNG32:assets/logo/boot-logo.png

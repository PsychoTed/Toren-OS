#!/bin/sh
# SPDX-License-Identifier: MIT OR Apache-2.0
# Run from the repository root with ImageMagick 6. Keep OS builds hermetic.
set -eu
convert assets/logo/logo.png -gravity center -crop 1024x1024+0+0 +repage \
    -alpha extract -resize 240x240 -depth 8 GRAY:assets/logo/panel-logo.alpha

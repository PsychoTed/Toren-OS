# SPDX-License-Identifier: MIT OR Apache-2.0
"""Regenerate the dock alpha masters with CairoSVG and Pillow."""
from io import BytesIO
from pathlib import Path

import cairosvg
from PIL import Image

for svg in sorted(Path(__file__).parent.glob("*.svg")):
    png = cairosvg.svg2png(url=str(svg), output_width=240, output_height=240)
    alpha = Image.open(BytesIO(png)).getchannel("A")
    svg.with_suffix(".alpha").write_bytes(alpha.tobytes())

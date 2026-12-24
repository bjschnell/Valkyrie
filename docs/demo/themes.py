#!/usr/bin/env python3
"""Draw docs/images/themes.png: the home screen in four themes, two by two.

The screens come from the `home_screen_renders_queue_sessions_and_preview` test:

    VALK_SNAPSHOT_DIR=/tmp/valk-frames cargo test -p valkyrie-tui --lib home_screen_renders_queue
    python3 docs/demo/themes.py /tmp/valk-frames docs/images/themes.png

Needs rsvg-convert (librsvg) and ImageMagick's `magick`.
"""

import json
import subprocess
import sys
import tempfile
from pathlib import Path

from frames import scrub, svg

THEMES = ["tokyonight", "matrix", "cyberpunk", "gruvbox"]


def main():
    frames_dir, out = Path(sys.argv[1]), sys.argv[2]
    with tempfile.TemporaryDirectory() as tmp:
        pngs = []
        for name in THEMES:
            rows = scrub(json.loads((frames_dir / f"{name}.json").read_text()))
            src, png = Path(tmp, f"{name}.svg"), Path(tmp, f"{name}.png")
            src.write_text(svg(rows, "").replace("valk · home", f"valk · {name}"))
            subprocess.run(["rsvg-convert", src, "-o", png], check=True)
            pngs.append(str(png))
        subprocess.run(["magick", "(", pngs[0], pngs[1], "+append", ")",
                        "(", pngs[2], pngs[3], "+append", ")", "-append", out], check=True)
    print(out)


if __name__ == "__main__":
    main()

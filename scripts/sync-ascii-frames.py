#!/usr/bin/env python3
"""Copy the CLI's ASCII animation frames into the website.

Regenerates apps/website/lib/cli-frames.ts from apps/cli/assets/ascii_motion_frames.rs_inc.
Rows and columns blank in every frame are trimmed, so all frames keep the same dimensions.
"""

import json
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SOURCE = ROOT / "apps/cli/assets/ascii_motion_frames.rs_inc"
TARGET = ROOT / "apps/website/lib/cli-frames.ts"

HEADER = """\
// Generated from apps/cli/assets/ascii_motion_frames.rs_inc, the same frames the CLI plays.
// Regenerate with scripts/sync-ascii-frames.py after changing that file.

"""


def read_frames() -> list[list[str]]:
    """Every frame as a list of lines."""
    frames = re.findall(r'r"(.*?)"', SOURCE.read_text(), re.S)
    return [frame.split("\n") for frame in frames]


def trim(frames: list[list[str]]) -> list[list[str]]:
    """Cuts every frame to the rows and columns that any frame draws in."""
    # in every frame, not in each one alone. otherwise every frame gets another size and the logo
    # jumps.
    drawn = [
        (row, column)
        for frame in frames
        for row, line in enumerate(frame)
        for column, glyph in enumerate(line)
        if glyph != " "
    ]
    rows = [row for row, _ in drawn]
    columns = [column for _, column in drawn]
    top, bottom = min(rows), max(rows)
    left, right = min(columns), max(columns)

    trimmed = []
    for frame in frames:
        missing_lines = [""] * (bottom + 1 - len(frame))
        lines = (frame + missing_lines)[top : bottom + 1]
        trimmed.append([line[left : right + 1].rstrip() for line in lines])
    return trimmed


def main() -> None:
    frames = trim(read_frames())
    texts = json.dumps(["\n".join(frame) for frame in frames], ensure_ascii=False, indent=2)
    TARGET.write_text(f"{HEADER}export const CLI_FRAMES: string[] = {texts};\n")
    width = max(len(line) for frame in frames for line in frame)
    print(f"wrote {len(frames)} frames, {len(frames[0])} rows x {width} cols")


if __name__ == "__main__":
    main()

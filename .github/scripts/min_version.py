"""Publish the minimum supported client in the raw GitHub release body."""
import os
import re
import sys
from pathlib import Path

PREFIX = "<!-- oxitune-min-version:"
VISIBLE = "**Phiên bản tối thiểu**"


def version(value):
    if not re.fullmatch(r"v?(?:0|[1-9][0-9]*)(?:\.(?:0|[1-9][0-9]*)){2}", value):
        raise ValueError("Expected a stable version such as 1.2.3 or v1.2.3")
    parts = tuple(map(int, value.removeprefix("v").split(".")))
    if any(part >= 2**64 for part in parts):
        raise ValueError("Version component exceeds the client range")
    return parts


def render(body, minimum, tag):
    if version(minimum) > version(tag):
        raise ValueError("MIN_VERSION exceeds the published version")
    marker = f"{PREFIX} {minimum.removeprefix('v')} -->"
    lines = body.splitlines(keepends=True)
    matches = [i for i, line in enumerate(lines) if line.strip().startswith(PREFIX)]
    if len(matches) > 1:
        raise ValueError("Ambiguous release policy")
    if matches:
        i = matches[0]
        lines[i] = marker + lines[i][len(lines[i].rstrip("\r\n")):]
        for j in range(i + 1, len(lines)):
            if not lines[j].strip():
                continue
            if lines[j].startswith(VISIBLE):
                lines[j] = f"{VISIBLE} `{minimum.removeprefix('v')}`\n"
            break
        return "".join(lines)
    return marker + "\n\n" + body


if __name__ == "__main__":
    tag, path = sys.argv[1:]
    notes = Path(path)
    minimum = os.environ.get("MIN_VERSION", "").strip() or "0.1.0"
    notes.write_text(render(notes.read_text(encoding="utf8"), minimum, tag), encoding="utf8")

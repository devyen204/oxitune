"""Build the release body and checksums from the checked-out tag and its assets."""
import hashlib
import html
import os
import re
import subprocess
import sys
from pathlib import Path

from min_version import PREFIX, VISIBLE, render, version


def git(*args):
    return subprocess.check_output(["git", *args], encoding="utf8").strip()


def section(text, name):
    parts = re.split(r"(?m)^##[ \t]+(.+)$", text)
    matches = [
        body.strip() for heading, body in zip(parts[1::2], parts[2::2])
        if heading.strip().split(" ", 1)[0].removeprefix("v") == name
    ]
    if len(matches) > 1:
        raise ValueError(f"Duplicate changelog section for {name}")
    return matches[0] if matches else ""


def changes(tag, changelog, previous_log):
    notes = section(changelog, tag.removeprefix("v"))
    if not notes:
        notes = section(changelog, "Unreleased")
        if notes == section(previous_log, "Unreleased"):
            raise ValueError(f"Add changes for {tag} to CHANGELOG.md")
    if not notes or PREFIX in notes:
        raise ValueError(f"Missing or invalid changes for {tag}")
    return notes


def assets(folder, tag, url):
    files = {
        f"oxitune-{tag}-windows-x64-setup.exe": "Windows x64 · Bộ cài",
        f"oxitune-{tag}-windows-x64.zip": "Windows x64 · Bản nén",
        f"oxitune-{tag}-linux-x64.tar.gz": "Linux x64 · Bản nén",
        "oxitune-windows-x64.exe": "Windows x64 · Tệp chạy trực tiếp",
        "oxitune-linux-x64": "Linux x64 · Tệp chạy trực tiếp",
    }
    actual = {p.name for p in folder.glob("oxitune-*")}
    if actual != files.keys():
        raise ValueError(f"Check release assets: {sorted(actual ^ files.keys())}")
    rows = ["| Hệ điều hành và gói | Tải xuống | Dung lượng |", "|---|---|---:|"]
    checksums = []
    for name, description in files.items():
        path = folder / name
        size = path.stat().st_size
        if not size:
            raise ValueError(f"Empty file: {name}")
        with path.open("rb") as stream:
            sha = hashlib.file_digest(stream, "sha256").hexdigest()
        checksums.append(f"{sha}  {name}\n")
        rows.append(f"| {description} | [`{name}`]({url}/{name}) | {size / 2**20:.2f} MiB |")
    (folder / "SHA256SUMS").write_bytes("".join(checksums).encode("ascii"))
    return "\n".join(rows)


def main(tag):
    current = version(tag)
    if not tag.startswith("v") or git("rev-parse", f"refs/tags/{tag}^{{commit}}") != git("rev-parse", "HEAD"):
        raise ValueError("Check out the exact release tag first")
    tags = git("tag", "--merged", "HEAD", "--list", "v*").splitlines()
    stable = [t for t in tags if re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", t)]
    previous = max((t for t in stable if version(t) < current), key=version, default=None)
    old = git("show", f"{previous}:CHANGELOG.md") if previous and git("ls-tree", "--name-only", previous, "CHANGELOG.md") else ""
    notes = changes(tag, Path("CHANGELOG.md").read_text(encoding="utf8"), old)
    minimum = os.environ.get("MIN_VERSION", "").strip() or "0.1.0"
    repo = "https://github.com/" + os.environ["GITHUB_REPOSITORY"]
    url = f"{repo}/releases/download/{tag}"
    folder = Path("dist")
    table = assets(folder, tag, url)
    span = f"{previous}..{tag}" if previous else tag
    history = git("log", "--reverse", "--format=%H %s", span).splitlines()
    commits = []
    for line in history:
        sha, _, subject = line.partition(" ")
        commits.append(f"- [`{sha[:8]}`]({repo}/commit/{sha}) <code>{html.escape(subject)}</code>")
    compare = f"[So sánh {previous} → {tag}]({repo}/compare/{previous}...{tag})" if previous else f"[Mã nguồn]({repo}/tree/{tag})"
    body = f"""{VISIBLE} `{minimum.removeprefix('v')}`

## Thay đổi trong Oxitune {tag}

{notes}

## Tải xuống

{table}

## Cài đặt và nâng cấp

- **Windows x64** · Thoát Oxitune từ khay hệ thống trước khi chạy bộ cài. Nếu dùng bản nén, giải nén rồi mở `oxitune.exe`. Cài FFmpeg bằng `winget install Gyan.FFmpeg` nếu máy chưa có.
- **Linux x64** · Giải nén gói tar.gz rồi chạy `./oxitune` trong thư mục vừa giải nén. Với tệp tải trực tiếp, chạy `chmod +x oxitune-linux-x64` rồi `./oxitune-linux-x64`. Trên Debian/Ubuntu, cài FFmpeg bằng `sudo apt install ffmpeg`.
- **Đang dùng Oxitune** · Mở Cài đặt → Kiểm tra ngay hoặc tải gói đúng hệ điều hành ở trên. Giữ lại thư mục cấu hình để dùng tiếp playlist và lịch sử. Oxitune tự tải yt-dlp theo mặc định.

## Kiểm tra tệp tải

Đối chiếu kết quả với dòng cùng tên trong [SHA256SUMS]({url}/SHA256SUMS) trước khi cài.

- PowerShell · `Get-FileHash .\\oxitune-{tag}-windows-x64-setup.exe -Algorithm SHA256`
- Linux · `sha256sum oxitune-{tag}-linux-x64.tar.gz`

{compare} · [Hướng dẫn sử dụng]({repo}/blob/{tag}/README.md) · [Báo lỗi]({repo}/issues)

<details>
<summary>Danh sách commit ({len(commits)})</summary>

{chr(10).join(commits)}

</details>
"""
    (folder / "notes.md").write_text(render(body, minimum, tag), encoding="utf8")


if __name__ == "__main__":
    main(sys.argv[1])

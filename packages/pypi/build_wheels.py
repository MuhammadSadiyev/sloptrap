#!/usr/bin/env python3
"""Build PEP-427 binary wheels for sloptrap from prebuilt native release binaries.

Uses only the Python standard library (3.11+ for tomllib).
Usage: python3 packages/pypi/build_wheels.py <version> <binaries_dir> <out_dir>
"""

from __future__ import annotations

import base64
import hashlib
import os
import sys
import tarfile
import tomllib
import zipfile
from pathlib import Path

TARGETS = [
    ("linux-x64", "sloptrap", "manylinux2014_x86_64.manylinux_2_17_x86_64", "sloptrap"),
    ("linux-arm64", "sloptrap", "manylinux2014_aarch64.manylinux_2_17_aarch64", "sloptrap"),
    ("darwin-arm64", "sloptrap", "macosx_11_0_arm64", "sloptrap"),
    ("darwin-x64", "sloptrap", "macosx_10_12_x86_64", "sloptrap"),
    ("win32-x64", "sloptrap.exe", "win_amd64", "sloptrap.exe"),
]


def record_entry(path: str, data: bytes) -> str:
    digest = hashlib.sha256(data).digest()
    b64 = base64.urlsafe_b64encode(digest).rstrip(b"=").decode("ascii")
    return f"{path},sha256={b64},{len(data)}"


def build_metadata(pyproject: dict, version: str, readme_text: str) -> bytes:
    proj = pyproject["project"]
    lines = [
        "Metadata-Version: 2.1",
        f"Name: {proj['name']}",
        f"Version: {version}",
        f"Summary: {proj['description']}",
    ]
    if "license" in proj:
        lic = proj["license"]
        if isinstance(lic, dict) and "text" in lic:
            lines.append(f"License: {lic['text']}")
        elif isinstance(lic, str):
            lines.append(f"License: {lic}")
    if "requires-python" in proj:
        lines.append(f"Requires-Python: {proj['requires-python']}")
    if "keywords" in proj:
        lines.append(f"Keywords: {','.join(proj['keywords'])}")
    for clf in proj.get("classifiers", []):
        lines.append(f"Classifier: {clf}")
    for label, url in proj.get("urls", {}).items():
        lines.append(f"Project-URL: {label}, {url}")
    lines.append("Description-Content-Type: text/markdown; charset=UTF-8; variant=GFM")
    lines.append("")
    lines.append(readme_text)
    return "\n".join(lines).encode("utf-8")


def build_wheel_file_content(platform_spec: str) -> bytes:
    lines = [
        "Wheel-Version: 1.0",
        "Generator: sloptrap-wheel-builder",
        "Root-Is-Purelib: false",
    ]
    for plat in platform_spec.split("."):
        lines.append(f"Tag: py3-none-{plat}")
    lines.append("")
    return "\n".join(lines).encode("utf-8")


def load_binary(binaries_dir: Path, pkg: str, inner_name: str) -> bytes | None:
    ext = ".exe" if inner_name.endswith(".exe") else ""
    raw_candidate = binaries_dir / f"sloptrap-{pkg}{ext}"
    if raw_candidate.is_file():
        return raw_candidate.read_bytes()

    tgz_candidate = binaries_dir / f"sloptrap-{pkg}.tar.gz"
    if tgz_candidate.is_file():
        with tarfile.open(tgz_candidate, "r:gz") as tf:
            for member in tf.getmembers():
                if member.isfile() and os.path.basename(member.name) == inner_name:
                    extracted = tf.extractfile(member)
                    if extracted is not None:
                        return extracted.read()

    zip_candidate = binaries_dir / f"sloptrap-{pkg}.zip"
    if zip_candidate.is_file():
        with zipfile.ZipFile(zip_candidate, "r") as zf:
            for name in zf.namelist():
                if os.path.basename(name) == inner_name:
                    return zf.read(name)

    return None


def write_unix_member(zf: zipfile.ZipFile, arcname: str, data: bytes, mode: int) -> None:
    info = zipfile.ZipInfo(arcname)
    info.create_system = 3  # Unix
    info.external_attr = mode << 16
    info.compress_type = zipfile.ZIP_DEFLATED
    zf.writestr(info, data)


def main(argv: list[str]) -> int:
    if len(argv) != 4:
        print(f"Usage: {argv[0]} <version> <binaries_dir> <out_dir>", file=sys.stderr)
        return 2

    version = argv[1].lstrip("v")
    binaries_dir = Path(argv[2])
    out_dir = Path(argv[3])
    out_dir.mkdir(parents=True, exist_ok=True)

    pypi_dir = Path(__file__).resolve().parent
    pyproject_path = pypi_dir / "pyproject.toml"
    with pyproject_path.open("rb") as fp:
        pyproject = tomllib.load(fp)

    readme_path = (pypi_dir / pyproject["project"]["readme"]).resolve()
    readme_text = readme_path.read_text(encoding="utf-8")

    name = pyproject["project"]["name"]
    dist_info = f"{name}-{version}.dist-info"
    data_scripts = f"{name}-{version}.data/scripts"

    metadata_bytes = build_metadata(pyproject, version, readme_text)

    built = 0
    for pkg, inner_name, platform_spec, script_name in TARGETS:
        bin_bytes = load_binary(binaries_dir, pkg, inner_name)
        if bin_bytes is None:
            continue

        wheel_bytes = build_wheel_file_content(platform_spec)
        script_arc = f"{data_scripts}/{script_name}"
        meta_arc = f"{dist_info}/METADATA"
        wheel_arc = f"{dist_info}/WHEEL"
        record_arc = f"{dist_info}/RECORD"

        records = [
            record_entry(script_arc, bin_bytes),
            record_entry(meta_arc, metadata_bytes),
            record_entry(wheel_arc, wheel_bytes),
            f"{record_arc},,",
        ]
        record_bytes = ("\n".join(records) + "\n").encode("utf-8")

        whl_name = f"{name}-{version}-py3-none-{platform_spec}.whl"
        whl_path = out_dir / whl_name
        with zipfile.ZipFile(whl_path, "w", compression=zipfile.ZIP_DEFLATED) as zf:
            write_unix_member(zf, script_arc, bin_bytes, 0o100755)
            write_unix_member(zf, meta_arc, metadata_bytes, 0o100644)
            write_unix_member(zf, wheel_arc, wheel_bytes, 0o100644)
            write_unix_member(zf, record_arc, record_bytes, 0o100644)

        print(f"Built {whl_path} ({whl_path.stat().st_size} bytes)")
        built += 1

    if built == 0:
        print(f"ERROR: no matching binaries or archives found in {binaries_dir}", file=sys.stderr)
        return 1

    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))

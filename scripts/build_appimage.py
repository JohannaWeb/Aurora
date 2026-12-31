#!/usr/bin/env python3
"""Build Aurora as an AppImage: one file that runs on other Linux computers.

    scripts/vendor_patches.py apply
    scripts/build_appimage.py          # writes target/appimage/Aurora-<version>-x86_64.AppImage

Distributions ship different FFmpeg versions, and theirs need a hundred more
libraries. So this builds a small FFmpeg with the formats Aurora plays and puts
it in the file. Everything else (glibc, the graphics driver, ALSA, fonts, X11 or
Wayland) comes from the computer Aurora runs on, which needs the glibc of the
computer this ran on or a newer one.

Needs a C compiler, nasm, pkg-config, meson and ninja. $CARGO_TARGET_DIR is used
if it is set.
"""

import hashlib
import os
import re
import shutil
import subprocess
import tarfile
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "target/appimage"
PREFIX = OUT / "prefix"
APPDIR = OUT / "Aurora.AppDir"

DAV1D = "dav1d-1.6.0"
FFMPEG = "ffmpeg-8.1.4"
APPIMAGE = "https://github.com/AppImage"
DOWNLOADS = {
    f"{DAV1D}.tar.xz": (
        f"https://downloads.videolan.org/pub/videolan/dav1d/{DAV1D.split('-')[1]}/{DAV1D}.tar.xz",
        "bf6e056c1260cd0de03bacc41a49c738809750c7c3544ec2629070dc512562b7",
    ),
    f"{FFMPEG}.tar.xz": (
        f"https://ffmpeg.org/releases/{FFMPEG}.tar.xz",
        "8155bdaf6640bfcec206d543a152832d1737a225eb64edf7d9e4f912f0f04bac",
    ),
    "appimagetool": (
        f"{APPIMAGE}/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage",
        "ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0",
    ),
    "runtime": (
        f"{APPIMAGE}/type2-runtime/releases/download/20251108/runtime-x86_64",
        "2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d",
    ),
}

# What `src/media` opens: `to_ff_codec_id` and `direct/container.rs`.
DECODERS = "h264,vp8,vp9,libdav1d,aac,opus,vorbis,mp3,mp3float,flac"
DEMUXERS = "mov,matroska,ogg,mp3,flac"
PARSERS = "h264,vp8,vp9,av1,aac,opus,vorbis,mpegaudio,flac"
LIBRARIES = ("avcodec", "avformat", "avutil", "swresample", "swscale")


def run(*command, cwd=ROOT, **env):
    print("+", *command, flush=True)
    subprocess.run([str(part) for part in command], cwd=cwd, env={**os.environ, **env}, check=True)


def download(name):
    url, expected = DOWNLOADS[name]
    path = OUT / "downloads" / name
    if not path.exists():
        path.parent.mkdir(parents=True, exist_ok=True)
        partial = path.with_suffix(".part")
        with urllib.request.urlopen(url) as response, partial.open("wb") as file:
            shutil.copyfileobj(response, file)
        partial.rename(path)
    actual = hashlib.sha256(path.read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"{path}: sha256 is {actual}, expected {expected}")
    return path


def unpack(name):
    source = OUT / name
    shutil.rmtree(source, ignore_errors=True)
    with tarfile.open(download(f"{name}.tar.xz")) as archive:
        archive.extractall(OUT, filter="data")
    return source


def build_decoders():
    if (PREFIX / "done").exists():
        return
    shutil.rmtree(PREFIX, ignore_errors=True)
    source = unpack(DAV1D)
    run("meson", "setup", "build", f"--prefix={PREFIX}", "--libdir=lib", "--buildtype=release",
        "--default-library=static", "-Denable_tools=false", "-Denable_tests=false", cwd=source)
    run("ninja", "-C", "build", "install", cwd=source)

    source = unpack(FFMPEG)
    run("./configure", f"--prefix={PREFIX}", "--enable-shared", "--disable-static",
        "--disable-everything", "--disable-autodetect", "--disable-programs", "--disable-doc",
        "--disable-network", "--disable-avdevice", "--disable-avfilter", "--enable-libdav1d",
        f"--enable-decoder={DECODERS}", f"--enable-demuxer={DEMUXERS}", f"--enable-parser={PARSERS}",
        "--enable-bsf=h264_mp4toannexb,aac_adtstoasc,vp9_superframe_split,extract_extradata",
        cwd=source, PKG_CONFIG_PATH=str(PREFIX / "lib/pkgconfig"))
    run("make", f"-j{os.cpu_count()}", "install", cwd=source)
    (PREFIX / "done").touch()


def build_aurora():
    target = Path(os.environ.get("CARGO_TARGET_DIR", OUT / "cargo"))
    # Not RUNPATH: FFmpeg's libraries look for each other the same way.
    rpath = "-Wl,--disable-new-dtags,-rpath,$ORIGIN/../lib"
    run("cargo", "rustc", "--release", "--locked", "--bin", "aurora", "--",
        # Before the system's folder, which ALSA and fontconfig add and which may have an FFmpeg.
        "-L", f"native={PREFIX / 'lib'}",
        "-C", f"link-arg={rpath}",
        CARGO_TARGET_DIR=str(target), PKG_CONFIG_PATH=str(PREFIX / "lib/pkgconfig"),
        LD_LIBRARY_PATH=str(PREFIX / "lib"))
    return target / "release/aurora"


def assemble(binary):
    shutil.rmtree(APPDIR, ignore_errors=True)
    for folder in ("usr/bin", "usr/lib", "usr/share/licenses"):
        (APPDIR / folder).mkdir(parents=True)

    run("strip", "-o", APPDIR / "usr/bin/aurora", binary)
    for name in LIBRARIES:
        library = (PREFIX / f"lib/lib{name}.so").resolve()
        soname = re.match(r"lib\w+\.so\.\d+", library.name)[0]
        run("strip", "--strip-unneeded", "-o", APPDIR / "usr/lib" / soname, library)

    licenses = APPDIR / "usr/share/licenses"
    shutil.copy(ROOT / "LICENSE", licenses / "Aurora")
    shutil.copy(OUT / FFMPEG / "COPYING.LGPLv2.1", licenses / FFMPEG)
    shutil.copy(OUT / DAV1D / "COPYING", licenses / DAV1D)

    shutil.copy(ROOT / "packaging/AppRun", APPDIR / "AppRun")
    (APPDIR / "AppRun").chmod(0o755)
    shutil.copy(ROOT / "packaging/aurora.desktop", APPDIR)
    shutil.copy(ROOT / "packaging/aurora.png", APPDIR)
    (APPDIR / ".DirIcon").symlink_to("aurora.png")


def check_libraries():
    """Fail if the program needs a library that is neither in the file nor on every desktop."""
    expected = {"libasound", "libfontconfig", "libfreetype", "libexpat", "libpng16", "libz",
                "libbz2", "libbrotlidec", "libbrotlicommon", "libgcc_s", "libm", "libc"}
    listing = subprocess.check_output(["ldd", APPDIR / "usr/bin/aurora"], text=True)
    for line in listing.splitlines():
        name, _, path = line.strip().partition(" => ")
        if path and not path.startswith(str(APPDIR)) and name.split(".so")[0] not in expected:
            raise SystemExit(f"unexpected library: {line.strip()}")


def pack():
    version = re.search(r'^version = "(.+)"', (ROOT / "Cargo.toml").read_text(), re.M)[1]
    result = OUT / f"Aurora-{version}-x86_64.AppImage"
    tool = download("appimagetool")
    tool.chmod(0o755)
    run(tool, "--appimage-extract-and-run", "--no-appstream", "--runtime-file",
        download("runtime"), APPDIR, result, ARCH="x86_64")
    print(f"{result} ({result.stat().st_size / 1e6:.0f} MB)")


if __name__ == "__main__":
    build_decoders()
    assemble(build_aurora())
    check_libraries()
    pack()

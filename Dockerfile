# syntax=docker/dockerfile:1

# Debian 13: media needs FFmpeg 6.0 or newer, and Debian 12 has 5.1.
FROM rust:1-trixie AS builder

# git and python3 run scripts/vendor_patches.py.
RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        git \
        python3 \
        libasound2-dev \
        libavcodec-dev \
        libavdevice-dev \
        libavfilter-dev \
        libavformat-dev \
        libavutil-dev \
        libclang-dev \
        libfontconfig1-dev \
        libwayland-dev \
        libx11-dev \
        libx11-xcb-dev \
        libxcb1-dev \
        libxcb-render0-dev \
        libxcb-shape0-dev \
        libxcb-xfixes0-dev \
        libswresample-dev \
        libswscale-dev \
        libxkbcommon-dev \
        pkg-config \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /workspace

COPY . ./Aurora

WORKDIR /workspace/Aurora
RUN scripts/vendor_patches.py apply && cargo build --release --locked

# mesa-vulkan-drivers renders in software where there is no GPU.
FROM debian:trixie-slim AS runtime

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        ca-certificates \
        ffmpeg \
        fontconfig \
        libasound2t64 \
        libgcc-s1 \
        libvulkan1 \
        libwayland-client0 \
        libwayland-cursor0 \
        libwayland-egl1 \
        libx11-6 \
        libx11-xcb1 \
        libxcb-render0 \
        libxcb-shape0 \
        libxcb-xfixes0 \
        libxkbcommon0 \
        mesa-vulkan-drivers \
    && rm -rf /var/lib/apt/lists/*

# Aurora looks for its fixtures where it was compiled.
WORKDIR /workspace/Aurora

COPY --from=builder /workspace/Aurora/target/release/aurora /usr/local/bin/aurora
COPY --from=builder /workspace/Aurora/fixtures ./fixtures
COPY --from=builder /workspace/Aurora/fonts ./fonts

ENTRYPOINT ["aurora"]

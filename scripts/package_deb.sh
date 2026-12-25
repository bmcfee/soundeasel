#!/usr/bin/env bash
# Builds a Debian/Ubuntu .deb package containing all SoundEasel standalone
# desktop applications, .desktop launchers, scalable icons, system-wide CLAP
# plugins (/usr/lib/clap), and DAW bank definition files.
#
# Usage:
#   scripts/package_deb.sh [--version 0.1.0] [--arch amd64] [--out-dir dist]

set -euo pipefail
umask 022

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
RAW_VERSION=""
ARCH=""
OUT_DIR="${ROOT_DIR}/dist"

while [[ $# -gt 0 ]]; do
    case "$1" in
        --version)
            RAW_VERSION="${2:?--version requires a value}"
            shift 2
            ;;
        --arch)
            ARCH="${2:?--arch requires a value}"
            shift 2
            ;;
        --out-dir)
            OUT_DIR="${2:?--out-dir requires a value}"
            shift 2
            ;;
        -h|--help)
            sed -n '2,9p' "$0"
            exit 0
            ;;
        *)
            echo "Unknown argument: $1" >&2
            exit 1
            ;;
    esac
done

if [[ -z "${ARCH}" ]]; then
    if command -v dpkg >/dev/null 2>&1; then
        ARCH="$(dpkg --print-architecture)"
    else
        ARCH="amd64"
    fi
fi

# Extract workspace Cargo.toml version as fallback when --version is omitted or non-numeric.
CARGO_VER="$(awk -F'"' '/^version *= *"/ { print $2; exit }' "${ROOT_DIR}/Cargo.toml")"
CARGO_VER="${CARGO_VER:-0.5.0}"

# Normalize version into valid Debian version syntax (must start with a digit).
if [[ -z "${RAW_VERSION}" ]]; then
    DEB_VERSION="${CARGO_VER}"
else
    STRIPPED="${RAW_VERSION#v}"
    if [[ "${STRIPPED}" =~ ^[0-9][0-9A-Za-z.+~:-]*$ ]]; then
        DEB_VERSION="${STRIPPED}"
    else
        SAFE_SUFFIX="$(printf '%s' "${STRIPPED}" | tr -c '0-9A-Za-z.+~' '-')"
        DEB_VERSION="${CARGO_VER}~${SAFE_SUFFIX}"
    fi
fi

BINS=(
    "soundeasel-sc88pro"
    "soundeasel-reface-cs"
    "soundeasel-reface-dx"
)

CLAPS=(
    "soundeasel-sc88pro.clap"
    "soundeasel-reface-cs.clap"
    "soundeasel-reface-dx.clap"
)

# Verify release binaries and CLAP bundles exist
for bin in "${BINS[@]}"; do
    if [[ ! -f "${ROOT_DIR}/target/release/${bin}" ]]; then
        echo "Missing release binary: ${ROOT_DIR}/target/release/${bin}" >&2
        echo "Run 'cargo build --release' for the standalone crates first." >&2
        exit 1
    fi
done

for clap in "${CLAPS[@]}"; do
    if [[ ! -e "${ROOT_DIR}/target/bundled/${clap}" ]]; then
        echo "Missing CLAP bundle: ${ROOT_DIR}/target/bundled/${clap}" >&2
        echo "Run 'make bundle-clap' first." >&2
        exit 1
    fi
done

# Validate .desktop files if desktop-file-validate is available
if command -v desktop-file-validate >/dev/null 2>&1; then
    for df in "${ROOT_DIR}"/packaging/linux/applications/*.desktop; do
        desktop-file-validate "${df}"
    done
fi

WORK_DIR="$(mktemp -d)"
trap 'rm -rf "${WORK_DIR}"' EXIT

PKG_ROOT="${WORK_DIR}/soundeasel_${DEB_VERSION}_${ARCH}"
mkdir -p \
    "${PKG_ROOT}/DEBIAN" \
    "${PKG_ROOT}/usr/bin" \
    "${PKG_ROOT}/usr/lib/clap" \
    "${PKG_ROOT}/usr/share/applications" \
    "${PKG_ROOT}/usr/share/icons/hicolor/scalable/apps" \
    "${PKG_ROOT}/usr/share/soundeasel/exports" \
    "${PKG_ROOT}/usr/share/doc/soundeasel"

# Install standalone binaries (stripped when strip is available)
for bin in "${BINS[@]}"; do
    install -m 0755 "${ROOT_DIR}/target/release/${bin}" "${PKG_ROOT}/usr/bin/${bin}"
    if command -v strip >/dev/null 2>&1; then
        strip --strip-unneeded "${PKG_ROOT}/usr/bin/${bin}" || true
    fi
done

# Install system-wide CLAP plugins (/usr/lib/clap is a standard Linux CLAP search path).
# On Linux, .clap files are ELF shared libraries: install as 0644 and strip unneeded symbols
# while preserving exported dynamic symbols (clap_entry).
for clap in "${CLAPS[@]}"; do
    if [[ -d "${ROOT_DIR}/target/bundled/${clap}" ]]; then
        cp -R "${ROOT_DIR}/target/bundled/${clap}" "${PKG_ROOT}/usr/lib/clap/"
    else
        install -m 0644 "${ROOT_DIR}/target/bundled/${clap}" "${PKG_ROOT}/usr/lib/clap/${clap}"
        if command -v strip >/dev/null 2>&1; then
            strip --strip-unneeded "${PKG_ROOT}/usr/lib/clap/${clap}" || true
        fi
    fi
done

# Install .desktop launchers and scalable SVG icons
for bin in "${BINS[@]}"; do
    install -m 0644 \
        "${ROOT_DIR}/packaging/linux/applications/${bin}.desktop" \
        "${PKG_ROOT}/usr/share/applications/${bin}.desktop"
    install -m 0644 \
        "${ROOT_DIR}/packaging/linux/icons/${bin}.svg" \
        "${PKG_ROOT}/usr/share/icons/hicolor/scalable/apps/${bin}.svg"
done

# Install DAW bank definitions
if [[ -d "${ROOT_DIR}/exports" ]]; then
    find "${ROOT_DIR}/exports" -maxdepth 1 -type f -exec install -m 0644 {} "${PKG_ROOT}/usr/share/soundeasel/exports/" \;
fi

# Debian copyright and changelog files
cat > "${PKG_ROOT}/usr/share/doc/soundeasel/copyright" <<'EOF'
Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/
Upstream-Name: SoundEasel
Source: https://github.com/bmcfee/soundeasel

Files: *
Copyright: 2025-2026 SoundEasel Contributors
License: MIT or Apache-2.0
EOF
chmod 0644 "${PKG_ROOT}/usr/share/doc/soundeasel/copyright"

CHANGELOG_DATE="$(date -R)"
cat <<EOF | gzip -9n > "${PKG_ROOT}/usr/share/doc/soundeasel/changelog.gz"
soundeasel (${DEB_VERSION}) unstable; urgency=medium

  * Release ${DEB_VERSION} (Roland SC-88Pro, Yamaha Reface CS, Yamaha Reface DX).

 -- SoundEasel Contributors <noreply@github.com>  ${CHANGELOG_DATE}
EOF
chmod 0644 "${PKG_ROOT}/usr/share/doc/soundeasel/changelog.gz"

INSTALLED_SIZE="$(du -sk "${PKG_ROOT}" | awk '{print $1}')"

cat > "${PKG_ROOT}/DEBIAN/control" <<EOF
Package: soundeasel
Version: ${DEB_VERSION}
Section: sound
Priority: optional
Architecture: ${ARCH}
Installed-Size: ${INSTALLED_SIZE}
Depends: libc6, libgcc-s1, libasound2t64 | libasound2, libgl1, libx11-6, libxcb1, libxkbcommon0
Recommends: zenity | kdialog
Maintainer: SoundEasel Contributors <noreply@github.com>
Homepage: https://github.com/bmcfee/soundeasel
Description: Hardware synthesizer MIDI/SysEx editors and CLAP plugins
 SoundEasel provides standalone desktop editors and CLAP plugins for classic
 hardware synthesizers, including the Roland SC-88Pro, Yamaha Reface CS, and
 Yamaha Reface DX (with SoundMondo patch browser and 4x8 bank stager).
EOF

cat > "${PKG_ROOT}/DEBIAN/postinst" <<'EOF'
#!/bin/sh
set -e
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database -q /usr/share/applications || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -q -t -f /usr/share/icons/hicolor || true
fi
EOF
chmod 0755 "${PKG_ROOT}/DEBIAN/postinst"

cat > "${PKG_ROOT}/DEBIAN/postrm" <<'EOF'
#!/bin/sh
set -e
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database -q /usr/share/applications || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -q -t -f /usr/share/icons/hicolor || true
fi
EOF
chmod 0755 "${PKG_ROOT}/DEBIAN/postrm"

mkdir -p "${OUT_DIR}"
DEB_PATH="${OUT_DIR}/soundeasel_${DEB_VERSION}_${ARCH}.deb"
dpkg-deb --root-owner-group --build "${PKG_ROOT}" "${DEB_PATH}"

echo "Created Debian package: ${DEB_PATH}"
dpkg-deb --info "${DEB_PATH}"

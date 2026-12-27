set shell := ["bash", "-euo", "pipefail", "-c"]

root := justfile_directory()
prefix := env("PREFIX", home_directory() / ".local")

default:
    @just --list --unsorted

# Build everything in release mode.
build:
    cargo build --release --locked --workspace

# Formatting, lints and every test.
check: format-check lint test

# Apply formatting.
format:
    cargo fmt --all

format-check:
    cargo fmt --all --check

lint:
    cargo clippy --workspace --all-targets --locked -- -D warnings

test:
    cargo test --workspace --locked

# Measure what a launch costs, on a computer that is not busy.
speed:
    cargo test --locked --package wrappings --test overhead -- --ignored --nocapture

# Build and install for the current user, or under PREFIX.
install: build
    install -Dm755 -t "{{ prefix }}/bin" target/release/wrappings target/release/wrappings-agent target/release/wrappings-gui
    install -Dm644 -t "{{ prefix }}/share/applications" packaging/com.mudlej.wrappings.desktop
    install -Dm644 -t "{{ prefix }}/share/icons/hicolor/scalable/apps" packaging/com.mudlej.wrappings.svg
    -gtk-update-icon-cache -qtf "{{ prefix }}/share/icons/hicolor"

# The single file for any recent distribution: work/dist/wrappings-x86_64.AppImage.
appimage: build
    #!/usr/bin/env bash
    set -euo pipefail
    tool_version=1.9.1
    tool_sha256=ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0
    runtime_version=20251108
    runtime_sha256=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d
    id=com.mudlej.wrappings
    dist="{{ root }}/work/dist"
    tools="{{ root }}/work/tools"
    appdir="$dist/AppDir"
    out="$dist/wrappings-x86_64.AppImage"

    fetch() {
      [[ -f "$2" ]] && echo "$3  $2" | sha256sum -c --quiet 2>/dev/null && return 0
      mkdir -p "$(dirname "$2")"
      curl -fsSL -o "$2.part" "$1"
      echo "$3  $2.part" | sha256sum -c --quiet || { echo "checksum mismatch for $1" >&2; exit 1; }
      mv "$2.part" "$2"
    }
    fetch "https://github.com/AppImage/appimagetool/releases/download/$tool_version/appimagetool-x86_64.AppImage" "$tools/appimagetool-$tool_version" "$tool_sha256"
    fetch "https://github.com/AppImage/type2-runtime/releases/download/$runtime_version/runtime-x86_64" "$tools/runtime-$runtime_version" "$runtime_sha256"
    chmod +x "$tools/appimagetool-$tool_version"

    rm -rf "$appdir"
    install -Dm755 -t "$appdir/usr/bin" target/release/wrappings target/release/wrappings-agent target/release/wrappings-gui
    install -Dm644 -t "$appdir/usr/share/applications" "packaging/$id.desktop"
    install -Dm644 -t "$appdir/usr/share/icons/hicolor/scalable/apps" "packaging/$id.svg"
    install -Dm644 -t "$appdir/usr/share/licenses/wrappings" LICENSE
    cp "packaging/$id.desktop" "packaging/$id.svg" "$appdir/"
    ln -s "$id.svg" "$appdir/.DirIcon"
    ln -s usr/bin/wrappings "$appdir/AppRun"
    rm -f "$out.part"
    ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 "$tools/appimagetool-$tool_version" --no-appstream --runtime-file "$tools/runtime-$runtime_version" "$appdir" "$out.part" >"$dist/appimagetool.log" 2>&1 || { cat "$dist/appimagetool.log" >&2; exit 1; }
    chmod +x "$out.part"
    mv -f "$out.part" "$out"
    (cd "$dist" && sha256sum "$(basename "$out")" > SHA256SUMS)
    echo "$out ($(du -h "$out" | cut -f1))"

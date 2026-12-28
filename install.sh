#!/bin/sh
# Build openquartzcomp and add it to the login screen (ly, SDDM, GDM, greetd).
set -eu

usage() {
    cat <<'TEXT'
Usage: sh install.sh [OPTION]

  (none)       Build and install
  --deps       Install the packages it uses first (Arch Linux), then the same
  --uninstall  Remove everything this script installed
  --help       Show this help
TEXT
}

# Built against, or needed to start.
REQUIRED="libinput libxkbcommon mesa pkgconf seatd systemd-libs"
# Each one adds a feature, see the README.
OPTIONAL="brightnessctl grim inter-font slurp swaylock wl-clipboard
    xdg-desktop-portal-gtk xdg-desktop-portal-wlr xorg-xwayland xwayland-satellite"

BIN=/usr/local/bin
SESSIONS=/usr/share/wayland-sessions
UNITS=/usr/local/lib/systemd/user
PORTALS=/usr/share/xdg-desktop-portal
ICONS=/usr/share/icons/hicolor/scalable/apps

fail() {
    echo "$1" >&2
    exit 1
}

uninstall() {
    sudo rm -f \
        "$BIN/openquartzcomp" \
        "$BIN/openquartzcomp-session" \
        "$SESSIONS/openquartzcomp.desktop" \
        "$UNITS/openquartzcomp-session.target" \
        "$PORTALS/openquartzcomp-portals.conf" \
        "$ICONS/openquartzcomp.svg"
    echo "Removed. Your settings are still in ~/.config/openquartzcomp."
}

install_deps() {
    command -v pacman >/dev/null || fail "--deps only knows pacman. Packages to look for: $REQUIRED $OPTIONAL"
    # Word splitting is wanted here.
    # shellcheck disable=SC2086
    sudo pacman -S --needed $REQUIRED $OPTIONAL
}

check() {
    command -v cargo >/dev/null || fail "cargo is missing, install Rust first (https://rustup.rs)."
    command -v pkg-config >/dev/null || fail "pkg-config is missing."
    for library in gbm libinput libseat libudev xkbcommon; do
        pkg-config --exists "$library" || fail "$library is missing. On Arch Linux: sh install.sh --deps"
    done
}

list_missing() {
    missing=""
    for tool in Xwayland xwayland-satellite swaylock grim slurp wl-copy brightnessctl wpctl; do
        command -v "$tool" >/dev/null || missing="$missing $tool"
    done
    if [ -n "$missing" ]; then
        echo
        echo "Optional tools not found:$missing"
        echo "On Arch Linux, sh install.sh --deps gets them. The README says what each one is for."
    fi
}

build_and_install() {
    [ "$(id -u)" -ne 0 ] || fail "Run this as your user, it calls sudo when it copies files."
    cd "$(dirname "$0")"
    check
    cargo build --release

    sudo install -Dm755 target/release/openquartzcomp "$BIN/openquartzcomp"
    sudo install -Dm755 data/openquartzcomp-session "$BIN/openquartzcomp-session"
    sudo install -Dm644 data/openquartzcomp.desktop "$SESSIONS/openquartzcomp.desktop"
    sudo install -Dm644 data/openquartzcomp-session.target "$UNITS/openquartzcomp-session.target"
    sudo install -Dm644 data/openquartzcomp-portals.conf "$PORTALS/openquartzcomp-portals.conf"
    sudo install -Dm644 assets/logo.svg "$ICONS/openquartzcomp.svg"
    systemctl --user daemon-reload 2>/dev/null || true

    echo
    echo "Installed. Log out and pick openquartzcomp on the login screen."
    echo "If something goes wrong: Ctrl Alt F3 for a terminal, and the log is in"
    echo "~/.local/state/openquartzcomp/session.log"
    list_missing
}

case "${1:-}" in
    "") build_and_install ;;
    --deps)
        install_deps
        build_and_install
        ;;
    --uninstall) uninstall ;;
    -h | --help) usage ;;
    *)
        usage >&2
        exit 2
        ;;
esac

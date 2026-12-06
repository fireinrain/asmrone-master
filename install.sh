#!/usr/bin/env sh
#
# Installer for asmrone-master on Linux and macOS.
#
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/fireinrain/asmrone-master/master/install.sh | sh
#
# Environment overrides:
#   ASMRONE_VERSION      release version without the leading `v` (default: latest)
#   ASMRONE_INSTALL_DIR  directory the binary is copied into
#
# Only POSIX shell, `uname`, `tar`, and curl or wget are required, so the script
# runs on minimal images that have no Rust toolchain.

set -eu

REPO="fireinrain/asmrone-master"
BIN="asmrone-master"
VERSION="${ASMRONE_VERSION:-latest}"

err() {
	printf 'error: %s\n' "$*" >&2
	exit 1
}

info() {
	printf '%s\n' "$*"
}

# Map the host to one of the target triples published by the release workflow.
detect_target() {
	os=$(uname -s 2>/dev/null || true)
	arch=$(uname -m 2>/dev/null || true)

	# A shell running under Rosetta reports x86_64 on Apple Silicon, which would
	# download the Intel build and then run it through translation. Ask the OS
	# for the real hardware instead.
	if [ "$os" = Darwin ] && [ "$arch" = x86_64 ] && command -v sysctl >/dev/null 2>&1; then
		if [ "$(sysctl -n hw.optional.arm64 2>/dev/null || true)" = 1 ]; then
			arch="arm64"
		fi
	fi

	case "$arch" in
	x86_64 | amd64) arch="x86_64" ;;
	arm64 | aarch64) arch="aarch64" ;;
	*) err "unsupported CPU architecture: ${arch:-unknown}" ;;
	esac

	case "$os" in
	Linux) printf '%s\n' "${arch}-unknown-linux-gnu" ;;
	Darwin) printf '%s\n' "${arch}-apple-darwin" ;;
	*) err "unsupported operating system: ${os:-unknown}" ;;
	esac
}

download() {
	url=$1
	dest=$2
	if command -v curl >/dev/null 2>&1; then
		curl -fsSL "$url" -o "$dest"
	elif command -v wget >/dev/null 2>&1; then
		wget -q "$url" -O "$dest"
	else
		err "need curl or wget to download $url"
	fi
}

# Prefer a system-wide location when it is writable, otherwise fall back to the
# per-user directory most shells already put on PATH.
default_install_dir() {
	if [ -n "${ASMRONE_INSTALL_DIR:-}" ]; then
		printf '%s\n' "$ASMRONE_INSTALL_DIR"
	elif [ -w /usr/local/bin ]; then
		printf '%s\n' /usr/local/bin
	else
		printf '%s\n' "$HOME/.local/bin"
	fi
}

# The published Linux binaries link against glibc; Alpine and other musl hosts
# need a source build, so warn up front instead of failing at exec time.
warn_on_musl() {
	[ "$(uname -s)" = Linux ] || return 0
	command -v ldd >/dev/null 2>&1 || return 0
	ldd --version 2>&1 | grep -q musl || return 0
	info "warning: this looks like a musl-based Linux; the published binary needs glibc."
	info "         use \`cargo install $BIN\` instead if it fails to start."
}

main() {
	target=$(detect_target)
	install_dir=$(default_install_dir)
	asset="${BIN}-${target}.tar.gz"

	if [ "$VERSION" = "latest" ]; then
		url="https://github.com/${REPO}/releases/latest/download/${asset}"
		tag="latest"
	else
		tag="v${VERSION#v}"
		url="https://github.com/${REPO}/releases/download/${tag}/${asset}"
	fi

	warn_on_musl
	info "installing ${BIN} for ${target} (${tag})"
	info "download ${url}"

	tmp=$(mktemp -d 2>/dev/null || mktemp -d -t asmrone)
	trap 'rm -rf "$tmp"' EXIT INT TERM

	archive="$tmp/$asset"
	download "$url" "$archive" || err "download failed; does release ${tag} publish ${asset}?"

	tar -xzf "$archive" -C "$tmp" || err "failed to extract ${asset}"

	binary="$tmp/${BIN}-${target}/${BIN}"
	[ -f "$binary" ] || err "binary missing from archive: ${BIN}-${target}/${BIN}"

	mkdir -p "$install_dir"
	if [ -w "$install_dir" ]; then
		cp "$binary" "$install_dir/$BIN"
		chmod 755 "$install_dir/$BIN"
	else
		sudo cp "$binary" "$install_dir/$BIN"
		sudo chmod 755 "$install_dir/$BIN"
	fi

	info "installed to $install_dir/$BIN"
	"$install_dir/$BIN" --version || true

	case ":$PATH:" in
	*":$install_dir:"*) ;;
	*)
		info ""
		info "note: $install_dir is not on PATH; add it to your shell profile:"
		info "  export PATH=\"$install_dir:\$PATH\""
		;;
	esac
}

main "$@"
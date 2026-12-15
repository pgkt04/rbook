#!/bin/sh
set -eu

repo="pgkt04/rbook"

os_raw=$(uname -s)
arch_raw=$(uname -m)

case "$os_raw" in
  Linux) os=linux ;;
  Darwin) os=macos ;;
  *) os= ;;
esac

case "$arch_raw" in
  x86_64|amd64) arch=x86_64 ;;
  arm64|aarch64) arch=aarch64 ;;
  *) arch= ;;
esac

case "${os}-${arch}" in
  linux-x86_64|linux-aarch64|macos-aarch64)
    asset="rbook-${os}-${arch}"
    ;;
  *)
    printf 'No prebuilt binary for %s/%s.\nBuild from source: cargo install --git https://github.com/%s\n' \
      "$os_raw" "$arch_raw" "$repo" >&2
    exit 1
    ;;
esac

tmpdir=$(mktemp -d)
trap 'rm -rf "$tmpdir"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

base_url="https://github.com/${repo}/releases/latest/download"
curl -fsSL "${base_url}/${asset}" -o "${tmpdir}/${asset}"
curl -fsSL "${base_url}/SHA256SUMS" -o "${tmpdir}/SHA256SUMS"

expected=$(awk -v f="$asset" '$2 == f { print $1; exit }' "${tmpdir}/SHA256SUMS")
if [ -z "$expected" ]; then
  printf 'Checksum for %s not found in SHA256SUMS.\n' "$asset" >&2
  exit 1
fi

if command -v sha256sum >/dev/null 2>&1; then
  actual=$(sha256sum "${tmpdir}/${asset}")
elif command -v shasum >/dev/null 2>&1; then
  actual=$(shasum -a 256 "${tmpdir}/${asset}")
else
  printf 'Need sha256sum or shasum to check the download.\n' >&2
  exit 1
fi
actual=${actual%% *}

if [ "$actual" != "$expected" ]; then
  printf 'Checksum mismatch for %s.\n' "$asset" >&2
  exit 1
fi

install_dir="${RBOOK_INSTALL_DIR:-$HOME/.local/bin}"
case "$install_dir" in
  /) ;;
  *) install_dir="${install_dir%/}" ;;
esac

mkdir -p "$install_dir"
chmod 755 "${tmpdir}/${asset}"
mv -f "${tmpdir}/${asset}" "${install_dir}/rbook"

version=$("${install_dir}/rbook" --version)
printf 'Installed %s to %s/rbook\n' "$version" "$install_dir"

case ":${PATH:-}:" in
  *:"$install_dir":*|*:"$install_dir/":*) ;;
  *) printf 'Add %s to your PATH to run rbook.\n' "$install_dir" ;;
esac

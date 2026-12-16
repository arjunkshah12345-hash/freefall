#!/bin/sh
# Installs the latest Freefall release on macOS or Linux.
#   curl -fsSL https://arjunkshah12345-hash.github.io/freefall-site/install.sh | sh
# FREEFALL_DIR chooses another folder: for Freefall.app on macOS, for the AppImage on Linux.
set -eu
base=${FREEFALL_URL:-https://github.com/arjunkshah12345-hash/freefall/releases/latest/download}
tmp=$(mktemp -d); mnt=""
trap '[ -z "$mnt" ] || hdiutil detach -quiet "$mnt" || true; rm -rf "$tmp"' EXIT
fail() { echo "Freefall: $*" >&2; exit 1; }
get() {
  echo "Downloading $1"
  curl -fL --retry 3 --progress-bar -o "$tmp/$1" "$base/$1" || fail "the download failed"
  curl -fsSL --retry 3 -o "$tmp/sums" "$base/SHA256SUMS" || fail "could not fetch the checksums"
  want=$(awk -v f="$1" '$2 == f { print $1 }' "$tmp/sums")
  have=$( (sha256sum "$tmp/$1" 2>/dev/null || shasum -a 256 "$tmp/$1") | cut -d' ' -f1)
  [ -n "$want" ] && [ "$want" = "$have" ] || fail "the download does not match its checksum, so nothing was installed"
}
case "$(uname -s)-$(uname -m)" in
  Darwin-arm64) f=Freefall-mac-arm64.dmg ;;
  Darwin-x86_64) f=Freefall-mac-intel.dmg ;;
  Linux-x86_64) f=Freefall-linux-x64.AppImage ;;
  *) fail "there is no build for $(uname -sm) yet. You can build it from source: https://github.com/arjunkshah12345-hash/freefall" ;;
esac
if [ "$(uname -s)" = Darwin ]; then
  dir=${FREEFALL_DIR:-/Applications}; [ -w "$dir" ] || dir="$HOME/Applications"; mkdir -p "$dir"
  if pgrep -x freefall >/dev/null 2>&1; then fail "Freefall is running. Quit it from the menu bar, then run this again."; fi
  get $f
  mnt="$tmp/mnt"; hdiutil attach -quiet -nobrowse -readonly -mountpoint "$mnt" "$tmp/$f"
  codesign --verify --deep --strict "$mnt/Freefall.app" || fail "the app is damaged, so nothing was installed"
  rm -rf "$dir/Freefall.app"; ditto "$mnt/Freefall.app" "$dir/Freefall.app"
  echo "Installed $dir/Freefall.app"; echo "Open it with: open \"$dir/Freefall.app\""
elif [ -z "${FREEFALL_DIR:-}" ] && command -v apt-get >/dev/null && { [ "$(id -u)" = 0 ] || command -v sudo >/dev/null; }; then
  f=Freefall-linux-x64.deb; get $f; chmod 755 "$tmp"; chmod 644 "$tmp/$f"
  if [ "$(id -u)" = 0 ]; then sudo=""; else sudo=sudo; echo "Installing with apt, which may ask for your password"; fi
  $sudo apt-get install -y "$tmp/$f"
  echo "Installed. Open Freefall from your apps, or run: freefall"
else
  dir=${FREEFALL_DIR:-$HOME/.local/bin}; get $f; mkdir -p "$dir" "$HOME/.local/share/applications"
  install -m 755 "$tmp/$f" "$dir/Freefall.AppImage"
  # Unpacks itself, so it works without FUSE.
  printf '#!/bin/sh\nAPPIMAGE_EXTRACT_AND_RUN=1 exec "%s/Freefall.AppImage" "$@"\n' "$dir" > "$dir/freefall"; chmod 755 "$dir/freefall"
  printf '[Desktop Entry]\nType=Application\nName=Freefall\nComment=Speak or type, and it operates your computer\nExec="%s/freefall"\nCategories=Utility;\n' "$dir" > "$HOME/.local/share/applications/freefall.desktop"
  echo "Installed. Open Freefall from your apps, or run: $dir/freefall"
fi

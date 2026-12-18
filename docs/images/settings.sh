#!/usr/bin/env bash
# Regenerates docs/images/settings-dark.png and settings-light.png, the
# README's pictures of the settings window, with meltty's headless
# settings snapshot (build meltty first):
#
#   docs/images/settings.sh [PATH_TO_MELTTY]
#
# The window edits a config file with a few options changed, in a scratch
# home, so that it names ~/.config/meltty/meltty.toml. ImageMagick, when
# installed, drops the alpha channel to keep the files small.
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
meltty=${1:-$root/target/debug/meltty}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
config=$work/.config/meltty/meltty.toml
mkdir -p "$(dirname "$config")"
cat >"$config" <<'EOF'
theme = { mode = "system", light = "Catppuccin Latte", dark = "Tokyo Night" }

[font]
size = 14
EOF

for appearance in dark light; do
  HOME=$work XDG_CONFIG_HOME=$work/.config XDG_STATE_HOME=$work/state \
    XDG_CACHE_HOME=$work/cache MELTTY_SESSION_FILE=$work/session.json \
    "$meltty" --config "$config" --settings-snapshot "$work/$appearance.png" \
    --steps "appearance=$appearance"
  out=$root/docs/images/settings-$appearance.png
  if command -v magick >/dev/null; then
    magick "$work/$appearance.png" -alpha off -strip -define png:compression-level=9 "$out"
  else
    cp "$work/$appearance.png" "$out"
  fi
  echo "wrote $out"
done

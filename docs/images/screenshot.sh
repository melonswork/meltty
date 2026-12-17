#!/usr/bin/env bash
# Regenerates docs/images/screenshot.png, the README's screenshot, with
# meltty's headless snapshot mode (build meltty first):
#
#   docs/images/screenshot.sh [PATH_TO_MELTTY]
#
# The snapshot splits a 110x25 area into three panes in a second tab and
# runs this script again (with `pane`) in each pane and in the first tab's
# pane. They run one after another, so a counter file says which part
# each one draws. ImageMagick, when installed, drops the alpha channel to
# keep the file small.
# shellcheck disable=SC2088 # the prompts show a literal ~
set -euo pipefail

self=$(cd "$(dirname "$0")" && pwd)/$(basename "$0")

if [[ "${1:-}" != pane ]]; then
  root=$(cd "$(dirname "$self")/../.." && pwd)
  meltty=${1:-$root/target/debug/meltty}
  work=$(mktemp -d)
  trap 'rm -rf "$work"' EXIT
  : >"$work/empty.toml"
  MELTTY_SHOT_DIR=$work MELTTY_SHOT_ICON=$root/packaging/linux/meltty.png \
    "$meltty" --config "$work/empty.toml" --snapshot "$work/shot.png" \
    --size 110x25 \
    --snapshot-layout new_tab,split_right,split_down,focus_pane_left \
    -e /bin/bash "$self" pane
  out=$root/docs/images/screenshot.png
  if command -v magick >/dev/null; then
    magick "$work/shot.png" -alpha off -strip -define png:compression-level=9 "$out"
  else
    cp "$work/shot.png" "$out"
  fi
  echo "wrote $out"
  exit
fi

# One pane: which one is it?
counter=$MELTTY_SHOT_DIR/counter
n=$(cat "$counter" 2>/dev/null || echo 0)
echo $((n + 1)) >"$counter.new" && mv "$counter.new" "$counter"

e=$'\033'
st=$'\a'
reset="${e}[0m"
bold="${e}[1m"
dim="${e}[2m"
red="${e}[31m"
green="${e}[32m"
blue="${e}[34m"
magenta="${e}[35m"
cyan="${e}[36m"
grey="${e}[90m"
pl=$'\xee\x82\xb0' # U+E0B0, a powerline arrow

# A prompt as shell integration marks it (OSC 133), then a command.
prompt() { # DIR [COMMAND]
  printf '%s' "${e}]133;A${st}${blue}${bold}$1${reset} ${magenta}❯${reset} ${e}]133;B${st}"
  if [[ -n "${2:-}" ]]; then
    printf '%s\r\n%s' "$2" "${e}]133;C${st}"
  fi
}
finished() { # STATUS
  printf '%s' "${e}]133;D;$1${st}"
}

printf '%s' "${e}[H${e}[2J"
case $n in
0)
  # A text sizing heading, an inline image (iTerm2's imgcat protocol) and
  # a listing.
  printf '%s' "${e}]2;meltty${st}"
  printf '\r\n %s' "${e}]66;s=3;meltty${st}"
  printf '%s' "${e}[2;23H${bold}GPU-accelerated terminal${reset}"
  printf '%s' "${e}[3;23H${grey}for macOS and Linux${reset}"
  printf '%s' "${e}[4;23H${grey}(this heading is OSC 66)${reset}"
  printf '\r\n\n'
  prompt "~/dev/meltty" "imgcat packaging/linux/meltty.png"
  printf '%s' "${e}]1337;File=inline=1;height=10;preserveAspectRatio=1:$(base64 <"$MELTTY_SHOT_ICON" | tr -d '\n')${st}"
  printf '\r\n'
  finished 0
  prompt "~/dev/meltty" "ls"
  printf "${blue}${bold}%-19s${reset}${blue}${bold}%-12s${reset}%s\r\n" crates docs AGENTS.md
  printf "${blue}${bold}%-19s${reset}${blue}${bold}%-12s${reset}%s\r\n" mise-tasks packaging Cargo.toml
  printf "${blue}${bold}%-19s${reset}%-12s%s\r\n" shell-integration README.md mise.toml
  finished 0
  prompt "~/dev/meltty"
  ;;
1)
  # Colours and text styles.
  prompt "~" "colours"
  for base in 40 100; do
    printf ' '
    for i in 0 1 2 3 4 5 6 7; do printf '%s' "${e}[$((base + i))m     "; done
    printf '%s\r\n' "$reset"
  done
  for row in 0 2 4; do
    printf ' '
    for col in $(seq 0 35); do
      top=$((16 + row * 36 + col))
      printf '%s' "${e}[38;5;${top};48;5;$((top + 36))m▀"
    done
    printf '%s\r\n' "$reset"
  done
  printf ' '
  for c in $(seq 232 255); do printf '%s' "${e}[48;5;${c}m "; done
  printf '%s\r\n ' "$reset"
  for i in $(seq 0 47); do
    r=$((255 - i * 5)) g=$((60 + i * 3)) b=$((90 + i * 3))
    printf '%s' "${e}[38;2;${r};${g};${b}m${e}[48;2;${b};${r};${g}m▀"
  done
  printf '%s\r\n' "$reset"
  printf ' %s  %s  %s  %s\r\n' "${bold}bold${reset}" "${e}[3mitalic${reset}" \
    "${e}[4:3m${e}[58:2::236:106:114mcurly${reset}" "${e}[4:2mdouble${reset}"
  printf ' %s  %s  %s  %s\r\n' "${e}[4:4mdotted${reset}" "${e}[9mstrike${reset}" \
    "${e}]8;;https://example.com${st}${e}[4mlink${e}]8;;${st}${reset}" "${dim}dim${reset}"
  printf ' %s  %s\r\n' "${e}[30;44m ~/dev ${e}[34;42m${pl}${e}[30m main ${e}[0;32m${pl}${reset}" \
    "▁▂▃▄▅▆▇█ ⣿ ✓ 🚀"
  finished 0
  prompt "~"
  ;;
2)
  # A build that reports its progress (OSC 9;4) to the tab bar.
  prompt "~/dev/meltty" "cargo build --release"
  printf '%s' "${e}]9;4;1;71${st}"
  for crate in "wgpu-hal v31.0.1" "swash v0.2.11" "meltty-vt v0.1.0" "meltty-term v0.1.0" "meltty-font v0.1.0"; do
    printf '%s\r\n' "   ${green}${bold}Compiling${reset} $crate"
  done
  printf '%s\r\n' "    ${cyan}${bold}Building${reset} [=====================>       ] 212/298"
  ;;
*)
  # The first tab: a failed run, shown as error progress on its tab.
  printf '%s' "${e}]2;cargo test${st}${e}]9;4;2;100${st}"
  printf '%s\r\n' "test result: ${red}FAILED${reset}"
  ;;
esac

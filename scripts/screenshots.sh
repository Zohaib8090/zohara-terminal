#!/usr/bin/env bash
# Open the desktop window on a virtual screen and take pictures of it.
#   scripts/screenshots.sh <path to ut-gui> <folder for the pictures>
# Each picture is also printed as base64 between BEGIN and END lines, so it
# can be read back out of a CI log.
set -u
gui=$(realpath "$1")
mkdir -p "$2"; out=$(realpath "$2")
mkdir -p "$out"
export LIBGL_ALWAYS_SOFTWARE=1 SHELL=/bin/bash
home=$(mktemp -d)
export HOME=$home XDG_CONFIG_HOME=$home/.config XDG_DATA_HOME=$home/.local/share XDG_STATE_HOME=$home/.local/state
mkdir -p "$home/project/src" "$XDG_CONFIG_HOME"
printf 'PS1="\\[\\e[1;34m\\]\\w\\[\\e[0m\\] \\$ "\n' > "$home/.bashrc"
cd "$home/project" || exit 1
failed=0

shot() {
  name=$1
  shift
  if timeout 60 xvfb-run -a -s "-screen 0 1280x800x24" "$gui" --screenshot "$out/$name.png" "$@" > "$out/$name.log" 2>&1 && [ -s "$out/$name.png" ]; then
    echo "BEGIN $name"
    base64 -w 4000 "$out/$name.png"
    echo "END $name"
  else
    echo "FAILED $name"
    tail -20 "$out/$name.log"
    failed=1
  fi
}

demo='ls -la /etc | head -12; printf "\e[31mred \e[32mgreen \e[33myellow \e[34mblue \e[35mmagenta \e[36mcyan\e[0m\n"'
shot window --exit-after-frames 60 --auto-type "$demo"
shot split --exit-after-frames 60 --auto-split horizontal --auto-type "$demo"
exit $failed

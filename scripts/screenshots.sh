#!/usr/bin/env bash
# Open the desktop window on a virtual screen and take pictures of it.
#   scripts/screenshots.sh <path to ut-gui> <folder for the pictures>
# Each picture is also printed as base64 between BEGIN and END lines, so it
# can be read back out of a CI log.
set -u
gui=$(realpath "$1")
mkdir -p "$2"; out=$(realpath "$2")
mkdir -p "$out"
export LIBGL_ALWAYS_SOFTWARE=1 SHELL=/bin/bash LC_ALL=C.UTF-8
home=$(mktemp -d)
export HOME=$home XDG_CONFIG_HOME=$home/.config XDG_DATA_HOME=$home/.local/share XDG_STATE_HOME=$home/.local/state
mkdir -p "$home/project/src" "$XDG_CONFIG_HOME"
printf 'PS1="\\[\\e[1;34m\\]\\w\\[\\e[0m\\] \\$ "\n' > "$home/.bashrc"
cd "$home/project" || exit 1
failed=0

mkdir -p "$home/Music" "$home/.ssh" "$XDG_CONFIG_HOME/zohara/terminal/workflows"
printf 'Host server\n    HostName 203.0.113.7\n    User zohaib\nHost build\n    HostName build.lan\n    ProxyJump server\n' > "$home/.ssh/config"
printf 'name: Release\nvariables: {VERSION: "1.2"}\nsteps:\n  - {name: test, command: cargo test}\n  - {name: tag, command: "git tag v{{VERSION}}"}\n' > "$XDG_CONFIG_HOME/zohara/terminal/workflows/Release.yaml"
git init -q -b main . 2>/dev/null
printf 'fn main() {\n    println!("salaam");\n}\n' > src/main.rs

# shot NAME STEP...: each step is one for `ut-gui --demo`.
shot() {
  name=$1
  shift
  steps=()
  for s in "$@"; do steps+=(--demo "$s"); done
  if timeout 60 xvfb-run -a -s "-screen 0 1280x800x24" "$gui" --picture "$out/$name.png" "${steps[@]}" > "$out/$name.log" 2>&1 && [ -s "$out/$name.png" ]; then
    echo "BEGIN $name"
    [ -n "${CI:-}" ] && base64 -w 4000 "$out/$name.png"
    echo "END $name"
  else
    echo "FAILED $name"
    tail -20 "$out/$name.log"
    failed=1
  fi
}

settings() {
  printf '[profiles.default]\n%b\n' "$1" > "$XDG_CONFIG_HOME/zohara/terminal/config.toml"
}

colours='printf "\e[31mred \e[32mgreen \e[33myellow \e[34mblue \e[35mmagenta \e[36mcyan\e[0m\n"'
shot window "type:ls -la" "type:$colours" "type:cat missing-file"
shot split "type:$colours" "do:split-right" "type:ls -la src" "do:split-down" "type:echo here"
shot confirm "type:ls" "type:rm -rf ~/project"
shot palette "type:ls" "palette:spl"
shot find "type:cat src/main.rs" "find:main"
shot history "type:ls -la" "type:git status" "type:false" "do:page-history"
shot workflows "do:page-workflows"
shot ssh "do:page-ssh"
shot system "do:page-system" "wait:120"
shot learn "do:page-learn"
shot welcome "welcome:" "wait:20"
shot sizes "do:split-right" "wait:10" "press:Ctrl+Plus" "press:Ctrl+Plus" "type:ls -la"
shot keys "do:page-keys" "wait:20"
settings 'theme = "zohara-light"'
shot settings "type:ls -la" "do:page-settings"
settings 'language = "ur"'
shot urdu "type:echo سلام دنیا abc" "do:page-learn"
settings 'theme = "clay"\nkey_bar = true'
shot touch "type:$colours" "type:printf '\\u256d\\u2500\\u252c\\u256e\\n\\u2502a\\u2502b\\n\\u2570\\u2500\\u2534\\u256f\\u2588\\u2584\\u2580\\n'"
exit $failed

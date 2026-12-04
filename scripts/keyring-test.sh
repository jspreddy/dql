#!/usr/bin/env bash
# Run the Linux keyring tests against a real gnome-keyring on a virtual display.
#
# Needs: dbus, gnome-keyring, gcr (its prompter), xvfb, xdotool.
# The keyring's password prompts are answered with xdotool, as a person would type them.
# Each case gets a fresh home, bus and keyring.
set -euo pipefail

here="$(cd "$(dirname "$0")/.." && pwd)"

if [[ -z "${KEYRING_TEST_CASE:-}" ]]; then
  for tool in dbus-run-session gnome-keyring-daemon Xvfb xdotool; do
    command -v "$tool" >/dev/null || { echo "keyring-test: $tool is not installed" >&2; exit 2; }
  done
  (cd "$here/rust-impl" && cargo test -p dql-cli --lib --no-run --quiet)
  # Prompts answered with "Automatically unlock" unticked: every unlock asks.
  KEYRING_TEST_CASE=untick dbus-run-session -- "$0" \
    the_collection_is_locked_after_each_use_and_takes_over_the_login_item
  # Left ticked, as gnome-keyring offers it: the next unlock asks nothing and is refused.
  KEYRING_TEST_CASE=keep dbus-run-session -- "$0" an_unlock_that_does_not_ask_is_refused
  exit 0
fi

password="keyring-test-password"
home="$(mktemp -d)"
export HOME="$home" XDG_DATA_HOME="$home/.local/share" DISPLAY=":97"
mkdir -p "$XDG_DATA_HOME/keyrings"
trap 'kill $(jobs -p) 2>/dev/null || true; rm -rf "$home"' EXIT

Xvfb "$DISPLAY" -screen 0 1024x768x24 >/dev/null 2>&1 &
sleep 1
# Services the bus starts, the keyring's prompter among them, need the display.
dbus-update-activation-environment DISPLAY HOME XDG_DATA_HOME
printf '%s' "$password" | gnome-keyring-daemon --unlock --components=secrets >/dev/null
sleep 1
gnome-keyring-daemon --start --components=secrets >/dev/null

# The first prompt creates the dqlrs keyring and asks for the password twice. Later ones
# unlock it: one password field, then the "Automatically unlock" checkbox, ticked by default.
(
  answered=0
  while sleep 0.5; do
    for window in $(xdotool search --name '^gcr-prompter$' 2>/dev/null); do
      xdotool windowactivate --sync "$window" 2>/dev/null || true
      xdotool type --delay 20 "$password"
      if [[ $answered -eq 0 ]]; then
        xdotool key Tab
        xdotool type --delay 20 "$password"
      elif [[ "$KEYRING_TEST_CASE" == untick ]]; then
        xdotool key Tab space
      fi
      xdotool key Return
      answered=$((answered + 1))
      echo "keyring-test ($KEYRING_TEST_CASE): answered keyring prompt $answered" >&2
      sleep 1.5
    done
  done
) &

cd "$here/rust-impl"
cargo test -p dql-cli --lib --quiet "locked_collection::tests::$1" -- --ignored --exact 2>&1 \
  | grep -Ev 'dbind-WARNING|fd limit'

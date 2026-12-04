#!/usr/bin/env bash
# Retake the README screenshots in docs/screenshots (macOS).
#   scripts/screenshots.sh
# Opens zipix on generated demo photos in each state (see screenshot_state in
# src/app.rs), captures only its window, then closes it. The screen must be
# unlocked; each window shows for a few seconds.
set -euo pipefail
cd "$(dirname "$0")/.."

work=target/screenshots
out=docs/screenshots
mkdir -p "$work" "$out"

# Small Swift helpers: is the screen locked, and the id of zipix's window.
cat > "$work/locked.swift" <<'SWIFT'
import CoreGraphics
let d = CGSessionCopyCurrentDictionary() as? [String: Any] ?? [:]
print((d["CGSSessionScreenIsLocked"] as? Bool ?? false) ? "yes" : "no")
SWIFT
cat > "$work/window.swift" <<'SWIFT'
import CoreGraphics
let pid = Int(CommandLine.arguments[1])!
let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] ?? []
for w in list where (w[kCGWindowOwnerPID as String] as? Int) == pid && (w[kCGWindowLayer as String] as? Int) == 0 {
    print(w[kCGWindowNumber as String]!)
    break
}
SWIFT

if [ "$(swift "$work/locked.swift")" = yes ]; then
  echo "The screen is locked: unlock it and run again." >&2
  exit 1
fi

# Demo photos, generated once.
photos=$work/photos
if [ ! -f "$photos/tall-peak.jpg" ]; then
  cargo run --release --example demo_photos -- "$photos"
fi

cargo build --features screenshots
bin=target/debug/zipix

pause() { perl -e "select(undef, undef, undef, $1)"; }

shoot() {
  local state=$1
  rm -rf "$photos/resized" # the export state writes here
  ZIPIX_SCREENSHOT=$state "$bin" "$photos" >/dev/null 2>&1 &
  local pid=$! id=""
  for _ in $(seq 1 30); do
    pause 0.5
    id=$(swift "$work/window.swift" "$pid" 2>/dev/null || true)
    [ -n "$id" ] && break
  done
  if [ -z "$id" ]; then
    kill "$pid" 2>/dev/null || true
    echo "No zipix window for '$state'." >&2
    exit 1
  fi
  pause 6 # thumbnails, preview and export
  screencapture -x -o -l"$id" "$work/$state.png"
  kill "$pid" 2>/dev/null || true
  wait "$pid" 2>/dev/null || true
  sips -Z 1600 "$work/$state.png" --out "$out/$state.png" >/dev/null
  echo "wrote $out/$state.png"
}

for state in main crop export; do
  shoot "$state"
done
rm -rf "$photos/resized"

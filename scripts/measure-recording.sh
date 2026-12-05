#!/usr/bin/env bash
# Samples CPU and memory of Meetings Tracker and its helpers while a recording runs, then prints the average and
# peak per process. Run on the Mac during a call (or a test recording):
#
#   scripts/measure-recording.sh            # 120 s, one sample every 2 s
#   scripts/measure-recording.sh 600 5      # 10 minutes, one sample every 5 s
#
# %CPU is per core (100 = one core busy). Needs no permissions; reads `ps` only. Teams is listed too, because
# reading its accessibility tree makes Teams itself work.
set -euo pipefail

DURATION="${1:-120}"
EVERY="${2:-2}"
PATTERN='Meetings Tracker|macos-audio-tap|macos-mic-listener|macos-screen-keyframes|macos-meeting-observer|sherpa-onnx|MSTeams|Microsoft Teams'
SAMPLES=$(( DURATION / EVERY ))
[ "$SAMPLES" -ge 1 ] || { echo "duration must be at least the interval" >&2; exit 2; }
TMP="$(mktemp -t mt-measure.XXXXXX)"
trap 'rm -f "$TMP"' EXIT

echo "sampling $SAMPLES times, every ${EVERY}s (${DURATION}s)..." >&2
i=0
while [ "$i" -lt "$SAMPLES" ]; do
  # comm is the full executable path on macOS; keep the last path component as the name.
  ps -A -o pcpu=,rss=,comm= | grep -E "$PATTERN" | grep -v grep \
    | awk '{ cpu=$1; rss=$2; $1=""; $2=""; sub(/^ +/, ""); n=split($0, parts, "/"); print parts[n] "\t" cpu "\t" rss }' >> "$TMP" || true
  i=$(( i + 1 ))
  sleep "$EVERY"
done

if [ ! -s "$TMP" ]; then
  echo "no matching process was running" >&2
  exit 1
fi

# Several processes can share a name (Teams helpers, two sherpa servers): each sample sums them.
printf '%-28s %10s %12s\n' "process" "avg %CPU" "avg RSS MB"
awk -F '\t' -v samples="$SAMPLES" '
  { cpu[$1] += $2; rss[$1] += $3; seen[$1] = 1 }
  END {
    for (name in seen) {
      printf "%-28s %10.1f %12.0f\n", name, cpu[name] / samples, rss[name] / samples / 1024
    }
  }' "$TMP" | sort
awk -F '\t' -v samples="$SAMPLES" '{ total += $2 } END { printf "%-28s %10.1f\n", "total", total / samples }' "$TMP"

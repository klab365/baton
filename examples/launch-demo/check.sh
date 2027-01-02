#!/bin/sh
# Run every case, then exit 1 if any of them failed.
cd "$(dirname "$0")" || exit 1
failed=0

expect() {
  actual=$(sh ./slugify.sh "$1")
  if [ "$actual" = "$2" ]; then
    echo "ok: '$1' -> '$2'"
  else
    echo "FAILED: '$1' -> expected '$2', got '$actual'"
    failed=1
  fi
}

expect 'Release Notes' 'release-notes'
expect 'Hello,  World!' 'hello-world'
expect '  Ready to ship?  ' 'ready-to-ship'

exit "$failed"

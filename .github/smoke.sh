#!/bin/bash
# The built app must start, stay up and draw its window.
"${FREEFALL_APP:-./target/release/freefall}" > shots/app.log 2>&1 & p=$!
sleep 20
case "$RUNNER_OS" in
  Linux) import -window root shots/app.png ;;
  macOS) screencapture -x shots/app.png ;;
  Windows) powershell -NoProfile -File .github/shot.ps1 shots/app.png ;;
esac
cat shots/app.log
kill -0 $p || { echo "exited early"; exit 1; }
kill $p

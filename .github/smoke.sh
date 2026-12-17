#!/bin/bash
# The built app must start, stay up and draw its window.
"${FREEFALL_APP:-./target/release/freefall}" > shots/app.log 2>&1 & p=$!
sleep 20
# Windows can be slow to start WebView2 the first time, so wait for the window itself.
if [ "$RUNNER_OS" = Windows ]; then
  powershell -NoProfile -Command '$t=20; while (-not (Get-Process freefall -ea 0 | ? MainWindowTitle -like "Freefall*")) { if ($t -ge 180) { Write-Host "no window after $t s"; Get-Process | ? Name -match "webview|freefall" | ft Name,Id,MainWindowTitle; exit 1 }; sleep 2; $t+=2 }; Write-Host "window open by $t s"; sleep 4' || bad=1
fi
case "$RUNNER_OS" in
  Linux) import -window root shots/app.png ;;
  macOS) screencapture -x shots/app.png ;;
  Windows) powershell -NoProfile -File .github/shot.ps1 shots/app.png ;;
esac
cat shots/app.log
kill -0 $p || { echo "exited early"; exit 1; }
kill $p
exit ${bad:-0}

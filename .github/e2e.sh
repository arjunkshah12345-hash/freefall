#!/bin/bash
# Real agent, real accessibility tree and input, scripted model: fill in a dialog and press OK.
set -uo pipefail
cd "$(dirname "$0")/.."
mkdir -p shots; : > shots/answer.txt
shot() {
  case "$RUNNER_OS" in
    Linux) import -window root "shots/$1.png" ;;
    macOS) screencapture -x "shots/$1.png" ;;
    Windows) powershell -NoProfile -File .github/shot.ps1 "shots/$1.png" ;;
  esac
}
python=python3; [ "$RUNNER_OS" = Windows ] && python=python
url=http://127.0.0.1:8099/v1; name=mock; task='Fill in the form'
if [ -n "${MODEL:-}" ]; then
  url=http://127.0.0.1:11434/v1; name=$MODEL; task='Type "hello from Freefall" as my name in this form, then press OK.'
  sleep 1 & model=$!
else
  $python .github/mock_model.py > shots/model.txt 2>&1 & model=$!
fi
case "$RUNNER_OS" in
  Linux)
    openbox & sleep 1
    gsettings set org.gnome.desktop.interface toolkit-accessibility true
    /usr/libexec/at-spi-bus-launcher --launch-immediately & sleep 1
    # Opened first, so picking the wrong app fails the test.
    zenity --info --title=Decoy --text="Not this one" & sleep 2
    zenity --entry --title=Form --text="Your name" > shots/answer.txt & form=$! ;;
  macOS)
    osascript -e 'tell me to activate' -e 'text returned of (display dialog "Your name" with title "Form" default answer "")' > shots/answer.txt & form=$! ;;
  Windows)
    powershell -NoProfile -Command 'Add-Type -AssemblyName Microsoft.VisualBasic; [Microsoft.VisualBasic.Interaction]::InputBox("Your name","Form")' > shots/answer.txt & form=$! ;;
esac
sleep 6
shot e2e-before
./target/debug/examples/inspect | tee shots/inspect.txt
# The model clicks the field by position, so reported positions must match the pixels.
./target/debug/examples/e2e "$url" "$name" "$task" 2>&1 | tee shots/e2e.txt; result=$?
for _ in $(seq 20); do kill -0 $form 2>/dev/null || break; sleep 0.5; done
shot e2e-after
cat shots/model.txt 2>/dev/null; kill $model $form 2>/dev/null
echo "dialog returned: $(cat shots/answer.txt)"
[ $result = 0 ] && grep -q "hello from Freefall" shots/answer.txt

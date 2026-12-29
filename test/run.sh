#!/bin/sh
# Builds the synthetic game and runs the mod in it: run.sh <ChamberCheckOnDemand.dll> [build number]
# Another build number than 1794606036 checks that the mod does nothing in other versions.
set -e
here=$(cd "$(dirname "$0")" && pwd)
out=$(mktemp -d)
x86_64-w64-mingw32-gcc -O1 -Wall -shared -o "$out/ViceHook.dll" "$here/hook.c"
x86_64-w64-mingw32-gcc -O1 -Wall -o "$out/mock.exe" "$here/mock.c"
cp "$1" "$out/ChamberCheckOnDemand.asi"
[ -n "$2" ] || printf '[ChamberCheckOnDemand]\r\nPadButton = LB+Down\r\n' > "$out/ChamberCheckOnDemand.ini"
cd "$out"
${WINE:-wine} mock.exe ChamberCheckOnDemand.asi $2 || echo "exit code $?"
echo "---- ChamberCheckOnDemand.log"
cut -c12- ChamberCheckOnDemand.log
ls -l "$out" | tail -n +2

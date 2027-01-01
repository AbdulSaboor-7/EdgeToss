#!/bin/bash
# Runs examples/drive.rs on an invisible desktop: drive.sh FOLDER EDGETOSS_EXE TOSS_0.1.0_EXE
set -e
cd "$(dirname "$0")/.."
mkdir -p "$1"
export DRIVE_DIR="$(cygpath -wa "$1")" EDGETOSS_EXE="$(cygpath -wa "$2")" TOSS_EXE="$(cygpath -wa "$3")"
timeout 240 powershell -NoProfile -ExecutionPolicy Bypass -File tests/hidden.ps1 "$(cygpath -wa target/dev/debug/examples/drive.exe)" >/dev/null
cat "$1/drive.log"
find "$1" -name crash.txt -exec cat {} \;

#!/bin/bash
# Готує dist/test/ — усе для перевірки на справжній Windows (.github/workflows/windows.yml). Після tools/package.sh:
#   app/      exe з пакета (той самий, що піде в реліз), словники й e2e_windows.exe
#   update/   збірка з --features update-test (оновлюється з локального сервера) і словники
#   release/  файли релізу — для tools/test-sign-release.ps1
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER="${CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER:-x86_64-w64-mingw32-gcc}"
BIN=target/x86_64-pc-windows-gnu/release
OUT=dist/test

rm -rf $OUT && mkdir -p $OUT/app $OUT/update
cp -r dist/release $OUT/release
cp dist/release/layout-switcher.exe $OUT/app/
cargo build --locked --release --target x86_64-pc-windows-gnu --example e2e_windows
cp $BIN/examples/e2e_windows.exe $OUT/app/
cargo build --locked --release --target x86_64-pc-windows-gnu --bin layout-switcher --features update-test
cp $BIN/layout-switcher.exe $OUT/update/
cp -r dict $OUT/app/ && cp -r dict $OUT/update/

#!/bin/sh
# Builds the guest programs (crates/guest-*) for the machine the sandbox
# emulates, RISC-V 64 with musl, as static programs, into worker/guest/.
# They are not in the image: whoever needs one writes it into a sandbox
# (specification §5.15 to §5.21). Needs the target once:
#   rustup target add riscv64gc-unknown-linux-musl
# and LLD (`ld.lld`) as the linker (.cargo/config.toml).
set -eu
cd "$(dirname "$0")/.."
TARGET=riscv64gc-unknown-linux-musl
cargo build --locked --release --target "$TARGET" -p guest-office
mkdir -p worker/guest
for program in xlsx2csv csv2xlsx xlsxedit xlsxcalc docx2txt docxfill docxedit pptx2txt md2docx md2pptx; do
  cp "target/$TARGET/release/$program" "worker/guest/$program"
done
ls -l worker/guest/

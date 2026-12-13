#!/bin/sh
# Builds the Linux (Ubuntu) package: target/linux/lan-remote-linux.tar.gz,
# with the app, its icon, an installer and the first-run guide.
# Run from the repository root:   sh linux/make-package.sh
# Needs Rust (rustup.rs) and a C compiler (build-essential). No admin.
set -eu
cargo build --release -p lanr-client
out=target/linux/lan-remote-linux
rm -rf "$out" target/linux/lan-remote-linux.tar.gz
mkdir -p "$out"
cp target/release/lan-remote "$out/"
cp assets/lan-remote.png "$out/"
cp linux/install.sh linux/FIRST-RUN.txt "$out/"
chmod +x "$out/lan-remote" "$out/install.sh"
tar -C target/linux -czf target/linux/lan-remote-linux.tar.gz lan-remote-linux
ls -l target/linux/lan-remote-linux.tar.gz

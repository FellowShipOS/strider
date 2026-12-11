#!/bin/bash
# strider-nfs-helper for real: NFS 3 and 4 mounts, what it refuses, and
# attempts to misuse it (tests/nfs-vm/init), in a throwaway Debian VM with its
# own NFS server and no network. Nothing on this computer is mounted.
# Needs docker (to make the VM's files), KVM and cpio.
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd); ROOT=$HERE/../..
WORK=$(mktemp -d); trap 'rm -rf "${WORK:?}"' EXIT
(cd "$ROOT" && cargo build --locked --release -p strider-nfs)
docker build -q -t strider-nfs-vmtest "$HERE" >/dev/null
c=$(docker create strider-nfs-vmtest true)
mkdir "$WORK/root"
docker cp "$c:/boot" "$WORK/boot"
docker export "$c" | tar -x -C "$WORK/root" --exclude='dev/*' --exclude='boot/*'
docker rm "$c" >/dev/null
install -m755 "$HERE/init" "$WORK/root/init"
install -m755 "${CARGO_TARGET_DIR:-$ROOT/target}/release/strider-nfs-helper" "$WORK/root/usr/libexec/"
cp "$ROOT/crates/strider-nfs/data/org.fellowship.strider.policy" "$WORK/root/p.policy"
(cd "$WORK/root" && find . | cpio -o -H newc -R 0:0 2>/dev/null >"$WORK/initrd")
timeout 400 qemu-system-x86_64 -enable-kvm -cpu host -smp 2 -m 8G -kernel "$WORK"/boot/vmlinuz-* -initrd "$WORK/initrd" \
    -append "console=ttyS0 quiet rdinit=/init panic=-1" -nographic -no-reboot -nic none 2>&1 | tr -d '\r' >"$WORK/log"
grep -aE '^(ok|FAIL|DONE|---)' "$WORK/log"
grep -aqE '^DONE [0-9]+ run, 0 ' "$WORK/log"

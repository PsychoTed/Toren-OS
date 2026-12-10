#!/usr/bin/env bash
# Compile-time checks: code that must be impossible to write must not
# compile. Run by `make test`.
#
# Each case adds a small module to a copy of the kernel, runs `cargo check`
# and requires it to fail with exactly the expected error code, in that very
# module. A case that compiles, or fails for any other reason, fails.
#
# Cases: a JitBlock cannot be forged, have its fields read, be copied or be
# sent to another thread (DOS-016), nor be shared between threads or written
# through a shared reference or while another reference is alive (DOS-026).
# The context switch's interrupt state cannot be read, restored or reset
# without `unsafe`, cannot be created or copied, and the old safe path is
# gone (DOS-019). No arbitrary range can be added as free memory, and
# reclaiming bootloader memory requires `unsafe` (DOS-022).

set -u
cd "$(dirname "$0")/.."

WORK=build/compile-fail
rm -rf "$WORK" && mkdir -p "$WORK"
cp -r kernel "$WORK/kernel"
rm -rf "$WORK/kernel/target"
cp rust-toolchain.toml "$WORK/"
# Own target directory reused between runs (dependencies are built once).
export CARGO_TARGET_DIR="$PWD/build/compile-fail-target"

# name | expected error code (- = must compile) | Rust code in a function
# The first case is a control: allowed use must compile, otherwise the
# other cases prove nothing.
CASES='
jit_allowed|-|let mut b = crate::mm::jit::alloc(1).unwrap(); let _ = (b.len(), b.rw_addr(), b.rx_ptr()); let _ = b.write(0, &[0xC3]); crate::mm::jit::free(b);
jit_forge|E0451|let _b = crate::mm::jit::JitBlock { rw: 0, rx: 0, len: 4096, _not_send: core::marker::PhantomData };
jit_read_field|E0616|let b = crate::mm::jit::alloc(1).unwrap(); let _p = b.rw;
jit_set_len|E0616|let mut b = crate::mm::jit::alloc(1).unwrap(); b.len = 1 << 30;
jit_clone|E0599|let b = crate::mm::jit::alloc(1).unwrap(); let _c = b.clone();
jit_send|E0277|fn send<T: Send>(_: T) {} send(crate::mm::jit::alloc(1).unwrap());
jit_sync|E0277|fn sync<T: Sync>(_: &T) {} sync(&crate::mm::jit::alloc(1).unwrap());
jit_write_shared|E0596|let b = crate::mm::jit::alloc(1).unwrap(); let r = &b; let _ = r.write(0, &[0xC3]);
jit_write_aliased|E0502|let mut b = crate::mm::jit::alloc(1).unwrap(); let r = &b; let _ = b.write(0, &[0xC3]); let _ = r.len();
irq_restore_safe|E0133|let s = unsafe { crate::sync::save_for_switch() }; crate::sync::restore_after_switch(s);
irq_reset_safe|E0133|crate::sync::reset_for_new_thread();
irq_save_safe|E0133|let _s = crate::sync::save_for_switch();
irq_fresh|E0599|let _s = crate::sync::IrqSaved::FRESH;
irq_forge|E0451|let _s = crate::sync::IrqSaved { depth: 0, was_on: false };
irq_copy|E0382|let s = unsafe { crate::sync::save_for_switch() }; unsafe { crate::sync::restore_after_switch(s); crate::sync::restore_after_switch(s); }
irq_old_api|E0425|crate::sync::restore(todo!());
frame_add_free|E0425|crate::mm::frame::add_free(0, 1 << 20);
frame_reclaim_safe|E0133|crate::mm::frame::reclaim_bootloader();
mm_reclaim_safe|E0133|crate::mm::reclaim_bootloader(true);
'

fail=0
echo "Compile-time checks:"
while IFS='|' read -r name code body; do
    [ -n "$name" ] || continue
    src="$WORK/kernel/src"
    cp kernel/src/main.rs "$src/main.rs"
    printf '\nmod compile_fail_probe;\n' >> "$src/main.rs"
    printf '#[allow(dead_code, unused)]\npub fn probe() {\n    %s\n}\n' "$body" > "$src/compile_fail_probe.rs"
    out=$(cd "$WORK/kernel" && cargo check --release --target x86_64-unknown-none --message-format short 2>&1)
    rc=$?
    if [ "$code" = - ]; then
        if [ $rc -eq 0 ]; then
            printf '  %-20s OK (compiles)\n' "$name"
        else
            printf '  %-20s FAIL (must compile)\n' "$name"
            echo "$out" | grep -E '^error|error\[' | head -5 | sed 's/^/      /'
            fail=1
        fi
    elif [ $rc -ne 0 ] && echo "$out" | grep -q "compile_fail_probe.rs.*error\[$code\]"; then
        printf '  %-20s OK (%s)\n' "$name" "$code"
    else
        printf '  %-20s FAIL (expected %s)\n' "$name" "$code"
        echo "$out" | grep -E 'error|warning: unused' | head -5 | sed 's/^/      /'
        fail=1
    fi
done <<< "$CASES"
exit $fail

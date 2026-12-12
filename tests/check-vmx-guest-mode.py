#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0

"""Run the VMX mode selector on the host with mocked MSR and VMCS reads."""

from pathlib import Path
import re
import subprocess
import sys
import tempfile

repository = Path(__file__).resolve().parents[1]
path = repository / "kernel/third_party/x86_vcpu/src/vmx/vcpu.rs"
source = path.read_text()
# Compile the production method body so the fixture tests which register
# it reads as well as how it classifies the field values.
mode = re.search(r'#\[derive\(PartialEq, Eq, Debug\)\]\npub enum VmCpuMode \{.*?^\}', source, re.M | re.S)[0]
function = re.search(r'    pub fn get_cpu_mode\(&self\) -> VmCpuMode \{.*?^    \}', source, re.M | re.S)[0]
mock = """
use std::cell::Cell;
const MSR_IA32_EFER_LMA_BIT: u64 = 1 << 10;
const CR0_PE: usize = 1;
thread_local! {
    static REGISTERS: Cell<(u64, u64, u32, usize)> = const { Cell::new((0, 0, 0, 0)) };
}
struct Msr;
impl Msr {
    const IA32_EFER: Self = Self;
    fn read(self) -> u64 { REGISTERS.get().0 }
}
struct VmcsGuest64;
impl VmcsGuest64 {
    const IA32_EFER: Self = Self;
    fn read(self) -> Option<u64> { Some(REGISTERS.get().1) }
}
struct VmcsGuest32;
impl VmcsGuest32 {
    const CS_ACCESS_RIGHTS: Self = Self;
    fn read(self) -> Option<u32> { Some(REGISTERS.get().2) }
}
struct VmcsGuestNW;
impl VmcsGuestNW {
    const CR0: Self = Self;
    fn read(self) -> Option<usize> { Some(REGISTERS.get().3) }
}
struct Vcpu;
"""
tests = """
#[test]
fn guest_mode_uses_guest_registers() {
    use VmCpuMode::*;
    let host = MSR_IA32_EFER_LMA_BIT;
    let guest_long = MSR_IA32_EFER_LMA_BIT;
    let actual = [
        (0, 0, 0), (0, 0, 1),
        (guest_long, 0, 1), (guest_long, 0x2000, 1),
    ].map(|(guest, cs, cr0)| {
        REGISTERS.set((host, guest, cs, cr0));
        Vcpu.get_cpu_mode()
    });
    assert_eq!(actual, [Real, Protected, Compatibility, Mode64]);
}
"""
with tempfile.TemporaryDirectory(prefix="toren-vmx-mode-") as tmp:
    root = Path(tmp)
    (root / "mode.rs").write_text(mock + mode + "\nimpl Vcpu {\n" + function + "\n}\n" + tests)
    subprocess.run(["rustc", "--edition=2024", "-A", "dead_code", "--test",
                    root / "mode.rs", "-o", root / "mode"], check=True)
    sys.exit(subprocess.run([root / "mode"]).returncode)

# corot ABI evidence

`kernel-crcs.json` records CRCs from the active boot_a kernel export tables, plus the SHA-256/build-id of 219 project vendor modules whose build-id notes matched `/sys/module/<name>/notes/.note.gnu.build-id` at extraction. 9,857 vendor CRC entries matched the kernel tables. No header Module.symvers CRC is used.

Device: Redmi/corot/corot:16/BP2A.250605.031.A3/OS3.0.305.0.WMLCNXM:user/release-keys.
Running release: 5.15.180-android13-8-00021-g46a5565a0982-ab13743836.
Accepted vendor vermagic: 5.15.180-android13-8-g95d07c485b77 SMP preempt mod_unload modversions aarch64.
These differ intentionally; do not substitute uname for vendor vermagic.

Extraction method: read Android boot v4 header, kernel_size at offset 8, kernel at 4096; decompress legacy LZ4. Use vmlinux-to-elf to recover kallsyms. For each normal/GPL export table, its 12-byte PREL32 entries index the corresponding 4-byte CRC table. Verify the relative name pointer and compare CRCs against loaded vendor KO __versions before accepting. Kernel file offsets for imported symbols and decompressed kernel SHA-256 are retained in JSON. Temporary raw kernel and extraction virtualenv are not distributed.

New locks were independently cross-checked in loaded 8250_mtk, adsp, aee_aed and other vendor modules:
_raw_spin_lock_irqsave = 34db050b; _raw_spin_unlock_irqrestore = d35cce70.
The three symbols absent from project vendor import tables were read directly from current boot:
register_kretprobe = 79345cb9; unregister_kprobe = eb78b1ed; unregister_kretprobe = ce598ef2.

Rebuild: `sh scripts/build.sh`. Requires prepared /root/eta-build/linux-5.15.180 tree (override K), LLVM tools, make, Python 3, and the original kos directory. No pip packages or modcc.txt/chgctl.mod.c input is required. The script regenerates metadata from actual LTO imports and current kbuild compiler command. Unknown imports or changed ABI evidence fail closed. Existing live vendor build-id notes are also checked; offline builds rely on the recorded manifest. This is a fixed-device ABI baseline, not an OTA-portable build.

Static verification is not runtime testing. No module was loaded as part of this work.

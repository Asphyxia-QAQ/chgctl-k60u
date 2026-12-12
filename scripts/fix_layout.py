#!/usr/bin/env python3
"""
fix_layout.py - make a kbuild-built .ko carry a `struct module` of the size and
member offsets used by the *running* Android/vendor kernel instead of the ones
produced by stock 5.15.180 headers.

Why this is needed
------------------
The vendor kernel is an ACK (android13-5.15) kernel; its `struct module` has
vendor-only members (`scmversion`, 4 x `android_kabi_reserved`, a bigger
`module_kobject`/`mutex`), so sizeof(struct module) is 0x3c0 and
offsetof(init)=0x178, offsetof(exit)=0x378.  Upstream 5.15.180 headers produce
0x380 / 0x138 / 0x328.  The kernel locates every member by ITS OWN offsets, so
the module's `.gnu.linkonce.this_module` payload must have the right size and
the `init`/`exit` pointers must sit at the vendor offsets.

All other members are written by the kernel after load, therefore their
initial value is irrelevant: the payload can simply be zero-filled padding.

What this script does
---------------------
1. appends a fresh 0x3c0-byte, 64-byte aligned payload at EOF;
2. points the `.gnu.linkonce.this_module` section header at it (sh_size=0x3c0,
   sh_addralign=64) and writes the module name at offset 0x18;
3. rewrites `.rela.gnu.linkonce.this_module` entries so init_module ->
   offset 0x178 and cleanup_module -> offset 0x378 (vendor layout);
4. updates __this_module's st_size.

Usage: fix_layout.py foo.ko [foo2.ko ...]   (modified in place)
"""
import struct
import sys
import os

SEC_THIS_MODULE = b'.gnu.linkonce.this_module'
SEC_RELA_THIS_MODULE = b'.rela.gnu.linkonce.this_module'

STRUCT_MODULE_SIZE = 0x3C0     # sizeof(struct module) on the running kernel
OFF_INIT = 0x178               # offsetof(struct module, init)
OFF_EXIT = 0x378               # offsetof(struct module, exit)
OFF_NAME = 0x18                # offsetof(struct module, name)
NAME_LEN = 56                  # MODULE_NAME_LEN
R_AARCH64_ABS64 = 257


def align(v, a):
    return (v + a - 1) & ~(a - 1)


class Elf:
    def __init__(self, path):
        self.path = path
        self.data = bytearray(open(path, 'rb').read())
        assert self.data[:4] == b'\x7fELF' and self.data[4] == 2, "not ELF64"
        (self.shoff,) = struct.unpack_from('<Q', self.data, 0x28)
        self.shentsize, self.shnum, self.shstrndx = struct.unpack_from('<HHH', self.data, 0x3a)

    def sec(self, i):
        o = self.shoff + i * self.shentsize
        f = struct.unpack_from('<IIQQQQIIQQ', self.data, o)
        return dict(idx=i, nameoff=f[0], type=f[1], flags=f[2], addr=f[3], off=f[4],
                    size=f[5], link=f[6], info=f[7], align=f[8], entsize=f[9], hdr_off=o)

    def sections(self):
        return [self.sec(i) for i in range(self.shnum)]

    def shstrtab(self):
        s = self.sec(self.shstrndx)
        return bytes(self.data[s['off']:s['off'] + s['size']])

    def set_sec(self, s, off=None, size=None, align=None):
        f = list(struct.unpack_from('<IIQQQQIIQQ', self.data, s['hdr_off']))
        if off is not None:
            f[4] = off
        if size is not None:
            f[5] = size
        if align is not None:
            f[8] = align
        struct.pack_into('<IIQQQQIIQQ', self.data, s['hdr_off'], *f)


def find_sec(shstr, secs, name):
    for s in secs:
        n = shstr[s['nameoff']:shstr.find(b'\0', s['nameoff'])]
        if n == name:
            return s
    return None


def symtab_of(elf, secs, link_idx):
    return secs[link_idx]


def sym_name(elf, secs, symtab, i):
    stro = secs[symtab['link']]
    strtab = bytes(elf.data[stro['off']:stro['off'] + stro['size']])
    o = symtab['off'] + i * 24
    st_name = struct.unpack_from('<I', elf.data, o)[0]
    return strtab[st_name:strtab.find(b'\0', st_name)].decode()


def fix(path):
    e = Elf(path)
    shstr = e.shstrtab()
    secs = e.sections()
    tm = find_sec(shstr, secs, SEC_THIS_MODULE)
    rela = find_sec(shstr, secs, SEC_RELA_THIS_MODULE)
    if tm is None:
        raise SystemExit("%s: no %s" % (path, SEC_THIS_MODULE))
    print("%s: this_module size=0x%x off=0x%x align=%d" % (path, tm['size'], tm['off'], tm['align']))
    old_size = tm['size']

    # module name from .modinfo (name=...) - the loader uses that, but fill the
    # field anyway so the blob is self consistent.
    mi = find_sec(shstr, secs, b'.modinfo')
    name = b''
    if mi:
        blob = bytes(e.data[mi['off']:mi['off'] + mi['size']])
        for item in blob.split(b'\0'):
            if item.startswith(b'name='):
                name = item[5:]
    if not name:
        name = os.path.basename(path)[:-3].encode()
    print("  module name: %r" % name)

    # 1. build payload
    payload = bytearray(STRUCT_MODULE_SIZE)
    payload[OFF_NAME:OFF_NAME + min(len(name), NAME_LEN - 1)] = name[:NAME_LEN - 1]

    # 2. append at 64-byte aligned EOF
    new_off = align(len(e.data), 64)
    e.data.extend(b'\0' * (new_off - len(e.data)))
    e.data.extend(payload)
    e.set_sec(tm, off=new_off, size=STRUCT_MODULE_SIZE, align=64)
    print("  new payload at file offset 0x%x, size 0x%x" % (new_off, STRUCT_MODULE_SIZE))

    # 3. rewrite relocations
    if rela is not None:
        symtab = secs[rela['link']]
        for i in range(rela['size'] // 24):
            o = rela['off'] + i * 24
            r_off, r_info, r_add = struct.unpack_from('<QQq', e.data, o)
            sym = r_info >> 32
            sn = sym_name(e, secs, symtab, sym)
            if sn == 'init_module':
                new = OFF_INIT
            elif sn == 'cleanup_module':
                new = OFF_EXIT
            else:
                print("  WARNING: unexpected reloc for symbol %r at 0x%x (left untouched)" % (sn, r_off))
                continue
            struct.pack_into('<Q', e.data, o, new)
            print("  reloc %-16s 0x%x -> 0x%x" % (sn, r_off, new))
    else:
        print("  (no %s)" % SEC_RELA_THIS_MODULE.decode())

    # 4. __this_module symbol size
    for s in secs:
        if s['type'] == 2:  # SYMTAB
            for i in range(s['size'] // 24):
                o = s['off'] + i * 24
                st_name, st_info, st_other, st_shndx, st_value, st_size = struct.unpack_from('<IBBHQQ', e.data, o)
                if sym_name(e, secs, s, i) == '__this_module':
                    struct.pack_into('<Q', e.data, o + 16, STRUCT_MODULE_SIZE)
                    print("  __this_module st_size 0x%x -> 0x%x" % (st_size, STRUCT_MODULE_SIZE))

    open(path, 'wb').write(bytes(e.data))
    print("  wrote %s (%d bytes, was %d)" % (path, len(e.data), new_off))


if __name__ == '__main__':
    if len(sys.argv) < 2:
        raise SystemExit(__doc__)
    for p in sys.argv[1:]:
        fix(p)

#!/bin/sh
# build chgctl.ko for the corot vendor kernel (LTO+CFI, vendor struct layout)
set -eu

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
K=${K:-/root/eta-build/linux-5.15.180}
SRC=${SRC:-$SCRIPT_DIR/../src}
SRC=$(CDPATH= cd -- "$SRC" && pwd)
OUT=${OUT:-$SRC/chgctl.ko}
CC=${CC:-clang}
LD=${LD:-ld.lld}
FIXLAYOUT=${FIXLAYOUT:-$SCRIPT_DIR/fix_layout.py}
MAKE_ARGS="LLVM=1 M=$SRC CONFIG_LTO=y CONFIG_LTO_CLANG=y CONFIG_LTO_CLANG_FULL=y CONFIG_CFI_CLANG=y"

echo "== 1. regenerate scripts/module.lds (CFI+LTO variant) =="
cd "$K"
$CC -E -P -C -Uarm64 -nostdinc -isystem /usr/lib/llvm-19/lib/clang/19/include \
  -I./arch/arm64/include -I./arch/arm64/include/generated -I./include \
  -I./arch/arm64/include/uapi -I./arch/arm64/include/generated/uapi \
  -I./include/uapi -I./include/generated/uapi \
  -include ./include/linux/compiler-version.h -include ./include/linux/kconfig.h \
  -include ./include/linux/compiler_types.h \
  -D__KERNEL__ -D__ASSEMBLY__ -DLINKER_SCRIPT -DCONFIG_CFI_CLANG -DCONFIG_LTO_CLANG \
  -o scripts/module.lds scripts/module.lds.S

echo "== 2. compile chgctl.c (clang + LTO + CFI) and lower to native =="
rm -f "$SRC/chgctl.o" "$SRC/chgctl.lto.o" "$SRC/.chgctl.o.cmd" "$SRC/.chgctl.lto.o.cmd"
nice -n 19 make -s $MAKE_ARGS chgctl.lto.o

echo "== 3. compile chgctl.mod.c (no CFI/LTO) =="
CC="$CC" python3 "$SCRIPT_DIR/module_abi.py" generate "$SRC"

echo "== 4. link chgctl.ko =="
$LD -EL -maarch64elf -z norelro -z noexecstack -r -T scripts/module.lds \
    -o "$OUT" "$SRC/chgctl.lto.o" "$SRC/chgctl.mod.o"

echo "== 5. rewrite .gnu.linkonce.this_module to vendor struct module layout =="
python3 "$FIXLAYOUT" "$OUT"

echo "== 6. static verification =="
python3 "$SCRIPT_DIR/module_abi.py" verify "$SRC" "$OUT"
fail=0
chk() { if [ "$2" = "$3" ]; then echo "   OK   $1: $2"; else echo "   FAIL $1: got '$2' want '$3'"; fail=1; fi; }

SYMS=$(llvm-nm --defined-only "$OUT")
for s in __cfi_check __cfi_check_fail __cfi_jt_init_module __cfi_jt_cleanup_module init_module cleanup_module; do
	if printf '%s\n' "$SYMS" | grep -q " $s\$"; then echo "   OK   symbol $s present"; else echo "   FAIL symbol $s missing"; fail=1; fi
done
UND=$(llvm-nm -u "$OUT")
echo "   ---- undefined symbols (imports):"
printf '%s\n' "$UND" | sed 's/^ *U /   U /'

VM=$(llvm-readelf -p .modinfo "$OUT" | grep -o 'vermagic=.*' | sed 's/vermagic=//')
chk vermagic "$VM" "5.15.180-android13-8-g95d07c485b77 SMP preempt mod_unload modversions aarch64"

MODLAYOUT=$(python3 - "$OUT" <<'EOF'
import struct,sys
d=open(sys.argv[1],'rb').read()
shoff,=struct.unpack_from('<Q',d,0x28); shent,shnum,shstrndx=struct.unpack_from('<HHH',d,0x3a)
secs=[dict(zip(('nameoff','type','flags','addr','off','size','link','info','align','entsize'),
               struct.unpack_from('<IIQQQQIIQQ',d,shoff+i*shent))) for i in range(shnum)]
st=d[secs[shstrndx]['off']:secs[shstrndx]['off']+secs[shstrndx]['size']]
def nm(i): o=secs[i]['nameoff']; return st[o:st.find(b'\0',o)].decode()
by={nm(i):s for i,s in enumerate(secs)}
tm=by['.gnu.linkonce.this_module']; r=by['.rela.gnu.linkonce.this_module']
sym=secs[r['link']]; s2=d[secs[sym['link']]['off']:secs[sym['link']]['off']+secs[sym['link']]['size']]
offs={}
for k in range(r['size']//24):
    o=r['off']+k*24; roff,rinfo,_=struct.unpack_from('<QQq',d,o); i=rinfo>>32
    o2=sym['off']+i*24; sn=struct.unpack_from('<I',d,o2)[0]
    offs[s2[sn:s2.find(b'\0',sn)].decode()]=roff
print("0x%x 0x%x 0x%x"%(tm['size'],offs.get('init_module',-1),offs.get('cleanup_module',-1)))
EOF
)
chk struct_module "$MODLAYOUT" "0x3c0 0x178 0x378"

CRC=$(python3 - "$OUT" <<'EOF'
import struct,sys
d=open(sys.argv[1],'rb').read()
shoff,=struct.unpack_from('<Q',d,0x28); shent,shnum,shstrndx=struct.unpack_from('<HHH',d,0x3a)
secs=[dict(zip(('nameoff','type','flags','addr','off','size','link','info','align','entsize'),
               struct.unpack_from('<IIQQQQIIQQ',d,shoff+i*shent))) for i in range(shnum)]
st=d[secs[shstrndx]['off']:secs[shstrndx]['off']+secs[shstrndx]['size']]
v=[s for i,s in enumerate(secs) if st[s['nameoff']:st.find(b'\0',s['nameoff'])]==b'__versions'][0]
crc,name=struct.unpack_from('<Q56s',d,v['off'])
assert name.split(b'\0')[0]==b'module_layout', name
print("0x%08x"%crc)
EOF
)
chk module_layout_crc "$CRC" "0x0222dd63"

echo
echo "== result =="
ls -l "$OUT"
sha256sum "$OUT"
[ "$fail" = 0 ] && echo "ALL STATIC CHECKS PASSED" || { echo "STATIC CHECKS FAILED"; exit 1; }

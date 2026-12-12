# ChgCtl 构建

固定适配 Redmi K60 Ultra corot 内核 5.15.180-android13-8。Clang CFI/LTO 构建。

依赖：内核树 `/root/eta-build/linux-5.15.180`（K 可覆盖）、LLVM 19、make、Python 3、Rust target `aarch64-unknown-linux-musl`。ABI 验证见 `scripts/abi/README.md`。

```sh
sh scripts/build.sh          # KO（自动生成 mod.c，核对 CRC/CFI/vermagic/struct module 布局）
cd rust && cargo test
cargo build --release --target aarch64-unknown-linux-musl
cd .. && cp src/chgctl.ko module/chgctl.ko
cp rust/target/aarch64-unknown-linux-musl/release/chgctl module/chgctl
```

- ABI 清单（`src/abi-imports.json` + `scripts/abi/kernel-crcs.json`）固化自设备实测；未知导入或 CRC 变化即中止。内核树与工具链不在包内
- 失败构建不要用旧 KO 顶替
- `module/config.toml` 是全关默认模板；设备上的 `config.toml` 是运行时状态，两者永不互相覆盖
- 温度单位：config 的 `pdm_fcc_target` 为 0.1°C（450=45°C）；CLI set 与 `tgt_on/off`、`app.*` 用 °C

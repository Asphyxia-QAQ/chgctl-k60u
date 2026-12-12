# ChgCtl - K60U

Redmi K60 Ultra (corot / MT6985) 充电控制 KernelSU 模块。

内核态 kprobe 组（12 挂点）接管 MTK 充电框架的温控-电流决策，用户态 Rust CLI 维护配置与温控目标，WebUI 可视化调节。

## 功能

- **电池温度伪装**：钳制 / 恒定模式，充电时生效
- **充电循环伪装**：修复 MIUI 循环数读数
- **去除阶梯充电**：绕过 vendor 分段限流
- **软恒压调节**：swcv 钉值 + 过压报警线联动豁免
- **电流控制**：KO 内温控-电流 PI 调节器，预测式压流，4A/6A 智能地板，贴线稳态无锯齿
- **PPS快充**：taper 拦截、usbpd 认证置位、21V APDO 解锁（实验性）
- **温控拦截**：屏蔽用户态 charge_control_limit 限流
- **充电策略调整**：亮屏/息屏温控目标、充电退出 SOC 等
- **WebUI**：KernelSU 内置浏览器面板

## 兼容性

**仅** Redmi K60 Ultra (corot) · HyperOS 3.0.305（内核 5.15.180-android13-8）。

KO 固化了该内核的符号 CRC 与 vendor 挂点签名，其余内核构建无法加载或 hook 不生效（安全失败，卸载即恢复）。

## 安装

KernelSU / Maven 类管理器刷入 `chgctl-k60u-v1.34.zip`，重启后：

```sh
dmesg | grep chgctl     # 期望 "chgctl: v2 armed"
cat /proc/chgctl        # 期望 fcc_hook=1 ov_hook=1
```

## 构建

见 [BUILD.md](BUILD.md)。依赖：内核树 5.15.180、LLVM 19、Rust musl target。

## 风险声明

修改充电策略与温控上报存在电池寿命与安全边界风险。作者不对任何因使用本模块造成的硬件损伤负责。请理解原理后再调整参数。

## License

GPL-3.0

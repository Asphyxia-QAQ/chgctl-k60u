# **ChgCtl - K60U**

### 仅适用于 Redmi K60 Ultra 的充电加速模块

## **简介**

> 内核态 kprobe 组（12 挂点）接管 MTK 充电框架的温控-电流决策，用户态 Rust CLI 维护配置与温控目标，WebUI 可视化调节。

- ### **什么是 `chgctl`？**

  - 运行在内核态的充电策略实现，对比 vendor 原生策略有着更精确的电流控制粒度和更高的充电功率上限
  - KO 固化了本机型内核的符号 CRC 与挂点签名，其余内核构建无法加载或 hook 不生效（安全失败，卸载即恢复）

## **兼容性**

**仅** Redmi K60 Ultra (corot / MT6985) · HyperOS 3.0.305（内核 5.15.180-android13-8）。

## **安装**

KernelSU 管理器刷入 Release 内的 `chgctl-k60u-v1.34.zip`，重启后验证：

```bash
dmesg | grep chgctl     # 期望 "chgctl: v2 armed"
cat /proc/chgctl        # 期望 fcc_hook=1 ov_hook=1
```

## **自定义（配置）**

- ### **配置路径：`/data/adb/modules/chgctl/config.toml`**

  WebUI（KernelSU 管理器内打开模块面板）可直接修改绝大多数参数，以下供手动编辑参考。

- ### **参数（`temperature`）说明：**

  - **mode**

    - 类型: `整数`
    - `0`: 关闭温度伪装
    - `1`: 钳制模式，超过 `clamp_max` 才伪装 \*
    - `2`: 恒定模式，始终显示 `fixed` 的值

  - **clamp_max**

    - 类型: `浮点数`（°C）
    - 钳制上限，真实温度超过此值时显示为该值

  - **clamp_min**

    - 类型: `浮点数`（°C）
    - 钳制下限，`0` = 禁用

  - **fixed**

    - 类型: `浮点数`（°C）
    - 恒定模式的显示值

  - **charge_only**

    - 类型: `bool`
    - `true`: 仅充电时伪装，拔充电器还原 \*
    - `false`: 始终伪装

- ### **参数（`cycle`）说明：**

  - **fake**

    - 类型: `整数`
    - `-1`: 关闭循环数伪装
    - `≥0`: 循环数伪装为该值

- ### **参数（`step_charge`）说明：**

  - **flatten**

    - 类型: `bool`
    - `true`: 阶梯充电表拉平到 `force_fcc`，绕过 vendor 分段限流 \*
    - `false`: 保持原厂阶梯表

  - **force_fcc**

    - 类型: `整数`（mA）
    - `0`: 默认档 17300 \*
    - `22000`: CCC 上限

  - **pdm_taper_off**

    - 类型: `bool`
    - `true`: 禁用直充 taper 降流，恒流直充到底 \*
    - `false`: 允许 vendor taper

  - **pdm_fcc_force**

    - 类型: `整数`（mA）
    - `0`: 默认档 17300 \*
    - `>0`: 电流上限；温控闭环开时作为天花板（只降不抬），温控关时顶满保流

  - **pdm_tune_boost**

    - 类型: `整数`
    - PDM 启动协商的步进放大倍率
    - `1`: 原厂；`4`: 推荐 \*；`>4` 有协商打摆风险（内部已封顶单步 5000mA）

  - **pdm_fcc_target**

    - 类型: `整数`（0.1°C）
    - 温控闭环目标，`450` = 45°C \*
    - `0`: 关闭闭环

  - **sc_tuisoc**

    - 类型: `整数`
    - 充电退出 SOC（原厂 80）
    - `-1`: 不改；`100`: 充满才退出

- ### **参数（`thermal_loop`）说明：**

  - **tgt_on / tgt_off**

    - 类型: `浮点数`（°C）
    - 亮屏 / 息屏的温控目标温度，guard 每 8s 按亮灭屏自动切换

  - **pdm_swcv_guard**

    - 类型: `bool`
    - `true`: 禁止 sw_cv 因温度降档（锯齿修复）\*
    - `false`: 允许 vendor 调整

  - **pdm_swcv_max**

    - 类型: `整数`（mV）
    - 软恒压钉值，`4450` = 原厂，`4500` = 压榨（自动联动过压豁免）

  - **ov_guard / ov_w0**

    - 类型: `bool` / `整数`（mV）
    - 满流段过压报警线基准改写开关与改写值，需两者同开；`ov_w0 = 0` 关闭

  - **thermal_ignore**

    - 类型: `bool`
    - `true`: 屏蔽用户态温控限流（charge_control_limit）\*
    - `false`: 保留系统限流

- ### **参数（`pps`）说明：**

  - **pps_auto**

    - 类型: `bool`
    - `true`: 充电时自动置位 PD 认证节点，解锁第三方充电器 PPS 直充
    - `false`: 关闭（官方充电器自动认证，无需开启）

- ### **参数（`app_temps`）说明：**

  - **`app.<包名>` = 温度**
    - 类型: `浮点数`（°C）
    - 亮屏时命中前台包名则该应用内使用指定温控目标
    - `0`: 删除该规则
    - 例: `app.com.tencent.mobileqq = 38`

- ### **参数（`debug`）说明：**

  - **verbose**

    - 类型: `bool`
    - `true`: KO 在 dmesg 输出调试日志（温度伪装原始值/输出值、观察采样等），用于排障
    - `false`: 关闭调试输出 \*

- ### **`config.toml` 配置标准例：**

```toml
[temperature]
mode = 1
clamp_max = 32
clamp_min = 0.0
fixed = 30.0
charge_only = true

[cycle]
fake = 5

[step_charge]
flatten = true
force_fcc = 0
pdm_taper_off = true
pdm_fcc_force = 0
pdm_tune_boost = 4
pdm_fcc_target = 450
sc_tuisoc = 100

[thermal_loop]
tgt_on = 45.0
tgt_off = 50
pdm_swcv_guard = true
pdm_swcv_max = 4500
ov_guard = false
ov_w0 = 0
thermal_ignore = true

[pps]
pps_auto = false

[debug]
verbose = false

[app_temps]
# app.com.tencent.mobileqq = 38
```

## **编译**

```bash
# 内核树 + LLVM 19 + Rust musl target（详见 BUILD.md）
sh scripts/build.sh
cd rust && cargo build --release --target aarch64-unknown-linux-musl
```

## **风险声明**

修改充电策略与温控上报存在电池寿命与安全边界风险。作者不对任何因使用本模块造成的硬件损伤负责，请理解原理后再调整参数。

## **License**

GPL-3.0

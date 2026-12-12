# ChgCtl — Redmi K60 Ultra 充电策略控制

仅适配 corot + 内核 5.15.180-android13-8-g95d07c485b77。内核 hook，卸载即全部还原。

## 功能

**电流与速度**

| 功能 | 说明 |
|---|---|
| 阶梯充电拉平 | 阶梯表全表统一电流，消除降档台阶；0=默认档 17300，22000=CCC 上限 |
| 启动加速 | 插枪→满流 ~30 秒；1~8× 可调，推荐 4（8× 会打爆 PDO 协商导致卡慢充） |
| 直充恒流 | 满流段不再随电压升高 taper 降流 |
| 电流上限 | 温控开=闭环天花板（只降不抬），温控关=顶满保流 |

**温度管理**

| 功能 | 说明 |
|---|---|
| 温控闭环 | PI 恒温器稳在设定点（硬线=+1.0°C）；亮屏/息屏分设定点，前台应用规则优先；设定点−4°C 起预防性缓收属正常 |
| 温度伪装 | 钳制或恒定模式；可仅充电时生效 |
| 循环伪装 | ≤100 触发框架激进充电策略 |
| 温控拦截 | 屏蔽用户态温控限流 |

**电压平台**

| 功能 | 说明 |
|---|---|
| 软恒压 | 防锯齿防护 + 钉值 4200~4500mV（4450=原厂，4500=压榨，自动联动过压豁免） |

**其他**

| 功能 | 说明 |
|---|---|
| 智能充电目标 | 充电退出 SOC 80~100（原厂 80），达电量后转缓充 |
| PD verified | 充电中自动置位，解锁第三方充电器 PPS（不保证功率变化） |

## 文件

- `chgctl.ko` — 内核模块（11 hook，全部带指令签名校验）
- `chgctl` — Rust 静态二进制后端
- `service.sh` — 开机加载 + config 重放
- `config.toml` — 持久化配置（`pdm_fcc_target` 历史兼容为 0.1°C，其余温度单位 °C）
- `webroot/index.html` — WebUI（单文件，零依赖）

## 参数（/sys/module/chgctl/parameters/）

| 参数 | 说明 |
|---|---|
| temp_mode / temp_cap / temp_floor / temp_fixed | 温度伪装：0=关 1=钳制 2=恒定；上限/下限/恒定值（0.1°C） |
| charge_only | 仅充电时伪装温度 |
| fake_cycle | 循环伪装（-1=关） |
| flatten_step / force_fcc | 阶梯拉平开关 / 目标 FCC（mA，0=默认档 17300） |
| pdm_taper_off | 直充降流禁用 |
| pdm_fcc_force | 电流上限（mA，0=关） |
| pdm_tune_boost | 启动加速倍率（1=原厂，推荐 4） |
| pdm_fcc_target | 温控设定点（0.1°C，0=关，350-550） |
| pdm_swcv_guard / pdm_swcv_max | sw_cv 降档防护 / 软恒压钉值 mV（4450=原厂，4500=上限） |
| ov_guard / ov_w0 | 过压报警线豁免开关 / 基准 mV（0=关，需同开） |
| sc_tuisoc | 充电退出 SOC（-1=不改，80-100） |
| thermal_ignore / verbose | 温控拦截 / 内核日志 |

config 专用键：`tgt_on` / `tgt_off`（亮屏/息屏设定点 °C，默认 45/48）、`app.<包名>`（规则，0=删除）、`pps_auto`、`ov_guard`。

## 使用

```
chgctl get
chgctl set pdm_fcc_force 17300
chgctl set tgt_on 45
chgctl set app_temp <包名> <温度|0>
```

- 进程：`stop`（保留 KO）→ `start` 恢复；`modunload` 停止并卸载
- 诊断：`cat /proc/chgctl`；PDM 日志：`echo 7 > /sys/devices/platform/charger/charger_log_level` 后看 dmesg `[XMCHG_PDM]`

## 回滚

- 临时：`chgctl stop && chgctl modunload`（`start` 可恢复）
- 永久：KSU 管理器删除/禁用模块后重启
- 紧急：KernelSU 音量下安全模式

## 风险须知

- 解除高温墙 + 长期满功率充电加速电池老化；超原厂电流硬改，散热恶劣场景慎用
- 温控闭环关闭后，高温快充可能撞厂商/JEITA 硬停；设定点 >50°C 损耗显著加剧
- gauge 芯片 IC 内硬件保护不受影响，仍是最后防线
- 伪装循环数可能影响保修判断，仅限本人设备
- 其他内核构建勿尝试（偏移均随构建失效）

## 技术细节

hook 挂点偏移、PDM 行为模型见 `AUDIT.md`。

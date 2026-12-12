# ChgCtl — 设计依据、hook 偏移与部署

## 已验证基线

- 温控闭环 PI：温度峰谷 ≤0.8°C，45±0.5°C 占比 97%
- 充电验收（boost=4）：13%→100% 18.6 分钟，PDO 失败 0，满流平台至 73%，4.50V 平台 73%→100%

## 设计依据

### 阶梯拉平默认 17300

vendor 阶梯表按温度分档（30~45.2°C，越热越小）。取全表 max 会把 44.68°C 以上本该 9600mA 的保护档拉满。17300 取自最保守的 cycle_800 表。

### 软恒压与过压报警线

- 原厂 sw_cv=4450，4500=IC 硬上限；4500 档 vcell 峰值 ~4496
- 报警线 = FV 票 + margin(20)，原厂线 4460 < 4496 → ov_w0=4580 抬线到 4600
- PDM 原生两段：满流段 FFC 票 4440（低 SOC 大电流）→ swcv 段 CHGTYPE 票 4500（~73% 起）
- swcv 进入基于电压/电量：高 SOC（>90%）插枪直接落入 swcv 段，开局 4.50V 属正常

### boost=4

boost=8 插枪瞬间电流请求满格 → PD 协商窗口被微调打爆 → `failed to tune PDO` → PDM 放弃直充（失败一次不重试）→ 卡 8.7V 慢充。boost=4 实机 0 失败。45W 头 PPS（9/11V）与 CP 2:1 高效区错配的固有锯齿与模块无关。

### 温控 PI（TG_* 常量）

Kp=200/Ki=8（快积分=追赶振荡）、TG_OUT_BAND=200（吸收 FG 量化抖动）、4s 步长（匹配 PDM 周期）、双窗口速率预测（FG 5s 离散更新，单窗跳变不外推）、样本过期 fail-closed。反例见代码注释。

## hook 挂点（corot 5.15.180-android13-8-g95d07c485b77）

| hook | 位置 | 作用 |
|---|---|---|
| kretprobe | bq28z610:fg_get_property+0x56f8 | 温度/循环/容量改写 |
| kretprobe | mt6375_battery:battery_psy_get_property+0x2d14 | 第二路径 |
| kretprobe | mtk_charger_framework:parse_step_charge_config+0x197cc | 捕获 info、重抹平阶梯表 |
| kprobe | mtk_charger_framework:mtk_charger_plug_in+0xf060 | 插枪捕获 + 温控复位 |
| kprobe | pd_cp_manager:pdm_taper_reduce_current+0x1f8 | 置空 x0（禁 taper） |
| kprobe | pd_cp_manager:pdm_main_sm+0x11c0 | 写 target_fcc 前改寄存器 |
| kprobe | pd_cp_manager:pdm_main_sm+0x25ac | madd 步进放大（boost） |
| kprobe ×2 | pdm_main_sm+0x10a4 / +0x20ec | sw_cv 双写入点钉值 |
| kprobe | pdm_vbat_monitor_workfunc+0x3c | 报警线基准改写（ov_guard） |

- 偏移来自 vendor .ko 静态反汇编 + 16 字节签名校验；带 relocation 的指令不选
- vendor struct module：0x3c0 / init@0x178 / exit@0x378（fix_layout.py 对齐）
- 符号定位：THIS_MODULE->list 遍历 + BTF 偏移（`kallsyms_lookup_name` 未导出，probe 法）
- PDM 结构偏移：vcell+596、ibatt+592、fv票+480、状态+504、swcv标志+539、计数+672；check_condition=0x2cdc、monitor=0x28fc
- 报警线 margin：chip+342==0→10 否则 20；swcv 段 CHGTYPE 票 4500 覆盖 FFC_VOTER

## PDM 行为模型

- 状态机：ENTRY→INIT_VBUS→ENABLE_CP→TUNE→EXIT；check_condition 返回 1/2 都置 EXIT
- EXIT 通路：接近充满（vcell≥min(chip表, fv票−10)+电流≤gap 计数≥4）、满流段过流（vcell>fv票−gap 单拍）、taper 计满（taper_count→31，原厂正常收尾）
- fv 票聚合：FFC 票满流段胜出，钉 FV 被 JEITA/daemon 压住（因此无满充电压钉值功能）
- PDO 失败一次即退出直充（无重试）；45W 头 PPS 与 CP 高效区错配 → 固有锯齿

## 约束

- 温度/循环改写仅作用于显示层；电量/关机判定链路（UISOC、shutdown）禁止 hook
- pdm_fcc_force=0 时闭环无执行器，guard 自动补 17300 兜底

## 部署

- KO/CLI/WebUI 更新：stop → cp → 清 .stopped → start；CLI 先 stop（Text file busy）
- pdm 重载时 chgctl.ko 必须跟着重载（kprobe 绑旧地址会静默死亡）
- vermagic/CRC 不符拒绝加载；换内核构建需重新核对全部偏移与签名

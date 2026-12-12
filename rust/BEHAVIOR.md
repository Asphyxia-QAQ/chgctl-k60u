# 后端行为契约

## config 解析

扁平键查找（分节标题仅作分组，不改变作用域）。支持 `key=value`、行内 `#` 注释、true/false 与 1/0、未知旧键忽略（不校验、不提供 get、不写设备）。重复键读取首项，更新时合并。非法已知字段报错，不猜单位。

## 温度单位

config 的 `pdm_fcc_target` 用 0.1°C（450=45°C）；CLI set 与 `tgt_on/off`、`app.*` 用 °C。应用规则 0 = 回退亮屏默认目标。

## get / set

get 只读设备，不写。WebUI 顶部仅显示错误；正常同步隐藏提示。

## 锁与心跳

- 单实例：守护持 `.guard.lock`；set 与参数写入共用 `.state.lock`
- 心跳每 60s 原子写 `guard.status`（唯一持久化状态）；温控关闭后仍写，但不取状态锁、不写参数
- `guard_heartbeat` 是最后报告值，可能陈旧，不是活进程证明

## supervise

service.sh 启动 supervise：子服务失败按 15→300s 退避重试；已加载的 KO 不重载；子服务 stderr 不落盘。supervise 自身被杀无自动恢复。

## pps_auto

持久化布尔（默认 false）。CLI set 只保存开关。守护每 8s 先做 PPS 检查再进温控（`pdm_fcc_target=0` 不跳过）：仅 `pps_auto=true` 且 status=Charging 时，`usbpd_verifed` 严格为 0 才写 1；关闭后不再写、也绝不写 0。只保证节点写入条件，不保证协议或功率变化。get 返回 `pps_auto`（配置）与 `pd_verified`（节点现值）。

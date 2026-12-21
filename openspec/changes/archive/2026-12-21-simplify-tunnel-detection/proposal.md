## Why

STUN 目标只能代表部分流量。禁用 STUN 后告警会失效，DNS 暂时失败也会重置用户的忽略记录。多个服务还会重复枚举网卡。

## What Changes

桌面和移动端只在入房、打开诊断页时分别检查一次系统公网路由。修正 Android IPsec 漏报和 Windows IPv6 过渡隧道误报。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `client-delivery` 将两端隧道提示的依据改为系统公网出口。

- `diagnostics` 打开诊断页时独立显示本次检查结果。

## Impact

影响引擎网卡检查、房间快照、移动端 JSON 和标题栏文案。协议、配置和实际流量路径不变。

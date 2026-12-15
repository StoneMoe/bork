## Why

Go 和 Rust 的公告逻辑都只选前四个公网端点，其中 IPv6 最多一个。Tracker 又按成员和 IP 覆盖端口。多网卡、双栈和不同目的地址对应不同出口映射时，对端可能根本拿不到可达路径。已建连接遇到 NAT 换端口也可能一直向旧地址发包。

## What Changes

- 完整公告每个不同的公网端点。Tracker 独立管理同一成员在同一 IP 的多个端口，旧客户端仍可分批获取提示。
- 用多个 STUN 目标观察映射，补发丢失的请求。网卡地址变化时更新公告。
- 将原地址重试、双侧相邻端口预测和桥接后的直连重试配合起来。并行验证路径，恢复已认证会话的端口变化。
- 保留邀请、BRK3 报文、单 UDP 端点和单桥，无需新配置。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `connectivity` 覆盖公网候选发布、会合、直连探测和故障恢复。
- `session-protocol` 补充已认证会话发现新来源的路径校验规则。
- `diagnostics` 在可复制报告里汇总公网映射、出口和公告结果。

## Impact

涉及 bork-engine、bork-core 和独立部署的 Tracker Worker。客户端和服务端都可以先单独升级。旧 Worker 的同 IP 端口覆盖问题须更新 Worker 才能完全消除。

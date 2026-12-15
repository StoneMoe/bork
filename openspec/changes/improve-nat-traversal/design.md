## Context

Bork 用一个 UDP 端点完成发现、握手和媒体收发。Tracker 只提供地址。NAT 的外部映射可能随目的地而变，收到一个 STUN 响应不足以断定过滤策略。参见 [RFC 4787](https://www.rfc-editor.org/rfc/rfc4787.html) 和 [FastP2P](https://github.com/windows0041/fastp2p)。

## Goals / Non-Goals

保留用户流程和线协议。优先保证地址能到达对端且得到实际尝试。避免开放任意端口范围探测、增加传输协议或引入托管中继。

## Decisions

- 沿用每地址一次的 HTTP announce，复用连接并限制并发。撤销按完整端点匹配。客户端按单个 swarm 容量请求现有 compact 列表，保留请求和响应字节限制。
- 按 [RFC 8489](https://www.rfc-editor.org/rfc/rfc8489.html#section-6.2.1) 的计时方式重试 Binding。解析地址分批轮换，已得到响应的事务停止重试。
- [Ford 等人的研究](https://www.usenix.org/legacy/event/usenix05/tech/general/full_papers/ford/ford_html/)描述了双方互发与映射复用。[n4](https://github.com/MikeWang000000/n4) 演示了双侧递增映射。[RFC 5128](https://www.rfc-editor.org/rfc/rfc5128.html#section-3.5) 说明预测依赖分配规律。保留现有端口范围和总频率，对优先顺序、原端点重发和会合时机做调整。
- [DCUtR 测量](https://arxiv.org/abs/2604.12484) 强调协同探测的作用。利用已有的加密单桥交换触发两端直连检查，无需单独信令服务。借鉴 [ICE 的对端反射候选](https://www.rfc-editor.org/rfc/rfc8445.html#section-7.3.1.3)，对已认证会话的新源独立做回程验证。

## Risks / Trade-offs

同一成员的多个端点会占用更多 Tracker 记录。Worker 有房间总容量和到期回收。第三方 Tracker 可能只返回部分地址。随机且严格按目的端口过滤的双侧 NAT、禁用 UDP 或缺少回环支持的共享出口仍可能无法直连。房间内有合适的已连接成员时可走单桥。

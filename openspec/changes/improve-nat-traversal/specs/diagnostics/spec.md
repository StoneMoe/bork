## ADDED Requirements

### Requirement: 公网映射与公告统计

客户端 SHALL 在可复制的连接诊断中列出 STUN 观察到的不同 IPv4 映射数和出口 IP 数，以及 Tracker 响应成功的不同本机端点数。统计结果只表述当前观测，不推断未知的 NAT 过滤策略。

#### Scenario: 多个目标观察到同一出口

- **WHEN** 两个 STUN 目标返回同一个公网 IPv4 地址的不同端口
- **THEN** 报告计为两条映射、一个出口 IP，保留对应服务器与端点的详情

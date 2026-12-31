## MODIFIED Requirements

### Requirement: 公网会合与网关映射

客户端 SHALL 自动尝试已启用的 STUN、PCP、NAT-PMP 和 UPnP，并可通过 Tracker 会合及同时 UDP 打洞。STUN 仅用于检测映射，Tracker 只提供候选提示。用户无需选择服务器、网关协议或中继。

#### Scenario: 映射失败但 STUN 返回可公告的公网地址

- **WHEN** 网关协议均失败，STUN 返回可向 Tracker 公告的地址
- **THEN** 客户端继续打洞，并只在诊断中显示网关映射失败原因

#### Scenario: 运营商共享地址或私网地址

- **WHEN** 发现本地映射或接收 Tracker 候选
- **THEN** 使用同一公网地址判定，排除私网和运营商共享地址，不因这些映射隐藏网关告警

#### Scenario: 公网服务能看到的内容

- **WHEN** 客户端向 Tracker 公告
- **THEN** Tracker 可见派生的 tracker hash、由本次临时身份派生的 20 字节 `peer_id`、候选与源地址，收不到种子、房间状态或媒体明文

#### Scenario: Tracker 请求限制候选数
- **WHEN** 客户端请求的数量少于可用候选数量
- **THEN** 自带 Tracker SHALL 排除请求者并按端点去重，按本次请求的上限返回候选。续约不需要保存分页位置，当前客户端可一次请求全部候选。

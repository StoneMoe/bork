# 跨平台发现与网关映射

## MODIFIED Requirements

### Requirement: 本地发现

客户端 SHALL 自动发现同房间的局域网成员。支持本机多实例的桌面端还应自动发现同机成员。正常可达的局域网中从开始发现到完成认证应在 10 秒内。Windows、Linux 和 Android 的局域网发现由 Bork 统一检查可用监听地址变化，mDNS 服务不得额外定期枚举网卡。

#### Scenario: 同一设备启动两个实例

- **WHEN** 同一台桌面电脑上两个实例使用同一邀请
- **THEN** 双方通过回环发现彼此，无需交换本地文件或手填地址

#### Scenario: 同一局域网的两个成员

- **WHEN** mDNS 和双向 UDP 可用，第二个成员加入同一房间
- **THEN** 客户端使用 mDNS 发现，并在 10 秒内完成认证

#### Scenario: 监听地址恢复

- **WHEN** Bork 检测到可用的局域网监听地址恢复
- **THEN** 自动恢复 mDNS 发布和浏览。指定监听 IP 时只使用指定地址作为本机候选

#### Scenario: Apple 设备通过 Bonjour 入房

- **WHEN** 应用已获得本地网络访问权限，局域网支持 Bonjour 和双向 UDP
- **THEN** 应用可以通过系统 Bonjour 服务发现同一邀请对应的房间成员，无需应用自行收发 mDNS 多播包

### Requirement: 公网会合与网关映射

客户端 SHALL 自动尝试已启用的 STUN、PCP 和 NAT-PMP，并可通过 Tracker 会合及同时 UDP 打洞。桌面端和 Android 在启用网关映射时还应尝试 UPnP。STUN 仅用于检测映射，Tracker 只提供候选提示。用户无需选择服务器、网关协议或中继。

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

#### Scenario: iOS 不具备原始多播权限

- **WHEN** 用户在 iOS 上启用网关映射
- **THEN** 客户端使用 PCP 和 NAT-PMP，跳过需要 SSDP 多播的 UPnP。映射不可用时仍可通过已启用的 STUN 和 Tracker 尝试直连

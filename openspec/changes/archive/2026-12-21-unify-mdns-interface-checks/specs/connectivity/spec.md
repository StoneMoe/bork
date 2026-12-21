## MODIFIED Requirements

### Requirement: 本地发现

客户端 SHALL 自动发现同房间的本机实例和局域网成员。正常可达的局域网中从开始发现到完成认证应在 10 秒内。Windows、Linux 和 Android 的局域网发现由 Bork 统一检查可用监听地址变化，mDNS 服务不得额外定期枚举网卡。

#### Scenario: 同一设备启动两个实例

- **WHEN** 两个实例使用同一邀请
- **THEN** 双方通过回环发现彼此，无需交换本地文件或手填地址

#### Scenario: 同一局域网的两个成员

- **WHEN** mDNS 和双向 UDP 可用，第二个成员加入同一房间
- **THEN** 客户端使用 mDNS 发现，并在 10 秒内完成认证

#### Scenario: 监听地址恢复

- **WHEN** Bork 检测到可用的局域网监听地址恢复
- **THEN** 自动恢复 mDNS 发布和浏览。指定监听 IP 时只使用指定地址作为本机候选

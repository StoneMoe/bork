## ADDED Requirements

### Requirement: 同名设备重连

客户端 SHALL 在通话期间按已识别的设备身份恢复指定输入和输出。

#### Scenario: 同名设备重连

- **WHEN** 已指定的设备断开，另一台设备继承其显示名
- **THEN** 等待原设备恢复，不自动切换到同名设备

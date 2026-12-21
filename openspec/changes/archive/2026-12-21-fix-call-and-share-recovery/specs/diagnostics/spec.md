## ADDED Requirements

### Requirement: 独立的录放状态

客户端 SHALL 分别记录采集与播放状态变化，Android 诊断页分别反映两路状态。

#### Scenario: 独立的录放状态

- **WHEN** 播放设备失效而录音仍正常
- **THEN** 诊断显示仅采集，日志记录播放不可用

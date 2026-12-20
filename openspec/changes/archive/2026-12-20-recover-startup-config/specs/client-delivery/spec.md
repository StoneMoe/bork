## ADDED Requirements

### Requirement: 桌面启动失败与配置恢复

桌面客户端 SHALL 显示启动失败原因。仅当 YAML 解析失败时，客户端 SHALL 允许用户将该文件重置为默认内容，并在操作前说明影响。

#### Scenario: 重置网络配置

- **WHEN** 网络配置无法解析，用户选择重置
- **THEN** 客户端只替换 `config.yml` 并继续启动

#### Scenario: 重置偏好

- **WHEN** 偏好无法解析，用户选择重置
- **THEN** 客户端只替换 `preference.yml` 并继续启动

#### Scenario: 退出或文件读写失败

- **WHEN** 用户退出或配置文件读写失败
- **THEN** 客户端保留原文件，读写失败时显示原因

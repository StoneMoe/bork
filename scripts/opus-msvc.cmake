# cmake-rs 的默认 Visual Studio 生成器用 CRT 参数覆盖了 Release 优化参数。
# 只补回 Opus 缺失的优化，保留外部指定的配置和运行库。
if(CMAKE_PROJECT_NAME STREQUAL "Opus" AND CMAKE_C_FLAGS_RELEASE AND NOT CMAKE_C_FLAGS_RELEASE MATCHES "[-/]O")
    string(APPEND CMAKE_C_FLAGS_RELEASE " /O2 /Ob2 /DNDEBUG")
endif()

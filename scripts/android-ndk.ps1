$ErrorActionPreference = 'Stop'
# miniaudio 仅在 Android x86_64 上生成绑定。Windows 版 libclang 查找内建头文件时需要 NDK 的资源目录。
if ($args -contains 'x86_64') {
    if (!$env:ANDROID_NDK_HOME) { throw 'Set ANDROID_NDK_HOME to the Android NDK directory.' }
    $llvm = (Resolve-Path -LiteralPath "$env:ANDROID_NDK_HOME/toolchains/llvm/prebuilt/windows-x86_64").Path.Replace('\', '/')
    $env:CLANG_PATH = "$llvm/bin/clang.exe"
    $resource = (& $env:CLANG_PATH -print-resource-dir).Replace('\', '/')
    if ($LASTEXITCODE -ne 0) { throw 'Unable to locate the NDK clang resource directory.' }
    $flags = "--target=x86_64-linux-android26 --sysroot='$llvm/sysroot' -resource-dir='$resource' -isystem '$resource/include'"
    Set-Item -LiteralPath 'Env:BINDGEN_EXTRA_CLANG_ARGS_x86_64-linux-android' -Value $flags
}
cargo ndk @args
exit $LASTEXITCODE

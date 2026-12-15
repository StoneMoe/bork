param(
    [Parameter(Mandatory = $true)]
    [string]$Executable
)

$ErrorActionPreference = "Stop"
$path = (Resolve-Path -LiteralPath $Executable).Path
# 签名清单只有一个 Windows 目标，所有客户端都按 x64 下载。
$pe = [System.Reflection.PortableExecutable.PEReader]::new([IO.File]::OpenRead($path))
try {
    if ($pe.PEHeaders.CoffHeader.Machine -ne [System.Reflection.PortableExecutable.Machine]::Amd64) {
        throw "Expected a Windows x64 executable: $path"
    }
} finally {
    $pe.Dispose()
}

$dumpbin = (Get-Command dumpbin.exe -ErrorAction SilentlyContinue).Source
if (-not $dumpbin) {
    $vswhere = Join-Path ([Environment]::GetFolderPath("ProgramFilesX86")) 'Microsoft Visual Studio\Installer\vswhere.exe'
    $dumpbin = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -find 'VC\Tools\MSVC\**\bin\Hostx64\x64\dumpbin.exe' |
        Sort-Object -Descending | Select-Object -First 1
}
if (-not $dumpbin) { throw 'Install MSVC x64 Build Tools or run from a Developer PowerShell.' }
$entries = & $dumpbin /nologo /dependents $path
if ($LASTEXITCODE -ne 0) { throw "dumpbin could not inspect $path" }
$imports = @($entries | ForEach-Object {
    if ($_ -match '^\s*([^\s]+\.dll)\s*$') { $Matches[1].ToLowerInvariant() }
} | Sort-Object -Unique)
if ($imports.Count -eq 0) { throw 'The PE import list is empty.' }

# 只接受系统组件。开发机的 System32 也可能装有可再发行运行库。
$system = @(
    'advapi32.dll', 'bcrypt.dll', 'bcryptprimitives.dll', 'combase.dll', 'comdlg32.dll',
    'crypt32.dll', 'd3d11.dll', 'd3d12.dll', 'd3dcompiler_47.dll', 'dwmapi.dll',
    'dwrite.dll', 'dxgi.dll', 'gdi32.dll', 'imm32.dll', 'iphlpapi.dll', 'kernel32.dll',
    'mf.dll', 'mfplat.dll', 'mfreadwrite.dll', 'mmdevapi.dll', 'msvcrt.dll', 'ntdll.dll',
    'ole32.dll', 'oleaut32.dll', 'opengl32.dll', 'propsys.dll', 'rpcrt4.dll', 'secur32.dll',
    'setupapi.dll', 'shell32.dll', 'shlwapi.dll', 'ucrtbase.dll', 'uiautomationcore.dll',
    'user32.dll', 'userenv.dll', 'uxtheme.dll', 'version.dll', 'winhttp.dll', 'winmm.dll',
    'wintrust.dll', 'ws2_32.dll'
)
$unknown = @($imports | Where-Object { $_ -notin $system -and $_ -notmatch '^api-ms-win-(core|crt)-[-a-z0-9]+\.dll$' })
if ($unknown.Count) { throw "Unsupported DLL imports in $path - $($unknown -join ', ')" }
Write-Host "Checked $($imports.Count) Windows system DLL imports in $path"

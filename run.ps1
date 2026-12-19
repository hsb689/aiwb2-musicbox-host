[CmdletBinding()]
param(
    [switch]$NoBuild,
    [switch]$Offline,
    [switch]$DebugBuild
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $MyInvocation.MyCommand.Path
$releaseExe = Join-Path $root 'target\release\aiwb2-musicbox-host.exe'
$debugExe = Join-Path $root 'target\debug\aiwb2-musicbox-host.exe'

if ($DebugBuild) {
    $exe = $debugExe
    if (-not $NoBuild -and -not (Test-Path -LiteralPath $exe)) {
        & (Join-Path $root 'build.ps1') -Offline:$Offline
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    }
}
else {
    $exe = $releaseExe
    if (-not $NoBuild -and -not (Test-Path -LiteralPath $exe)) {
        & (Join-Path $root 'build.ps1') -Release -Offline:$Offline
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    }
    if (-not (Test-Path -LiteralPath $exe) -and (Test-Path -LiteralPath $debugExe)) {
        $exe = $debugExe
    }
}

if (-not (Test-Path -LiteralPath $exe)) {
    throw '还没有可执行文件。请先运行 .\build.ps1 -Release -Offline（或去掉 -Offline）。'
}

# 用 cmd 的 start 在独立进程 / 窗口中启动，避免某些非交互宿主中
# Start-Process 等待 GUI 消息循环而不返回。
& "$env:ComSpec" /c start "" "$exe"
if ($LASTEXITCODE -ne 0) { throw "启动失败（exit $LASTEXITCODE）：$exe" }
Start-Sleep -Milliseconds 800
$pids = @(Get-Process -Name 'aiwb2-musicbox-host' -ErrorAction SilentlyContinue |
    Where-Object { $_.Path -eq $exe } | Select-Object -ExpandProperty Id)
if ($pids.Count -gt 0) {
    Write-Host "已启动 Ai-WB2 MusicBox 控制台（PID $($pids -join ', ')）"
}
else {
    Write-Host '已提交启动请求。'
}
Write-Host "程序：$exe"

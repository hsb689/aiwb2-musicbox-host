[CmdletBinding()]
param(
    [switch]$Release,
    [switch]$Offline,
    [switch]$Test
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $MyInvocation.MyCommand.Path
$workspaceRoot = Split-Path -Parent $root
$tools = Join-Path $workspaceRoot 'tools'
$toolCargo = Join-Path $tools 'cargo\bin\cargo.exe'

if (Test-Path -LiteralPath $toolCargo) {
    $env:CARGO_HOME = Join-Path $tools 'cargo'
    $env:RUSTUP_HOME = Join-Path $tools 'rustup'
    $env:PATH = (Join-Path $tools 'cargo\bin') + ';' + $env:PATH
    $cargo = $toolCargo
    Write-Host "使用工作区 Rust 工具链：$toolCargo"
}
else {
    $cargoCommand = Get-Command cargo -ErrorAction SilentlyContinue
    if (-not $cargoCommand) {
        throw '未找到 cargo。请安装 Rust，或把工具链放到工作区的 tools\cargo 与 tools\rustup 下。'
    }
    $cargo = $cargoCommand.Source
    Write-Host "使用 PATH 中的 Rust 工具链：$cargo"
}

# MinGW 链接器会使用 TMP/TEMP；把它固定到项目内可写目录，
# 既避免宿主环境临时目录不可写，也不污染用户目录。
$tmp = Join-Path $root '.tmp'
New-Item -ItemType Directory -Force -Path $tmp | Out-Null
$env:TMP = $tmp
$env:TEMP = $tmp

$testArgs = @('test', '--manifest-path', (Join-Path $root 'core-tests\Cargo.toml'))
if ($Offline) { $testArgs += '--offline' }

$buildArgs = @('build', '--manifest-path', (Join-Path $root 'Cargo.toml'))
if ($Release) { $buildArgs += '--release' }
if ($Offline) { $buildArgs += '--offline' }

if ($Test) {
    Write-Host '== 运行纯 Rust 协议 / 导入测试（core-tests）=='
    & $cargo @testArgs
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}

Write-Host "== cargo $($buildArgs -join ' ') =="
& $cargo @buildArgs
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$profileDir = if ($Release) { 'release' } else { 'debug' }
$exe = Join-Path $root "target\$profileDir\aiwb2-musicbox-host.exe"
Write-Host ''
Write-Host "构建完成：$exe"
if ($Release) {
    Write-Host '运行启动脚本：.\run.ps1'
}

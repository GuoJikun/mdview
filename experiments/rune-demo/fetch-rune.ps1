# 拉取 Rune 源码到本示例的 vendor/（不提交进 git）。
# 用途：当前网络下 `git clone github.com` 不稳定时，用 GitHub archive 压缩包落地同一 rev。
param(
    [string]$Rev = "69838344718e28d85cd114b9b295ff3e97c401f1"
)
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $MyInvocation.MyCommand.Path
$dest = Join-Path $root "vendor\rune"
if (Test-Path (Join-Path $dest "crates\rune\Cargo.toml")) {
    Write-Host "Rune 已存在：$dest"
    exit 0
}
$vendor = Join-Path $root "vendor"
New-Item -ItemType Directory -Force -Path $vendor | Out-Null
$tgz = Join-Path $env:TEMP "rune-$Rev.tar.gz"
if (-not (Test-Path $tgz)) {
    Write-Host "下载 Rune $Rev ..."
    Invoke-WebRequest -Uri "https://github.com/anomalyco/rune/archive/$Rev.tar.gz" -OutFile $tgz
}
Write-Host "解压到 $dest ..."
tar -xzf $tgz -C $vendor
$extracted = Join-Path $vendor "rune-$Rev"
if (Test-Path $extracted) {
    Move-Item $extracted $dest
}
if (-not (Test-Path (Join-Path $dest "crates\rune\Cargo.toml"))) {
    throw "Rune 解压失败，未找到 $dest\crates\rune\Cargo.toml"
}
Write-Host "完成：$dest"

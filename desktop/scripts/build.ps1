<#
.SYNOPSIS
  构建免安装的桌面版：把同版本的 agent-cli-x.exe 嵌入，产出单个 exe 和 SHA256 文件。
.EXAMPLE
  powershell -ExecutionPolicy Bypass -File desktop\scripts\build.ps1
#>
param(
  # 使用已构建好的 CLI；不指定时先构建 release 版
  [string]$Cli
)
$ErrorActionPreference = 'Stop'
$desktop = Split-Path -Parent $PSScriptRoot
$root = Split-Path -Parent $desktop
$version = (Get-Content -Raw -Encoding UTF8 (Join-Path $desktop 'mygo.json') | ConvertFrom-Json).version

if (-not $Cli) {
  cargo build --release --locked --manifest-path (Join-Path $root 'Cargo.toml')
  if ($LASTEXITCODE -ne 0) { throw 'agent-cli-x 构建失败' }
  $Cli = Join-Path $root 'target\release\agent-cli-x.exe'
}
$actual = (& $Cli --version) -replace '^agent-cli-x ', ''
if ($actual -ne $version) { throw "CLI 版本 $actual 与桌面版 $version 不一致" }
Copy-Item -Force $Cli (Join-Path $desktop 'bundle\agent-cli-x.exe')

Push-Location $desktop
try {
  go test .
  if ($LASTEXITCODE -ne 0) { throw '桌面版测试失败' }
  # 固定 mygo 版本，与 go.mod 一致；不制作安装器
  go run github.com/egoist/mygo/cmd/mygo@v0.10.0 build -platform windows/amd64 -skip-installer
  if ($LASTEXITCODE -ne 0) { throw '桌面版打包失败' }
} finally { Pop-Location }

$dist = Join-Path $desktop 'build\dist'
New-Item -ItemType Directory -Force $dist | Out-Null
$name = "agent-cli-x-desktop-v$version-x86_64-windows.exe"
$out = Join-Path $dist $name
Copy-Item -Force (Join-Path $desktop 'build\windows-amd64\agent-cli-x-desktop.exe') $out
$hash = (Get-FileHash -Algorithm SHA256 $out).Hash.ToLower()
[IO.File]::WriteAllText("$out.sha256", "$hash  $name`n")
Write-Host "$out ($([math]::Round((Get-Item $out).Length / 1MB, 1)) MB)"

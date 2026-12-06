#Requires -Version 5.1
<#
.SYNOPSIS
    Installer for asmrone-master on Windows.

.DESCRIPTION
    Downloads the release archive that matches this machine and copies the
    binary into a per-user directory that is added to PATH.

.PARAMETER Version
    Release version without the leading `v`. Defaults to the latest release.

.PARAMETER InstallDir
    Directory the binary is copied into. Defaults to
    $env:LOCALAPPDATA\Programs\asmrone-master.

.EXAMPLE
    irm https://raw.githubusercontent.com/fireinrain/asmrone-master/master/install.ps1 | iex

.EXAMPLE
    .\install.ps1 -Version 0.3.0 -InstallDir C:\Tools\bin
#>
[CmdletBinding()]
param(
    [string]$Version = "latest",
    [string]$InstallDir = (Join-Path $env:LOCALAPPDATA "Programs\asmrone-master")
)

$ErrorActionPreference = "Stop"

$Repo = "fireinrain/asmrone-master"
$Bin = "asmrone-master"

function Get-Target {
    # Use the .NET runtime identifier so ARM64 and x64 hosts are told apart even
    # when PowerShell runs emulated on ARM.
    $arch = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture
    switch ($arch) {
        "X64" { return "x86_64-pc-windows-msvc" }
        "Arm64" { return "aarch64-pc-windows-msvc" }
        default { throw "unsupported CPU architecture: $arch" }
    }
}

function Add-ToUserPath {
    param([string]$Dir)

    $current = [Environment]::GetEnvironmentVariable("Path", "User")
    $parts = @()
    if ($current) { $parts = $current -split ";" | Where-Object { $_ -ne "" } }
    if ($parts -contains $Dir) {
        Write-Host "$Dir is already on the user PATH"
        return
    }

    $updated = (@($parts) + $Dir) -join ";"
    [Environment]::SetEnvironmentVariable("Path", $updated, "User")
    $env:Path = "$env:Path;$Dir"
    Write-Host "added $Dir to the user PATH; open a new terminal to pick it up"
}

$target = Get-Target
$asset = "$Bin-$target.zip"

if ($Version -eq "latest") {
    $url = "https://github.com/$Repo/releases/latest/download/$asset"
    $label = "latest"
}
else {
    $tag = "v$($Version.TrimStart('v'))"
    $url = "https://github.com/$Repo/releases/download/$tag/$asset"
    $label = $tag
}

Write-Host "installing $Bin for $target ($label)"
Write-Host "download $url"

$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ("asmrone-" + [guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force -Path $tmp | Out-Null

try {
    $archive = Join-Path $tmp $asset
    Invoke-WebRequest -Uri $url -OutFile $archive -UseBasicParsing

    $expanded = Join-Path $tmp "expanded"
    Expand-Archive -Path $archive -DestinationPath $expanded -Force

    $binary = Join-Path (Join-Path $expanded "$Bin-$target") "$Bin.exe"
    if (-not (Test-Path $binary)) {
        throw "binary missing from archive: $Bin-$target\$Bin.exe"
    }

    New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
    Copy-Item -Path $binary -Destination (Join-Path $InstallDir "$Bin.exe") -Force

    Write-Host "installed to $(Join-Path $InstallDir "$Bin.exe")"
    Add-ToUserPath -Dir $InstallDir
}
finally {
    Remove-Item -Recurse -Force -Path $tmp -ErrorAction SilentlyContinue
}

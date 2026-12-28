# Installs Oophaga for the current user. No administrator rights needed.
#
# From an unpacked download: double-click install.cmd
# Straight from GitHub:      $env:OOPHAGA_REPO="owner/name"; irm <url of this file> | iex
$ErrorActionPreference = "Stop"
$target = Join-Path $env:LOCALAPPDATA "Oophaga"
$here = $PSScriptRoot

if (-not $here -or -not (Test-Path (Join-Path $here "oophaga.exe"))) {
    if (-not $env:OOPHAGA_REPO) { throw "Run this from the unpacked download, or set OOPHAGA_REPO=owner/name" }
    $tmp = Join-Path $env:TEMP ("oophaga-" + [guid]::NewGuid())
    New-Item -ItemType Directory $tmp | Out-Null
    Write-Host "Downloading Oophaga..."
    $url = "https://github.com/$($env:OOPHAGA_REPO)/releases/latest/download/oophaga-windows-x86_64.zip"
    Invoke-WebRequest $url -OutFile "$tmp\o.zip" -UseBasicParsing
    Expand-Archive "$tmp\o.zip" $tmp
    $here = Join-Path $tmp "oophaga-windows-x86_64"
}

Write-Host "Installing to $target..."
if (Test-Path $target) { Remove-Item -Recurse -Force $target }
Copy-Item -Recurse $here $target

$path = [Environment]::GetEnvironmentVariable("Path", "User")
if (($path -split ";") -notcontains $target) {
    [Environment]::SetEnvironmentVariable("Path", ($path.TrimEnd(";") + ";" + $target).TrimStart(";"), "User")
    Write-Host "Added Oophaga to your PATH. Open a new terminal to use it."
}
& "$target\oophaga.exe" --version
Write-Host "Done. Try: oophaga `"$target\examples\hello.ooph`""

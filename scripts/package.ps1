# Collects everything that belongs into the download in dist/lu-wallpaper.
param([string]$Target = "target/release")
$ErrorActionPreference = "Stop"

$dist = "dist/lu-wallpaper"
if (Test-Path $dist) { Remove-Item $dist -Recurse -Force }
New-Item $dist -ItemType Directory | Out-Null
foreach ($program in "lu-wallpaper.exe", "lu-wallpaper-ui.exe", "lu.exe") {
    Copy-Item "$Target/$program" $dist
}
Copy-Item "$Target/lu-screensaver.exe" "$dist/Lu Wallpaper.scr"
Copy-Item LICENSE, README.md $dist
Get-ChildItem $dist | Format-Table Name, @{ n = "MB"; e = { [math]::Round($_.Length / 1MB, 2) } }

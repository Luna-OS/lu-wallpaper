# Collects everything that belongs into the download in dist/lu-wallpaper and packs it into
# dist/lu-wallpaper-setup.exe.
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

# The program of the window with the other files behind it, see crates/lu-ui/src/setup/files.rs.
$window = "lu-wallpaper-ui.exe"
$package = [IO.Path]::GetFullPath("dist/package.zip", $PWD)
Get-ChildItem $dist -Exclude $window | Compress-Archive -DestinationPath $package -CompressionLevel Optimal -Force
$setup = [IO.File]::Create([IO.Path]::GetFullPath("dist/lu-wallpaper-setup.exe", $PWD))
foreach ($part in (Resolve-Path "$dist/$window").Path, $package) {
    $setup.Write([IO.File]::ReadAllBytes($part))
}
$setup.Write([BitConverter]::GetBytes([uint64](Get-Item $package).Length))
$setup.Write([Text.Encoding]::ASCII.GetBytes("LuSetup1"))
$setup.Dispose()
Remove-Item $package

Get-ChildItem $dist, dist/lu-wallpaper-setup.exe | Format-Table Name, @{ n = "MB"; e = { [math]::Round($_.Length / 1MB, 2) } }

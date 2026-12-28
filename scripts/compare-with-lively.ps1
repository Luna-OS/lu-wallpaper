# Runs the same video with Lively and with Lu Wallpaper and measures what the computer has to do.
# Installs the latest Lively for the current user, so only use it on a throwaway system.
param(
    [Parameter(Mandatory)][string]$Program,
    [Parameter(Mandatory)][string]$Output,
    [int]$Seconds = 15
)
$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Drawing, System.Windows.Forms

New-Item $Output -ItemType Directory -Force | Out-Null
$Output = (Resolve-Path $Output).Path
$clip = (Resolve-Path (Join-Path $PSScriptRoot "smoke/clip.mp4")).Path
$lu = (Resolve-Path "$Program/lu.exe").Path
$env:LU_WALLPAPER_DATA = Join-Path $Output "data"
$report = [System.Collections.Generic.List[string]]::new()
$report.Add("| Programm | Zustand | CPU (ein Kern) | davon dwm.exe | RAM (privat) | Prozesse |")
$report.Add("| --- | --- | ---: | ---: | ---: | ---: |")

# `-Wait` would also wait for everything that the program starts.
function Start-Program([string]$path, [string[]]$arguments, [int]$seconds = 60) {
    $process = Start-Process $path -ArgumentList $arguments -PassThru
    if (-not $process.WaitForExit($seconds * 1000)) { throw "$path $arguments does not finish" }
    Write-Host "$(Get-Date -Format T) $path $arguments"
}

function Save-Screen([string]$name) {
    $area = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $bitmap = [System.Drawing.Bitmap]::new($area.Width, $area.Height)
    $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
    $graphics.CopyFromScreen($area.Location, [System.Drawing.Point]::Empty, $area.Size)
    $graphics.Dispose(); $bitmap.Save((Join-Path $Output "$name.png")); $bitmap.Dispose()
}

function Get-Cpu($processes) {
    ($processes | ForEach-Object { $_.Refresh(); $_.TotalProcessorTime.TotalMilliseconds } | Measure-Object -Sum).Sum
}

# Everything that runs from the folder of the program, plus the window manager that shows it.
function Measure-Load([string]$name, [string]$state, [string]$folder) {
    $processes = @(Get-Process | Where-Object { $_.Path -and $_.Path.StartsWith($folder, "OrdinalIgnoreCase") })
    $dwm = @(Get-Process dwm)
    $before, $dwmBefore = (Get-Cpu $processes), (Get-Cpu $dwm)
    $end = (Get-Date).AddSeconds($Seconds)
    while ((Get-Date) -lt $end) { [System.Windows.Forms.Application]::DoEvents(); Start-Sleep -Milliseconds 100 }
    $cpu, $dwmCpu = ((Get-Cpu $processes) - $before), ((Get-Cpu $dwm) - $dwmBefore)
    $ram = ($processes | Measure-Object PrivateMemorySize64 -Sum).Sum / 1MB
    $line = "| {0} | {1} | {2:N1} % | {3:N1} % | {4:N0} MB | {5} |" -f $name, $state,
        (($cpu + $dwmCpu) / $Seconds / 10), ($dwmCpu / $Seconds / 10), $ram, $processes.Count
    Write-Host $line
    Write-Host ("    " + (($processes | ForEach-Object { "$($_.Name) $([int]($_.PrivateMemorySize64 / 1MB)) MB" }) -join ", "))
    $report.Add($line)
}

function Measure-Program([string]$name, [string]$folder) {
    (New-Object -ComObject Shell.Application).MinimizeAll()
    Start-Sleep -Seconds 10
    Save-Screen $name
    Measure-Load $name "Video läuft" $folder
    $form = [System.Windows.Forms.Form]@{ Text = "Cover"; FormBorderStyle = "None"; TopMost = $true; StartPosition = "Manual" }
    $form.Bounds = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $form.Show(); $form.Activate()
    # Lu Wallpaper frees the decoder after 20 seconds.
    foreach ($i in 1..250) { [System.Windows.Forms.Application]::DoEvents(); Start-Sleep -Milliseconds 100 }
    Measure-Load $name "Desktop verdeckt" $folder
    $form.Close(); [System.Windows.Forms.Application]::DoEvents()
}

# ---- Lu Wallpaper ---------------------------------------------------------------------------------
Start-Program $lu "set", "`"$clip`""
Measure-Program "Lu Wallpaper" (Resolve-Path $Program).Path
Start-Program $lu "quit"

# ---- Lively ---------------------------------------------------------------------------------------
$release = Invoke-RestMethod "https://api.github.com/repos/rocksdanister/lively/releases/latest" -Headers $(
    if ($env:GH_TOKEN) { @{ Authorization = "Bearer $env:GH_TOKEN" } } else { @{} })
$asset = $release.assets | Where-Object name -Like "lively_setup_*full*.exe" |
    Sort-Object { $_.name -notlike "*x64*" }, { $_.name -like "*arm*" } | Select-Object -First 1
Write-Host "Lively $($release.tag_name): $($asset.name)"
$setup = Join-Path ([System.IO.Path]::GetTempPath()) $asset.name
Invoke-WebRequest $asset.browser_download_url -OutFile $setup
$folder = Join-Path $env:LOCALAPPDATA "Programs\Lively Wallpaper"
Start-Program $setup "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/CURRENTUSER", "/DIR=`"$folder`"" 240
$lively = Join-Path $folder "Lively.exe"
Start-Process $lively
Start-Sleep -Seconds 25
Save-Screen "Lively-start"
Start-Program $lively "setwp", "--file", "`"$clip`""
Start-Sleep -Seconds 15
# The window is not needed in the background. Lively keeps running without it.
Get-Process Lively.UI* -ErrorAction SilentlyContinue | Stop-Process -Force
Measure-Program "Lively $($release.tag_name)" $folder
Get-Process | Where-Object { $_.Path -and $_.Path.StartsWith($folder, "OrdinalIgnoreCase") } | Stop-Process -Force

$cpu = (Get-CimInstance Win32_Processor | Select-Object -First 1).Name
$gpu = (Get-CimInstance Win32_VideoController).Name -join ", "
$report.Add("")
$report.Add("$((Get-CimInstance Win32_OperatingSystem).Caption), $cpu, $gpu. Video: 1080p, 30 Bilder/s.")
$report | Write-Host
if ($env:GITHUB_STEP_SUMMARY) { @("### Vergleich mit Lively", "") + $report | Add-Content $env:GITHUB_STEP_SUMMARY }
$report | Set-Content (Join-Path $Output "report.md")

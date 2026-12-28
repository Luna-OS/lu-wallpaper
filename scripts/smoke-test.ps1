# Runs the real program on a real desktop and looks at the pixels.
param(
    [Parameter(Mandatory)][string]$Program,
    [Parameter(Mandatory)][string]$Output
)
$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Drawing, System.Windows.Forms
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class Native {
    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindow(string c, string t);
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
}
"@
[Native]::SetProcessDPIAware() | Out-Null

New-Item $Output -ItemType Directory -Force | Out-Null
$Output = (Resolve-Path $Output).Path
$media = Join-Path $PSScriptRoot "smoke"
$lu = (Resolve-Path "$Program/lu.exe").Path
$env:LU_WALLPAPER_DATA = Join-Path $Output "data"
$env:LU_WALLPAPER_PIPE = "lu-wallpaper-smoke-test"
$env:LU_WALLPAPER_LOG = "debug"

$failures = [System.Collections.Generic.List[string]]::new()
$report = [System.Collections.Generic.List[string]]::new()
$report.Add("| Wallpaper | Zustand | CPU (ein Kern) | RAM daemon | RAM browser |")
$report.Add("| --- | --- | --- | --- | --- |")

function Check([bool]$ok, [string]$what) {
    Write-Host ("{0} {1}" -f ($ok ? "ok    " : "FAILED"), $what)
    if (-not $ok) { $failures.Add($what) }
}

# Also fails if a pipe stays open, for example because the background process has inherited it.
function Invoke-Lu {
    $start = [System.Diagnostics.ProcessStartInfo]::new($lu)
    foreach ($argument in $args) { $start.ArgumentList.Add($argument) }
    $start.RedirectStandardOutput = $start.RedirectStandardError = $true
    $start.StandardOutputEncoding = $start.StandardErrorEncoding = [System.Text.Encoding]::UTF8
    $process = [System.Diagnostics.Process]::Start($start)
    $text, $problem = $process.StandardOutput.ReadToEndAsync(), $process.StandardError.ReadToEndAsync()
    if (-not [System.Threading.Tasks.Task]::WaitAll(@($text, $problem), 20000)) {
        throw "lu $args does not finish (process has exited: $($process.HasExited))"
    }
    $process.WaitForExit()
    if ($process.ExitCode -ne 0) { throw "lu $args`: $($problem.Result)" }
    $text.Result.Trim()
}

function Get-Active { (Invoke-Lu status --json | ConvertFrom-Json).active | Select-Object -First 1 }

function Wait-Until([scriptblock]$condition, [int]$seconds = 30) {
    $end = (Get-Date).AddSeconds($seconds)
    while ((Get-Date) -lt $end) {
        if (& $condition) { return $true }
        Start-Sleep -Milliseconds 200
    }
    $false
}

function Save-Screen([string]$name) {
    $area = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $bitmap = [System.Drawing.Bitmap]::new($area.Width, $area.Height)
    $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
    $graphics.CopyFromScreen($area.Location, [System.Drawing.Point]::Empty, $area.Size)
    $graphics.Dispose()
    $bitmap.Save((Join-Path $Output "$name.png"))
    $bitmap
}

# Colour in the lower part of the right side: far away from icons and taskbar.
function Get-Colour($bitmap) { $bitmap.GetPixel([int]($bitmap.Width * 0.9), [int]($bitmap.Height * 0.8)) }

# Whether something is different, looked at in many places.
function Test-Moves($first, $second) {
    foreach ($x in 1..19) {
        foreach ($y in 1..8) {
            $point = [int]($first.Width * $x / 20), [int]($first.Height * $y / 10)
            if ($first.GetPixel($point[0], $point[1]) -ne $second.GetPixel($point[0], $point[1])) { return $true }
        }
    }
    $false
}

function Test-Colour($colour, [int]$r, [int]$g, [int]$b) {
    ([math]::Abs($colour.R - $r) -le 12) -and ([math]::Abs($colour.G - $g) -le 12) -and
    ([math]::Abs($colour.B - $b) -le 12)
}

function Measure-Load([string]$name, [string]$state) {
    $daemon = Get-Process lu-wallpaper
    $browser = @(Get-Process msedgewebview2 -ErrorAction SilentlyContinue)
    $before = $daemon.TotalProcessorTime.TotalMilliseconds +
        ($browser | ForEach-Object { $_.TotalProcessorTime.TotalMilliseconds } | Measure-Object -Sum).Sum
    Start-Sleep -Seconds 5
    $daemon.Refresh(); $browser | ForEach-Object { $_.Refresh() }
    $after = $daemon.TotalProcessorTime.TotalMilliseconds +
        ($browser | ForEach-Object { $_.TotalProcessorTime.TotalMilliseconds } | Measure-Object -Sum).Sum
    $cpu = ($after - $before) / 50
    $ram = $daemon.PrivateMemorySize64 / 1MB
    $web = ($browser | Measure-Object PrivateMemorySize64 -Sum).Sum / 1MB
    $report.Add(("| {0} | {1} | {2:N1} % | {3:N0} MB | {4:N0} MB |" -f $name, $state, $cpu, $ram, $web))
    $cpu
}

function Set-Wallpaper([string]$name, [string]$path) {
    Invoke-Lu set $path | Out-Null
    $ready = Wait-Until { $a = Get-Active; $a.ready -or $a.error }
    $active = Get-Active
    Check ($ready -and $active.ready) "$name starts $($active.error)"
    Start-Sleep -Seconds 1
    $active.ready
}

# ---- Preparation --------------------------------------------------------------------------------

$os = Get-CimInstance Win32_OperatingSystem
Write-Host "$($os.Caption) $($os.Version), $((Get-CimInstance Win32_VideoController).Name -join ', ')"
if (-not (Get-Process explorer -ErrorAction SilentlyContinue)) {
    Start-Process explorer
    Start-Sleep -Seconds 5
}
(New-Object -ComObject Shell.Application).MinimizeAll()
Start-Sleep -Seconds 1
(Save-Screen "0-before").Dispose()

$picture = Join-Path $Output "picture.png"
$bitmap = [System.Drawing.Bitmap]::new(1600, 1200)
$graphics = [System.Drawing.Graphics]::FromImage($bitmap)
$graphics.Clear([System.Drawing.Color]::FromArgb(200, 40, 120))
$graphics.Dispose(); $bitmap.Save($picture); $bitmap.Dispose()

try {
    Invoke-Lu start | Out-Null
    Write-Host (Invoke-Lu status)

    # ---- Picture --------------------------------------------------------------------------------
    if (Set-Wallpaper "Picture" $picture) {
        $screen = Save-Screen "1-picture"
        $colour = Get-Colour $screen
        Check (Test-Colour $colour 200 40 120) "Picture is on the desktop ($colour)"
        $screen.Dispose()
        Check ((Measure-Load "Bild" "läuft") -lt 1) "Picture needs no CPU"
    }

    # ---- GIF ------------------------------------------------------------------------------------
    if (Set-Wallpaper "GIF" (Join-Path $media "animation.gif")) {
        $screen = Save-Screen "2-gif"
        $colour = Get-Colour $screen
        Check (Test-Colour $colour 0 170 85) "GIF is on the desktop ($colour)"
        $screen.Dispose()
        Measure-Load "GIF" "läuft" | Out-Null
    }

    # ---- Video ----------------------------------------------------------------------------------
    if (Set-Wallpaper "Video" (Join-Path $media "clip.mp4")) {
        $first = Save-Screen "3-video"
        Start-Sleep -Milliseconds 1500
        $second = Save-Screen "3-video-later"
        Check (Test-Moves $first $second) "Video moves"
        $first.Dispose(); $second.Dispose()
        Measure-Load "Video 1080p30" "läuft" | Out-Null
        $shot = Join-Path $Output "3-video-own-screenshot.png"
        Invoke-Lu screenshot $shot | Out-Null
        Check (Test-Path $shot) "Video screenshot"
        # This screen is 4:3 and the video 16:9, like one video across two monitors it does not fit.
        foreach ($case in @(@("Fit", 2, $true), @("Stretch", 1, $false), @("Fill", 3, $false))) {
            Invoke-Lu prop "scaler=$($case[1])" | Out-Null
            Start-Sleep -Milliseconds 500
            $shot = Join-Path $Output "3-video-$($case[0].ToLower()).png"
            Invoke-Lu screenshot $shot | Out-Null
            $picture = [System.Drawing.Bitmap]::new($shot)
            # Nothing in the video is black.
            $bars = foreach ($y in 3, ($picture.Height - 4)) {
                $colour = $picture.GetPixel([int]($picture.Width / 2), $y)
                ($colour.R + $colour.G + $colour.B) -lt 20
            }
            $picture.Dispose()
            Check (($bars -contains $true) -eq $case[2] -and ($bars -contains $false) -ne $case[2]) `
                "Video, $($case[0]): bars at the top and bottom: $bars"
        }
        Invoke-Lu pause | Out-Null
        Start-Sleep -Seconds 1
        Check ((Measure-Load "Video 1080p30" "pausiert") -lt 1) "Paused video needs no CPU"
        Start-Sleep -Seconds 16
        Measure-Load "Video 1080p30" "pausiert > 20 s" | Out-Null
        Invoke-Lu play | Out-Null
        Start-Sleep -Seconds 2
        $first = Save-Screen "3-video-resumed"
        Start-Sleep -Milliseconds 1500
        $second = Save-Screen "3-video-resumed-later"
        Check (Test-Moves $first $second) "Video continues after the pause"
        $first.Dispose(); $second.Dispose()
    }

    # ---- Web page -------------------------------------------------------------------------------
    if (Set-Wallpaper "Web page" (Join-Path $media "web")) {
        $screen = Save-Screen "4-web"
        $colour = Get-Colour $screen
        Check (Test-Colour $colour 0 85 170) "Web page is on the desktop with its property ($colour)"
        $screen.Dispose()
        Invoke-Lu prop "background=#AA5500" | Out-Null
        Start-Sleep -Milliseconds 500
        $screen = Save-Screen "4-web-changed"
        $colour = Get-Colour $screen
        Check (Test-Colour $colour 170 85 0) "Property change arrives in the page ($colour)"
        $screen.Dispose()
        Measure-Load "Web" "läuft" | Out-Null
        Invoke-Lu pause | Out-Null
        Start-Sleep -Seconds 1
        Measure-Load "Web" "pausiert" | Out-Null
        Invoke-Lu play | Out-Null
    }

    # ---- Program --------------------------------------------------------------------------------
    # PowerShell 7 cannot create programs, the old one can.
    $app = Join-Path $Output "test-program.exe"
    $code = 'using System.Windows.Forms; static class P { [System.STAThread] static void Main() { ' +
        'Application.Run(new Form { Text = "Test", BackColor = System.Drawing.Color.FromArgb(120, 0, 200) }); } }'
    powershell -NoProfile -Command ("Add-Type -TypeDefinition '$code' -OutputType WindowsApplication " +
        "-OutputAssembly '$app' -ReferencedAssemblies System.Windows.Forms, System.Drawing") | Out-Null
    & $lu set $app 2>$null
    Check ($LASTEXITCODE -eq 2) "Program needs permission"
    Invoke-Lu set $app --allow-programs | Out-Null
    $ready = Wait-Until { $a = Get-Active; $a.ready -or $a.error }
    Check ((Get-Active).ready) "Program starts $((Get-Active).error)"
    Start-Sleep -Seconds 1
    $screen = Save-Screen "5-program"
    $colour = Get-Colour $screen
    Check (Test-Colour $colour 120 0 200) "Program is on the desktop ($colour)"
    $screen.Dispose()
    Invoke-Lu close | Out-Null
    Check (Wait-Until { -not (Get-Process test-program -ErrorAction SilentlyContinue) } 5) "Program is closed"
    Remove-Item $app -ErrorAction SilentlyContinue

    # ---- Pausing behind windows -----------------------------------------------------------------
    if (Set-Wallpaper "Video again" (Join-Path $media "clip.mp4")) {
        $form = [System.Windows.Forms.Form]@{ Text = "Cover"; WindowState = "Maximized" }
        $form.Show(); [System.Windows.Forms.Application]::DoEvents()
        Check (Wait-Until { [System.Windows.Forms.Application]::DoEvents(); (Get-Active).playback -eq "paused" } 5) "Maximised window pauses"
        $form.WindowState = "Normal"; $form.FormBorderStyle = "None"
        $form.Bounds = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
        $form.TopMost = $true; [System.Windows.Forms.Application]::DoEvents()
        Check (Wait-Until { [System.Windows.Forms.Application]::DoEvents(); (Get-Active).playback -eq "hidden" } 5) "Fullscreen window hides"
        $form.Close(); [System.Windows.Forms.Application]::DoEvents()
        Check (Wait-Until { (Get-Active).playback -eq "playing" } 5) "Continues afterwards"
    }

    # ---- Window -----------------------------------------------------------------------------------
    # The folder of the program has the same name, its window must not be mistaken for the program.
    $folder = (New-Item (Join-Path $Output "Lu Wallpaper") -ItemType Directory -Force).FullName
    Start-Process explorer $folder
    $title = if (Wait-Until { [Native]::FindWindow("CabinetWClass", "Lu Wallpaper") -ne 0 } 10) { "same title" } else { "other title" }
    Invoke-Lu ui | Out-Null
    $open = Wait-Until { (Get-Process lu-wallpaper-ui -ErrorAction SilentlyContinue).MainWindowTitle -eq "Lu Wallpaper" } 15
    Check $open "Window opens next to the folder of the program ($title)"
    Start-Sleep -Seconds 3
    (Save-Screen "8-window").Dispose()
    $ui = Get-Process lu-wallpaper-ui -ErrorAction SilentlyContinue
    Check ($null -ne $ui) "Window stays open"
    if ($ui) {
        $report.Add(("| Fenster | offen | | {0:N0} MB | |" -f ($ui.PrivateMemorySize64 / 1MB)))
        $ui.CloseMainWindow() | Out-Null
        Check (Wait-Until { -not (Get-Process lu-wallpaper-ui -ErrorAction SilentlyContinue) } 5) "Window closes"
    }

    # ---- Explorer restart -----------------------------------------------------------------------
    Get-Process explorer | Stop-Process -Force
    if (-not (Wait-Until { [Native]::FindWindow("Progman", [NullString]::Value) -ne 0 } 10)) { Start-Process explorer }
    Start-Sleep -Seconds 6
    Check (Wait-Until { (Get-Active).ready } 20) "Survives a restart of Explorer"
    (New-Object -ComObject Shell.Application).MinimizeAll()
    Start-Sleep -Seconds 1
    $first = Save-Screen "6-after-explorer"
    Start-Sleep -Milliseconds 1500
    $second = Save-Screen "6-after-explorer-later"
    Check (Test-Moves $first $second) "Video moves after the restart of Explorer"
    $first.Dispose(); $second.Dispose()

    Invoke-Lu quit | Out-Null
    Check (Wait-Until { -not (Get-Process lu-wallpaper -ErrorAction SilentlyContinue) } 5) "Quits"
    Start-Sleep -Seconds 1
    (Save-Screen "7-after-quit").Dispose()
}
catch {
    $failures.Add("$_")
    Write-Host "FAILED $_"
    (Save-Screen "9-error").Dispose()
}
finally {
    Get-Process lu-wallpaper -ErrorAction SilentlyContinue | Stop-Process -Force
    $log = Join-Path $env:LU_WALLPAPER_DATA "lu-wallpaper.log"
    if (Test-Path $log) {
        Copy-Item $log $Output
        Write-Host "---- log ----"
        Get-Content $log | Select-Object -Last 200 | Write-Host
    }
    Remove-Item $env:LU_WALLPAPER_DATA -Recurse -Force -ErrorAction SilentlyContinue
    $report | Write-Host
    if ($env:GITHUB_STEP_SUMMARY) {
        @("### Smoke test: $($os.Caption)", "") + $report + "" +
            ($failures | ForEach-Object { "- :x: $_" }) | Add-Content $env:GITHUB_STEP_SUMMARY
    }
}
if ($failures.Count) { throw "$($failures.Count) checks failed: $($failures -join '; ')" }
# Otherwise the shell returns the exit code of the last program, which was meant to fail.
exit 0

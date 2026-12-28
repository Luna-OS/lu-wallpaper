# Temporary: compares ways to present on the raised desktop.
param([string]$Program, [string]$Output)
$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Drawing, System.Windows.Forms
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class Threads {
    [DllImport("kernel32.dll")] static extern IntPtr OpenThread(uint access, bool inherit, uint id);
    [DllImport("kernel32.dll")] static extern int GetThreadDescription(IntPtr thread, out IntPtr text);
    [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr h);
    public static string Name(int id) {
        var h = OpenThread(0x0800, false, (uint)id); if (h == IntPtr.Zero) return "?";
        IntPtr text; GetThreadDescription(h, out text); CloseHandle(h);
        return Marshal.PtrToStringUni(text);
    }
}
"@
New-Item $Output -ItemType Directory -Force | Out-Null
$Output = (Resolve-Path $Output).Path
$lu = (Resolve-Path "$Program/lu.exe").Path
$env:LU_WALLPAPER_DATA = Join-Path $Output "data"
$env:LU_WALLPAPER_LOG = "debug"
$report = @("| Variante | Wallpaper | CPU Prozess | CPU dwm | Farbe | Threads |", "| --- | --- | --- | --- | --- | --- |")
(New-Object -ComObject Shell.Application).MinimizeAll()
foreach ($variant in "layered", "plain", "composition", "composition-layered") {
    $env:LU_WALLPAPER_EXPERIMENT = $variant
    Start-Process "$Program/lu-wallpaper.exe" "--background"
    Start-Sleep -Seconds 2
    foreach ($file in "animation.gif", "clip.mp4") {
        Start-Process $lu -ArgumentList "set", (Join-Path $PSScriptRoot "smoke/$file") -Wait -NoNewWindow
        Start-Sleep -Seconds 4
        $p = Get-Process lu-wallpaper; $dwm = Get-Process dwm
        $threads = @{}; $p.Threads | ForEach-Object { $threads[$_.Id] = $_.TotalProcessorTime.TotalMilliseconds }
        $a = $p.TotalProcessorTime.TotalMilliseconds; $d = ($dwm | ForEach-Object { $_.TotalProcessorTime.TotalMilliseconds } | Measure-Object -Sum).Sum
        Start-Sleep -Seconds 8
        $p.Refresh(); $dwm | ForEach-Object { $_.Refresh() }
        $cpu = ($p.TotalProcessorTime.TotalMilliseconds - $a) / 80
        $dcpu = (($dwm | ForEach-Object { $_.TotalProcessorTime.TotalMilliseconds } | Measure-Object -Sum).Sum - $d) / 80
        $top = $p.Threads | ForEach-Object { [pscustomobject]@{ Name = [Threads]::Name($_.Id); Cpu = ($_.TotalProcessorTime.TotalMilliseconds - [double]$threads[$_.Id]) / 80 } } |
            Sort-Object Cpu -Descending | Select-Object -First 5 | ForEach-Object { "{0} {1:N1}" -f ($_.Name ? $_.Name : "-"), $_.Cpu }
        $area = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
        $bitmap = [System.Drawing.Bitmap]::new($area.Width, $area.Height)
        $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
        $graphics.CopyFromScreen($area.Location, [System.Drawing.Point]::Empty, $area.Size)
        $bitmap.Save((Join-Path $Output "$variant-$file.png"))
        $c = $bitmap.GetPixel([int]($area.Width * 0.9), [int]($area.Height * 0.8))
        $report += "| {0} | {1} | {2:N1} % | {3:N1} % | {4},{5},{6} | {7} |" -f $variant, $file, $cpu, $dcpu, $c.R, $c.G, $c.B, ($top -join ", ")
        Write-Host $report[-1]
    }
    Start-Process $lu -ArgumentList "quit" -Wait -NoNewWindow
    Start-Sleep -Seconds 1
}
Get-Content (Join-Path $env:LU_WALLPAPER_DATA "lu-wallpaper.log") | Write-Host
Copy-Item (Join-Path $env:LU_WALLPAPER_DATA "lu-wallpaper.log") $Output
Remove-Item $env:LU_WALLPAPER_DATA -Recurse -Force
$report | Add-Content $env:GITHUB_STEP_SUMMARY

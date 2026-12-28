# Installs, updates and removes the program on a real desktop, like a user would.
param(
    [Parameter(Mandatory)][string]$Setup,
    [Parameter(Mandatory)][string]$Output
)
$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Drawing, System.Windows.Forms
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class SetupNative {
    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindow(string c, string t);
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
}
"@
[SetupNative]::SetProcessDPIAware() | Out-Null

New-Item $Output -ItemType Directory -Force | Out-Null
$Output = (Resolve-Path $Output).Path
$Setup = (Resolve-Path $Setup).Path
$folder = Join-Path $env:LOCALAPPDATA "Programs\Lu Wallpaper"
$data = Join-Path $env:LOCALAPPDATA "Lu Wallpaper"
$startMenu = Join-Path ([Environment]::GetFolderPath("Programs")) "Lu Wallpaper.lnk"
$desktopIcon = Join-Path ([Environment]::GetFolderPath("Desktop")) "Lu Wallpaper.lnk"
$entry = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Lu Wallpaper"
$run = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"
$files = "lu-wallpaper.exe", "lu-wallpaper-ui.exe", "lu.exe", "Lu Wallpaper.scr", "README.md", "LICENSE"
$failures = [System.Collections.Generic.List[string]]::new()

function Check([bool]$ok, [string]$what) {
    Write-Host ("{0} {1}" -f ($ok ? "ok    " : "FAILED"), $what)
    if (-not $ok) { $failures.Add($what) }
}

function Wait-Until([scriptblock]$condition, [int]$seconds = 20) {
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
    $bitmap.Dispose()
}

function Find-Window([string]$title) { [SetupNative]::FindWindow([NullString]::Value, $title) }

function Send-Enter([string]$title) {
    # WM_KEYDOWN and WM_KEYUP, with the scan code because the window looks at that.
    $window = Find-Window $title
    [SetupNative]::PostMessage($window, 0x100, 13, 0x001C0001) | Out-Null
    [SetupNative]::PostMessage($window, 0x101, 13, [IntPtr]0xC01C0001L) | Out-Null
}

# `-Wait` would also wait for the background process.
function Invoke-Program([string]$path, [string[]]$arguments) {
    $process = Start-Process $path -ArgumentList $arguments -PassThru
    if (-not $process.WaitForExit(60000)) { throw "$path $arguments does not finish" }
    $process.ExitCode
}

function Get-Autostart { (Get-ItemProperty $run)."Lu Wallpaper" }
function Test-Running([string]$name) { $null -ne (Get-Process $name -ErrorAction SilentlyContinue) }
function Test-Files { -not ($files | Where-Object { -not (Test-Path (Join-Path $folder $_)) }) }
function Test-Clean { (Get-ChildItem $folder -Force).Count -eq $files.Count }

try {
    # ---- With the window, everything at its default ---------------------------------------------
    $title = "Install Lu Wallpaper"
    Start-Process $Setup
    Check (Wait-Until { (Find-Window $title) -ne 0 }) "Setup opens"
    Start-Sleep -Seconds 3
    Save-Screen "setup-1-start"
    Send-Enter $title
    Start-Sleep -Milliseconds 1500
    Save-Screen "setup-2-working"
    Check (Wait-Until { (Test-Path $entry) -and (Test-Running "lu-wallpaper") }) "Installs and starts the program"
    Start-Sleep -Seconds 4
    Save-Screen "setup-3-done"
    Check (Test-Files) "All files are there"
    Check (Test-Clean) "Nothing else is left in the folder"
    Check (Test-Path $startMenu) "Entry in the start menu"
    Check (-not (Test-Path $desktopIcon)) "No icon on the desktop without asking for it"
    $link = (New-Object -ComObject WScript.Shell).CreateShortcut($startMenu)
    Check ($link.TargetPath -eq (Join-Path $folder "lu-wallpaper.exe")) "Entry points to the program"
    Check ((Get-Autostart) -eq "`"$folder\lu-wallpaper.exe`" --background") "Starts with Windows ($(Get-Autostart))"
    $app = Get-ItemProperty $entry
    Write-Host "       $($app.DisplayName) $($app.DisplayVersion), $($app.EstimatedSize) KB, $($app.UninstallString)"
    Check ($app.DisplayName -eq "Lu Wallpaper" -and $app.InstallLocation -eq $folder) "Is in the list of programs"
    Send-Enter $title
    Check (Wait-Until { (Find-Window "Lu Wallpaper") -ne 0 }) "Last button opens the program"
    Check (Wait-Until { (Find-Window $title) -eq 0 }) "Setup closes"
    Start-Sleep -Seconds 2
    Save-Screen "setup-4-program"

    # ---- Update while everything is running ------------------------------------------------------
    $lu = Join-Path $folder "lu.exe"
    & $lu app --startup false | Out-Null
    Check ($null -eq (Get-Autostart)) "Autostart can be turned off"
    $before = (Get-Process lu-wallpaper).Id
    Check ((Invoke-Program $Setup "--silent") -eq 0) "Silent update"
    Check (Test-Running "lu-wallpaper") "Background process runs again"
    Check ((Get-Process lu-wallpaper).Id -ne $before) "It is the new one"
    Check (-not (Test-Running "lu-wallpaper-ui")) "The old window is closed"
    Check ((Test-Files) -and (Test-Clean)) "Files have been exchanged"
    Check ($null -eq (Get-Autostart)) "Update leaves autostart alone"
    Set-ItemProperty "HKCU:\Control Panel\Desktop" "SCRNSAVE.EXE" (Join-Path $folder "Lu Wallpaper.scr")

    # ---- Remove, the library stays ---------------------------------------------------------------
    & $lu app --startup true | Out-Null
    Set-Content (Join-Path $folder "mine.txt") "not part of the program"
    $title = "Remove Lu Wallpaper"
    # What the settings of Windows do.
    Start-Process cmd -ArgumentList "/c", "start `"`" $((Get-ItemProperty $entry).UninstallString)" -WindowStyle Hidden
    Check (Wait-Until { (Find-Window $title) -ne 0 }) "Removal opens"
    Start-Sleep -Seconds 3
    Save-Screen "setup-5-remove"
    Send-Enter $title
    Check (Wait-Until { -not (Test-Path $entry) }) "Removes the program"
    Start-Sleep -Seconds 4
    Save-Screen "setup-6-removed"
    Send-Enter $title
    Check (Wait-Until { (Find-Window $title) -eq 0 }) "Removal closes"
    Check (-not (Test-Running "lu-wallpaper")) "Nothing is running any more"
    Check ((Get-ChildItem $folder).Name -eq "mine.txt") "Only the file of somebody else stays"
    Check (-not (Test-Path $startMenu)) "Start menu is clean"
    Check ($null -eq (Get-Autostart)) "Autostart is gone"
    Check ($null -eq (Get-ItemProperty "HKCU:\Control Panel\Desktop")."SCRNSAVE.EXE") "Screen saver is gone"
    Check (Test-Path (Join-Path $data "settings.json")) "Settings stay"
    Check (Wait-Until { -not (Get-ChildItem $env:TEMP -Filter "lu-wallpaper-*.exe") }) "The copy in the temporary folder is gone"
    Remove-Item $folder -Recurse

    # ---- Once more without questions, with everything ---------------------------------------------
    $other = Join-Path $env:RUNNER_TEMP "Other place"
    Check ((Invoke-Program $Setup "--silent", "--desktop-icon", "--folder", "`"$other`"") -eq 0) "Silent installation"
    $folder = Join-Path $other "Lu Wallpaper"
    Check ((Test-Files) -and (Test-Path $desktopIcon)) "Other folder, icon on the desktop"
    Invoke-Program (Join-Path $folder "lu-wallpaper-ui.exe") "--uninstall", "--silent", "--with-data" | Out-Null
    Check (Wait-Until { -not (Test-Path $folder) }) "Silent removal deletes the folder"
    Check (Wait-Until { -not (Test-Path $data) }) "Library and settings are gone, too"
    Check (-not (Test-Path $desktopIcon)) "Icon on the desktop is gone"
}
catch {
    $failures.Add("$_")
    Write-Host "FAILED $_ $($_.ScriptStackTrace)"
    Save-Screen "setup-9-error"
}
finally {
    $log = Join-Path $data "lu-wallpaper.log"
    if (Test-Path $log) { Write-Host "---- log ----"; Get-Content $log }
}
if ($failures.Count) { throw "$($failures.Count) checks failed: $($failures -join '; ')" }
exit 0

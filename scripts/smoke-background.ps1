param([string]$Executable = '', [switch]$WaitForExpiry)
$ErrorActionPreference = 'Stop'
$projectRoot = Split-Path -Parent $PSScriptRoot
if (-not $Executable) { $Executable = Join-Path $projectRoot 'target\release\rgmail.exe' }
if (Get-CimInstance Win32_Process -Filter "name = 'rgmail.exe'" | Where-Object { $_.CommandLine -match '--preview' }) { throw 'Close the existing RgMail preview first.' }
Add-Type -AssemblyName System.Drawing
Add-Type @'
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class RgMailBackgroundProbe {
    [StructLayout(LayoutKind.Sequential)] public struct Point { public int X, Y; }
    [StructLayout(LayoutKind.Sequential)] public struct Rect { public int Left, Top, Right, Bottom; }
    public delegate bool EnumProc(IntPtr h, IntPtr data);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc callback, IntPtr data);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint owner);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr h, StringBuilder text, int count);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern IntPtr GetWindowLongPtrW(IntPtr h, int index);
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int command);
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint message, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out Rect rect);
    [DllImport("user32.dll")] public static extern IntPtr WindowFromPoint(Point point);
    [DllImport("user32.dll")] public static extern IntPtr GetWindow(IntPtr window, uint command);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr window, IntPtr dc, uint flags);
    [DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);
    [DllImport("dwmapi.dll")] public static extern int DwmGetWindowAttribute(IntPtr h, int attribute, out int value, int size);
    public static IntPtr Find(uint process, bool main) {
        var result=IntPtr.Zero;
        EnumWindows((h,data)=>{
            uint owner; GetWindowThreadProcessId(h,out owner);
            if(owner!=process) return true;
            var title=new StringBuilder(256); GetWindowTextW(h,title,256);
            var text=title.ToString();
            if(main ? text=="RgMail Preview" : text.StartsWith("RgMail") && text!="RgMail Preview") { result=h; return false; }
            return true;
        },IntPtr.Zero);
        return result;
    }
}
'@
$outputDir = Join-Path $projectRoot 'target\ui-smoke'
New-Item -ItemType Directory -Path $outputDir -Force | Out-Null
$previousDpi = [RgMailBackgroundProbe]::SetThreadDpiAwarenessContext([IntPtr](-4))
# All input is addressed to this synthetic process; the hardware pointer is untouched.
# The preview's --background path hides its own window after the first paint.
# Let the GUI initialize normally so StartupInfo cannot suppress its first show.
$fixture = Start-Process -FilePath $Executable -ArgumentList @('--preview', '--preview-tray', '--background', '--preview-notification') -WindowStyle Normal -PassThru -RedirectStandardError (Join-Path $outputDir 'background-toast.log')
try {
    $main = [IntPtr]::Zero
    $popup = [IntPtr]::Zero
    for ($attempt=0; $attempt -lt 60; $attempt++) {
        $fixture.Refresh()
        if ($fixture.HasExited) { throw 'Synthetic preview exited unexpectedly.' }
        $main = [RgMailBackgroundProbe]::Find($fixture.Id, $true)
        $popup = [RgMailBackgroundProbe]::Find($fixture.Id, $false)
        if ($main -ne [IntPtr]::Zero -and $popup -ne [IntPtr]::Zero -and [RgMailBackgroundProbe]::IsWindowVisible($popup) -and -not [RgMailBackgroundProbe]::IsWindowVisible($main)) { break }
        Start-Sleep -Milliseconds 100
    }
    if ($main -eq [IntPtr]::Zero -or [RgMailBackgroundProbe]::IsWindowVisible($main)) { throw 'Background root was not hidden.' }
    if ($popup -eq [IntPtr]::Zero -or -not [RgMailBackgroundProbe]::IsWindowVisible($popup)) { throw 'New-mail popup was not visible while the root was hidden.' }
    $foreground = [RgMailBackgroundProbe]::GetForegroundWindow()
    if ($foreground -eq $main -or $foreground -eq $popup) { throw 'Background startup or notification took focus.' }
    $style = [RgMailBackgroundProbe]::GetWindowLongPtrW($popup, -20).ToInt64()
    # winit implements skip-taskbar with ITaskbarList::DeleteTab, not WS_EX_APPWINDOW.
    if (($style -band 8) -eq 0) { throw 'Notification was not placed above regular windows.' }
    Start-Sleep -Milliseconds 400
    $painted = $false
    for ($paintAttempt=0; $paintAttempt -lt 15; $paintAttempt++) {
        $rect = New-Object RgMailBackgroundProbe+Rect
        [RgMailBackgroundProbe]::GetWindowRect($popup, [ref]$rect) | Out-Null
        $bitmap = New-Object System.Drawing.Bitmap(($rect.Right-$rect.Left), ($rect.Bottom-$rect.Top))
        $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
        try {
            $dc = $graphics.GetHdc()
            try { $printed = [RgMailBackgroundProbe]::PrintWindow($popup, $dc, 2) } finally { $graphics.ReleaseHdc($dc) }
            if (-not $printed) { $graphics.CopyFromScreen($rect.Left, $rect.Top, 0, 0, $bitmap.Size) }
            $bluePixels = 0
            for ($scanY=10; $scanY -lt [Math]::Min(48,$bitmap.Height); $scanY+=2) {
                for ($scanX=10; $scanX -lt [Math]::Min(48,$bitmap.Width); $scanX+=2) {
                    $color = $bitmap.GetPixel($scanX,$scanY)
                    if ([Math]::Abs([int]$color.R-55) -lt 8 -and [Math]::Abs([int]$color.G-101) -lt 8 -and [Math]::Abs([int]$color.B-194) -lt 8) { $bluePixels++ }
                }
            }
            $painted = $bluePixels -gt 20
            $bitmap.Save((Join-Path $outputDir 'notification-card.png'), [System.Drawing.Imaging.ImageFormat]::Png)
        } finally { $graphics.Dispose(); $bitmap.Dispose() }
        if ($painted) { break }
        Start-Sleep -Milliseconds 200
    }
    if (-not $painted) {
        $point = New-Object RgMailBackgroundProbe+Point
        $point.X = [int](($rect.Left+$rect.Right)/2); $point.Y = [int](($rect.Top+$rect.Bottom)/2)
        $cloaked = 0
        [RgMailBackgroundProbe]::DwmGetWindowAttribute($popup,14,[ref]$cloaked,4) | Out-Null
        $actual = [RgMailBackgroundProbe]::WindowFromPoint($point)
        $actualOwner = [uint32]0
        [RgMailBackgroundProbe]::GetWindowThreadProcessId($actual,[ref]$actualOwner) | Out-Null
        Write-Output "Popup=$popup ownerWindow=$([RgMailBackgroundProbe]::GetWindow($popup,4)) actualAtPoint=$actual process=$((Get-Process -Id $actualOwner).ProcessName) rect=$($rect.Left),$($rect.Top),$($rect.Right),$($rect.Bottom) cloaked=$cloaked style=$style dpiPrevious=$previousDpi"
        throw 'Notification window exists but its card was not painted.'
    }
    Write-Output 'Hidden background root; visible notification without focus or taskbar button OK'
    [RgMailBackgroundProbe]::ShowWindow($main, 4) | Out-Null
    Start-Sleep -Milliseconds 250
    if (-not [RgMailBackgroundProbe]::IsWindowVisible($main)) { throw 'Preview could not be shown for close testing.' }
    [RgMailBackgroundProbe]::PostMessage($main, 0x10, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
    for ($attempt=0; $attempt -lt 30 -and [RgMailBackgroundProbe]::IsWindowVisible($main); $attempt++) { Start-Sleep -Milliseconds 100 }
    $fixture.Refresh()
    if ($fixture.HasExited -or [RgMailBackgroundProbe]::IsWindowVisible($main)) { throw 'Close did not preserve a hidden background process.' }
    Write-Output 'Close request hides root and keeps the process alive OK'
    # Exercise native viewport dismissal or expiry. Button hit testing is covered
    # by headless egui input tests, avoiding interference with the hardware pointer.
    if (-not $WaitForExpiry) { [RgMailBackgroundProbe]::PostMessage($popup, 0x10, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null }
    for ($attempt=0; $attempt -lt 120 -and [RgMailBackgroundProbe]::IsWindowVisible($popup); $attempt++) { Start-Sleep -Milliseconds 100 }
    $fixture.Refresh()
    if ($fixture.HasExited) { throw 'Notification dismissal exited the background process.' }
    if ([RgMailBackgroundProbe]::IsWindowVisible($popup) -or [RgMailBackgroundProbe]::IsWindowVisible($main)) {
        throw "Notification dismissal: popupVisible=$([RgMailBackgroundProbe]::IsWindowVisible($popup)), mainVisible=$([RgMailBackgroundProbe]::IsWindowVisible($main))"
    }
    Write-Output "Notification dismissal/expiry leaves mail running hidden OK (expiry=$WaitForExpiry)"
} finally {
    $fixture.Refresh()
    # This fixture intentionally intercepts WM_CLOSE, so terminate only the preview we created.
    if (-not $fixture.HasExited) { Stop-Process -Id $fixture.Id; $fixture.WaitForExit(5000) | Out-Null }
    if ($previousDpi -ne [IntPtr]::Zero) { [RgMailBackgroundProbe]::SetThreadDpiAwarenessContext($previousDpi) | Out-Null }
}

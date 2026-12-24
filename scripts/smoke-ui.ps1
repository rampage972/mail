param([string]$Executable = '', [string]$Scenario = 'inbox', [switch]$FeatureChecks, [switch]$MailboxChecks)
$ErrorActionPreference = 'Stop'
$projectRoot = Split-Path -Parent $PSScriptRoot
if (-not $Executable) { $Executable = Join-Path $projectRoot 'target\release\rgmail.exe' }
if (Get-CimInstance Win32_Process -Filter "name = 'rgmail.exe'" | Where-Object { $_.CommandLine -match '--preview' }) { throw 'Close the existing RgMail preview before running the UI smoke check.' }
$outputDir = Join-Path $projectRoot 'target\ui-smoke'
New-Item -ItemType Directory -Path $outputDir -Force | Out-Null
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
Add-Type @'
using System;
using System.Runtime.InteropServices;
using System.Collections.Generic;
using System.Text;
public static class RgMailProbe {
    [DllImport("user32.dll", EntryPoint="SendMessageW")] public static extern IntPtr MenuHandle(IntPtr window, uint msg, IntPtr w, IntPtr l);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetMenuStringW(IntPtr menu, uint item, StringBuilder text, int length, uint flags);
    [StructLayout(LayoutKind.Sequential)] public struct Rect { public int Left, Top, Right, Bottom; }
    [StructLayout(LayoutKind.Sequential)] public struct Point { public int X, Y; }
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out Rect r);
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern void SwitchToThisWindow(IntPtr h, bool altTab);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint msg, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] public static extern bool MoveWindow(IntPtr h, int x, int y, int width, int height, bool repaint);
    [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
    [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h, ref Point p);
    [DllImport("user32.dll")] public static extern bool GetCursorPos(out Point p);
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern void mouse_event(uint flags, uint x, uint y, uint data, UIntPtr extra);
    public delegate bool EnumProc(IntPtr h, IntPtr data);
    [DllImport("user32.dll")] public static extern bool EnumChildWindows(IntPtr parent, EnumProc callback, IntPtr data);
    [DllImport("user32.dll", EntryPoint="SendMessageW", CharSet=CharSet.Unicode)] public static extern IntPtr ReadText(IntPtr h, uint msg, IntPtr w, StringBuilder text);
    [DllImport("user32.dll", EntryPoint="SendMessageW", CharSet=CharSet.Unicode)] public static extern IntPtr WriteText(IntPtr h, uint msg, IntPtr w, string text);
    public static bool SetSavePath(IntPtr dialog, string path) {
        var found=IntPtr.Zero;
        EnumChildWindows(dialog,(h,data)=>{
            var cls=new StringBuilder(256); GetClassName(h,cls,256);
            if(cls.ToString()=="Edit") {
                var value=new StringBuilder(512); ReadText(h,0x000D,(IntPtr)512,value);
                if(value.ToString()=="Ke-hoach.csv") { found=h; return false; }
            }
            return true;
        },IntPtr.Zero);
        if(found==IntPtr.Zero) return false;
        WriteText(found,0x000C,IntPtr.Zero,path);
        return true;
    }
    public static bool SetOpenPaths(IntPtr dialog, string paths) {
        var found=IntPtr.Zero;
        EnumChildWindows(dialog,(h,data)=>{
            var cls=new StringBuilder(256); GetClassName(h,cls,256);
            if(cls.ToString()=="Edit" && IsWindowVisible(h)) { found=h; return false; }
            return true;
        },IntPtr.Zero);
        if(found==IntPtr.Zero) return false;
        WriteText(found,0x000C,IntPtr.Zero,paths);
        return true;
    }
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    public static string[] InspectChildren(IntPtr parent) {
        var rows = new List<string>();
        EnumChildWindows(parent, (h, data) => {
            var cls=new StringBuilder(512); GetClassName(h,cls,512);
            Rect r; GetWindowRect(h,out r);
            rows.Add(h + " class=" + cls + " visible=" + IsWindowVisible(h) + " rect=" + r.Left + "," + r.Top + "," + r.Right + "," + r.Bottom);
            return true;
        }, IntPtr.Zero);
        return rows.ToArray();
    }
    public static IntPtr FindDialog(uint processId) {
        var found=IntPtr.Zero;
        EnumWindows((h,data)=>{
            uint owner; GetWindowThreadProcessId(h,out owner);
            var cls=new StringBuilder(512); GetClassName(h,cls,512);
            if(owner==processId && cls.ToString()=="#32770" && IsWindowVisible(h)) { found=h; return false; }
            return true;
        },IntPtr.Zero);
        return found;
    }
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc callback, IntPtr data);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint owner);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder text, int n);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassName(IntPtr h, StringBuilder text, int n);
    public static string[] Inspect(uint processId) {
        var rows = new List<string>();
        EnumWindows((h, data) => {
            uint owner; GetWindowThreadProcessId(h, out owner);
            if(owner == processId) {
                var title=new StringBuilder(512); var cls=new StringBuilder(512);
                GetWindowText(h,title,512); GetClassName(h,cls,512);
                rows.Add(h + " title=" + title + " class=" + cls + " minimized=" + IsIconic(h));
            }
            return true;
        }, IntPtr.Zero);
        return rows.ToArray();
    }
    public static IntPtr FindContentWindow(uint processId) {
        var found = IntPtr.Zero;
        EnumWindows((h, data) => {
            uint owner; GetWindowThreadProcessId(h, out owner);
            if(owner == processId) {
                var title=new StringBuilder(512); GetWindowText(h,title,512);
                if(title.ToString() == "RgMail Preview") { found=h; return false; }
            }
            return true;
        }, IntPtr.Zero);
        return found;
    }
}
'@
function Click-MailWindow([IntPtr]$Handle, [int]$X, [int]$Y) {
    if ([RgMailProbe]::GetForegroundWindow() -ne $Handle) { throw 'Preview lost focus; input check cancelled.' }
    $point = New-Object RgMailProbe+Point
    $point.X = $X; $point.Y = $Y
    [RgMailProbe]::ClientToScreen($Handle, [ref]$point) | Out-Null
    [RgMailProbe]::SetCursorPos($point.X, $point.Y) | Out-Null
    Start-Sleep -Milliseconds 100
    [RgMailProbe]::mouse_event(2, 0, 0, 0, [UIntPtr]::Zero)
    Start-Sleep -Milliseconds 100
    [RgMailProbe]::mouse_event(4, 0, 0, 0, [UIntPtr]::Zero)
    Start-Sleep -Milliseconds 350
}
function Find-MailControl([IntPtr]$Handle, [string]$Name) {
    $root = [System.Windows.Automation.AutomationElement]::FromHandle($Handle)
    $condition = New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty, $Name)
    for ($queryAttempt = 0; $queryAttempt -lt 20; $queryAttempt++) {
        $element = $root.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $condition)
        if ($element -and -not $element.Current.IsOffscreen) { return $element }
        Start-Sleep -Milliseconds 150
    }
    throw "Visible control not found: $Name"
}
function Click-MailControl([IntPtr]$Handle, [string]$Name) {
    $element = Find-MailControl $Handle $Name
    $bounds = $element.Current.BoundingRectangle
    $origin = New-Object RgMailProbe+Point
    [RgMailProbe]::ClientToScreen($Handle, [ref]$origin) | Out-Null
    Click-MailWindow $Handle ([int]($bounds.X + $bounds.Width/2 - $origin.X)) ([int]($bounds.Y + $bounds.Height/2 - $origin.Y))
}
function Save-PreviewAttachment([IntPtr]$Handle, [int]$ProcessId) {
    $savePath = Join-Path $outputDir ("attachment-" + [Guid]::NewGuid().ToString('N') + '.csv')
    Click-MailControl $Handle 'Tải xuống'
    $dialog = [IntPtr]::Zero
    for ($dialogAttempt = 0; $dialogAttempt -lt 40; $dialogAttempt++) {
        $dialog = [RgMailProbe]::FindDialog($ProcessId)
        if ($dialog -ne [IntPtr]::Zero) { break }
        Start-Sleep -Milliseconds 150
    }
    if ($dialog -eq [IntPtr]::Zero) { throw 'Save attachment dialog did not open.' }
    $filenameSet = $false
    for ($editorAttempt = 0; $editorAttempt -lt 30 -and -not $filenameSet; $editorAttempt++) {
        $filenameSet = [RgMailProbe]::SetSavePath($dialog, $savePath)
        if (-not $filenameSet) { Start-Sleep -Milliseconds 150 }
    }
    if (-not $filenameSet) { throw 'Save dialog filename editor was not found.' }
    [RgMailProbe]::PostMessage($dialog, 0x0111, [IntPtr]1, [IntPtr]::Zero) | Out-Null
    $expected = "Công việc,Thời gian`r`nHọp nhóm,09:00`r`n"
    $savedExactly = $false
    for ($saveAttempt = 0; $saveAttempt -lt 50 -and -not $savedExactly; $saveAttempt++) {
        if (Test-Path -LiteralPath $savePath) {
            try { $savedExactly = [System.IO.File]::ReadAllText($savePath) -ceq $expected } catch { }
        }
        if (-not $savedExactly) { Start-Sleep -Milliseconds 100 }
    }
    if (-not $savedExactly) { throw 'The attachment was not saved with its exact original bytes.' }
    Write-Output 'Attachment Save As: exact preview bytes saved OK'
    [RgMailProbe]::SetForegroundWindow($Handle) | Out-Null
}
function Test-FolderTree([IntPtr]$Handle) {
    $null = Find-MailControl $Handle '2026'
    $parent = Find-MailControl $Handle 'Dự án'
    $bounds = $parent.Current.BoundingRectangle
    $origin = New-Object RgMailProbe+Point
    [RgMailProbe]::ClientToScreen($Handle, [ref]$origin) | Out-Null
    $arrowX = [int]($bounds.Left - 9 - $origin.X)
    $arrowY = [int]($bounds.Y + $bounds.Height/2 - $origin.Y)
    Click-MailWindow $Handle $arrowX $arrowY
    $root = [System.Windows.Automation.AutomationElement]::FromHandle($Handle)
    $condition = New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty, '2026')
    $child = $root.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $condition)
    if ($child -and -not $child.Current.IsOffscreen) { throw 'Collapsed folder branch still shows its child.' }
    Click-MailWindow $Handle $arrowX $arrowY
    $null = Find-MailControl $Handle '2026'
    Write-Output 'Folder tree: collapse and expand OK'
}
function Drag-MailControl([IntPtr]$Handle, [string]$Source, [string]$Target) {
    $sourceBounds = (Find-MailControl $Handle $Source).Current.BoundingRectangle
    $targetBounds = (Find-MailControl $Handle $Target).Current.BoundingRectangle
    if ([RgMailProbe]::GetForegroundWindow() -ne $Handle) { throw 'Preview lost focus; drag cancelled.' }
    $sourceX = [int]($sourceBounds.X + $sourceBounds.Width/2)
    $sourceY = [int]($sourceBounds.Y + $sourceBounds.Height/2)
    $targetX = [int]($targetBounds.X + $targetBounds.Width/2)
    $targetY = [int]($targetBounds.Y + $targetBounds.Height/2)
    [RgMailProbe]::SetCursorPos($sourceX, $sourceY) | Out-Null
    Start-Sleep -Milliseconds 150
    [RgMailProbe]::mouse_event(2, 0, 0, 0, [UIntPtr]::Zero)
    try {
        Start-Sleep -Milliseconds 150
        for ($step = 1; $step -le 15; $step++) {
            if ([RgMailProbe]::GetForegroundWindow() -ne $Handle) { throw 'Preview lost focus during drag.' }
            [RgMailProbe]::SetCursorPos([int]($sourceX + ($targetX-$sourceX)*$step/15), [int]($sourceY + ($targetY-$sourceY)*$step/15)) | Out-Null
            Start-Sleep -Milliseconds 40
        }
        Start-Sleep -Milliseconds 200
        Save-MailWindow $Handle 'label-drop-hover'
    } finally {
        [RgMailProbe]::mouse_event(4, 0, 0, 0, [UIntPtr]::Zero)
    }
    Start-Sleep -Milliseconds 500
}
function Test-MailboxActions([IntPtr]$Handle) {
    $mail = 'Mai Nguyễn; Kế hoạch cho tuần làm việc mới; Chưa đọc'
    $team = 'Đội ngũ sản phẩm; Cập nhật thiết kế — một trải nghiệm email đơn giản hơn; Chưa đọc'
    $calendar = 'Lịch công việc; Nhắc lịch: họp nhóm lúc 09:00 ngày mai; Đã đọc'
    $null = Find-MailControl $Handle 'Còn 240.3 MB / 700.0 MB'
    Drag-MailControl $Handle $mail '2026'
    Assert-MailAbsent $Handle $mail
    Click-MailControl $Handle '2026'
    $null = Find-MailControl $Handle $mail
    Click-MailControl $Handle 'Hộp thư đến (1)'
    Assert-MailAbsent $Handle $mail
    Click-MailControl $Handle 'Chọn thư: Cập nhật thiết kế — một trải nghiệm email đơn giản hơn'
    Click-MailControl $Handle 'Chọn thư: Nhắc lịch: họp nhóm lúc 09:00 ngày mai'
    $read = Find-MailControl $Handle 'Đánh dấu đã đọc'
    $delete = Find-MailControl $Handle 'Xoá'
    if ($read.Current.BoundingRectangle.Height -lt 36 -or $delete.Current.BoundingRectangle.Height -lt 36) { throw 'Selection actions are too small.' }
    Save-MailWindow $Handle 'selection-actions'
    Drag-MailControl $Handle $team 'Dự án'
    Assert-MailAbsent $Handle $team
    Assert-MailAbsent $Handle $calendar
    Click-MailControl $Handle 'Dự án'
    $null = Find-MailControl $Handle $team
    $null = Find-MailControl $Handle $calendar
    Click-MailControl $Handle 'Chọn thư: Cập nhật thiết kế — một trải nghiệm email đơn giản hơn'
    Click-MailControl $Handle 'Di chuyển tới'
    $root = [System.Windows.Automation.AutomationElement]::FromHandle($Handle)
    $condition = New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty, '2026')
    $targets = @($root.FindAll([System.Windows.Automation.TreeScope]::Descendants, $condition) | Where-Object { -not $_.Current.IsOffscreen })
    $menuTarget = $targets | Sort-Object { $_.Current.BoundingRectangle.X } | Select-Object -Last 1
    $bounds = $menuTarget.Current.BoundingRectangle
    $origin = New-Object RgMailProbe+Point
    [RgMailProbe]::ClientToScreen($Handle, [ref]$origin) | Out-Null
    Click-MailWindow $Handle ([int]($bounds.X + $bounds.Width/2 - $origin.X)) ([int]($bounds.Y + $bounds.Height/2 - $origin.Y))
    $null = Find-MailControl $Handle 'Bản xem trước · đã chuyển 1 thư'
    Assert-MailAbsent $Handle $team
    Click-MailControl $Handle '2026'
    $null = Find-MailControl $Handle $team
    $null = Find-MailControl $Handle $mail
    Save-MailWindow $Handle 'moved-mail-and-quota'
    Write-Output 'Mailbox actions: single/group moves, source/cache removal, move menu, quota and action sizes OK'
}
function Assert-MailAbsent([IntPtr]$Handle, [string]$Name) {
    Start-Sleep -Milliseconds 300
    $root = [System.Windows.Automation.AutomationElement]::FromHandle($Handle)
    $condition = New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty, $Name)
    $matches = @($root.FindAll([System.Windows.Automation.TreeScope]::Descendants, $condition) | Where-Object { -not $_.Current.IsOffscreen })
    if ($matches.Count) { throw "Moved mail still visible in source: $Name" }
}
function Save-MailWindow([IntPtr]$Handle, [string]$Name) {
    $rect = New-Object RgMailProbe+Rect
    [RgMailProbe]::GetWindowRect($Handle, [ref]$rect) | Out-Null
    $bitmap = New-Object System.Drawing.Bitmap(($rect.Right-$rect.Left), ($rect.Bottom-$rect.Top))
    $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
    try {
        $graphics.CopyFromScreen($rect.Left, $rect.Top, 0, 0, $bitmap.Size)
        $bitmap.Save((Join-Path $outputDir "$Name.png"), [System.Drawing.Imaging.ImageFormat]::Png)
        Write-Output "$Name screenshot: $($bitmap.Width)x$($bitmap.Height)"
    } finally { $graphics.Dispose(); $bitmap.Dispose() }
}
function Assert-FormattedMail([string]$Name, [int]$ContentLeft = 550) {
    # The preview HTML contains a red heading. Its pixels prove that HTML was
    # rendered, rather than just checking that an empty WebView HWND exists.
    $bitmap = [System.Drawing.Bitmap]::FromFile((Join-Path $outputDir "$Name.png"))
    try {
        $redPixels = 0
        for ($scanY = 200; $scanY -lt ($bitmap.Height - 50); $scanY += 2) {
            for ($scanX = $ContentLeft; $scanX -lt ($bitmap.Width - 20); $scanX += 2) {
                $pixel = $bitmap.GetPixel($scanX, $scanY)
                if ($pixel.R -gt 130 -and $pixel.G -lt 80 -and $pixel.B -lt 80) { $redPixels++ }
            }
        }
        if ($redPixels -lt 40) { throw "Formatted HTML was not rendered in $Name ($redPixels red pixels)." }
        Write-Output "${Name}: formatted HTML visible OK"
    } finally { $bitmap.Dispose() }
}
$arguments = switch ($Scenario) {
    'empty' { @('--preview-empty') }
    'error' { @('--preview-error') }
    'background' { @('--preview', '--background') }
    default { @('--preview') }
}
# This is an interactive UI preview. Starting a GUI with SW_HIDE can suppress
# its first show command and invalidate repaint/close checks in the harness.
$cursorBefore = New-Object RgMailProbe+Point
[RgMailProbe]::GetCursorPos([ref]$cursorBefore) | Out-Null
$appProcess = Start-Process -FilePath $Executable -ArgumentList $arguments -WindowStyle Normal -PassThru -RedirectStandardError (Join-Path $outputDir "$Scenario.log")
$failure = $null
try {
    for ($attempt = 0; $attempt -lt 40; $attempt++) {
        $appProcess.Refresh()
        if ($appProcess.HasExited) { throw "RgMail exited with code $($appProcess.ExitCode)" }
        if ([RgMailProbe]::FindContentWindow($appProcess.Id) -ne [IntPtr]::Zero) { break }
        Start-Sleep -Milliseconds 250
    }
    $window = [RgMailProbe]::FindContentWindow($appProcess.Id)
    if ($window -eq 0) { throw 'No RgMail window found.' }
    # Debug builds also have a console and may not support WaitForInputIdle.
    try { $appProcess.WaitForInputIdle(10000) | Out-Null } catch { }
    Start-Sleep -Seconds 2
    $appProcess.Refresh()
    $window = [RgMailProbe]::FindContentWindow($appProcess.Id)
    if ($window -eq 0) { throw 'No settled RgMail window found.' }
    if ($Scenario -eq 'background') {
        for ($attempt = 0; $attempt -lt 20 -and [RgMailProbe]::IsWindowVisible($window); $attempt++) { Start-Sleep -Milliseconds 250 }
        if ([RgMailProbe]::IsWindowVisible($window)) {
            Get-CimInstance Win32_Process -Filter "ProcessId = $($appProcess.Id)" | Select-Object CommandLine | Format-List
            [RgMailProbe]::Inspect($appProcess.Id) | Write-Output
            throw 'Background startup did not hide the window.'
        }
        Write-Output 'Background startup: hidden from taskbar, process remains alive OK'
    } else {
        [RgMailProbe]::ShowWindow($window, 9) | Out-Null
        [RgMailProbe]::SetForegroundWindow($window) | Out-Null
        if ([RgMailProbe]::GetForegroundWindow() -ne $window) { [RgMailProbe]::SwitchToThisWindow($window, $true) }
        [RgMailProbe]::MoveWindow($window, 50, 50, 1196, 799, $true) | Out-Null
        Start-Sleep -Seconds 1
        if ($Scenario -ne 'sidebar-tray' -and [RgMailProbe]::GetForegroundWindow() -ne $window) {
            $foreground=[RgMailProbe]::GetForegroundWindow(); $owner=[uint32]0
            [RgMailProbe]::GetWindowThreadProcessId($foreground,[ref]$owner) | Out-Null
            Write-Output "Preview target=$window process=$($appProcess.Id); foreground=$foreground owner=$owner"
            [RgMailProbe]::Inspect($appProcess.Id) | Write-Output
            throw 'Preview is not foreground; screen capture cancelled.'
        }
        if ($Scenario -ne 'sidebar-tray') { Save-MailWindow $window $Scenario }
        if ($Scenario -eq 'sidebar-tray') {
            (Find-MailControl $window '◀').GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
            $null = Find-MailControl $window '▶'
            (Find-MailControl $window '▶').GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
            $null = Find-MailControl $window 'Soạn thư'
            # Simulate the tray callback on the preview HWND only.
            [RgMailProbe]::PostMessage($window, 0x8015, [IntPtr]1, [IntPtr]0x205) | Out-Null
            Start-Sleep -Milliseconds 500
            $root = [System.Windows.Automation.AutomationElement]::RootElement
            $condition = New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::ProcessIdProperty, $appProcess.Id)
            $menu = $root.FindAll([System.Windows.Automation.TreeScope]::Children, $condition) |
                Where-Object { $_.Current.ClassName -eq '#32768' } | Select-Object -First 1
            if (-not $menu) { throw 'Preview tray menu missing' }
            $popup = [IntPtr]$menu.Current.NativeWindowHandle
            $handle = [RgMailProbe]::MenuHandle($popup, 0x1e1, [IntPtr]::Zero, [IntPtr]::Zero)
            $label = New-Object System.Text.StringBuilder 128
            [RgMailProbe]::GetMenuStringW($handle, 2, $label, 128, 0x400) | Out-Null
            if ($label.ToString() -ne 'Kiểm tra cập nhật') { throw "Unexpected menu item: $label" }
            [RgMailProbe]::PostMessage($popup, 0x102, [IntPtr]0x6b, [IntPtr]1) | Out-Null
            $null = Find-MailControl $window 'Phiên bản & cập nhật'
            Write-Output 'Update settings visible'
            Write-Output 'Sidebar toggles and tray update settings OK'
        } elseif ($Scenario -eq 'compose') {
            Click-MailControl $window 'Soạn thư'
            $null = Find-MailControl $window 'Cc — Bản sao'
            $null = Find-MailControl $window 'Bcc — Bản sao ẩn'
            if ((Find-MailControl $window 'Gửi thư').Current.IsEnabled) { throw 'Preview must never send email.' }
            Click-MailControl $window 'Đính kèm tệp…'
            $dialog = [IntPtr]::Zero
            for ($i=0; $i -lt 40; $i++) {
                $dialog = [RgMailProbe]::FindDialog($appProcess.Id)
                if ($dialog -ne [IntPtr]::Zero) { break }
                Start-Sleep -Milliseconds 100
            }
            if ($dialog -eq [IntPtr]::Zero) { throw 'Open attachment dialog did not appear.' }
            [RgMailProbe]::PostMessage($dialog, 0x0111, [IntPtr]2, [IntPtr]::Zero) | Out-Null
            Start-Sleep -Milliseconds 500
            $first = Join-Path $outputDir 'compose-report.txt'
            $second = Join-Path $outputDir 'compose-data.bin'
            [IO.File]::WriteAllText($first, 'Synthetic attachment only')
            [IO.File]::WriteAllBytes($second, [byte[]](0,255,128))
            Click-MailControl $window 'Đính kèm tệp…'
            $set = $false
            for ($i=0; $i -lt 40; $i++) {
                $dialog = [RgMailProbe]::FindDialog($appProcess.Id)
                if ($dialog -ne [IntPtr]::Zero) {
                    $set = [RgMailProbe]::SetOpenPaths($dialog, ('"' + $first + '" "' + $second + '"'))
                    if ($set) { break }
                }
                Start-Sleep -Milliseconds 150
            }
            if (-not $set) { throw 'Open dialog filename editor not found.' }
            [RgMailProbe]::PostMessage($dialog, 0x0111, [IntPtr]1, [IntPtr]::Zero) | Out-Null
            Start-Sleep -Seconds 1
            $null = Find-MailControl $window 'compose-report.txt (0.0 KiB)'
            $null = Find-MailControl $window 'compose-data.bin (0.0 KiB)'
            Save-MailWindow $window 'compose-attachments'
            Click-MailControl $window 'Gỡ'
            $null = Find-MailControl $window 'compose-data.bin (0.0 KiB)'
            [RgMailProbe]::MoveWindow($window, 50, 50, 820, 640, $true) | Out-Null
            Start-Sleep -Milliseconds 500
            $null = Find-MailControl $window 'Gửi thư'
            Save-MailWindow $window 'compose-compact'
            Write-Output 'Compose: Cc/Bcc, disabled preview sending, native multi-file picker, cancel, attachment removal and compact layout OK'
        } elseif ($MailboxChecks) {
            Test-MailboxActions $window
        } elseif ($Scenario -eq 'inbox') {
            Click-MailControl $window 'Mai Nguyễn; Kế hoạch cho tuần làm việc mới; Chưa đọc'
            Start-Sleep -Seconds 8
            Save-MailWindow $window 'reader'
            Assert-FormattedMail 'reader'
            Click-MailControl $window 'Lịch công việc; Nhắc lịch: họp nhóm lúc 09:00 ngày mai; Đã đọc'
            $null = Find-MailControl $window 'Nhắc lịch: họp nhóm lúc 09:00 ngày mai'
            Click-MailControl $window 'Mai Nguyễn; Kế hoạch cho tuần làm việc mới; Đã đọc'
            Start-Sleep -Milliseconds 750
            Save-MailWindow $window 'reader-switched'
            Assert-FormattedMail 'reader-switched'
            Click-MailControl $window 'Văn bản'
            Save-MailWindow $window 'plain'
            if ([RgMailProbe]::InspectChildren($window) -match 'class=WRY_WEBVIEW visible=True') { throw 'HTML viewer still visible in text mode.' }
            Click-MailControl $window 'Định dạng gốc'
            Start-Sleep -Milliseconds 750
            Save-MailWindow $window 'reader-restored'
            Assert-FormattedMail 'reader-restored'
            if ($FeatureChecks) {
                Save-PreviewAttachment $window $appProcess.Id
                Test-FolderTree $window
                Click-MailControl $window 'Xoá'
                $null = Find-MailControl $window 'Chọn thư để đọc'
                Click-MailControl $window 'Thùng rác'
                Click-MailControl $window 'Mai Nguyễn; Kế hoạch cho tuần làm việc mới; Đã đọc'
                Start-Sleep -Milliseconds 750
                Save-MailWindow $window 'trash-reader'
                Assert-FormattedMail 'trash-reader'
                Click-MailControl $window 'Xoá'
                $null = Find-MailControl $window 'Xoá vĩnh viễn'
                Save-MailWindow $window 'delete-confirmation'
                if ([RgMailProbe]::InspectChildren($window) -match 'class=WRY_WEBVIEW visible=True') { throw 'HTML viewer overlaps delete confirmation.' }
                Click-MailControl $window 'Huỷ'
                Click-MailControl $window 'Xoá'
                Click-MailControl $window 'Xoá vĩnh viễn'
                $null = Find-MailControl $window 'Không có thư trong danh sách hiện tại'
                Write-Output 'Delete: move to Trash, cancel permanent delete, confirm permanent delete OK'
                Click-MailControl $window 'Hộp thư đến (1)'
                Click-MailControl $window 'Đội ngũ sản phẩm; Cập nhật thiết kế — một trải nghiệm email đơn giản hơn; Chưa đọc'
                Start-Sleep -Milliseconds 750
            }
            Click-MailControl $window 'Cài đặt ứng dụng'
            Save-MailWindow $window 'settings'
            if ([RgMailProbe]::InspectChildren($window) -match 'class=WRY_WEBVIEW visible=True') { throw 'HTML viewer overlaps settings.' }
            [RgMailProbe]::PostMessage($window, 0x100, [IntPtr]27, [IntPtr]::Zero) | Out-Null
            [RgMailProbe]::PostMessage($window, 0x101, [IntPtr]27, [IntPtr]::Zero) | Out-Null
            [RgMailProbe]::MoveWindow($window, 50, 50, 820, 640, $true) | Out-Null
            Start-Sleep -Milliseconds 500
            Save-MailWindow $window 'compact'
            Assert-FormattedMail 'compact' 200
        }
    }
} catch {
    $failure = $_
    throw
} finally {
    [RgMailProbe]::SetCursorPos($cursorBefore.X, $cursorBefore.Y) | Out-Null
    if (-not $appProcess.HasExited) {
        $window = [RgMailProbe]::FindContentWindow($appProcess.Id)
        if ($window -ne [IntPtr]::Zero) {
            [RgMailProbe]::ShowWindow($window, 9) | Out-Null
            [RgMailProbe]::PostMessage($window, 0x10, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
        }
        if (-not $appProcess.WaitForExit(5000)) {
            Stop-Process -Id $appProcess.Id
            if (-not $failure) { throw 'Preview did not close after WM_CLOSE; the fixture was terminated.' }
        }
    }
}

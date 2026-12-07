param([string]$Executable)
$ErrorActionPreference='Stop'
$projectRoot=Split-Path -Parent $PSScriptRoot
if(-not $Executable){$Executable=Join-Path $projectRoot 'dist\RgMail\rgmail.exe'}
$outputDir=Join-Path $projectRoot 'target\ui-inspect'
New-Item -ItemType Directory -Path $outputDir -Force | Out-Null
Add-Type -AssemblyName System.Drawing,UIAutomationClient,UIAutomationTypes
Add-Type @'
using System;
using System.Text;
using System.Runtime.InteropServices;
public static class RgInspect {
 public delegate bool EnumProc(IntPtr h,IntPtr d);
 [StructLayout(LayoutKind.Sequential)]public struct Rect{public int Left,Top,Right,Bottom;}
 [DllImport("user32.dll")]public static extern bool EnumWindows(EnumProc cb,IntPtr d);
 [DllImport("user32.dll")]public static extern uint GetWindowThreadProcessId(IntPtr h,out uint p);
 [DllImport("user32.dll",CharSet=CharSet.Unicode)]public static extern int GetWindowText(IntPtr h,StringBuilder s,int n);
 [DllImport("user32.dll")]public static extern bool GetWindowRect(IntPtr h,out Rect r);
 [DllImport("user32.dll")]public static extern bool MoveWindow(IntPtr h,int x,int y,int w,int height,bool repaint);
 [DllImport("user32.dll")]public static extern bool PrintWindow(IntPtr h,IntPtr dc,uint flags);
 [DllImport("user32.dll")]public static extern bool PostMessage(IntPtr h,uint m,IntPtr w,IntPtr l);
 public static IntPtr Find(uint pid){var result=IntPtr.Zero;EnumWindows((h,d)=>{uint owner;GetWindowThreadProcessId(h,out owner);if(owner==pid){var title=new StringBuilder(256);GetWindowText(h,title,256);if(title.ToString()=="RgMail Preview"){result=h;return false;}}return true;},IntPtr.Zero);return result;}
}
'@
function Save-Preview([IntPtr]$Handle,[string]$Name){
 $rect=New-Object RgInspect+Rect
 [RgInspect]::GetWindowRect($Handle,[ref]$rect)|Out-Null
 $bitmap=New-Object Drawing.Bitmap(($rect.Right-$rect.Left),($rect.Bottom-$rect.Top))
 $graphics=[Drawing.Graphics]::FromImage($bitmap);$dc=$graphics.GetHdc()
 try{$ok=[RgInspect]::PrintWindow($Handle,$dc,2)}finally{$graphics.ReleaseHdc($dc)}
 try{if(-not $ok){throw 'PrintWindow failed.'};$bitmap.Save((Join-Path $outputDir "$Name.png"),[Drawing.Imaging.ImageFormat]::Png);Write-Output "$Name captured"}finally{$graphics.Dispose();$bitmap.Dispose()}
}
function Invoke-PreviewButton([string]$Name,[switch]$Contains){
 $elements=$script:automationRoot.FindAll([Windows.Automation.TreeScope]::Descendants,[Windows.Automation.Condition]::TrueCondition)
 foreach($element in $elements){
  $current=$element.Current
  if($current.IsEnabled -and (($Contains -and $current.Name.Contains($Name)) -or (-not $Contains -and $current.Name -eq $Name))){
   $pattern=$null
   if($element.TryGetCurrentPattern([Windows.Automation.InvokePattern]::Pattern,[ref]$pattern)){$pattern.Invoke();Start-Sleep -Milliseconds 500;Write-Output "Invoked: $Name";return}
  }
 }
 throw "No enabled invoke control: $Name"
}
$app=Start-Process -FilePath $Executable -ArgumentList '--preview' -WindowStyle Normal -PassThru
try{
 $window=[IntPtr]::Zero
 for($attempt=0;$attempt -lt 60;$attempt++){$window=[RgInspect]::Find($app.Id);if($window -ne [IntPtr]::Zero){break};if($app.HasExited){throw 'Preview exited.'};Start-Sleep -Milliseconds 200}
 if($window -eq [IntPtr]::Zero){throw 'No preview window.'}
 $app.WaitForInputIdle(10000)|Out-Null
 [RgInspect]::MoveWindow($window,40,40,1200,820,$true)|Out-Null
 Start-Sleep -Seconds 1
 $script:automationRoot=[Windows.Automation.AutomationElement]::FromHandle($window)
 Save-Preview $window 'inbox'
 Invoke-PreviewButton 'Kế hoạch cho tuần làm việc mới' -Contains
 Start-Sleep -Seconds 3
 Save-Preview $window 'html-reader'
 Invoke-PreviewButton 'Cài đặt'
 Save-Preview $window 'settings'
 Invoke-PreviewButton 'Đóng'
 Invoke-PreviewButton 'Đã gửi'
 Save-Preview $window 'sent-folder'
}finally{
 if(-not $app.HasExited){$window=[RgInspect]::Find($app.Id);if($window -ne [IntPtr]::Zero){[RgInspect]::PostMessage($window,0x10,[IntPtr]::Zero,[IntPtr]::Zero)|Out-Null};if(-not $app.WaitForExit(5000)){Stop-Process -Id $app.Id;throw 'Preview required forced cleanup.'}}
}

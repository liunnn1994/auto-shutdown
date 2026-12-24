param([ValidateSet('Main','Minimize','Progress','Later','Shutdown','Cancel')][string]$Mode = 'Main')
$WindowTitle = if ($Mode -in @('Main','Minimize')) { 'NSH regression - MAIN_WINDOW_TITLE' } else { 'NSH regression - COUNTDOWN_TITLE' }
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes,System.Drawing
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public class NshCapture {
    [StructLayout(LayoutKind.Sequential)] public struct Point { public int X, Y; }
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindowW(IntPtr className, string title);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr hwnd, IntPtr hdc, uint flags);
    [DllImport("user32.dll")] public static extern IntPtr SendMessageW(IntPtr hwnd, uint msg, UIntPtr wp, IntPtr lp);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern bool GetCursorPos(out Point point);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);
    [DllImport("user32.dll")] public static extern void mouse_event(uint flags, uint dx, uint dy, uint data, UIntPtr extra);
}
'@
[NshCapture]::SetThreadDpiAwarenessContext([IntPtr](-4)) | Out-Null
$uia = [System.Windows.Automation.AutomationElement]
$until = [DateTime]::UtcNow.AddSeconds(10)
do {
    $handle = [NshCapture]::FindWindowW([IntPtr]::Zero, $WindowTitle)
    if ($handle -and [NshCapture]::IsWindowVisible($handle)) {
        $root = $uia::FromHandle($handle)
        if ($root) { break }
    }
    Start-Sleep -Milliseconds 100
} while ([DateTime]::UtcNow -lt $until)
if (!$root) { throw 'NSH test window not found' }
function Find-Control([string]$Name) {
    $until = [DateTime]::UtcNow.AddSeconds(5)
    do {
        $element = $root.FindFirst([System.Windows.Automation.TreeScope]::Descendants,
            [System.Windows.Automation.PropertyCondition]::new($uia::NameProperty, $Name))
        if ($element) { return $element }
        Start-Sleep -Milliseconds 100
    } while ([DateTime]::UtcNow -lt $until)
    throw "Missing native control: $Name"
}
function Press([string]$Name) {
    if ($root.Current.IsOffscreen) { throw "Test window hidden before action: $Name" }
    $element = Find-Control $Name
    $element.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
    Start-Sleep -Milliseconds 200
}
function Set-Field([string]$Name, [string]$Value) {
    $condition = [System.Windows.Automation.AndCondition]::new(
        [System.Windows.Automation.PropertyCondition]::new($uia::NameProperty, $Name),
        [System.Windows.Automation.PropertyCondition]::new($uia::IsValuePatternAvailableProperty, $true))
    $field = $root.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $condition)
    if (!$field) { throw "Missing editable input: $Name" }
    $field.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).SetValue($Value)
    Start-Sleep -Milliseconds 100
}
function Save-Screenshot([string]$Name) {
$bounds = $root.Current.BoundingRectangle
$image = [System.Drawing.Bitmap]::new([int]$bounds.Width, [int]$bounds.Height)
$graphics = [System.Drawing.Graphics]::FromImage($image)
try {
    $dc = $graphics.GetHdc()
    try {
        if (![NshCapture]::PrintWindow([IntPtr]$root.Current.NativeWindowHandle, $dc, 2)) { throw 'Cannot capture native window' }
    } finally { $graphics.ReleaseHdc($dc) }
    $image.Save((Join-Path $PSScriptRoot "../target/$Name"))
} finally { $graphics.Dispose(); $image.Dispose() }
}
if ($Mode -eq 'Minimize') {
    # Find HTMINBUTTON via the window's real hit test, then click it with mouse
    # input. Do not substitute SC_MINIMIZE: NSH's caption handler bypasses it.
    $hwnd = [IntPtr]$root.Current.NativeWindowHandle
    [NshCapture]::SetForegroundWindow($hwnd) | Out-Null
    $bounds = $root.Current.BoundingRectangle
    $x = $y = $null
    :scan foreach ($py in ([int]$bounds.Top + 10)..([int]$bounds.Top + 60)) {
        for ($px = [int]$bounds.Right - 1; $px -gt $bounds.Right - 250; $px -= 3) {
            $packed = ($px -band 0xffff) -bor (($py -band 0xffff) -shl 16)
            if ([NshCapture]::SendMessageW($hwnd, 0x84, [UIntPtr]::Zero, [IntPtr]$packed).ToInt64() -eq 8) {
                $x = $px; $y = $py
                break scan
            }
        }
    }
    if ($null -eq $x) { throw 'Actual NSH minimize button not found' }
    $cursor = [NshCapture+Point]::new()
    [NshCapture]::GetCursorPos([ref]$cursor) | Out-Null
    try {
        if (![NshCapture]::SetCursorPos($x, $y)) { throw 'Cannot move pointer to caption button' }
        Start-Sleep -Milliseconds 100
        [NshCapture]::mouse_event(0x0002, 0, 0, 0, [UIntPtr]::Zero)
        [NshCapture]::mouse_event(0x0004, 0, 0, 0, [UIntPtr]::Zero)
        $until = [DateTime]::UtcNow.AddSeconds(5)
        while ([NshCapture]::IsWindowVisible($hwnd) -and [DateTime]::UtcNow -lt $until) {
            Start-Sleep -Milliseconds 50
        }
        if ([NshCapture]::IsWindowVisible($hwnd)) { throw "Caption minimize did not hide the window to tray (iconic=$([NshCapture]::IsIconic($hwnd)), click=$x,$y)" }
    } finally { [NshCapture]::SetCursorPos($cursor.X, $cursor.Y) | Out-Null }
    Write-Output 'Actual NSH caption minimize button hides the window to tray.'
    exit 0
}
if ($Mode -ne 'Main') {
    Find-Control '心跳失联警告' | Out-Null
    $progress = Find-Control '关机倒计时进度'
    $range = $progress.GetCurrentPattern([System.Windows.Automation.RangeValuePattern]::Pattern)
    $initial = $range.Current.Value
    Start-Sleep -Seconds 2
    if ($range.Current.Value -ge $initial) { throw "Countdown display is frozen: $initial -> $($range.Current.Value)" }
    if ($Mode -eq 'Progress') {
        Write-Output 'Countdown accessibility progress advances during the native modal loop.'
        exit 0
    }
    Save-Screenshot 'ui-countdown.png'
    $label = @{ Later = '稍后关机 (30s)'; Shutdown = '立即关机'; Cancel = '取消关机' }[$Mode]
    Press $label
    Write-Output "Test-only countdown button passed: $label"
    exit 0
}
Find-Control '配置' | Out-Null
Save-Screenshot 'ui-collapsed.png'
$switch = Find-Control '开机启动'
$switchCondition = [System.Windows.Automation.PropertyCondition]::new($uia::IsTogglePatternAvailableProperty, $true)
$switch = $root.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $switchCondition)
$toggle = $switch.GetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern)
$toggle.Toggle()
Start-Sleep -Milliseconds 200
if ($toggle.Current.ToggleState -ne [System.Windows.Automation.ToggleState]::On) { throw 'Autostart switch did not update' }
$toggle.Toggle()
Start-Sleep -Milliseconds 200
if ($toggle.Current.ToggleState -ne [System.Windows.Automation.ToggleState]::Off) { throw 'Autostart switch did not restore' }
Press '配置'
Set-Field '失联超时（秒）' '0'
$numericCondition = [System.Windows.Automation.AndCondition]::new(
    [System.Windows.Automation.PropertyCondition]::new($uia::NameProperty, '失联超时（秒）'),
    [System.Windows.Automation.PropertyCondition]::new($uia::IsValuePatternAvailableProperty, $true))
$numeric = $root.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $numericCondition)
if ($numeric.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).Current.Value -ne '1') { throw 'Invalid numeric input was accepted' }
# Numeric editors reject invalid keystrokes; blank is editable but cannot be saved.
Set-Field '失联超时（秒）' '' 
Press '保存'
Find-Control '请输入大于 0 的整数（最大 4294967295 秒）。' | Out-Null
Set-Field '失联超时（秒）' '1'
Set-Field '关机倒计时（秒）' '15'
Press '保存'
Find-Control '配置未修改。' | Out-Null
$addressCondition = [System.Windows.Automation.AndCondition]::new(
    [System.Windows.Automation.PropertyCondition]::new($uia::NameProperty, '广播设备标识'),
    [System.Windows.Automation.PropertyCondition]::new($uia::IsValuePatternAvailableProperty, $true))
function Wait-DeviceAddress([string]$stage) {
    $deadline = [DateTime]::UtcNow.AddSeconds(5)
    do {
        $address = $root.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $addressCondition)
        if ($address) {
            $value = $address.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).Current.Value
            if ($value -eq 'radio://123456') { return }
        }
        Start-Sleep -Milliseconds 50
    } while ([DateTime]::UtcNow -lt $deadline)
    throw "Device address $stage was '$value'"
}
Set-Field '广播设备标识' 'radio://123456'
Wait-DeviceAddress 'before collapse'
Press '配置'
Press '配置'
Wait-DeviceAddress 'after reopening'
Press '启动监控'
Find-Control '等待首次有效心跳' | Out-Null
Press '测试'
Find-Control '测试中…' | Out-Null
# This only targets the test binary, whose monitor and shutdown boundary are disabled.
$root.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition) |
    ForEach-Object { [pscustomobject]@{ Name = $_.Current.Name; Type = $_.Current.ControlType.ProgrammaticName; Enabled = $_.Current.IsEnabled } } |
    ConvertTo-Json | Set-Content -Encoding utf8 (Join-Path $PSScriptRoot '../target/ui-controls.json')
Save-Screenshot "ui-main.png"
Write-Output 'Native accessibility, configuration validation, unchanged save, target input and action buttons passed.'

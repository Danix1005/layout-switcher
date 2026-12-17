<#
.SYNOPSIS
    Увімкнути (або вимкнути) фонове стеження за чернетками релізів: tools\sign-watch.ps1 при вході у Windows.

.DESCRIPTION
    Реєструє завдання Планувальника «layout-switcher sign-watch» для поточного користувача (без вікна, при вході) і
    одразу його запускає. Якщо завдання створити не можна — кладе запуск в «Автозавантаження». Права адміністратора
    не потрібні.

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File tools\install-sign-watch.ps1

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File tools\install-sign-watch.ps1 -Uninstall
#>
[CmdletBinding()]
param([switch]$Uninstall)

$ErrorActionPreference = "Stop"
$taskName = "layout-switcher sign-watch"
$watch = Join-Path $PSScriptRoot "sign-watch.ps1"
$user = "$env:USERDOMAIN\$env:USERNAME"
$startup = Join-Path ([Environment]::GetFolderPath("Startup")) "layout-switcher-sign-watch.cmd"
$conhost = Join-Path $env:SystemRoot "System32\conhost.exe"
# conhost --headless: PowerShell без вікна (і без вікна Windows Terminal); повідомлення сторожа показуються як звичайно.
$cmdArgs = "--headless powershell.exe -NoProfile -ExecutionPolicy Bypass -File `"$watch`""

function Stop-Watchers {
    Get-CimInstance Win32_Process -Filter "Name = 'powershell.exe'" |
        Where-Object { $_.ProcessId -ne $PID -and $_.CommandLine -like "*\sign-watch.ps1*" -and $_.CommandLine -notlike "*-Test*" } |
        ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
}

if ($Uninstall) {
    Unregister-ScheduledTask -TaskName $taskName -Confirm:$false -ErrorAction SilentlyContinue
    if (Test-Path $startup) { Remove-Item $startup -Force }
    Stop-Watchers
    Write-Host "Стеження за чернетками вимкнено."
    exit 0
}

if (-not (Test-Path $watch)) { Write-Host "Нема $watch" -ForegroundColor Red; exit 1 }
Stop-Watchers

$how = ""
try {
    $action = New-ScheduledTaskAction -Execute $conhost -Argument $cmdArgs -WorkingDirectory $PSScriptRoot
    $trigger = New-ScheduledTaskTrigger -AtLogOn -User $user
    $principal = New-ScheduledTaskPrincipal -UserId $user -LogonType Interactive -RunLevel Limited
    $settings = New-ScheduledTaskSettingsSet -ExecutionTimeLimit ([TimeSpan]::Zero) -AllowStartIfOnBatteries `
        -DontStopIfGoingOnBatteries -MultipleInstances IgnoreNew
    Register-ScheduledTask -TaskName $taskName -Action $action -Trigger $trigger -Principal $principal -Settings $settings `
        -Description "layout-switcher: пропонує підписати нову чернетку релізу (tools\sign-watch.ps1)" -Force | Out-Null
    if (Test-Path $startup) { Remove-Item $startup -Force }
    Start-ScheduledTask -TaskName $taskName
    $how = "завдання Планувальника «$taskName»"
} catch {
    Write-Host "Завдання Планувальника не створилось ($($_.Exception.Message)) — додаю в «Автозавантаження»." -ForegroundColor Yellow
    [IO.File]::WriteAllText($startup, "@start `"`" `"$conhost`" $cmdArgs`r`n", [Text.Encoding]::ASCII)
    Start-Process -FilePath $conhost -ArgumentList $cmdArgs -WorkingDirectory $PSScriptRoot
    $how = "«Автозавантаження» ($startup)"
}

Start-Sleep -Seconds 5
$log = Join-Path $PSScriptRoot "sign-watch.log"
Write-Host "Увімкнено: $how."
if (Test-Path $log) {
    Write-Host "Останні записи sign-watch.log:"
    Get-Content $log -Tail 3 -Encoding UTF8 | ForEach-Object { Write-Host "  $_" }
}
Write-Host "Перевірити вікно нагадування: powershell -ExecutionPolicy Bypass -File `"$watch`" -Test"

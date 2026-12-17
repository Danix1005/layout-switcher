<#
.SYNOPSIS
    Стежити за чернетками релізів layout-switcher і пропонувати їх підписати.

.DESCRIPTION
    Працює у фоні: запускається при вході у Windows (встановлює tools\install-sign-watch.ps1). Раз на 10 хв питає
    GitHub, чи є чернетка релізу з усіма файлами. Коли є — показує вікно «Підписати й опублікувати?»:
      «Так» — відкриває вікно з tools\sign-release.ps1 (SafeNet попросить PIN), потім показує, чим закінчилось;
      «Ні»  — нагадає через годину.
    Без вашого «Так» нічого не підписує й не викладає. Протокол — tools\sign-watch.log.

.PARAMETER Test
    Перевірити вікно: показати його для вигаданої версії; «Так» запускає check-sign-env.ps1 (нічого не підписує,
    PIN не питає).

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File tools\sign-watch.ps1 -Test
#>
[CmdletBinding()]
param(
    [string]$Repo = "Danix1005/layout-switcher",
    [int]$EveryMinutes = 10,
    [int]$RemindMinutes = 60,
    [switch]$Test
)

$ErrorActionPreference = "Continue"
# Програми, встановлені вже після входу у Windows (gh), — щоб їх теж було видно.
$env:Path = (@([Environment]::GetEnvironmentVariable("Path", "Machine"), [Environment]::GetEnvironmentVariable("Path", "User"), $env:Path) |
    Where-Object { $_ }) -join ";"
$env:GH_NO_UPDATE_NOTIFIER = "1"
$env:GH_PROMPT_DISABLED = "1"
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing

$logPath = Join-Path $PSScriptRoot "sign-watch.log"
$signScript = Join-Path $PSScriptRoot "sign-release.ps1"
$checkScript = Join-Path $PSScriptRoot "check-sign-env.ps1"

function Log([string]$text) {
    try {
        if ((Test-Path $logPath) -and (Get-Item $logPath).Length -gt 1MB) { Move-Item $logPath "$logPath.1" -Force }
        Add-Content -LiteralPath $logPath -Value ("{0:yyyy-MM-dd HH:mm:ss}  {1}" -f (Get-Date), $text) -Encoding UTF8
    } catch { }
}

# Вікно поверх усіх: у фонового процесу нема свого вікна, і без власника повідомлення могло б сховатися за іншими.
function Show-Box([string]$text, [string]$buttons = "OK", [string]$icon = "Information") {
    $owner = New-Object System.Windows.Forms.Form
    $owner.TopMost = $true
    $owner.ShowInTaskbar = $false
    $owner.FormBorderStyle = [System.Windows.Forms.FormBorderStyle]::None
    $owner.Opacity = 0
    $owner.StartPosition = [System.Windows.Forms.FormStartPosition]::CenterScreen
    $owner.Size = New-Object System.Drawing.Size(1, 1)
    $owner.Show()
    $owner.Activate()
    try {
        $r = [System.Windows.Forms.MessageBox]::Show($owner, $text, "layout-switcher — підпис релізу",
            [System.Windows.Forms.MessageBoxButtons]$buttons, [System.Windows.Forms.MessageBoxIcon]$icon)
        return "$r"
    } finally {
        $owner.Close()
        $owner.Dispose()
    }
}

function Ask-Text([string]$name, [string]$tag, [string]$commit) {
    $short = if ($commit.Length -ge 7) { $commit.Substring(0, 7) } else { $commit }
    return "Нова версія готова до підпису: $name ($tag, коміт $short).`n`n" +
        "Підключіть токен і натисніть «Так» — відкриється вікно підпису, SafeNet попросить PIN. " +
        "Після підпису реліз буде опубліковано, і програма на комп'ютерах запропонує оновлення.`n`n" +
        "«Ні» — нагадаю через $RemindMinutes хв."
}

# Окреме видиме вікно PowerShell зі скриптом; чекаємо, поки закінчиться, і повертаємо код виходу.
function Run-Window([string]$script, [string[]]$more) {
    $argv = @("-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "`"$script`"") + $more
    $p = Start-Process -FilePath "powershell.exe" -ArgumentList $argv -WorkingDirectory $PSScriptRoot -PassThru -Wait
    return $p.ExitCode
}

# Чернетки: тег, назва, коміт, кількість файлів. (У --jq без подвійних лапок — Windows PowerShell 5.1 їх губить.)
function Get-Drafts {
    $jq = '.[] | select(.draft) | [.tag_name, .name, .target_commitish, (.assets | length)] | @tsv'
    $out = @(& gh api "repos/$Repo/releases?per_page=10" --jq $jq 2>&1 | ForEach-Object { "$_" })
    if ($LASTEXITCODE -ne 0) { throw ("gh api: " + ($out -join " ").Trim()) }
    foreach ($line in $out) {
        $f = $line -split "`t"
        if ($f.Count -ge 4) {
            [pscustomobject]@{ Tag = $f[0]; Name = $f[1]; Commit = $f[2]; Assets = [int]$f[3] }
        }
    }
}

if ($Test) {
    $r = Show-Box ("ПЕРЕВІРКА — так виглядатиме нагадування. «Так» запустить лише перевірку готовності (без підпису).`n`n" +
        (Ask-Text "layout-switcher 0.0.0" "v0.0.0" "0000000")) "YesNo" "Question"
    Log "test: відповідь $r"
    if ($r -eq "Yes") {
        $code = Run-Window $checkScript @()
        Log "test: check-sign-env код $code"
        Show-Box "Перевірку завершено. Звіт — tools\sign-check.txt." | Out-Null
    }
    exit 0
}

# Лише один сторож на користувача.
$created = $false
$mutex = New-Object System.Threading.Mutex($true, "Local\layout-switcher-sign-watch", [ref]$created)
if (-not $created) { exit 0 }

Log "старт: pid $PID, перевірка раз на $EveryMinutes хв"
$nextAsk = @{}
$lastError = ""
$first = $true
while ($true) {
    try {
        $drafts = @(Get-Drafts)
        if ($lastError) { Log "GitHub знову відповідає"; $lastError = "" }
        if ($first) { Log "перша перевірка: чернеток $($drafts.Count)"; $first = $false }
        foreach ($d in $drafts) {
            if ($d.Assets -lt 3) { continue } # GitHub ще викладає файли
            if ($nextAsk.ContainsKey($d.Tag) -and (Get-Date) -lt $nextAsk[$d.Tag]) { continue }
            Log "чернетка $($d.Tag) (коміт $($d.Commit)): питаю"
            $r = Show-Box (Ask-Text $d.Name $d.Tag $d.Commit) "YesNo" "Question"
            if ($r -ne "Yes") {
                $nextAsk[$d.Tag] = (Get-Date).AddMinutes($RemindMinutes)
                Log "чернетка $($d.Tag): пізніше"
                continue
            }
            Log "чернетка $($d.Tag): підписую"
            $code = Run-Window $signScript @("-Version", $d.Tag.TrimStart("v"))
            Log "чернетка $($d.Tag): sign-release код $code"
            if ($code -eq 0) {
                Show-Box "$($d.Tag) підписано й опубліковано. Програма на комп'ютерах запропонує оновлення протягом доби." | Out-Null
            } else {
                $nextAsk[$d.Tag] = (Get-Date).AddMinutes($RemindMinutes)
                Show-Box "Підписати $($d.Tag) не вдалося (код $code). Подробиці — tools\sign-release.log. Нагадаю через $RemindMinutes хв." "OK" "Warning" | Out-Null
            }
        }
    } catch {
        $msg = "$($_.Exception.Message)"
        if ($msg -ne $lastError) { Log "помилка: $msg"; $lastError = $msg }
    }
    Start-Sleep -Seconds ($EveryMinutes * 60)
}

<#
.SYNOPSIS
    Перевірити, чи готовий цей комп'ютер підписати й опублікувати реліз layout-switcher.

.DESCRIPTION
    Нічого не змінює, не підписує й не викладає, PIN не питає. Перевіряє: GitHub CLI (встановлено, увійшов, бачить
    чернетку релізу), signtool, сертифікат підпису коду (токен), службу смарт-карток і SafeNet, доступ до сервера
    позначок часу DigiCert і GitHub. Звіт — на екрані й у файлі tools\sign-check.txt поруч зі скриптом.

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File tools\check-sign-env.ps1
#>
[CmdletBinding()]
param([string]$Repo = "Danix1005/layout-switcher")

$ErrorActionPreference = "Continue"
# Програми, встановлені вже після відкриття цього вікна (winget install GitHub.cli), — щоб їх теж було видно.
$env:Path = (@([Environment]::GetEnvironmentVariable("Path", "Machine"), [Environment]::GetEnvironmentVariable("Path", "User"), $env:Path) |
    Where-Object { $_ }) -join ";"
$report = Join-Path $PSScriptRoot "sign-check.txt"
$lines = New-Object System.Collections.Generic.List[string]
$problems = New-Object System.Collections.Generic.List[string]

function Log([string]$text) { Write-Host $text; $lines.Add($text) }
function Ok([string]$text) { Log "  [OK]  $text" }
function Bad([string]$text) { Log "  [!!]  $text"; $problems.Add($text) }

# Зовнішня програма: код виходу й увесь вивід текстом (stderr теж), без винятків.
function Run([string]$exe, [string[]]$argv) {
    try {
        $out = & $exe @argv 2>&1 | ForEach-Object { "$_" }
        return @{ Code = $LASTEXITCODE; Out = (($out | Where-Object { $_ }) -join "`n") }
    } catch {
        return @{ Code = -1; Out = $_.Exception.Message }
    }
}

Log "Перевірка підпису релізу — $(Get-Date -Format 'yyyy-MM-dd HH:mm:ss'), комп'ютер $env:COMPUTERNAME, користувач $env:USERNAME"
Log "PowerShell $($PSVersionTable.PSVersion) ($($PSVersionTable.PSEdition)); політика виконання: $(Get-ExecutionPolicy)"
$self = Join-Path $PSScriptRoot "sign-release.ps1"
if (Test-Path $self) {
    Log "sign-release.ps1: $((Get-FileHash -Algorithm SHA256 -LiteralPath $self).Hash.Substring(0, 16))…"
} else {
    Bad "поруч нема sign-release.ps1"
}

# ── 1. GitHub CLI ──
Log ""
Log "1. GitHub CLI"
$gh = Get-Command gh -ErrorAction SilentlyContinue
if (-not $gh) {
    Bad "gh не встановлено: winget install GitHub.cli (потім відкрийте нове вікно PowerShell і gh auth login)"
} else {
    $v = Run "gh" @("--version")
    $first = ($v.Out -split "`n")[0]
    Ok "$first ($($gh.Source))"
    if ($first -match 'gh version (\d+)\.(\d+)') {
        if ([int]$Matches[1] -lt 2 -or ([int]$Matches[1] -eq 2 -and [int]$Matches[2] -lt 29)) {
            Bad "gh застарий (потрібен 2.29+ для --latest): winget upgrade GitHub.cli"
        }
    }
    $att = Run "gh" @("attestation", "verify", "--help")
    if ($att.Out -match "--source-digest") {
        Ok "gh уміє перевіряти походження збірки (gh attestation verify)"
    } else {
        Bad "gh застарий для перевірки походження збірки: winget upgrade GitHub.cli"
    }
    $auth = Run "gh" @("auth", "status")
    if ($auth.Code -eq 0) {
        $who = ($auth.Out -split "`n" | Where-Object { $_ -match "Logged in|account" } | Select-Object -First 1)
        Ok "увійшов у GitHub: $($who.Trim())"
        $scopes = ($auth.Out -split "`n" | Where-Object { $_ -match "scopes" } | Select-Object -First 1)
        if ($scopes) { Log "        $($scopes.Trim())" }
        $rel = Run "gh" @("api", "repos/$Repo/releases?per_page=5", "--jq", ".[] | [.tag_name, .draft] | @tsv")
        if ($rel.Code -ne 0) {
            Bad "не вдалося прочитати релізи $Repo : $($rel.Out)"
        } else {
            $drafts = @($rel.Out -split "`n" | Where-Object { $_ -match "`ttrue$" } | ForEach-Object { ($_ -split "`t")[0] })
            if ($drafts.Count -gt 0) {
                Ok "бачить чернетку релізу: $($drafts -join ', ')"
                $view = Run "gh" @("release", "view", $drafts[0], "--repo", $Repo, "--json", "isDraft", "--jq", ".isDraft")
                if ($view.Code -eq 0 -and $view.Out.Trim() -eq "true") {
                    Ok "gh release view бачить її як чернетку"
                } else {
                    Bad "gh release view $($drafts[0]) не спрацював: $($view.Out)"
                }
            } else {
                Ok "доступ до релізів є; чернеток зараз нема (усе опубліковано — це нормально)"
            }
        }
    } else {
        Bad "gh не увійшов у GitHub: виконайте gh auth login (GitHub.com, HTTPS, браузер)"
        Log "        $($auth.Out -replace "`n", "`n        ")"
    }
}

# ── 2. signtool ──
Log ""
Log "2. signtool"
$signtool = $null
$cmd = Get-Command signtool.exe -ErrorAction SilentlyContinue
if ($cmd) { $signtool = $cmd.Source }
if (-not $signtool) {
    foreach ($root in @("${env:ProgramFiles(x86)}\Windows Kits\10\bin", "$env:ProgramFiles\Windows Kits\10\bin")) {
        if (-not (Test-Path $root)) { continue }
        $found = Get-ChildItem -Path $root -Recurse -Filter signtool.exe -ErrorAction SilentlyContinue |
            Where-Object { $_.FullName -match '\\x64\\' } | Sort-Object FullName -Descending | Select-Object -First 1
        if ($found) { $signtool = $found.FullName; break }
    }
}
if ($signtool) {
    Ok "$signtool (версія $((Get-Item $signtool).VersionInfo.FileVersion))"
} else {
    Bad "signtool.exe не знайдено ні в PATH, ні в Windows Kits\10\bin\*\x64 — скажіть, де він у вас лежить"
}

# ── 3. Сертифікат ──
Log ""
Log "3. Сертифікат підпису коду"
$now = Get-Date
$certs = @()
foreach ($store in @("Cert:\CurrentUser\My", "Cert:\LocalMachine\My")) {
    $certs += @(Get-ChildItem $store -CodeSigningCert -ErrorAction SilentlyContinue | ForEach-Object {
        [pscustomobject]@{ Store = $store; Cert = $_ }
    })
}
if ($certs.Count -eq 0) {
    Bad "сертифіката підпису коду з закритим ключем не видно. Вставте токен, запустіть SafeNet Authentication Client і повторіть."
} else {
    foreach ($c in $certs) {
        $x = $c.Cert
        $state = if ($x.NotAfter -lt $now) { "ПРОСТРОЧЕНИЙ" } elseif ($x.NotBefore -gt $now) { "ще не чинний" } else { "чинний" }
        Log ("  - {0}" -f $x.Subject)
        Log ("      видав: {0}" -f $x.Issuer)
        Log ("      відбиток: {0}; {1}: {2:yyyy-MM-dd} — {3:yyyy-MM-dd}; сховище: {4}" -f $x.Thumbprint, $state, $x.NotBefore, $x.NotAfter, $c.Store)
    }
    $valid = @($certs | Where-Object { $_.Store -eq "Cert:\CurrentUser\My" -and $_.Cert.NotAfter -gt $now -and $_.Cert.NotBefore -lt $now })
    if ($valid.Count -eq 1) {
        Ok "скрипт підпису візьме цей сертифікат сам ($($valid[0].Cert.Thumbprint))"
    } elseif ($valid.Count -gt 1) {
        Bad "чинних сертифікатів кілька — запускайте sign-release.ps1 з -Thumbprint <відбиток потрібного>"
    } else {
        Bad "у «Особисті» поточного користувача нема чинного сертифіката підпису коду"
    }
}

# ── 4. Смарт-картка й SafeNet ──
Log ""
Log "4. Токен"
$scard = Get-Service -Name SCardSvr -ErrorAction SilentlyContinue
if ($scard) { Log "  служба смарт-карток (SCardSvr): $($scard.Status)" }
$sac = Get-Service | Where-Object { $_.Name -like "SAC*" -or $_.DisplayName -like "*SafeNet*" }
if ($sac) { $sac | ForEach-Object { Log "  служба: $($_.DisplayName) — $($_.Status)" } } else { Log "  служб SafeNet не видно (якщо токен працює — це не страшно)" }
$proc = Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.ProcessName -like "SAC*" }
if ($proc) { Log "  запущено: $(($proc | ForEach-Object ProcessName | Sort-Object -Unique) -join ', ')" }
$readers = @(Get-PnpDevice -PresentOnly -ErrorAction SilentlyContinue | Where-Object { $_.Class -in @("SmartCardReader", "SmartCard") })
if ($readers.Count -gt 0) {
    $readers | ForEach-Object { Log "  пристрій: $($_.FriendlyName) ($($_.Class), $($_.Status))" }
} else {
    Log "  зчитувачів смарт-карток не видно (токен не вставлено?)"
}

# ── 5. Мережа ──
Log ""
Log "5. Мережа"
foreach ($t in @(@("timestamp.digicert.com", 80), @("github.com", 443), @("api.github.com", 443), @("uploads.github.com", 443),
        @("tuf-repo-cdn.sigstore.dev", 443), @("tuf-repo.github.com", 443))) {
    $ok = $false
    try {
        $tcp = New-Object Net.Sockets.TcpClient
        $iar = $tcp.BeginConnect($t[0], $t[1], $null, $null)
        $ok = $iar.AsyncWaitHandle.WaitOne(5000) -and $tcp.Connected
        $tcp.Close()
    } catch { $ok = $false }
    if ($ok) { Ok "$($t[0]):$($t[1]) доступний" } else { Bad "$($t[0]):$($t[1]) недоступний (проксі чи фаєрвол?)" }
}

# ── Підсумок ──
Log ""
if ($problems.Count -eq 0) {
    Log "ПІДСУМОК: усе готово. Далі: powershell -ExecutionPolicy Bypass -File `"$self`" -DryRun"
} else {
    Log "ПІДСУМОК: є що виправити ($($problems.Count)):"
    $problems | ForEach-Object { Log "  - $_" }
}
[IO.File]::WriteAllLines($report, $lines, (New-Object Text.UTF8Encoding $true))
Write-Host ""
Write-Host "Звіт збережено: $report"

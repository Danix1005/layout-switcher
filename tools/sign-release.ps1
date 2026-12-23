<#
.SYNOPSIS
    Підписати чернетку релізу layout-switcher вашим сертифікатом (токен) і опублікувати її.

.DESCRIPTION
    GitHub Actions збирає новий випуск і викладає його ЧЕРНЕТКОЮ: встановлені копії програми чернеток не бачать.
    Цей скрипт на вашому комп'ютері з токеном:
      1. знаходить чернетку (або бере -Version) і завантажує layout-switcher.exe, layout-switcher-windows.zip,
         SHA256SUMS; перевіряє суми й походження: файли зібрав release.yml цього репозиторію на GitHub з того
         коміту гілки main, на який вказує чернетка (gh attestation verify);
         У самому exe має бути записана версія чернетки;
      2. підписує exe (signtool, SHA-256, позначка часу DigiCert) — тут токен попросить PIN; підписана програма
         перевіряє сама себе: чи прийме її автооновлення (а копію без підпису — чи відхилить);
      3. кладе підписаний exe і в zip, перераховує SHA256SUMS;
      4. замінює файли в чернетці й публікує її — тоді програма на всіх комп'ютерах побачить оновлення.

    Потрібно: GitHub CLI (winget install GitHub.cli; один раз: gh auth login), signtool з Windows SDK
    (winget install Microsoft.WindowsSDK.10.0.22621 — або той, яким ви вже підписуєте), токен у комп'ютері.

.PARAMETER Version
    Версія без «v» (0.9.9). Без неї — найновіша чернетка.

.PARAMETER Thumbprint
    Відбиток (SHA1) сертифіката для підпису. Без нього — єдиний чинний сертифікат підпису коду в
    «Особисті» поточного користувача (так видно сертифікат з токена SafeNet).

.PARAMETER NoPublish
    Підписати й замінити файли, але лишити чернеткою (опублікувати потім: gh release edit vX.Y.Z --draft=false --latest).

.PARAMETER DryRun
    Пробний прогін: завантажити, підписати й перевірити ЛИШЕ локальну копію в тимчасовій теці; на GitHub нічого
    не змінюється (перевірка токена й скрипта).

.PARAMETER SkipProvenance
    Не перевіряти походження файлів. Лише на випадок, коли служба підтверджень GitHub недоступна, а файли чернетки
    ви перевірили інакше.

.PARAMETER Resume
    Продовжити, якщо попередній запуск обірвався на викладанні (мережа, GitHub): тека з уже підписаними файлами, яку він
    назвав. PIN більше не потрібен — лише замінити файли в чернетці й опублікувати.

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File tools\sign-release.ps1
#>
[CmdletBinding()]
param(
    [string]$Version,
    [string]$Repo = "Danix1005/layout-switcher",
    [string]$Thumbprint,
    [string]$TimestampUrl = "http://timestamp.digicert.com",
    [switch]$NoPublish,
    [switch]$DryRun,
    [switch]$SkipProvenance,
    [string]$Resume
)

$ErrorActionPreference = "Stop"
# Програми, встановлені вже після відкриття цього вікна (winget install GitHub.cli), — щоб їх теж було видно.
$env:Path = (@([Environment]::GetEnvironmentVariable("Path", "Machine"), [Environment]::GetEnvironmentVariable("Path", "User"), $env:Path) |
    Where-Object { $_ }) -join ";"
# Усе, що скрипт пише, — ще й у tools\sign-release.log (щоб розібратися, якщо щось пішло не так).
try { Start-Transcript -Path (Join-Path $PSScriptRoot "sign-release.log") -Force | Out-Null } catch { }
Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem

$Assets = @("layout-switcher.exe", "layout-switcher-windows.zip", "SHA256SUMS")

function Say([string]$text) { Write-Host "==> $text" -ForegroundColor Cyan }
function Stop-Log { try { Stop-Transcript | Out-Null } catch { } }
function Fail([string]$text) { Write-Host "ПОМИЛКА: $text" -ForegroundColor Red; Stop-Log; exit 1 }

# Зовнішня програма (signtool): її вивід — на екран і в лог; повертає код виходу.
function Invoke-Native([string]$exe, [string[]]$argv) {
    $prev = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    & $exe @argv 2>&1 | ForEach-Object { Write-Host "    $_" }
    $code = $LASTEXITCODE
    $ErrorActionPreference = $prev
    return $code
}

# Повідомлення gh про помилки (stderr) ідуть прямо на екран: перехоплювати stderr зовнішньої програми у Windows
# PowerShell 5.1 не можна — при ErrorActionPreference=Stop це обриває скрипт.
function Invoke-Gh {
    $out = & gh @args
    if ($LASTEXITCODE -ne 0) { Fail "gh $($args -join ' ') завершився з кодом $LASTEXITCODE" }
    return $out
}

# Запитати саму програму, чи поставило б її автооновлення файл $target (підпис тієї самої компанії). Повертає код
# виходу: 0 — так, 1 — ні, 3 — сама програма без підпису.
function Test-UpdateSignature([string]$program, [string]$target) {
    $p = Start-Process -FilePath $program -ArgumentList "`"--check-signature=$target`"" -Wait -PassThru
    return $p.ExitCode
}

# Номер версії, записаний у самому exe (0.9.11): його звіряє з номером релізу й автооновлення.
function Get-ExeVersion([string]$path) {
    $v = (Get-Item -LiteralPath $path).VersionInfo
    return "$($v.FileMajorPart).$($v.FileMinorPart).$($v.FileBuildPart)"
}

function Get-Sha256([string]$path) {
    (Get-FileHash -Algorithm SHA256 -LiteralPath $path).Hash.ToLowerInvariant()
}

# SHA256SUMS -> @{ ім'я = сума }  (формат sha256sum: «<сума>  <ім'я>» або «<сума> *<ім'я>»)
function Read-Sums([string]$path) {
    $map = @{}
    foreach ($line in (Get-Content -LiteralPath $path)) {
        if ($line -match '^([0-9a-fA-F]{64}) [ *](.+)$') { $map[$Matches[2].Trim()] = $Matches[1].ToLowerInvariant() }
    }
    return $map
}

function Find-SignTool {
    $cmd = Get-Command signtool.exe -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    $roots = @("${env:ProgramFiles(x86)}\Windows Kits\10\bin", "$env:ProgramFiles\Windows Kits\10\bin")
    foreach ($root in $roots) {
        if (-not (Test-Path $root)) { continue }
        $found = Get-ChildItem -Path $root -Recurse -Filter signtool.exe -ErrorAction SilentlyContinue |
            Where-Object { $_.FullName -match '\\x64\\' } | Sort-Object FullName -Descending | Select-Object -First 1
        if ($found) { return $found.FullName }
    }
    Fail "не знайшов signtool.exe. Встановіть Windows SDK (winget install Microsoft.WindowsSDK.10.0.22621) або додайте signtool у PATH."
}

function Find-Certificate {
    if ($Thumbprint) { return $Thumbprint.Replace(" ", "").ToUpperInvariant() }
    $now = Get-Date
    $certs = @(Get-ChildItem Cert:\CurrentUser\My | Where-Object {
        $_.NotAfter -gt $now -and ($_.EnhancedKeyUsageList | Where-Object { $_.ObjectId -eq "1.3.6.1.5.5.7.3.3" })
    })
    if ($certs.Count -eq 1) { return $certs[0].Thumbprint }
    if ($certs.Count -eq 0) {
        Fail "не бачу сертифіката підпису коду. Вставте токен і перевірте, що працює SafeNet Authentication Client (сертифікат має бути видно в certmgr.msc -> Особисті)."
    }
    Write-Host "Знайдено кілька сертифікатів підпису коду:"
    $certs | ForEach-Object { Write-Host ("  {0}  {1}  (до {2:yyyy-MM-dd})" -f $_.Thumbprint, $_.Subject, $_.NotAfter) }
    Fail "вкажіть потрібний: -Thumbprint <відбиток>"
}

# ── 0. GitHub CLI ──
if (-not (Get-Command gh -ErrorAction SilentlyContinue)) {
    Fail "не знайшов gh (GitHub CLI). Встановіть: winget install GitHub.cli, потім один раз: gh auth login"
}
$ErrorActionPreference = "Continue"
& gh auth status *> $null
$authCode = $LASTEXITCODE
$ErrorActionPreference = "Stop"
if ($authCode -ne 0) { Fail "gh не увійшов у GitHub. Виконайте один раз: gh auth login" }

# ── 1. Чернетка ──
if ($Version) {
    $tag = "v" + $Version.TrimStart("v")
} else {
    $tag = (Invoke-Gh api "repos/$Repo/releases?per_page=20" --jq '[.[] | select(.draft)][0].tag_name' | Out-String).Trim()
    if (-not $tag -or $tag -eq "null") { Fail "чернеток релізу нема: GitHub ще збирає випуск (кілька хвилин після пушу) або все вже опубліковано." }
}
# (у --jq без лапок: Windows PowerShell 5.1 губить лапки в аргументах зовнішніх програм)
$isDraft = (Invoke-Gh release view $tag --repo $Repo --json isDraft --jq .isDraft | Out-String).Trim()
$title = (Invoke-Gh release view $tag --repo $Repo --json name --jq .name | Out-String).Trim()
if ($isDraft -ne "true") { Fail "$tag уже опубліковано. Підписувати треба чернетку — до публікації." }
Say "Чернетка: $title ($tag)"

if ($Resume) {
    if ($DryRun) { Fail "-Resume і -DryRun разом не мають сенсу" }
    if (-not (Test-Path -LiteralPath $Resume -PathType Container)) { Fail "нема теки $Resume" }
    $work = (Resolve-Path -LiteralPath $Resume).ProviderPath
} else {
    $work = Join-Path ([IO.Path]::GetTempPath()) ("ls-sign-" + [Guid]::NewGuid().ToString("N").Substring(0, 8))
    New-Item -ItemType Directory -Path $work | Out-Null
}
$exe = Join-Path $work "layout-switcher.exe"
$zip = Join-Path $work "layout-switcher-windows.zip"
$keep = [bool]$Resume # підписані файли лишити на диску, щоб можна було продовжити
$rebuild = "видаліть чернетку (gh release delete $tag --repo $Repo) і перезапустіть збірку: GitHub, Actions, Release, Re-run all jobs"
try {
  if (-not $Resume) {
    # ── 2. Завантажити й перевірити ──
    Say "Завантажую файли чернетки в $work"
    $dl = @("release", "download", $tag, "--repo", $Repo, "--dir", $work)
    foreach ($a in $Assets) { $dl += @("--pattern", $a) }
    Invoke-Gh @dl | Out-Null
    foreach ($a in $Assets) { if (-not (Test-Path (Join-Path $work $a))) { Fail "у чернетці нема $a" } }
    $sums = Read-Sums (Join-Path $work "SHA256SUMS")
    foreach ($a in $Assets | Where-Object { $_ -ne "SHA256SUMS" }) {
        if ($sums[$a] -ne (Get-Sha256 (Join-Path $work $a))) {
            Fail "$a не збігається з SHA256SUMS: файл пошкоджено під час завантаження (тоді просто повторіть) або попередній запуск обірвався посеред викладання. Для другого — продовжте його з -Resume і текою, яку він назвав, або $rebuild."
        }
    }
    Say "Файли завантажено цілими (SHA-256 збігаються)"

    if ("v$(Get-ExeVersion $exe)" -ne $tag) {
        Fail "у exe записано версію $(Get-ExeVersion $exe), а чернетка — ${tag}: встановлені копії такого оновлення не поставлять. Не підписую."
    }
    $sig = Get-AuthenticodeSignature $exe
    if ($sig.Status -ne "NotSigned") {
        Write-Host "    підпис: $($sig.Status), $($sig.SignerCertificate.Subject)"
        Fail "exe в чернетці вже підписано: попередній запуск дійшов до викладання, але не до публікації (або був з -NoPublish). Якщо це ваш підпис, опублікуйте: gh release edit $tag --repo $Repo --draft=false --latest. Якщо ні — $rebuild."
    }

    # Суми лежать у тій самій чернетці, тож підміни не покажуть. Походження підтверджує GitHub: хто й з чого зібрав.
    if ($SkipProvenance) {
        Write-Host "УВАГА: походження файлів не перевіряю (-SkipProvenance)" -ForegroundColor Yellow
    } else {
        $commit = (Invoke-Gh release view $tag --repo $Repo --json targetCommitish --jq .targetCommitish | Out-String).Trim()
        if ($commit -notmatch '^[0-9a-f]{40}$') { Fail "чернетка вказує не на коміт ($commit) — її створив не release.yml" }
        foreach ($f in @($exe, $zip)) {
            $code = Invoke-Native "gh" @("attestation", "verify", $f, "--repo", $Repo, "--signer-workflow", "$Repo/.github/workflows/release.yml",
                "--source-ref", "refs/heads/main", "--source-digest", $commit, "--deny-self-hosted-runners")
            if ($code -ne 0) {
                Fail "GitHub не підтвердив, що $(Split-Path -Leaf $f) зібрав release.yml з коміту $($commit.Substring(0, 7)) (код $code). Не підписую."
            }
        }
        Say "Походження підтверджено: зібрав GitHub (release.yml) з коміту $($commit.Substring(0, 7)) гілки main"
    }
    $unsigned = Join-Path $work "unsigned.exe"
    Copy-Item -LiteralPath $exe -Destination $unsigned

    # ── 3. Підпис ──
    $signtool = Find-SignTool
    $thumb = Find-Certificate
    Say "Підписую сертифікатом $thumb (токен може попросити PIN)"
    $code = Invoke-Native $signtool @("sign", "/fd", "sha256", "/tr", $TimestampUrl, "/td", "sha256", "/sha1", $thumb, "/d", "layout-switcher", $exe)
    if ($code -ne 0) { Fail "signtool не підписав exe (код $code)" }
    $code = Invoke-Native $signtool @("verify", "/pa", $exe)
    if ($code -ne 0) { Fail "підпис не пройшов перевірку (signtool verify, код $code)" }
    $sig = Get-AuthenticodeSignature $exe
    Say "Підпис на місці й перевірений: $($sig.Status), $($sig.SignerCertificate.Subject)"
    if ($sig.TimeStamperCertificate) { Say "Позначка часу: $($sig.TimeStamperCertificate.Subject)" }

    # Та сама перевірка, яку програма робить перед оновленням, — на справжній Windows і до публікації: якби вона
    # відхиляла правильний підпис, встановлені копії не змогли б оновитися далі.
    $code = Test-UpdateSignature $exe $exe
    if ($code -ne 0) { Fail "програма не визнала власного підпису (код $code) — оновлення з цієї версії не працювали б. Не публікую." }
    $code = Test-UpdateSignature $exe $unsigned
    if ($code -ne 1) { Fail "програма не відхилила файл без підпису (код $code). Не публікую." }
    Say "Перевірка підпису в самій програмі працює: підписаний файл приймає, без підпису — відхиляє"

    # ── 4. Підписаний exe — і в zip ──
    $archive = [IO.Compression.ZipFile]::Open($zip, [IO.Compression.ZipArchiveMode]::Update)
    try {
        $entry = $archive.Entries | Where-Object { $_.Name -eq "layout-switcher.exe" } | Select-Object -First 1
        if (-not $entry) { Fail "у zip нема layout-switcher.exe" }
        $name = $entry.FullName
        $entry.Delete()
        [IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, $exe, $name, [IO.Compression.CompressionLevel]::Optimal) | Out-Null
    } finally {
        $archive.Dispose()
    }
    Say "У zip замінено $name"

    # ── 5. Нові контрольні суми (формат sha256sum, LF, без BOM) ──
    $text = ""
    foreach ($a in $Assets | Where-Object { $_ -ne "SHA256SUMS" }) { $text += "$(Get-Sha256 (Join-Path $work $a))  $a`n" }
    [IO.File]::WriteAllText((Join-Path $work "SHA256SUMS"), $text, (New-Object Text.UTF8Encoding $false))
    Write-Host $text.TrimEnd()
  }

    # Підписані файли готові (щойно або попереднім запуском): перед викладанням — ще раз, що в теці саме вони.
    foreach ($a in $Assets) { if (-not (Test-Path (Join-Path $work $a))) { Fail "у теці $work нема $a" } }
    $sums = Read-Sums (Join-Path $work "SHA256SUMS")
    foreach ($a in $Assets | Where-Object { $_ -ne "SHA256SUMS" }) {
        if ($sums[$a] -ne (Get-Sha256 (Join-Path $work $a))) { Fail "$a у теці $work не збігається з SHA256SUMS" }
    }
    $sig = Get-AuthenticodeSignature $exe
    if ($sig.Status -ne "Valid" -or "v$(Get-ExeVersion $exe)" -ne $tag) {
        Fail "у теці $work не підписаний exe версії ${tag}: підпис $($sig.Status), версія $(Get-ExeVersion $exe)"
    }

    if ($DryRun) {
        Say "DryRun: підписані файли в $work; на GitHub нічого не змінено"
        $work = $null # не видаляти — щоб можна було подивитись
        Stop-Log
        exit 0
    }

    # ── 6. Замінити файли в чернетці й опублікувати ──
    Say "Замінюю файли в чернетці"
    $keep = $true
    $up = @("release", "upload", $tag, "--repo", $Repo, "--clobber")
    foreach ($a in $Assets) { $up += (Join-Path $work $a) }
    Invoke-Gh @up | Out-Null

    if ($NoPublish) {
        $keep = $false
        Say "Готово: чернетку підписано. Опублікувати: gh release edit $tag --repo $Repo --draft=false --latest"
        Stop-Log
        exit 0
    }
    Invoke-Gh release edit $tag --repo $Repo --draft=false --latest | Out-Null
    $keep = $false

    # ── 7. Перевірити опубліковане ──
    $check = Join-Path $work "check"
    New-Item -ItemType Directory -Path $check | Out-Null
    $dl = @("release", "download", $tag, "--repo", $Repo, "--dir", $check)
    foreach ($a in $Assets) { $dl += @("--pattern", $a) }
    Invoke-Gh @dl | Out-Null
    $sums = Read-Sums (Join-Path $check "SHA256SUMS")
    foreach ($a in $Assets | Where-Object { $_ -ne "SHA256SUMS" }) {
        if ($sums[$a] -ne (Get-Sha256 (Join-Path $check $a))) { Fail "опублікований $a не збігається з SHA256SUMS" }
    }
    $sig = Get-AuthenticodeSignature (Join-Path $check "layout-switcher.exe")
    if ($sig.Status -ne "Valid") { Fail "опублікований exe: підпис $($sig.Status)" }
    Say "Опубліковано й перевірено: https://github.com/$Repo/releases/tag/$tag"
    Say "Підписав: $($sig.SignerCertificate.Subject)"
} finally {
    if ($keep) {
        try { Start-Transcript -Path (Join-Path $PSScriptRoot "sign-release.log") -Append | Out-Null } catch { }
        Write-Host "Викладання не закінчено. Підписані файли лишилися в $work" -ForegroundColor Yellow
        Write-Host "Продовжити (PIN не потрібен): powershell -ExecutionPolicy Bypass -File `"$PSCommandPath`" -Resume `"$work`"" -ForegroundColor Yellow
    } elseif ($work -and (Test-Path $work)) {
        Remove-Item -Recurse -Force $work
    }
    Stop-Log
}

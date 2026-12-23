<#
.SYNOPSIS
    Перевірити tools\sign-release.ps1 без GitHub і без токена.

.DESCRIPTION
    Запускає справжній sign-release.ps1, але gh тут підставний (чернетка релізу — тимчасова тека), а сертифікат —
    тестовий. Випадки: підпис і публікація; обрив посеред викладання й -Resume; чернетка вже підписана; у exe інша
    версія; GitHub не підтвердив походження; -DryRun. Проганяється на GitHub при кожному пуші (.github/workflows/ci.yml).
    Потрібні signtool, доступ до сервера позначок часу й тестовий сертифікат підпису коду, якому довіряє Windows.

.PARAMETER Files
    Тека з layout-switcher.exe, layout-switcher-windows.zip і SHA256SUMS (dist\release після tools/package.sh).

.PARAMETER Thumbprint
    Відбиток тестового сертифіката.
#>
[CmdletBinding()]
param([Parameter(Mandatory = $true)][string]$Files, [Parameter(Mandatory = $true)][string]$Thumbprint)

$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem
$script = Join-Path $PSScriptRoot "sign-release.ps1"
$info = (Get-Item (Join-Path $Files "layout-switcher.exe")).VersionInfo
$version = "$($info.FileMajorPart).$($info.FileMinorPart).$($info.FileBuildPart)"
$failures = 0

# «GitHub» і його стан. Функція gh перекриває справжню програму: PowerShell спершу шукає функції.
$global:Fake = @{}
function global:gh {
    $global:LASTEXITCODE = 0
    $list = @($args)
    switch ("$($list[0]) $($list[1])") {
        "auth status" { return }
        "release view" {
            if ($list -contains "isDraft") { return "$(-not $global:Fake.Published)".ToLowerInvariant() }
            if ($list -contains "name") { return "layout-switcher (test)" }
            return "a" * 40
        }
        "release download" { Copy-Item "$($global:Fake.Server)\*" $list[[Array]::IndexOf($list, "--dir") + 1]; return }
        "attestation verify" { if (-not $global:Fake.Attested) { $global:LASTEXITCODE = 1 }; return }
        "release upload" {
            foreach ($f in $list | Where-Object { Test-Path $_ -PathType Leaf }) {
                Copy-Item $f $global:Fake.Server -Force
                if ($global:Fake.BreakUpload) { $global:Fake.BreakUpload = $false; $global:LASTEXITCODE = 1; return }
            }
            return
        }
        "release edit" { $global:Fake.Published = $true; return }
    }
    $global:LASTEXITCODE = 99
}

function Reset-Draft {
    $dir = Join-Path ([IO.Path]::GetTempPath()) ("ls-sign-test-" + [Guid]::NewGuid().ToString("N").Substring(0, 8))
    New-Item -ItemType Directory -Path $dir | Out-Null
    foreach ($a in "layout-switcher.exe", "layout-switcher-windows.zip", "SHA256SUMS") { Copy-Item (Join-Path $Files $a) $dir }
    $global:Fake = @{ Server = $dir; Published = $false; Attested = $true; BreakUpload = $false }
}

# Запустити скрипт: @{ Code; Text }
function Invoke-Sign([hashtable]$params) {
    $all = @{ Repo = "test/test"; Thumbprint = $Thumbprint; Version = $version }
    foreach ($k in $params.Keys) { $all[$k] = $params[$k] }
    $text = (& $script @all *>&1 | Out-String)
    return @{ Code = $LASTEXITCODE; Text = $text }
}

function Test-Case([string]$name, [scriptblock]$body) {
    $global:Problems = @()
    try { & $body } catch { $global:Problems += "$_ ($($_.InvocationInfo.ScriptLineNumber))" }
    if ($global:Problems.Count -eq 0) { Write-Host "OK       $name" } else {
        $script:failures++
        Write-Host "::error::${name}: $($global:Problems -join '; ')"
        if ($global:Last) { Write-Host $global:Last.Text }
    }
}

function Assert([bool]$ok, [string]$what) { if (-not $ok) { $global:Problems += $what } }

function Get-Sha([string]$path) { (Get-FileHash -Algorithm SHA256 -LiteralPath $path).Hash.ToLowerInvariant() }

# Чернетка підписана й ціла: exe, той самий exe у zip, суми.
function Assert-Signed {
    $exe = Join-Path $global:Fake.Server "layout-switcher.exe"
    $zip = Join-Path $global:Fake.Server "layout-switcher-windows.zip"
    $sig = Get-AuthenticodeSignature $exe
    Assert ($sig.Status -eq "Valid" -and $sig.SignerCertificate.Thumbprint -eq $Thumbprint) "exe не підписано: $($sig.Status)"
    Assert ($null -ne $sig.TimeStamperCertificate) "нема позначки часу"
    $expected = "$(Get-Sha $exe)  layout-switcher.exe`n$(Get-Sha $zip)  layout-switcher-windows.zip`n"
    Assert ([IO.File]::ReadAllText((Join-Path $global:Fake.Server "SHA256SUMS")) -ceq $expected) "SHA256SUMS не збігаються"
    $dir = Join-Path $global:Fake.Server "unzipped"
    [IO.Compression.ZipFile]::ExtractToDirectory($zip, $dir)
    $inside = @(Get-ChildItem $dir -Recurse -Filter layout-switcher.exe)
    Assert ($inside.Count -eq 1 -and (Get-Sha $inside[0].FullName) -eq (Get-Sha $exe)) "у zip не той exe"
    Assert (@(Get-ChildItem $dir -Recurse -Filter uk_forms.fst).Count -eq 1) "у zip нема словників"
}

Test-Case "підписати й опублікувати" {
    Reset-Draft
    $global:Last = Invoke-Sign @{}
    Assert ($global:Last.Code -eq 0) "код $($global:Last.Code)"
    Assert $global:Fake.Published "не опубліковано"
    Assert-Signed
}
Test-Case "викладання обірвалось — продовжити з -Resume" {
    Reset-Draft
    $global:Fake.BreakUpload = $true
    $global:Last = Invoke-Sign @{}
    Assert ($global:Last.Code -eq 1 -and -not $global:Fake.Published) "після обриву код $($global:Last.Code), опубліковано: $($global:Fake.Published)"
    Assert ($global:Last.Text -match 'лишилися в (\S+)') "нема підказки, де файли"
    $dir = $Matches[1]
    $global:Last = Invoke-Sign @{}
    Assert ($global:Last.Code -eq 1 -and $global:Last.Text -match "-Resume") "повторний запуск не пояснив, що робити"
    $global:Last = Invoke-Sign @{ Resume = $dir }
    Assert ($global:Last.Code -eq 0 -and $global:Fake.Published) "-Resume: код $($global:Last.Code), опубліковано: $($global:Fake.Published)"
    Assert (-not (Test-Path $dir)) "тимчасову теку не прибрано"
    Assert-Signed
}
Test-Case "-NoPublish, а потім повторний запуск" {
    Reset-Draft
    $global:Last = Invoke-Sign @{ NoPublish = $true }
    Assert ($global:Last.Code -eq 0 -and -not $global:Fake.Published) "код $($global:Last.Code), опубліковано: $($global:Fake.Published)"
    $global:Last = Invoke-Sign @{}
    Assert ($global:Last.Code -eq 1 -and $global:Last.Text -match "вже підписано") "не сказав, що чернетку вже підписано"
    Assert-Signed
}
Test-Case "у exe не та версія, що в чернетки" {
    Reset-Draft
    $global:Last = Invoke-Sign @{ Version = "99.0.0" }
    Assert ($global:Last.Code -eq 1 -and $global:Last.Text -match "записано версію") "код $($global:Last.Code)"
    Assert ((Get-AuthenticodeSignature (Join-Path $global:Fake.Server "layout-switcher.exe")).Status -eq "NotSigned") "чернетку змінено"
}
Test-Case "GitHub не підтвердив походження" {
    Reset-Draft
    $global:Fake.Attested = $false
    $global:Last = Invoke-Sign @{}
    Assert ($global:Last.Code -eq 1 -and $global:Last.Text -match "не підтвердив") "код $($global:Last.Code)"
    Assert (-not $global:Fake.Published) "опубліковано"
}
Test-Case "-DryRun нічого не змінює" {
    Reset-Draft
    $before = Get-Sha (Join-Path $global:Fake.Server "layout-switcher.exe")
    $global:Last = Invoke-Sign @{ DryRun = $true }
    Assert ($global:Last.Code -eq 0 -and -not $global:Fake.Published) "код $($global:Last.Code), опубліковано: $($global:Fake.Published)"
    Assert ($before -eq (Get-Sha (Join-Path $global:Fake.Server "layout-switcher.exe"))) "чернетку змінено"
}

Remove-Item function:global:gh
Write-Host $(if ($failures) { "НЕ ПРОЙШЛО: $failures" } else { "УСЕ ПРОЙШЛО" })
exit $failures

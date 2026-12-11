# Собирает MSI установщика Windows-агента AiPanel.
#
# В пакете нет ничего личного: ни токена, ни адреса панели, ни настроек — только
# exe и действия установки. Конфиг агента (`agent.toml`) лежит в каталоге
# состояния и при обновлении не трогается, поэтому один и тот же пакет годится
# всем и может выкладываться в релизы.
#
# Нужен WiX Toolset 5 (с версии 6 требуется платная подписка OSMF):
#
#     dotnet tool install --global wix --version 5.*
#
# Примеры:
#
#     pwsh scripts/build-agent-msi.ps1
#     pwsh scripts/build-agent-msi.ps1 -Source ..\AiPanel-msi -Out C:\Temp\msi
#
# `-Source` собирает агента из другого дерева (например, из worktree на нужном
# коммите): оттуда же берутся исходники пакета.
param(
    [string]$Source = '',
    [string]$Out = '',
    [string]$Wix = 'wix',
    [switch]$NoBuild,

    # Версия пакета. По умолчанию берётся из Cargo.toml; другое значение нужно
    # только для проверки обновления (например, 25.8.1).
    [string]$Version = '',

    # Имена путей внутри профиля и задачи планировщика. Значения по умолчанию
    # совпадают с архивом и с уже установленным агентом; менять их имеет смысл
    # только для проверки пакета, чтобы не тронуть рабочую копию.
    [string]$RootDirName = '.local',
    [string]$BinDirName = 'bin',
    [string]$AgentHomeName = '.aipanel',
    [string]$TaskName = 'AiPanelAgent'
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$repo = Split-Path -Parent $PSScriptRoot
if (-not $Source) { $Source = $repo }
$Source = (Resolve-Path -LiteralPath $Source).Path

function Write-Step([string]$text) {
    Write-Host ''
    Write-Host $text -ForegroundColor Cyan
}

# Версия MSI обязана быть числовой тройкой: 25.8.0. Из Cargo.toml берётся
# `[workspace.package] version` — та же версия, что у панели и агента.
function Get-ProjectVersion([string]$dir) {
    $manifest = Join-Path $dir 'Cargo.toml'
    if (-not (Test-Path -LiteralPath $manifest)) {
        throw "Нет $manifest — $dir не похож на репозиторий AiPanel."
    }
    $text = Get-Content -LiteralPath $manifest -Raw -Encoding utf8
    $section = [regex]::Match($text, '(?s)\[workspace\.package\](.*?)(?:\r?\n\[|\Z)')
    if (-not $section.Success) { throw 'В Cargo.toml нет [workspace.package].' }
    $version = [regex]::Match($section.Groups[1].Value, '(?m)^version\s*=\s*"([^"]+)"')
    if (-not $version.Success) { throw 'В [workspace.package] нет version.' }
    $value = $version.Groups[1].Value
    if ($value -notmatch '^\d+\.\d+\.\d+$') {
        throw "Версия $value не подходит для MSI: нужны три числа, например 25.8.0."
    }
    return $value
}

# Секреты из .env: их не должно быть в пакете ни в каком виде. Пользовательские
# токены и пароли — единственное, что могло бы туда попасть по ошибке.
function Assert-NoSecrets([string]$file, [string]$repoDir) {
    $envFile = Join-Path $repoDir '.env'
    if (-not (Test-Path -LiteralPath $envFile)) { return }
    $line = Get-Content -LiteralPath $envFile -Encoding utf8 |
        Where-Object { $_ -like 'PANEL_USERS=*' } | Select-Object -First 1
    if (-not $line) { return }
    $raw = $line.Substring('PANEL_USERS='.Length).Trim()
    if ($raw.StartsWith("'")) { $raw = $raw.Substring(1, $raw.Length - 2) }
    $users = $raw | ConvertFrom-Json
    $data = [System.Text.Encoding]::Latin1.GetString([System.IO.File]::ReadAllBytes($file))
    $leaks = @()
    foreach ($user in $users.PSObject.Properties) {
        foreach ($field in @('token', 'password')) {
            $secret = $user.Value.$field
            if ($secret -and $data.Contains($secret)) { $leaks += "$field пользователя $($user.Name)" }
        }
    }
    if ($leaks.Count -gt 0) {
        Remove-Item -LiteralPath $file -Force
        throw "В пакете оказались чужие секреты ($($leaks -join ', ')) — сборка остановлена."
    }
}

Write-Step 'AiPanel: сборка MSI агента'

$version = if ($Version) {
    if ($Version -notmatch '^\d+\.\d+\.\d+$') { throw "Версия $Version не подходит для MSI: нужны три числа, например 25.8.0." }
    $Version
} else {
    Get-ProjectVersion $Source
}
$exe = Join-Path $Source 'target\release\aipanel-agent.exe'
Write-Host "Версия: $version"
Write-Host "Исходники: $Source"

if ($NoBuild) {
    if (-not (Test-Path -LiteralPath $exe)) { throw "Нет $exe, а сборка отключена (-NoBuild)." }
    Write-Host 'Сборка агента пропущена (-NoBuild).'
} else {
    Write-Step 'Собираю агента'
    Push-Location $Source
    try {
        & cargo build --release -p aipanel-agent
        if ($LASTEXITCODE -ne 0) { throw 'Сборка агента не удалась.' }
    } finally {
        Pop-Location
    }
    if (-not (Test-Path -LiteralPath $exe)) { throw "После сборки нет $exe." }
}

# PowerShell-действия установщика. Пакет не может нести абсолютные пути: он
# собирается на одной машине, а ставится на другой. Поэтому в скрипты
# подставляются пути относительно профиля того, кто ставит пакет.
$wixVersion = $null
try { $wixVersion = & $Wix --version } catch {}
if ($LASTEXITCODE -ne 0 -or -not $wixVersion) {
    throw "WiX не запускается ($Wix). Установите его: dotnet tool install --global wix --version 5.*"
}
if ($wixVersion -notmatch '^5\.') {
    throw "Нужен WiX 5, а найден ${wixVersion}: с версии 6 набор требует принятия платной подписки OSMF."
}
Write-Host "WiX: $wixVersion"

$actionsDir = Join-Path $Source 'packaging\agent\actions'
$wxs = Join-Path $Source 'packaging\agent\Agent.wxs'
$icon = Join-Path $Source 'crates\agent\icon.ico'
foreach ($path in @($actionsDir, $wxs, $icon)) {
    if (-not (Test-Path -LiteralPath $path)) { throw "Нет $path." }
}

function Expand-Action([string]$name, [hashtable]$values) {
    $path = Join-Path $actionsDir $name
    if (-not (Test-Path -LiteralPath $path)) { throw "Нет $path." }
    $text = Get-Content -LiteralPath $path -Raw -Encoding utf8
    foreach ($key in $values.Keys) { $text = $text.Replace("@@$key@@", $values[$key]) }
    if ($text -match '@@[A-Z]+@@') { throw "В $name остались неподставленные места: $($Matches[0])." }
    return [Convert]::ToBase64String([System.Text.Encoding]::Unicode.GetBytes($text))
}

$exeRel = "$RootDirName\$BinDirName\aipanel-agent.exe"
$homeRel = $AgentHomeName
$stopCommand = Expand-Action 'stop-agent.ps1' @{ EXE = $exeRel; HOME = $homeRel }
$finishCommand = Expand-Action 'finish-install.ps1' @{ EXE = $exeRel; HOME = $homeRel; TASK = $TaskName }
$removeCommand = Expand-Action 'remove-agent.ps1' @{ TASK = $TaskName }

$outDir = if ($Out) { $Out } else { Join-Path $repo 'artifacts' }
New-Item -ItemType Directory -Force -Path $outDir | Out-Null
$msi = Join-Path $outDir ("AiPanelAgent-{0}-x64.msi" -f $version)

Write-Step 'Собираю MSI'
& $Wix build $wxs -arch x64 -o $msi `
    -d "Version=$version" `
    -d "AgentExe=$exe" `
    -d "AgentIcon=$icon" `
    -d "RootDirName=$RootDirName" `
    -d "BinDirName=$BinDirName" `
    -d "StopCommand=$stopCommand" `
    -d "FinishCommand=$finishCommand" `
    -d "RemoveCommand=$removeCommand"
if ($LASTEXITCODE -ne 0) { throw 'Сборка MSI не удалась.' }

$file = Get-Item -LiteralPath $msi
Assert-NoSecrets $msi $repo
$hash = (Get-FileHash -LiteralPath $msi -Algorithm SHA256).Hash
$size = [math]::Round($file.Length / 1MB, 1)

Write-Host ''
Write-Host "MSI:     $($file.FullName)"
Write-Host "Версия:  $version"
Write-Host "Размер:  $size МБ"
Write-Host "SHA-256: $hash"
Write-Host ''
Write-Host 'Пакет без личных данных: токен и agent.toml остаются на месте при обновлении.'

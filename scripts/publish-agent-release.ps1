# Выкладывает MSI агента в релизы GitHub и Rbit/Gitea.
#
# Создаёт релиз с тегом `v<версия>`, если его ещё нет, и прикладывает к нему
# установщик и файл с SHA-256. Повторный запуск с той же версией заменяет
# вложения, а не падает: пересобранный пакет можно выкладывать заново.
#
# Нужны:
#   * `gh` с выполненным `gh auth login` — для GitHub;
#   * токен записи Git-сервера (Rbit/Gitea). По умолчанию берётся из
#     `git credential fill` для хоста удалённого репозитория, либо из
#     переменной GITEA_TOKEN, либо параметром -Token.
#
# Адреса берутся из git-remotes, а не из констант в скрипте: репозиторий
# публичный, и адресов внутренних серверов в нём быть не должно.
#
# Пример:
#
#     pwsh scripts/publish-agent-release.ps1 -Msi artifacts/AiPanelAgent-25.8.0-x64.msi
param(
    [Parameter(Mandatory)][string]$Msi,
    [string]$Tag = '',
    [string]$Title = '',
    [string]$NotesFile = '',
    [string]$GiteaRemote = '',
    [string]$GithubRemote = 'github',
    [string]$Token = '',
    [switch]$SkipGithub,
    [switch]$SkipGitea
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

if ($PSVersionTable.PSVersion.Major -lt 6) {
    throw 'Нужен PowerShell 7 (pwsh): Windows PowerShell 5.1 не умеет отправлять файлы через Invoke-RestMethod -Form.'
}

$repo = Split-Path -Parent $PSScriptRoot
$msiPath = (Resolve-Path -LiteralPath $Msi).Path
$msiFile = Get-Item -LiteralPath $msiPath

$versionMatch = [regex]::Match($msiFile.Name, 'AiPanelAgent-(\d+\.\d+\.\d+)-')
if (-not $versionMatch.Success) {
    throw "Имя файла $($msiFile.Name) не похоже на AiPanelAgent-<версия>-x64.msi."
}
$version = $versionMatch.Groups[1].Value
$tag = if ($Tag) { $Tag } else { "v$version" }
$title = if ($Title) { $Title } else { "AiPanel $version" }
$commit = (git -C $repo rev-parse HEAD).Trim()

function Get-RemoteUrl([string]$name) {
    $url = git -C $repo remote get-url $name 2>$null
    if ($LASTEXITCODE -ne 0) { return '' }
    return $url.Trim()
}

# https://host/owner/repo.git, ssh://git@host/owner/repo.git, git@host:owner/repo.git
function Split-Remote([string]$url) {
    if ($url -match '^(?<scheme>[a-z+]+)://(?:[^@/]+@)?(?<host>[^/:]+)(?::\d+)?/(?<path>.+?)(?:\.git)?/?$') {
        return @{ Host = $Matches.host; Path = ($Matches.path -replace '\.git$', '') }
    }
    if ($url -match '^(?:[^@]+@)?(?<host>[^:]+):(?<path>.+?)(?:\.git)?$') {
        return @{ Host = $Matches.host; Path = ($Matches.path -replace '\.git$', '') }
    }
    throw "Не разобрать адрес репозитория: $url"
}

function Get-GitCredentialToken([string]$hostName) {
    $inputText = "protocol=https`nhost=$hostName`n`n"
    $lines = $inputText | git credential fill 2>$null
    if ($LASTEXITCODE -ne 0) { return '' }
    foreach ($line in $lines) {
        if ($line.StartsWith('password=')) { return $line.Substring('password='.Length) }
    }
    return ''
}

function Get-ReleaseNotes([string]$versionNumber) {
    if ($NotesFile) { return (Get-Content -LiteralPath $NotesFile -Raw -Encoding utf8).Trim() }
    $notes = Join-Path $repo 'crates\server\static\releases.md'
    if (-not (Test-Path -LiteralPath $notes)) { return '' }
    $majorMinor = ($versionNumber -split '\.')[0..1] -join '.'
    $text = Get-Content -LiteralPath $notes -Raw -Encoding utf8
    # Заголовок раздела: `## 25.18 - …`, где тире может быть любым.
    $match = [regex]::Match($text, "(?ms)^## $([regex]::Escape($majorMinor))\s+[^\n]*\n(.*?)(?=^## |\z)")
    if ($match.Success) { return $match.Groups[1].Value.Trim() }
    return ''
}

$notesText = Get-ReleaseNotes $version
$hash = (Get-FileHash -LiteralPath $msiPath -Algorithm SHA256).Hash
$sumFile = "$msiPath.sha256"
Set-Content -LiteralPath $sumFile -Value "$hash  $($msiFile.Name)" -Encoding ascii

$installNote = @"
Установщик Windows-агента: ``$($msiFile.Name)``.
Запустите его — агент остановится, файлы заменятся, автозапуск настроится заново.
Настройки агента (``agent.toml``), подписки и сессии не меняются.

SHA-256 пакета: ``$hash``
"@
$body = if ($notesText) { "$notesText`n`n### Windows-агент`n`n$installNote" } else { "### Windows-агент`n`n$installNote" }
$bodyFile = Join-Path ([System.IO.Path]::GetTempPath()) "aipanel-release-$version.md"
Set-Content -LiteralPath $bodyFile -Value $body -Encoding utf8

try {
    if (-not $SkipGithub) {
        $githubUrl = Get-RemoteUrl $GithubRemote
        if (-not $githubUrl) { throw "Нет удалённого репозитория '$GithubRemote'. Укажите -GithubRemote или -SkipGithub." }
        $github = Split-Remote $githubUrl
        $githubRepo = $github.Path

        Write-Host "GitHub: $githubRepo, тег $tag" -ForegroundColor Cyan
        & gh release view $tag --repo $githubRepo 2>$null | Out-Null
        if ($LASTEXITCODE -ne 0) {
            Write-Host 'Создаю релиз GitHub…'
            & gh release create $tag --repo $githubRepo --title $title --notes-file $bodyFile --target $commit 2>$null
            if ($LASTEXITCODE -ne 0) {
                # Коммита может не быть на GitHub (например, туда ещё не
                # отправлен master): тогда тег встанет на ветку по умолчанию.
                Write-Host "Коммита $commit нет на GitHub — релиз встанет на ветку по умолчанию. Сначала отправьте туда master." -ForegroundColor Yellow
                & gh release create $tag --repo $githubRepo --title $title --notes-file $bodyFile
                if ($LASTEXITCODE -ne 0) { throw 'Не удалось создать релиз на GitHub.' }
            }
        }
        # Заголовок и заметки обновляем и у существующего релиза: пересборка
        # той же версии не должна оставлять старый текст.
        & gh release edit $tag --repo $githubRepo --title $title --notes-file $bodyFile
        if ($LASTEXITCODE -ne 0) { throw 'Не удалось обновить текст релиза GitHub.' }
        & gh release upload $tag $msiPath $sumFile --repo $githubRepo --clobber
        if ($LASTEXITCODE -ne 0) { throw 'Не удалось приложить файлы к релизу GitHub.' }
        $url = (& gh release view $tag --repo $githubRepo --json url --jq .url).Trim()
        Write-Host "GitHub: $url" -ForegroundColor Green
    }

    if (-not $SkipGitea) {
        $giteaUrl = if ($GiteaRemote) { Get-RemoteUrl $GiteaRemote } else { '' }
        $giteaRemoteName = $GiteaRemote
        if (-not $giteaUrl) {
            foreach ($name in @('origin', 'gitea')) {
                $candidate = Get-RemoteUrl $name
                if ($candidate -and $candidate -notmatch 'github\.com') {
                    $giteaUrl = $candidate
                    $giteaRemoteName = $name
                    break
                }
            }
        }
        if (-not $giteaUrl) { throw 'Не найден удалённый Git-сервер. Укажите -GiteaRemote или -SkipGitea.' }
        $gitea = Split-Remote $giteaUrl
        $api = "https://$($gitea.Host)/api/v1/repos/$($gitea.Path)"

        $giteaToken = $Token
        if (-not $giteaToken) { $giteaToken = $env:GITEA_TOKEN }
        if (-not $giteaToken) { $giteaToken = Get-GitCredentialToken $gitea.Host }
        if (-not $giteaToken) { throw "Нет токена для $($gitea.Host): задайте -Token или GITEA_TOKEN." }
        $headers = @{ Authorization = "token $giteaToken" }

        Write-Host "Gitea: $($gitea.Path), тег $tag" -ForegroundColor Cyan

        # Rbit/Gitea не принимает полный SHA в target_commitish («нет такой
        # ветки»), поэтому тег ставим сами на нужный коммит и отправляем в
        # репозиторий. Если не вышло — релиз создаст тег на ветке по умолчанию.
        $haveTag = (git -C $repo rev-parse -q --verify "refs/tags/$tag" 2>$null)
        if (-not $haveTag) { & git -C $repo tag $tag $commit 2>$null | Out-Null }
        & git -C $repo push $giteaRemoteName "refs/tags/$tag" 2>$null | Out-Null
        if ($LASTEXITCODE -ne 0) {
            Write-Host "Тег $tag не отправился — релиз создаст его на ветке по умолчанию." -ForegroundColor Yellow
        }

        $release = $null
        try {
            $release = Invoke-RestMethod -Uri "$api/releases/tags/$tag" -Headers $headers
        } catch {}
        if ($release) {
            $patch = @{ name = $title; body = $body } | ConvertTo-Json
            try {
                $release = Invoke-RestMethod -Method Patch -Uri "$api/releases/$($release.id)" `
                    -Headers $headers -ContentType 'application/json' -Body $patch
            } catch {}
        } else {
            $payload = @{
                tag_name         = $tag
                name             = $title
                body             = $body
                draft            = $false
                prerelease       = $false
            } | ConvertTo-Json
            $release = Invoke-RestMethod -Method Post -Uri "$api/releases" -Headers $headers -ContentType 'application/json' -Body $payload
            Write-Host 'Создан релиз Gitea.'
        }

        $assets = @()
        $listed = Invoke-RestMethod -Uri "$api/releases/$($release.id)/assets" -Headers $headers
        if ($listed) { $assets = @($listed) }
        foreach ($file in @($msiPath, $sumFile)) {
            $name = Split-Path -Leaf $file
            $localSize = (Get-Item -LiteralPath $file).Length
            foreach ($asset in $assets) {
                if ($asset.name -eq $name) {
                    # Rbit удаляет вложение по адресу из его поля url (у него
                    # свой путь, не как у Gitea); Gitea-адрес — запасной.
                    $deleteUrl = "$api/releases/$($release.id)/assets/$($asset.id)"
                    if ($asset.PSObject.Properties['url']) { $deleteUrl = $asset.url }
                    Invoke-RestMethod -Method Delete -Uri $deleteUrl -Headers $headers | Out-Null
                }
            }

            # Rbit сохраняет тело запроса как есть и multipart не разбирает:
            # с -Form вложение оказывается конвертом формы. Gitea, наоборот,
            # ждёт multipart. Поэтому сначала шлём сырые байты и сверяем
            # размер; если сервер понял иначе — отправляем форму.
            $uploaded = $null
            try {
                $bytes = [System.IO.File]::ReadAllBytes($file)
                $uploaded = Invoke-RestMethod -Method Post `
                    -Uri "$api/releases/$($release.id)/assets?name=$([uri]::EscapeDataString($name))" `
                    -Headers $headers -ContentType 'application/octet-stream' -Body $bytes
            } catch {}
            if (-not $uploaded -or $uploaded.size -ne $localSize) {
                if ($uploaded) {
                    $deleteUrl = "$api/releases/$($release.id)/assets/$($uploaded.id)"
                    if ($uploaded.PSObject.Properties['url']) { $deleteUrl = $uploaded.url }
                    Invoke-RestMethod -Method Delete -Uri $deleteUrl -Headers $headers | Out-Null
                }
                $uploaded = Invoke-RestMethod -Method Post `
                    -Uri "$api/releases/$($release.id)/assets?name=$([uri]::EscapeDataString($name))" `
                    -Headers $headers -Form @{ attachment = Get-Item -LiteralPath $file }
            }
            if ($uploaded.size -ne $localSize) {
                throw "Вложение $name загрузилось размером $($uploaded.size) вместо $localSize — сервер сохранил не файл."
            }
            Write-Host "Gitea: приложен $name ($localSize байт)"
        }
        $tagPage = "https://$($gitea.Host)/$($gitea.Path)/releases/tag/$tag"
        Write-Host "Gitea: $tagPage" -ForegroundColor Green
    }
} finally {
    Remove-Item -LiteralPath $bodyFile -Force -ErrorAction SilentlyContinue
}

Write-Host ''
Write-Host "Версия: $version"
Write-Host "MSI:    $msiPath"
Write-Host "SHA-256:$hash"

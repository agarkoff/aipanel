# Останавливает установленного агента перед заменой файлов MSI.
#
# Скрипт вшивается в пакет (base64 в таблице CustomAction) и запускается самим
# установщиком: вывода не ждут, и ошибка здесь не должна отменять установку.
# Поэтому код выхода всегда 0, а все сбои глушатся.
#
# Путь к exe и каталог состояния подставляет scripts/build-agent-msi.ps1 вместо
# @@EXE@@ и @@HOME@@. Они относительны профиля: пакет собирается на одной
# машине, а ставится на другой, поэтому абсолютный путь вшить нельзя.
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$exe = Join-Path $env:USERPROFILE '@@EXE@@'
$agentHome = Join-Path $env:USERPROFILE '@@HOME@@'

try {
    if (Test-Path -LiteralPath $exe) {
        & $exe stop --home $agentHome 2>$null | Out-Null
    }
} catch {}

# Процессы из этого же exe могли пережить stop (например, у них другой каталог
# состояния). Запущенный файл Windows не даёт перезаписать, поэтому ждём и
# добиваем. Окна (run-window) и ввод (inject) не трогаем: это рабочие процессы.
for ($i = 0; $i -lt 20; $i++) {
    $alive = @()
    try {
        $alive = @(Get-CimInstance Win32_Process -Filter "Name = 'aipanel-agent.exe'" -ErrorAction Stop |
            Where-Object { $_.ExecutablePath -eq $exe -and $_.CommandLine -notmatch '\s(run-window|inject)\s' })
    } catch {}
    if ($alive.Count -eq 0) { break }
    foreach ($proc in $alive) {
        try { Stop-Process -Id $proc.ProcessId -Force -ErrorAction Stop } catch {}
    }
    Start-Sleep -Milliseconds 250
}

exit 0

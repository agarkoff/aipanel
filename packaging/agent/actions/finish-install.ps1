# Настраивает автозапуск и запускает агента после установки файлов MSI.
#
# Скрипт вшивается в пакет (base64 в таблице CustomAction) и запускается самим
# установщиком от имени того, кто ставит пакет. Задача та же, что ставит
# install.ps1 из архива: при входе в Windows и каждые 5 минут — чтобы агент
# поднялся, если упал или его остановили.
#
# Пути подставляет scripts/build-agent-msi.ps1 вместо @@EXE@@, @@HOME@@ и
# @@TASK@@. Путь и каталог относительны профиля: пакет собирается на одной
# машине, а ставится на другой.
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$exe = Join-Path $env:USERPROFILE '@@EXE@@'
$agentHome = Join-Path $env:USERPROFILE '@@HOME@@'
$config = Join-Path $agentHome 'agent.toml'
$taskName = '@@TASK@@'

try {
    $taskArgs = '--headless "' + $exe + '" status --config "' + $config + '" --home "' + $agentHome + '"'
    $action = New-ScheduledTaskAction -Execute 'conhost.exe' -Argument $taskArgs
    $user = $env:USERDOMAIN + '\' + $env:USERNAME
    $logon = New-ScheduledTaskTrigger -AtLogOn -User $user
    $repeat = New-ScheduledTaskTrigger -Once -At (Get-Date).AddMinutes(1) `
        -RepetitionInterval (New-TimeSpan -Minutes 5) -RepetitionDuration (New-TimeSpan -Days 3650)
    $settings = New-ScheduledTaskSettingsSet -StartWhenAvailable -AllowStartIfOnBatteries `
        -DontStopIfGoingOnBatteries -MultipleInstances IgnoreNew -ExecutionTimeLimit ([TimeSpan]::Zero)
    $principal = New-ScheduledTaskPrincipal -UserId $user -LogonType Interactive -RunLevel Limited
    Register-ScheduledTask -TaskName $taskName -Action $action -Trigger @($logon, $repeat) `
        -Settings $settings -Principal $principal -Force | Out-Null
} catch {}

if (Test-Path -LiteralPath $config) {
    # Запускаем агента через задачу: её действие — `conhost --headless ... status`,
    # то есть тот же путь, что и при входе в Windows. Через задачу удобно ещё и
    # потому, что процесс запускает служба планировщика, а не установщик: иначе
    # PowerShell ждёт потомков и MSI не заканчивается, пока живёт агент.
    $started = $false
    try {
        & schtasks.exe /Run /TN $taskName 2>$null | Out-Null
        $started = $LASTEXITCODE -eq 0
    } catch {}
    if (-not $started) {
        try {
            Start-Process -FilePath $exe -ArgumentList @('--config', $config, '--home', $agentHome) `
                -WindowStyle Hidden | Out-Null
        } catch {}
    }
} else {
    # Пакет не носит ни адреса панели, ни токена, поэтому без agent.toml агенту
    # некуда подключаться. Конфиг выдаёт администратор панели.
    try {
        $text = 'Агент AiPanel установлен, но файл настроек не найден:'
        $text += "`r`n" + $config + "`r`n`r`n"
        $text += 'Положите рядом agent.toml, который выдаёт администратор панели, и запустите агента:'
        $text += "`r`n" + $exe + ' status --config "' + $config + '" --home "' + $agentHome + '"'
        (New-Object -ComObject WScript.Shell).Popup($text, 45, 'AiPanel', 48) | Out-Null
    } catch {}
}

exit 0

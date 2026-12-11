# Убирает задачу автозапуска при удалении пакета MSI.
#
# Агент к этому моменту уже остановлен (действие StopAgent), а сам exe удаляет
# установщик. Каталог состояния ~/.aipanel не трогается: в нём настройки,
# подписки и сессии пользователя.
#
# Имя задачи подставляет scripts/build-agent-msi.ps1 вместо @@TASK@@.
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$taskName = '@@TASK@@'

try { Unregister-ScheduledTask -TaskName $taskName -Confirm:$false -ErrorAction Stop } catch {}

exit 0

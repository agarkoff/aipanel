<#
.SYNOPSIS
Строгий гейт для скриптов PowerShell: строгий режим, остановка на ошибке и
запрет служебных переменных (в первую очередь `$home`).

.DESCRIPTION
Правило проекта: скрипт на PowerShell начинается со строгого режима и остановки
на ошибке, а служебные переменные не присваивают и не передают в чужие команды.
См. AGENTS.md, «Скрипты PowerShell: строгий режим и никакого `$home`».

`$home` в PowerShell — не свободное имя, а та же переменная, что `$HOME`, и она
только для чтения. Присваивание в неё не срабатывает: ошибка уходит в поток
ошибок, а скрипт идёт дальше со старым значением — каталогом пользователя. Если
ошибку никто не остановил (нет `$ErrorActionPreference = 'Stop'`), дальше едет
всё, что взяло это значение: так агент один раз запустился с `--home <профиль>`
вместо своего каталога, подключился к боевому серверу вторым экземпляром и
пять минут мигал в панели.

Проверки статические: скрипт ничего не запускает и не меняет, а разбирает файл
настоящим парсером PowerShell, поэтому строка с `$home` в тексте сообщения или
в комментарии нарушением не считается.

1. Файл разбирается: синтаксическая ошибка — нарушение.
2. Первые два оператора файла — `Set-StrictMode -Version Latest` и
   `$ErrorActionPreference = 'Stop'` (в любом порядке; `param()`, атрибуты и
   комментарии перед ними разрешены). Без остановки на ошибке неудачное
   присваивание молча продолжает работу со старым значением; без строгого
   режима опечатка в имени даёт пустоту вместо ошибки.
3. Служебные переменные не присваивают, не объявляют параметрами, не создают
   через `Set-Variable`/`New-Variable` и не берут счётчиком цикла: `$home`,
   `$host`, `$pid`, `$pwd`, `$profile`, `$pshome`, `$true`, `$false`, `$shellid`,
   `$psversiontable`, `$executioncontext`, `$islinux`, `$ismacos`, `$iswindows`.
   Своя область (`$script:home`, `$local:home`) — другая переменная, её можно;
   `$env:HOME` — переменная окружения, тоже можно; `$args`, `$event`, `$input` —
   обычные местные имена, они не в счёт.
4. `$ErrorActionPreference` не ослабляют: `Continue`, `SilentlyContinue` и
   `Ignore` — нарушение. Ослабленный режим и есть «ошибка была, но её никто не
   увидел».
5. Служебную переменную не передают значением `--home`/`-home`/`--config`/
   `-config`: `--home $home` — это каталог пользователя, а не каталог агента.
   Так выглядит та же ошибка, когда присваивание было раньше и его никто не
   заметил.

Команды, которые выполняют вручную (в том числе агент), проверяются так же:
`pwsh scripts/check-pwsh.ps1 -Command '<строка>'`. И первым делом в такой
команде — `$ErrorActionPreference = 'Stop'`: тогда неудачное присваивание
останавливает её, а не оставляет работать с чужим значением.

Код возврата: 0 — чисто, 1 — нарушения, 2 — не удалось прочитать дерево git.

.PARAMETER Path
Проверить только эти файлы или каталоги (по умолчанию — всё дерево репозитория,
а вне git — текущий каталог).

.PARAMETER Command
Проверить одну строку-команду, как её набрали бы в консоли (правила 1, 3–5;
правило о первых двух операторах к одной строке не применяется).

.PARAMETER SelfTest
Прогнать проверки на встроенных образцах: хороший файл проходит, каждый вид
нарушения ловится. Нужен, чтобы гейт можно было переносить в другой проект и
сразу видеть, что он там работает.

.EXAMPLE
pwsh scripts/check-pwsh.ps1

.EXAMPLE
pwsh scripts/check-pwsh.ps1 scripts

.EXAMPLE
pwsh scripts/check-pwsh.ps1 -Command '$home = "C:\x"; aipanel-agent status --home $home'

.EXAMPLE
pwsh scripts/check-pwsh.ps1 -SelfTest
#>

[CmdletBinding()]
param(
  [string[]]$Path = @(),
  [string]$Command = '',
  [switch]$SelfTest
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

# Текст сообщений — по-русски и в UTF-8: в консоли с другой кодовой страницей
# он иначе превращается в мусор.
try { [Console]::OutputEncoding = [System.Text.Encoding]::UTF8 } catch {}

# Служебные переменные, в которые нельзя писать. Первые — те, что только для
# чтения: присваивание в них не срабатывает, ошибка уходит в поток ошибок, а
# значение остаётся старым. `$pwd` и `$profile` пишутся, но это пути самого
# движка, и своё значение в них — тот же тихий подлог. Список короткий нарочно:
# `$args`, `$event`, `$input` и подобные — обычные местные имена, и запрет на
# них ловил бы живой код (`$args = @('pane'); & $tool @args`).
$reserved = @(
  'home', 'host', 'pid', 'pwd', 'profile', 'pshome', 'true', 'false',
  'shellid', 'psversiontable', 'executioncontext', 'islinux', 'ismacos', 'iswindows'
)

# Ключи командной строки, значение которых — каталог или файл настройки: сюда
# служебная переменная попадать не должна.
$homeFlags = @('--home', '-home')
$configFlags = @('--config', '-config')
$homeValues = @('home', 'pshome', 'profile')

# Как назвать переменную в сообщении: `$home` и `$HOME` — одно и то же.
function Get-VariableLabel([string]$name) { '$' + $name.ToLowerInvariant() }

# Имя элемента команды: строка, параметр (`-Home`) или текст как есть.
function Get-ElementName($element) {
  if ($element -is [System.Management.Automation.Language.StringConstantExpressionAst]) { return $element.Value }
  if ($element -is [System.Management.Automation.Language.CommandParameterAst]) { return $element.ParameterName }
  $element.Extent.Text
}

# Служебная переменная? Своя область (`$script:home`) и переменная окружения
# (`$env:HOME`) — это другие переменные, они не в счёт.
function Test-ReservedVariable([System.Management.Automation.Language.VariableExpressionAst]$variable) {
  $path = $variable.VariablePath
  if ($path.IsDriveQualified) { return $false }
  if ($path.IsScript -or $path.IsLocal -or $path.IsPrivate) { return $false }
  $reserved -contains $path.UserPath.ToLowerInvariant()
}

# Оператор-команда: в дереве разбора это PipelineAst с одним CommandAst.
function Get-CommandStatement($statement) {
  if ($statement -isnot [System.Management.Automation.Language.PipelineAst]) { return $null }
  if ($statement.PipelineElements.Count -ne 1) { return $null }
  $element = $statement.PipelineElements[0]
  if ($element -isnot [System.Management.Automation.Language.CommandAst]) { return $null }
  $element
}

# Правая часть присваивания: в дереве разбора она обёрнута в CommandExpressionAst.
function Get-RightExpression([System.Management.Automation.Language.AssignmentStatementAst]$statement) {
  $right = $statement.Right
  if ($right -is [System.Management.Automation.Language.CommandExpressionAst]) { return $right.Expression }
  $right
}

# Оператор — это половина строгого заголовка? `kind` — 'strict' или 'stop'.
function Test-HeaderStatement($statement, [string]$kind) {
  if ($kind -eq 'strict') {
    $cmd = Get-CommandStatement $statement
    if (-not $cmd) { return $false }
    if ($cmd.CommandElements.Count -ne 3) { return $false }
    if ((Get-ElementName $cmd.CommandElements[0]) -ne 'Set-StrictMode') { return $false }
    $rest = ($cmd.CommandElements | Select-Object -Skip 1 | ForEach-Object { $_.Extent.Text }) -join ' '
    return ($rest -match '^-Version\s+Latest$')
  }
  if ($statement -isnot [System.Management.Automation.Language.AssignmentStatementAst]) { return $false }
  $left = $statement.Left
  if ($left -isnot [System.Management.Automation.Language.VariableExpressionAst]) { return $false }
  if ($left.VariablePath.UserPath -ne 'ErrorActionPreference') { return $false }
  $right = Get-RightExpression $statement
  if ($right -isnot [System.Management.Automation.Language.StringConstantExpressionAst]) { return $false }
  $right.Value -eq 'Stop'
}

# Первые два оператора: строгий режим и остановка на ошибке.
function Add-HeaderViolation {
  param(
    [System.Management.Automation.Language.ScriptBlockAst]$Ast,
    [string]$Name,
    [System.Collections.Generic.List[string]]$Into
  )
  $statements = @($Ast.EndBlock.Statements)
  $first = if ($statements.Count -gt 0) { $statements[0] } else { $null }
  $second = if ($statements.Count -gt 1) { $statements[1] } else { $null }
  $ok = $false
  foreach ($pair in @(@('strict', 'stop'), @('stop', 'strict'))) {
    if (-not $first -or -not $second) { continue }
    if ((Test-HeaderStatement $first $pair[0]) -and (Test-HeaderStatement $second $pair[1])) { $ok = $true; break }
  }
  if ($ok) { return }
  $at = if ($first) { $first.Extent.StartLineNumber } else { 1 }
  $Into.Add(('{0}:{1}  первые два оператора — Set-StrictMode -Version Latest и $ErrorActionPreference = ''Stop''' -f $Name, $at))
}

# Служебные переменные: присваивание, параметр, Set-Variable, счётчик цикла,
# значение ключа --home/--config.
function Add-VariableViolations {
  param(
    [System.Management.Automation.Language.ScriptBlockAst]$Ast,
    [string]$Name,
    [System.Collections.Generic.List[string]]$Into
  )

  $assignments = @($Ast.FindAll({
        param($node) $node -is [System.Management.Automation.Language.AssignmentStatementAst]
      }, $true))
  foreach ($node in $assignments) {
    $left = $node.Left
    if ($left -isnot [System.Management.Automation.Language.VariableExpressionAst]) { continue }
    if (-not (Test-ReservedVariable $left)) { continue }
    $Into.Add(('{0}:{1}  присваивание служебной переменной {2}' -f $Name, $node.Extent.StartLineNumber, (Get-VariableLabel $left.VariablePath.UserPath)))
  }

  foreach ($block in @($Ast.FindAll({ param($node) $node -is [System.Management.Automation.Language.ParamBlockAst] }, $true))) {
    foreach ($p in $block.Parameters) {
      $var = $p.Name.VariablePath.UserPath
      if ($reserved -contains $var.ToLowerInvariant()) {
        $Into.Add(('{0}:{1}  параметр {2} — служебная переменная' -f $Name, $p.Extent.StartLineNumber, (Get-VariableLabel $var)))
      }
    }
  }

  foreach ($loop in @($Ast.FindAll({ param($node) $node -is [System.Management.Automation.Language.ForEachStatementAst] }, $true))) {
    $var = $loop.Variable
    if ($var -isnot [System.Management.Automation.Language.VariableExpressionAst]) { continue }
    if (-not (Test-ReservedVariable $var)) { continue }
    $Into.Add(('{0}:{1}  счётчик цикла {2} — служебная переменная' -f $Name, $loop.Extent.StartLineNumber, (Get-VariableLabel $var.VariablePath.UserPath)))
  }

  foreach ($cmd in @($Ast.FindAll({ param($node) $node -is [System.Management.Automation.Language.CommandAst] }, $true))) {
    if ($cmd.CommandElements.Count -eq 0) { continue }
    $verb = Get-ElementName $cmd.CommandElements[0]
    if ($verb -in @('Set-Variable', 'New-Variable', 'Remove-Variable')) {
      # Имя — это то, что стоит после -Name (или первым аргументом); значение
      # (`-Value 'home'`) служебной переменной не делает.
      $nameArg = $null
      for ($i = 1; $i -lt $cmd.CommandElements.Count; $i++) {
        $el = $cmd.CommandElements[$i]
        if ($el -is [System.Management.Automation.Language.CommandParameterAst] -and $el.ParameterName -eq 'Name') {
          if ($i + 1 -lt $cmd.CommandElements.Count) { $nameArg = $cmd.CommandElements[$i + 1] }
          break
        }
      }
      if (-not $nameArg -and $cmd.CommandElements.Count -gt 1) { $nameArg = $cmd.CommandElements[1] }
      if ($nameArg -is [System.Management.Automation.Language.StringConstantExpressionAst]) {
        if ($reserved -contains $nameArg.Value.ToLowerInvariant()) {
          $Into.Add(('{0}:{1}  {2} для служебной переменной {3}' -f $Name, $cmd.Extent.StartLineNumber, $verb, (Get-VariableLabel $nameArg.Value)))
        }
      }
    }
    # `--home $home`, `--config $profile`: значение — каталог пользователя, а не
    # каталог агента или файл настройки. `--home` парсер видит обычной строкой,
    # а `-Home` — параметром команды, поэтому смотрим оба вида.
    for ($i = 0; $i -lt $cmd.CommandElements.Count - 1; $i++) {
      $flag = $cmd.CommandElements[$i]
      $key = ''
      if ($flag -is [System.Management.Automation.Language.CommandParameterAst]) {
        $key = $flag.ParameterName.ToLowerInvariant()
      } elseif ($flag -is [System.Management.Automation.Language.StringConstantExpressionAst]) {
        $key = $flag.Value.ToLowerInvariant()
      }
      if (-not $key) { continue }
      $isHome = ($homeFlags -contains $key) -or ($key -eq 'home')
      $isConfig = ($configFlags -contains $key) -or ($key -eq 'config')
      if (-not $isHome -and -not $isConfig) { continue }
      $value = $cmd.CommandElements[$i + 1]
      if ($value -isnot [System.Management.Automation.Language.VariableExpressionAst]) { continue }
      if ($value.VariablePath.IsDriveQualified) { continue }
      $var = $value.VariablePath.UserPath.ToLowerInvariant()
      $bad = ($isHome -and $homeValues -contains $var) -or ($isConfig -and ($var -eq 'home' -or $var -eq 'pshome'))
      if ($bad) {
        $Into.Add(('{0}:{1}  {2} {3}: служебная переменная вместо пути' -f $Name, $cmd.Extent.StartLineNumber, $key, (Get-VariableLabel $var)))
      }
    }
  }
}

# Ослабление остановки на ошибке.
function Add-WeakStopViolations {
  param(
    [System.Management.Automation.Language.ScriptBlockAst]$Ast,
    [string]$Name,
    [System.Collections.Generic.List[string]]$Into
  )
  foreach ($node in @($Ast.FindAll({ param($n) $n -is [System.Management.Automation.Language.AssignmentStatementAst] }, $true))) {
    $left = $node.Left
    if ($left -isnot [System.Management.Automation.Language.VariableExpressionAst]) { continue }
    if ($left.VariablePath.UserPath -ne 'ErrorActionPreference') { continue }
    $right = Get-RightExpression $node
    $ok = $right -is [System.Management.Automation.Language.StringConstantExpressionAst] -and $right.Value -eq 'Stop'
    if (-not $ok) {
      $Into.Add(('{0}:{1}  $ErrorActionPreference ослаблен: ошибки не остановят скрипт' -f $Name, $node.Extent.StartLineNumber))
    }
  }
}

# Все нарушения текста: файла (`-CheckHeader`) или одной команды.
function Test-ScriptText {
  param(
    [string]$Text,
    [string]$Name,
    [bool]$CheckHeader
  )
  $found = New-Object System.Collections.Generic.List[string]
  $tokens = $null
  $errors = $null
  $ast = [System.Management.Automation.Language.Parser]::ParseInput($Text, [ref]$tokens, [ref]$errors)
  if ($errors.Count -gt 0) {
    $e = $errors[0]
    $found.Add(('{0}:{1}  не разбирается: {2}' -f $Name, $e.Extent.StartLineNumber, $e.Message))
    return $found
  }
  if ($CheckHeader) { Add-HeaderViolation -Ast $ast -Name $Name -Into $found }
  Add-VariableViolations -Ast $ast -Name $Name -Into $found
  Add-WeakStopViolations -Ast $ast -Name $Name -Into $found
  $found
}

function Test-ScriptFile([string]$full, [string]$rel) {
  Test-ScriptText -Text ([System.IO.File]::ReadAllText($full)) -Name $rel -CheckHeader $true
}

# Встроенные образцы: гейт, который не ловит то, ради чего написан, хуже
# отсутствующего.
function Invoke-SelfTest {
  $head = "Set-StrictMode -Version Latest`n`$ErrorActionPreference = 'Stop'`n"
  $cases = @(
    @{ Name = 'чистый файл'; Text = $head + '$agentHome = ''C:\x''' + "`n"; Want = 0 },
    @{ Name = 'присваивание $home'; Text = $head + '$home = ''C:\x''' + "`n"; Want = 1 },
    @{ Name = 'присваивание $HOME заглавными'; Text = $head + '$HOME = ''C:\x''' + "`n"; Want = 1 },
    @{ Name = 'присваивание $host'; Text = $head + '$host = ''x''' + "`n"; Want = 1 },
    @{ Name = 'присваивание $pwd'; Text = $head + '$pwd = ''C:\x''' + "`n"; Want = 1 },
    @{ Name = 'присваивание через +='; Text = $head + '$home += ''x''' + "`n"; Want = 1 },
    @{ Name = 'параметр $home'; Text = 'param([string]$home)' + "`n" + $head; Want = 1 },
    @{ Name = 'Set-Variable home'; Text = $head + 'Set-Variable -Name home -Value ''x''' + "`n"; Want = 1 },
    @{ Name = 'значение Set-Variable не имя'; Text = $head + 'Set-Variable -Name dir -Value ''home''' + "`n"; Want = 0 },
    @{ Name = 'счётчик цикла $home'; Text = $head + 'foreach ($home in 1..2) { $home }' + "`n"; Want = 1 },
    @{ Name = 'своё имя $args для аргументов'; Text = $head + '$args = @(''pane''); & tool @args' + "`n"; Want = 0 },
    @{ Name = '--home $home'; Text = $head + 'aipanel-agent status --home $home' + "`n"; Want = 1 },
    @{ Name = '--home $agentHome'; Text = $head + 'aipanel-agent status --home $agentHome' + "`n"; Want = 0 },
    @{ Name = 'своя область $script:home'; Text = $head + '$script:home = ''C:\x''' + "`n"; Want = 0 },
    @{ Name = 'переменная окружения $env:HOME'; Text = $head + '$env:HOME = ''C:\x''' + "`n"; Want = 0 },
    @{ Name = 'строка с $home в тексте'; Text = $head + 'Write-Host "домашний каталог: $home"' + "`n"; Want = 0 },
    @{ Name = 'комментарий про $home'; Text = $head + '# здесь был $home = ''x''' + "`n"; Want = 0 },
    @{ Name = 'без строгого заголовка'; Text = '$agentHome = ''C:\x''' + "`n"; Want = 1 },
    @{ Name = 'заголовок после кода'; Text = 'Write-Host 1' + "`n" + $head; Want = 1 },
    @{ Name = 'ослабленный ErrorActionPreference'; Text = $head + '$ErrorActionPreference = ''SilentlyContinue''' + "`n"; Want = 1 },
    @{ Name = 'синтаксическая ошибка'; Text = $head + 'if (' + "`n"; Want = 1 }
  )
  $bad = 0
  foreach ($case in $cases) {
    $found = @(Test-ScriptText -Text $case.Text -Name 'образец' -CheckHeader $true)
    if ($found.Count -eq $case.Want) {
      Write-Host ('ok    {0}' -f $case.Name)
      continue
    }
    $bad += 1
    Write-Host ('FAIL  {0}: ожидалось нарушений {1}, найдено {2}' -f $case.Name, $case.Want, $found.Count)
    foreach ($v in $found) { Write-Host "        $v" }
  }
  if ($bad -gt 0) {
    Write-Host ''
    Write-Host ("Гейт не работает: {0} из {1} образцов проверены неверно." -f $bad, $cases.Count)
    return 1
  }
  Write-Host ''
  Write-Host ("Самопроверка пройдена: {0} образцов." -f $cases.Count)
  return 0
}

if ($SelfTest) { exit (Invoke-SelfTest) }

if ($Command) {
  $found = @(Test-ScriptText -Text $Command -Name 'команда' -CheckHeader $false)
  if ($found.Count -gt 0) {
    Write-Host 'Нарушения в команде:'
    foreach ($v in $found) { Write-Host "  $v" }
    Write-Host ''
    Write-Host 'Служебные переменные в PowerShell заняты: $home — это $HOME, и он только'
    Write-Host 'для чтения. Возьмите своё имя ($agentHome, $panelHome) и начните команду'
    Write-Host 'с $ErrorActionPreference = ''Stop'' — тогда неудачное присваивание её'
    Write-Host 'остановит, а не оставит работать с чужим значением.'
    exit 1
  }
  Write-Host 'Нарушений в команде нет.'
  exit 0
}

# Гит, запустивший скрипт из хука, оставляет в окружении GIT_DIR и
# GIT_WORK_TREE; с ними `-C` считает деревом каталог скрипта, а не репозиторий.
# Подсказки окружения убираем.
foreach ($v in 'GIT_DIR', 'GIT_WORK_TREE', 'GIT_INDEX_FILE', 'GIT_PREFIX', 'GIT_COMMON_DIR', 'GIT_OBJECT_DIRECTORY') {
  Remove-Item "Env:$v" -ErrorAction SilentlyContinue
}
# Корень — у текущего каталога. Каталог скрипта для этого не годится: гейт
# бывает системным инструментом (`~/.local/bin/check-pwsh.ps1`), и тогда его
# каталог — не проект, а домашний репозиторий. Из хука git всё равно запускает
# из корня, а вручную скрипт зовут из проекта, который проверяют.
$root = $null
if (Get-Command git -ErrorAction SilentlyContinue) {
  $top = & git -C (Get-Location).Path rev-parse --show-toplevel 2>$null
  if ($top) { $root = ($top | Select-Object -First 1).Trim() }
}

# Гейт переносится в другой проект как есть, поэтому работает и без git: тогда
# проверяется то, что указали в -Path, а без -Path — текущий каталог.
$base = if ($root) { $root } else { (Get-Location).Path }
$wanted = @()
foreach ($p in $Path) {
  # Путь можно писать и от корня репозитория, и от текущего каталога.
  $abs = if ([System.IO.Path]::IsPathRooted($p)) { $p } else { Join-Path $base $p }
  if (-not (Test-Path -LiteralPath $abs)) {
    $abs = if ([System.IO.Path]::IsPathRooted($p)) { $p } else { Join-Path (Get-Location) $p }
  }
  if (-not (Test-Path -LiteralPath $abs)) {
    Write-Host "Путь не найден: $p"
    exit 2
  }
  $wanted += [System.IO.Path]::GetFullPath($abs).Replace('\', '/').TrimEnd('/')
}

$exts = @('.ps1', '.psm1')
$selfFull = [System.IO.Path]::GetFullPath($PSCommandPath).Replace('\', '/')
$files = New-Object System.Collections.Generic.List[object]

function Add-File([string]$full, [string]$name) {
  $full = [System.IO.Path]::GetFullPath($full).Replace('\', '/')
  if ($full -ieq $selfFull) { return }
  $files.Add([pscustomobject]@{ Full = $full; Name = $name })
}

# Явно указанные пути читаются с диска: так гейт работает и вне git, и для
# каталога из другого проекта.
function Add-FromDisk([string]$wanted) {
  $cwd = (Get-Location).Path.Replace('\', '/').TrimEnd('/')
  if (Test-Path -LiteralPath $wanted -PathType Leaf) {
    Add-File $wanted (Split-Path $wanted -Leaf)
    return
  }
  foreach ($f in @(Get-ChildItem -LiteralPath $wanted -Recurse -File -ErrorAction SilentlyContinue)) {
    if ([System.IO.Path]::GetExtension($f.Name).ToLowerInvariant() -notin $exts) { continue }
    $full = $f.FullName.Replace('\', '/')
    if ($full -match '(^|/)(target[^/]*|node_modules|\.git)/') { continue }
    $name = if ($full.StartsWith("$cwd/")) { $full.Substring($cwd.Length + 1) } else { $full }
    Add-File $full $name
  }
}

if ($wanted.Count -gt 0) {
  foreach ($w in $wanted) { Add-FromDisk $w }
} elseif ($root) {
  # Отслеживаемые и новые (но не игнорируемые) файлы: проверка должна ловить и
  # файл, который ещё не закоммитили.
  $listed = & git -C $root ls-files -z --cached --others --exclude-standard
  if ($LASTEXITCODE -ne 0) {
    Write-Host 'Не удалось получить список файлов: git ls-files завершился с ошибкой.'
    exit 2
  }
  foreach ($f in (($listed -split "`0") | Where-Object { $_ })) {
    $rel = $f.Replace('\', '/')
    if ([System.IO.Path]::GetExtension($rel).ToLowerInvariant() -notin $exts) { continue }
    if ($rel -match '(^|/)(target[^/]*|node_modules)/') { continue }
    Add-File (Join-Path $root $rel) $rel
  }
} else {
  # Ни git, ни -Path: проверяем текущий каталог. Гейт — системный инструмент, и
  # в простом каталоге скриптов он должен работать без всякой подготовки.
  Add-FromDisk (Get-Location).Path
}

if ($files.Count -eq 0) {
  Write-Host 'Скриптов PowerShell не найдено: проверять нечего.'
  exit 2
}

$violations = New-Object System.Collections.Generic.List[string]
foreach ($f in $files) {
  foreach ($v in @(Test-ScriptFile -Full $f.Full -Rel $f.Name)) { $violations.Add($v) }
}

Write-Host ("Проверено файлов: {0}" -f $files.Count)
if ($violations.Count -gt 0) {
  Write-Host ''
  Write-Host 'Нарушения: строгий режим, остановка на ошибке или служебные переменные.'
  foreach ($v in $violations) { Write-Host "  $v" }
  Write-Host ''
  Write-Host 'Скрипт начинается так:'
  Write-Host ''
  Write-Host '  Set-StrictMode -Version Latest'
  Write-Host '  $ErrorActionPreference = ''Stop'''
  Write-Host ''
  Write-Host 'Служебные переменные не присваивают и не передают в --home/--config:'
  Write-Host '$home — это $HOME, и он только для чтения. Своё имя ($agentHome,'
  Write-Host '$panelHome) ничего не ломает, а служебное молча оставляет старое'
  Write-Host 'значение — каталог пользователя — и скрипт едет дальше с ним.'
  Write-Host 'Здесь правило описано в AGENTS.md, «Скрипты PowerShell: строгий режим и'
  Write-Host 'никакого $home»; в другом проекте — допишите его в свой AGENTS.md.'
  exit 1
}
Write-Host 'Скрипты PowerShell строгие, служебные переменные не тронуты.'
exit 0

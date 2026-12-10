<#
.SYNOPSIS
Ищет блокировку, взятую второй раз в том же выражении.

.DESCRIPTION
Правило проекта: блокировку (`self.lock()`, `app.lock()` и любая другая
`std::sync::Mutex`) не берут дважды в одном выражении. См. AGENTS.md,
«Блокировки: одну не берут дважды».

`std::sync::Mutex` не реентрантный: второй захват на том же потоке — не ошибка,
а вечное ожидание. Хранитель, созданный как временное значение, живёт до конца
оператора, поэтому такая строка

    let path = self.lock().known.get(sid).or_else(|| self.find_path(sid))?;

навсегда подвешивает не только этот вызов, но и всех, кому нужна та же
блокировка: у агента так умирал весь Claude Code — лента вставала на «Загрузка
ленты…», пока агента не перезапустят. Поэтому проверка статическая и строгая:
после `.lock()` в том же операторе не должно быть вызовов методов того же
объекта. Хранителя берут отдельным оператором, а поиск и прочие вызовы делают
до или после него.

Скрипт ничего не меняет: читает файлы под git и печатает `файл:строка`.
Комментарии и строковые литералы не проверяются — пример кода в пояснении не
является захватом блокировки.

Код возврата: 0 — чисто, 1 — нарушения, 2 — не удалось прочитать дерево git.

.PARAMETER Path
Проверить только эти файлы или каталоги (по умолчанию — всё дерево).

.EXAMPLE
pwsh scripts/check-locks.ps1

.EXAMPLE
pwsh scripts/check-locks.ps1 crates/agent/src
#>

[CmdletBinding()]
param(
  [string[]]$Path = @()
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

# Текст сообщений — по-русски и в UTF-8: в консоли с другой кодовой страницей
# он иначе превращается в мусор.
try { [Console]::OutputEncoding = [System.Text.Encoding]::UTF8 } catch {}

# Только код проекта: тесты и скрипты проверяются наравне с остальным.
$exts = @('.rs')

# Гит, запустивший скрипт из хука, оставляет в окружении GIT_DIR и
# GIT_WORK_TREE; с ними `-C` считает деревом каталог скрипта, а не репозиторий.
# Корень ищем по каталогу скрипта, без подсказок окружения.
foreach ($v in 'GIT_DIR', 'GIT_WORK_TREE', 'GIT_INDEX_FILE', 'GIT_PREFIX', 'GIT_COMMON_DIR', 'GIT_OBJECT_DIRECTORY') {
  Remove-Item "Env:$v" -ErrorAction SilentlyContinue
}
$root = & git -C $PSScriptRoot rev-parse --show-toplevel 2>$null
if (-not $root) {
  Write-Host 'Не удалось определить корень репозитория: git не отвечает.'
  exit 2
}
$root = ($root | Select-Object -First 1).Trim()

# Отслеживаемые и новые (но не игнорируемые) файлы: проверка должна ловить и
# файл, который ещё не закоммитили.
$listed = & git -C $root ls-files -z --cached --others --exclude-standard
if ($LASTEXITCODE -ne 0) {
  Write-Host 'Не удалось получить список файлов: git ls-files завершился с ошибкой.'
  exit 2
}
$listed = ($listed -split "`0") | Where-Object { $_ }
$selfFull = [System.IO.Path]::GetFullPath($PSCommandPath).Replace('\', '/')

$scan = New-Object System.Collections.Generic.List[string]
foreach ($f in $listed) {
  $rel = $f.Replace('\', '/')
  $ext = [System.IO.Path]::GetExtension($rel).ToLowerInvariant()
  if ($exts -notcontains $ext) { continue }
  # Каталоги сборки и зависимостей: это не исходники проекта.
  if ($rel -match '(^|/)(target[^/]*|node_modules)/') { continue }
  $full = [System.IO.Path]::GetFullPath((Join-Path $root $rel)).Replace('\', '/')
  if ($full -ieq $selfFull) { continue }
  $scan.Add($rel)
}

if ($Path.Count -gt 0) {
  $wanted = @()
  foreach ($p in $Path) {
    # Путь можно писать и от корня репозитория, и от текущего каталога.
    $abs = if ([System.IO.Path]::IsPathRooted($p)) { $p } else { Join-Path $root $p }
    if (-not (Test-Path -LiteralPath $abs)) {
      $abs = if ([System.IO.Path]::IsPathRooted($p)) { $p } else { Join-Path (Get-Location) $p }
    }
    $wanted += [System.IO.Path]::GetFullPath($abs).Replace('\', '/').TrimEnd('/')
  }
  $scan = @(
    $scan | Where-Object {
      $full = [System.IO.Path]::GetFullPath((Join-Path $root $_)).Replace('\', '/')
      $hit = $false
      foreach ($w in $wanted) {
        if ($full -ieq $w -or $full.StartsWith("$w/")) { $hit = $true; break }
      }
      $hit
    }
  )
  if ($scan.Count -eq 0) {
    Write-Host 'Под указанные пути не попал ни один файл с кодом: проверять нечего.'
    exit 2
  }
}

# Хранитель блокировки в объекте, у которого её берут: после `.lock()` в том же
# операторе вызов метода этого объекта означает второй захват (`self.find_path`,
# `app.something`). `me` — тот же объект под местным именем.
$owner = '\b(?:self|app|agent|me)\s*\.\s*([A-Za-z_]\w*)\s*\('

# Комментарии и литералы заменяются пробелами с сохранением переводов строк:
# номера строк в сообщениях должны совпадать с файлом, а код внутри строки
# (`"self.lock()"` в тесте или пояснении) — не обращение к блокировке.
function Hide-Noise([string]$text) {
  $patterns = @(
    '(?s)r#*"(?:\\.|[^"\\])*?"#*',          # сырая строка r"…", r#"…"#
    '(?s)b?"(?:\\.|[^"\\])*"',               # обычная строка, в том числе b"…"
    '''(?:\\.|[^''\\])''',                    # символьный литерал, но не время жизни 'a
    '(?s)/\*.*?\*/',                         # блочный комментарий
    '//[^\n]*'                               # строчный комментарий
  )
  foreach ($p in $patterns) {
    $text = [regex]::Replace($text, $p, { param($m) [regex]::Replace($m.Value, '[^\n]', ' ') })
  }
  $text
}

# Регион вокруг позиции `$at`: до `;`, `{`, `}` на нулевой глубине скобок. Если
# оператор заканчивается открывающей скобкой (`if let`/`match` по хранителю),
# в регион входит и тело блока: временное значение из условия живёт до конца
# блока, а не до его открывающей скобки.
function Get-Region([string]$text, [int]$at) {
  $open = '(['
  $close = ')]'
  $i = $at - 1
  $depth = 0
  $start = 0
  while ($i -ge 0) {
    $c = $text[$i]
    if ($close.IndexOf($c) -ge 0) { $depth++ }
    elseif ($open.IndexOf($c) -ge 0) { if ($depth -gt 0) { $depth-- } }
    elseif ($depth -eq 0 -and ($c -eq ';' -or $c -eq '{' -or $c -eq '}')) { $start = $i + 1; break }
    $i--
  }
  $i = $at
  $depth = 0
  $end = $text.Length
  while ($i -lt $text.Length) {
    $c = $text[$i]
    if ($open.IndexOf($c) -ge 0) { $depth++ }
    elseif ($close.IndexOf($c) -ge 0) { if ($depth -gt 0) { $depth-- } }
    elseif ($depth -eq 0 -and ($c -eq ';' -or $c -eq '}')) { $end = $i; break }
    elseif ($depth -eq 0 -and $c -eq '{') {
      # Скобка блока: ищем парную и включаем тело в регион.
      $n = 0
      $j = $i
      while ($j -lt $text.Length) {
        if ($text[$j] -eq '{') { $n++ }
        elseif ($text[$j] -eq '}') {
          $n--
          if ($n -eq 0) { $j++; break }
        }
        $j++
      }
      $end = $j
      break
    }
    $i++
  }
  @($start, $end)
}

function Get-Line([string]$text, [int]$offset) {
  $line = 1
  $i = 0
  while ($i -lt $offset -and $i -lt $text.Length) {
    if ($text[$i] -eq "`n") { $line++ }
    $i++
  }
  $line
}

$violations = New-Object System.Collections.Generic.List[string]
foreach ($rel in $scan) {
  $full = Join-Path $root $rel
  $text = Hide-Noise ([System.IO.File]::ReadAllText($full))
  foreach ($lock in [regex]::Matches($text, '\.\s*lock\s*\(')) {
    $bounds = Get-Region $text $lock.Index
    $start = [int]$bounds[0]
    $end = [int]$bounds[1]
    if ($end -le $lock.Index) { continue }
    $after = $text.Substring($lock.Index + $lock.Length, $end - $lock.Index - $lock.Length)
    # Второй захват в том же операторе — та же ошибка, даже без вызова метода.
    $second = [regex]::Match($after, '\.\s*lock\s*\(')
    $call = [regex]::Match($after, $owner)
    if (-not $second.Success -and -not $call.Success) { continue }
    $hit = if ($second.Success) { $second } else { $call }
    $line = Get-Line $text ($lock.Index + $lock.Length + $hit.Index)
    $snippet = ($text.Substring($start, $end - $start) -replace '\s+', ' ').Trim()
    if ($snippet.Length -gt 160) { $snippet = $snippet.Substring(0, 160) + '…' }
    $violations.Add(('{0}:{1}  {2}' -f $rel, $line, $snippet.TrimStart([char[]]'{ ')))
  }
}

Write-Host ("Проверено файлов: {0}" -f $scan.Count)
if ($violations.Count -gt 0) {
  Write-Host ''
  Write-Host 'Нарушения: блокировка берётся второй раз в том же операторе.'
  foreach ($v in $violations) { Write-Host "  $v" }
  Write-Host ''
  Write-Host 'Возьмите хранителя отдельным оператором, а поиск пути и прочие вызовы'
  Write-Host 'того же объекта сделайте до или после него:'
  Write-Host ''
  Write-Host '  let known = self.lock().known.get(sid).and_then(|k| k.path.clone());'
  Write-Host '  let path = known.or_else(|| self.find_path(sid))?;'
  Write-Host ''
  Write-Host 'Второй захват std::sync::Mutex на том же потоке не ошибка, а вечное'
  Write-Host 'ожидание — см. AGENTS.md, «Блокировки: одну не берут дважды».'
  exit 1
}
Write-Host 'Повторных захватов блокировки нет.'
exit 0

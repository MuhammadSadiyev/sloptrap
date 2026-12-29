param(
  [string]$OutGif = "assets/demo.gif"
)

$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Drawing

$W = 1040
$H = 600
$PadX = 28
$TopBarH = 44
$PadY = 22
$LineH = 23
$FontSize = 14

# TokyoNight palette
function HexColor([string]$hex) {
  return [System.Drawing.ColorTranslator]::FromHtml($hex)
}
$cBg      = HexColor "#1a1b26"
$cBar     = HexColor "#16161e"
$cBorder  = HexColor "#292e42"
$cFg      = HexColor "#c0caf5"
$cMuted   = HexColor "#565f89"
$cDim     = HexColor "#787c99"
$cRed     = HexColor "#f7768e"
$cGreen   = HexColor "#9ece6a"
$cYellow  = HexColor "#e0af68"
$cBlue    = HexColor "#7aa2f7"
$cCyan    = HexColor "#7dcfff"
$cMagenta = HexColor "#bb9af7"
$cDotR    = HexColor "#ff5f56"
$cDotY    = HexColor "#ffbd2e"
$cDotG    = HexColor "#27c93f"

$fontMono  = New-Object System.Drawing.Font("Consolas", $FontSize, [System.Drawing.FontStyle]::Regular, [System.Drawing.GraphicsUnit]::Pixel)
$fontBold  = New-Object System.Drawing.Font("Consolas", $FontSize, [System.Drawing.FontStyle]::Bold, [System.Drawing.GraphicsUnit]::Pixel)
$fontTitle = New-Object System.Drawing.Font("Segoe UI", 12, [System.Drawing.FontStyle]::Regular, [System.Drawing.GraphicsUnit]::Pixel)

function New-Segment([string]$text, $color, [bool]$bold = $false) {
  return [PSCustomObject]@{ Text = $text; Color = $color; Bold = $bold }
}
function SegLine($segments) { return ,$segments }

function Draw-Frame([string]$outPath, [object[]]$lines, [string]$title = "sloptrap — terminal", [bool]$cursor = $false) {
  $bmp = New-Object System.Drawing.Bitmap($W, $H)
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
  $g.TextRenderingHint = [System.Drawing.Text.TextRenderingHint]::ClearTypeGridFit
  $g.Clear($cBg)

  $barBrush = New-Object System.Drawing.SolidBrush($cBar)
  $g.FillRectangle($barBrush, 0, 0, $W, $TopBarH)
  $barBrush.Dispose()

  $borderPen = New-Object System.Drawing.Pen($cBorder, 1)
  $g.DrawLine($borderPen, 0, $TopBarH, $W, $TopBarH)
  $g.DrawRectangle($borderPen, 0, 0, $W - 1, $H - 1)
  $borderPen.Dispose()

  foreach ($d in @(@(22,$cDotR), @(44,$cDotY), @(66,$cDotG))) {
    $b = New-Object System.Drawing.SolidBrush($d[1])
    $g.FillEllipse($b, $d[0], 15, 13, 13)
    $b.Dispose()
  }

  $tb = New-Object System.Drawing.SolidBrush($cDim)
  $ts = $g.MeasureString($title, $fontTitle)
  $g.DrawString($title, $fontTitle, $tb, ($W - $ts.Width) / 2, 13)
  $tb.Dispose()

  $sf = [System.Drawing.StringFormat]::GenericTypographic
  $sf.FormatFlags = $sf.FormatFlags -bor [System.Drawing.StringFormatFlags]::MeasureTrailingSpaces
  $y = $TopBarH + $PadY
  $lastX = [float]$PadX
  $lastY = [float]$y

  foreach ($line in $lines) {
    $x = [float]$PadX
    foreach ($seg in $line) {
      $f = if ($seg.Bold) { $fontBold } else { $fontMono }
      $sb = New-Object System.Drawing.SolidBrush($seg.Color)
      $g.DrawString($seg.Text, $f, $sb, $x, $y, $sf)
      $sz = $g.MeasureString($seg.Text, $f, 2000, $sf)
      $x += $sz.Width
      $sb.Dispose()
    }
    $lastX = $x
    $lastY = $y
    $y += $LineH
  }

  if ($cursor) {
    $cb = New-Object System.Drawing.SolidBrush($cCyan)
    $g.FillRectangle($cb, $lastX + 2, $lastY + 2, 8, 16)
    $cb.Dispose()
  }

  $bmp.Save($outPath, [System.Drawing.Imaging.ImageFormat]::Png)
  $g.Dispose()
  $bmp.Dispose()
}

$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ("sloptrap-gif-" + [guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $tmp | Out-Null

try {
  $frameDefs = @()
  $addFrame = {
    param([object[]]$lines, [double]$dur, [bool]$cur = $false, [string]$title = "sloptrap — zero-token AST diff gate")
    $idx = $frameDefs.Count
    $p = Join-Path $tmp ("f_{0:D3}.png" -f $idx)
    Draw-Frame $p $lines $title $cur
    $script:frameDefs += [PSCustomObject]@{ Path = $p; Dur = $dur }
  }

  $cmd1 = "npx sloptrap audit --commits 30"
  foreach ($step in @("npx sloptrap ", $cmd1)) {
    & $addFrame @(
      (SegLine @((New-Segment "$ " $cGreen $true), (New-Segment $step $cFg $true)))
    ) 0.25 $true
  }

  $auditOut = @(
    (SegLine @((New-Segment "$ " $cGreen $true), (New-Segment $cmd1 $cFg $true))),
    (SegLine @((New-Segment "sloptrap audit -- last 30 commit(s) (30 file(s), " $cCyan $true), (New-Segment "88ms" $cGreen $true), (New-Segment ", 0 LLM tokens)" $cCyan $true))),
    (SegLine @((New-Segment "------------------------------------------------------------------------" $cBorder))),
    (SegLine @((New-Segment "8 error(s)" $cRed $true), (New-Segment " | " $cMuted), (New-Segment "1 warning(s)" $cYellow $true), (New-Segment " | " $cMuted), (New-Segment "5 affected commit(s)" $cFg $true))),
    (SegLine @((New-Segment "" $cFg))),
    (SegLine @((New-Segment "BY RULE" $cBlue $true))),
    (SegLine @((New-Segment "  SL001  " $cRed $true), (New-Segment "swallowed-error      " $cFg), (New-Segment "error" $cRed), (New-Segment "    2" $cFg $true))),
    (SegLine @((New-Segment "  SL031  " $cRed $true), (New-Segment "debug-leftover       " $cFg), (New-Segment "error" $cRed), (New-Segment "    2" $cFg $true))),
    (SegLine @((New-Segment "  SL002  " $cRed $true), (New-Segment "stub-panic           " $cFg), (New-Segment "error" $cRed), (New-Segment "    1" $cFg $true))),
    (SegLine @((New-Segment "  SL013  " $cRed $true), (New-Segment "deleted-assertion    " $cFg), (New-Segment "error" $cRed), (New-Segment "    1" $cFg $true))),
    (SegLine @((New-Segment "  SL020  " $cRed $true), (New-Segment "suppression-bypass   " $cFg), (New-Segment "error" $cRed), (New-Segment "    1" $cFg $true))),
    (SegLine @((New-Segment "  SL030  " $cRed $true), (New-Segment "truncation-marker    " $cFg), (New-Segment "error" $cRed), (New-Segment "    1" $cFg $true))),
    (SegLine @((New-Segment "  SL021  " $cYellow $true), (New-Segment "lazy-any             " $cFg), (New-Segment "warn " $cYellow), (New-Segment "    1" $cFg $true))),
    (SegLine @((New-Segment "" $cFg))),
    (SegLine @((New-Segment "TOP AFFECTED COMMITS" $cBlue $true))),
    (SegLine @((New-Segment "  b6acdae  " $cMagenta), (New-Segment " 2 err,  1 warn  " $cFg), (New-Segment "[SL020, SL021, SL030]" $cYellow), (New-Segment "  chore: quick patch config value" $cDim))),
    (SegLine @((New-Segment "  31a0c2e  " $cMagenta), (New-Segment " 2 err,  0 warn  " $cFg), (New-Segment "[SL002, SL031]" $cRed), (New-Segment "         wip: parser stub implementation" $cDim))),
    (SegLine @((New-Segment "  944d6de  " $cMagenta), (New-Segment " 2 err,  0 warn  " $cFg), (New-Segment "[SL001, SL031]" $cRed), (New-Segment "         fix: retry logic without err check" $cDim))),
    (SegLine @((New-Segment "  3883a0b  " $cMagenta), (New-Segment " 1 err,  0 warn  " $cFg), (New-Segment "[SL013]" $cRed), (New-Segment "                refactor: simplify auth test" $cDim))),
    (SegLine @((New-Segment "" $cFg))),
    (SegLine @((New-Segment "Run 'sloptrap init' to trap these before your agent stops." $cGreen)))
  )
  & $addFrame $auditOut 2.4 $false "sloptrap audit — 88ms, 0 LLM tokens"

  & $addFrame @(
    (SegLine @((New-Segment "$ " $cGreen $true), (New-Segment "sloptrap init --agents all" $cFg $true)))
  ) 0.35 $true "sloptrap init — 5 agents + git pre-commit"

  $initOut = @(
    (SegLine @((New-Segment "$ " $cGreen $true), (New-Segment "sloptrap init --agents all" $cFg $true))),
    (SegLine @((New-Segment "claude   " $cCyan $true), (New-Segment "-> .claude/settings.local.json (UserPromptSubmit + Stop)" $cFg))),
    (SegLine @((New-Segment "codex    " $cCyan $true), (New-Segment "-> .codex/hooks.json (UserPromptSubmit + Stop)" $cFg))),
    (SegLine @((New-Segment "cursor   " $cCyan $true), (New-Segment "-> .cursor/hooks.json (beforeSubmitPrompt + stop)" $cFg))),
    (SegLine @((New-Segment "gemini   " $cCyan $true), (New-Segment "-> .gemini/settings.json (BeforeAgent + AfterAgent)" $cFg))),
    (SegLine @((New-Segment "opencode " $cCyan $true), (New-Segment "-> .opencode/plugins/sloptrap.ts (chat.message + session.idle)" $cFg))),
    (SegLine @((New-Segment "git      " $cCyan $true), (New-Segment "-> .git/hooks/pre-commit (`sloptrap check --staged`)" $cFg))),
    (SegLine @((New-Segment "" $cFg))),
    (SegLine @((New-Segment "✓ Idempotent JSONC merge complete — existing hooks untouched." $cGreen $true)))
  )
  & $addFrame $initOut 1.8 $false "sloptrap init — 5 agents + git pre-commit"

  $stopFail = @(
    (SegLine @((New-Segment "agent> " $cMagenta $true), (New-Segment 'Attempting to finish turn: "fix auth retry timeout"' $cDim))),
    (SegLine @((New-Segment "" $cFg))),
    (SegLine @((New-Segment "● Stop hook: sloptrap hook claude --event stop  " $cBlue $true), (New-Segment "[exit 2 · 9.9ms]" $cRed $true))),
    (SegLine @((New-Segment "src/auth.test.ts:1" $cFg $true), (New-Segment " | " $cMuted), (New-Segment "SL013" $cRed $true), (New-Segment " | " $cMuted), (New-Segment "assertions 2 -> 0 in test 'verifies token'" $cFg))),
    (SegLine @((New-Segment "  → Restore assertions or replace with an assert/expect/verify helper" $cYellow))),
    (SegLine @((New-Segment "src/retry.ts:4" $cFg $true), (New-Segment "     | " $cMuted), (New-Segment "SL001" $cRed $true), (New-Segment " | " $cMuted), (New-Segment "empty catch {} block" $cFg))),
    (SegLine @((New-Segment "  → Handle or rethrow the error, or add a comment explaining why" $cYellow))),
    (SegLine @((New-Segment "src/retry.ts:5" $cFg $true), (New-Segment "     | " $cMuted), (New-Segment "SL031" $cRed $true), (New-Segment " | " $cMuted), (New-Segment "`debugger` statement left in code" $cFg))),
    (SegLine @((New-Segment "  → Remove the debugger statement before finishing" $cYellow))),
    (SegLine @((New-Segment "" $cFg))),
    (SegLine @((New-Segment "↺ Agent self-correcting (0 human review rounds, 0 gate tokens)..." $cCyan)))
  )
  & $addFrame $stopFail 2.5 $false "Stop hook — trapped 3 errors in 9.9ms"

  $stopPass = @(
    (SegLine @((New-Segment "agent> " $cMagenta $true), (New-Segment 'Attempting to finish turn: "fix auth retry timeout"' $cDim))),
    (SegLine @((New-Segment "" $cFg))),
    (SegLine @((New-Segment "● Stop hook: sloptrap hook claude --event stop  " $cBlue $true), (New-Segment "[exit 2 · 9.9ms]" $cRed $true))),
    (SegLine @((New-Segment "src/auth.test.ts:1" $cDim), (New-Segment " | SL013 | assertions 2 -> 0  " $cMuted), (New-Segment "[fixed]" $cGreen))),
    (SegLine @((New-Segment "src/retry.ts:4    " $cDim), (New-Segment " | SL001 | empty catch {}       " $cMuted), (New-Segment "[fixed]" $cGreen))),
    (SegLine @((New-Segment "src/retry.ts:5    " $cDim), (New-Segment " | SL031 | debugger statement   " $cMuted), (New-Segment "[fixed]" $cGreen))),
    (SegLine @((New-Segment "" $cFg))),
    (SegLine @((New-Segment "● Stop hook: sloptrap hook claude --event stop  " $cBlue $true), (New-Segment "[exit 0 · 9.4ms]" $cGreen $true))),
    (SegLine @((New-Segment "✓ PASS — 0 errors, 0 LLM tokens spent." $cGreen $true))),
    (SegLine @((New-Segment "" $cFg))),
    (SegLine @((New-Segment "  Linux: 9.9ms Stop hook  ·  macOS: 26.3ms  ·  Single 7.7–8.6 MB binary" $cCyan)))
  )
  & $addFrame $stopPass 2.6 $false "Stop hook — PASS (0 errors)"

  $outDir = Split-Path -Parent $OutGif
  if ($outDir -and -not (Test-Path $outDir)) {
    New-Item -ItemType Directory -Path $outDir -Force | Out-Null
  }

  $concat = Join-Path $tmp "frames.txt"
  $sb = New-Object System.Text.StringBuilder
  foreach ($fd in $frameDefs) {
    $fp = $fd.Path.Replace('\', '/')
    [void]$sb.AppendLine("file '$fp'")
    [void]$sb.AppendLine("duration $($fd.Dur)")
  }
  $lastFp = $frameDefs[-1].Path.Replace('\', '/')
  [void]$sb.AppendLine("file '$lastFp'")
  [System.IO.File]::WriteAllText($concat, $sb.ToString(), (New-Object System.Text.UTF8Encoding($false)))

  $palette = Join-Path $tmp "palette.png"
  & ffmpeg -y -loglevel error -f concat -safe 0 -i $concat -vf "palettegen=max_colors=64:stats_mode=diff" $palette
  if ($LASTEXITCODE -ne 0) { throw "palettegen failed" }
  & ffmpeg -y -loglevel error -f concat -safe 0 -i $concat -i $palette -lavfi "paletteuse=dither=none" -loop 0 $OutGif
  if ($LASTEXITCODE -ne 0) { throw "paletteuse failed" }

  $kb = [math]::Round((Get-Item $OutGif).Length / 1KB, 1)
  Write-Host "DEMO_GIF_OK: $OutGif ($kb KB, $($frameDefs.Count) frames)"
} finally {
  $fontMono.Dispose()
  $fontBold.Dispose()
  $fontTitle.Dispose()
  Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
}

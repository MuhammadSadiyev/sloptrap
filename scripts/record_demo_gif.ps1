param(
  [string]$OutGif = "assets/demo.gif",
  [string]$SloptrapBin = "target/release/sloptrap.exe"
)

$ErrorActionPreference = "Stop"

Add-Type @"
using System;
using System.Runtime.InteropServices;

public static class WinCap {
    [StructLayout(LayoutKind.Sequential)]
    public struct RECT {
        public int Left;
        public int Top;
        public int Right;
        public int Bottom;
    }

    [StructLayout(LayoutKind.Sequential)]
    public struct POINT {
        public int X;
        public int Y;
    }

    [DllImport("user32.dll")]
    public static extern bool SetProcessDpiAwarenessContext(IntPtr dpiContext);

    [DllImport("user32.dll")]
    public static extern bool SetForegroundWindow(IntPtr hWnd);

    [DllImport("user32.dll")]
    public static extern bool ShowWindow(IntPtr hWnd, int nCmdShow);

    [DllImport("user32.dll")]
    public static extern bool SetWindowPos(IntPtr hWnd, IntPtr hWndInsertAfter, int X, int Y, int cx, int cy, uint uFlags);

    [DllImport("user32.dll")]
    public static extern bool GetClientRect(IntPtr hWnd, out RECT lpRect);

    [DllImport("user32.dll")]
    public static extern bool ClientToScreen(IntPtr hWnd, ref POINT lpPoint);
}
"@

# Per-Monitor DPI Aware V2 (-4) so DWM bounds match ffmpeg gdigrab physical pixels 1:1.
[void][WinCap]::SetProcessDpiAwarenessContext([IntPtr](-4))

$binFull = (Resolve-Path $SloptrapBin).Path
$binDir = Split-Path -Parent $binFull
$outFull = [System.IO.Path]::GetFullPath($OutGif)
$outDir = Split-Path -Parent $outFull
if ($outDir -and -not (Test-Path $outDir)) {
  New-Item -ItemType Directory -Path $outDir -Force | Out-Null
}

$mintty = "C:\Program Files\Git\usr\bin\mintty.exe"
if (-not (Test-Path $mintty)) {
  throw "mintty.exe not found at $mintty"
}

function Write-Utf8NoBom([string]$path, [string]$content) {
  $parent = Split-Path -Parent $path
  if ($parent -and -not (Test-Path $parent)) {
    New-Item -ItemType Directory -Path $parent -Force | Out-Null
  }
  [System.IO.File]::WriteAllText($path, $content, (New-Object System.Text.UTF8Encoding($false)))
}

function To-UnixPath([string]$winPath) {
  $p = $winPath.Replace('\', '/')
  if ($p -match '^([A-Za-z]):/(.*)$') {
    return "/$($Matches[1].ToLower())/$($Matches[2])"
  }
  return $p
}

$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ("sloptrap-rec-" + [guid]::NewGuid().ToString("N"))
$repo = Join-Path $tmp "demo-app"
New-Item -ItemType Directory -Path (Join-Path $repo "src") -Force | Out-Null

$minttyPid = 0
$ffProc = $null

try {
  Push-Location $repo
  git init -q | Out-Null
  git config user.name "Demo Dev"
  git config user.email "dev@example.com"
  git config core.autocrlf false

  # Build a realistic 15-commit multi-language repo with real slop commits for `audit`.
  Write-Utf8NoBom "$repo/src/auth.ts" "export function verifyToken(tok: string): boolean {`n  return tok.length > 10;`n}`n"
  Write-Utf8NoBom "$repo/src/auth.test.ts" "import { expect, test } from 'vitest';`nimport { verifyToken } from './auth';`n`ntest('verifies token', () => {`n  expect(verifyToken('abcdefghijkl')).toBe(true);`n  expect(verifyToken('short')).toBe(false);`n});`n"
  Write-Utf8NoBom "$repo/src/retry.ts" "export async function fetchWithRetry(url: string): Promise<Response> {`n  return fetch(url);`n}`n"
  Write-Utf8NoBom "$repo/src/worker.py" "def run_job(payload: dict) -> bool:`n    return bool(payload.get('id'))`n"
  Write-Utf8NoBom "$repo/src/parser.rs" "pub fn parse_port(raw: &str) -> Option<u16> {`n    raw.trim().parse::<u16>().ok()`n}`n"
  git add .; git commit -qm "feat: initial service skeleton"

  Write-Utf8NoBom "$repo/src/config.ts" "export const DEFAULT_TIMEOUT_MS = 5000;`n"
  git add .; git commit -qm "chore: add default timeout config"

  Write-Utf8NoBom "$repo/src/config.ts" "// @ts-ignore`nexport const DEFAULT_TIMEOUT_MS = 5000;`n// ... rest of implementation unchanged`n"
  git add .; git commit -qm "chore: quick patch config value"

  Write-Utf8NoBom "$repo/src/metrics.ts" "export function record(name: string, val: number): number {`n  return name.length + val;`n}`n"
  git add .; git commit -qm "feat: add basic metrics helper"

  Write-Utf8NoBom "$repo/src/parser.rs" "pub fn parse_port(raw: &str) -> Option<u16> {`n    dbg!(raw);`n    todo!()`n}`n"
  git add .; git commit -qm "wip: parser stub implementation"

  Write-Utf8NoBom "$repo/src/parser.rs" "pub fn parse_port(raw: &str) -> Option<u16> {`n    raw.trim().parse::<u16>().ok()`n}`n"
  git add .; git commit -qm "fix: restore parse_port implementation"

  Write-Utf8NoBom "$repo/src/retry.ts" "export async function fetchWithRetry(url: string): Promise<Response | undefined> {`n  try {`n    return await fetch(url);`n  } catch {}`n  debugger;`n  return undefined;`n}`n"
  git add .; git commit -qm "fix: retry logic without err check"

  Write-Utf8NoBom "$repo/src/retry.ts" "export async function fetchWithRetry(url: string): Promise<Response> {`n  return fetch(url);`n}`n"
  git add .; git commit -qm "revert: clean up retry handler"

  Write-Utf8NoBom "$repo/src/auth.test.ts" "import { expect, test } from 'vitest';`nimport { verifyToken } from './auth';`n`ntest('verifies token', () => {`n  verifyToken('abcdefghijkl');`n});`n"
  git add .; git commit -qm "refactor: simplify auth test"

  Write-Utf8NoBom "$repo/src/auth.test.ts" "import { expect, test } from 'vitest';`nimport { verifyToken } from './auth';`n`ntest('verifies token', () => {`n  expect(verifyToken('abcdefghijkl')).toBe(true);`n  expect(verifyToken('short')).toBe(false);`n});`n"
  git add .; git commit -qm "test: restore auth assertions"

  Write-Utf8NoBom "$repo/src/worker.py" "def run_job(payload: dict) -> bool:`n    try:`n        return bool(payload['id'])`n    except Exception:`n        pass`n    return False`n"
  git add .; git commit -qm "fix: guard missing job id"

  Write-Utf8NoBom "$repo/src/worker.py" "def run_job(payload: dict) -> bool:`n    return bool(payload.get('id'))`n"
  git add .; git commit -qm "fix: use dict.get instead of bare except"

  Write-Utf8NoBom "$repo/README.md" "# demo-app`n"
  git add .; git commit -qm "docs: add repo readme"

  Write-Utf8NoBom "$repo/src/health.ts" "export const ok = () => ({ status: 'ok' });`n"
  git add .; git commit -qm "feat: add health endpoint"

  Write-Utf8NoBom "$repo/src/version.ts" "export const VERSION = '0.1.1';`n"
  git add .; git commit -qm "chore: bump version constant"

  # Leave real uncommitted slop edits for live `sloptrap check --format agent`.
  Write-Utf8NoBom "$repo/src/auth.test.ts" "import { expect, test } from 'vitest';`nimport { verifyToken } from './auth';`n`ntest('verifies token', () => {`n  verifyToken('abcdefghijkl');`n});`n"
  Write-Utf8NoBom "$repo/src/retry.ts" "export async function fetchWithRetry(url: string): Promise<Response | undefined> {`n  try {`n    return await fetch(url);`n  } catch {}`n  debugger;`n  return undefined;`n}`n"

  Pop-Location

  $startFlag = Join-Path $tmp "start.go"
  $doneFlag = Join-Path $tmp "demo.done"
  $shLog = Join-Path $tmp "sh.log"

  $runShTemplate = @'
#!/usr/bin/bash
set +e
exec 2>>"__SH_LOG__"
export PATH="__BIN_DIR__:/usr/bin:/mingw64/bin:$PATH"
cd "__REPO__" || exit 1
clear

GREEN='\033[1;32m'
BLUE='\033[1;34m'
RED='\033[1;31m'
RESET='\033[0m'

prompt() {
  printf "%b~/demo-app%b %b$%b " "$BLUE" "$RESET" "$GREEN" "$RESET"
}

type_cmd() {
  local cmd="$1"
  local i=0
  local len=${#cmd}
  while [ "$i" -lt "$len" ]; do
    printf '%s' "${cmd:$i:2}"
    sleep 0.02
    i=$((i + 2))
  done
  sleep 0.15
  printf '\n'
}

while [ ! -f "__START_FLAG__" ]; do
  sleep 0.05
done

prompt
sleep 0.35

# Scene 1: Audit 15 real commits (command stays visible at row 1 on 24-row terminal)
type_cmd "sloptrap audit --commits 15"
sloptrap audit --commits 15
echo "STEP1=$?" >> "__SH_LOG__"
sleep 3.0

# Scene 2: Stack init + check on the same screen (zero wasted black space, zero line wraps)
clear
prompt
sleep 0.2
type_cmd "sloptrap init --agents claude,cursor,opencode"
sloptrap init --agents claude,cursor,opencode
echo "STEP2=$?" >> "__SH_LOG__"
sleep 1.8

echo ""
prompt
sleep 0.2
type_cmd "sloptrap check"
sloptrap check
rc=$?
echo "STEP3=$rc" >> "__SH_LOG__"
printf "%b[exit %d]%b\n" "$RED" "$rc" "$RESET"
sleep 3.4

touch "__DONE_FLAG__"
sleep 0.4
'@

  $runSh = $runShTemplate.
    Replace("__BIN_DIR__", (To-UnixPath $binDir)).
    Replace("__REPO__", (To-UnixPath $repo)).
    Replace("__START_FLAG__", (To-UnixPath $startFlag)).
    Replace("__DONE_FLAG__", (To-UnixPath $doneFlag)).
    Replace("__SH_LOG__", (To-UnixPath $shLog)).
    Replace("`r`n", "`n")

  $runShPath = Join-Path $tmp "run_demo.sh"
  Write-Utf8NoBom $runShPath $runSh

  $existingPids = @(Get-Process mintty -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Id)

  $minttyArgs = @(
    "-t", "sloptrap",
    "-o", "Title=sloptrap",
    "-o", "Font=`"Cascadia Mono`"",
    "-o", "FontHeight=13",
    "-o", "BackgroundColour=26,27,38",
    "-o", "ForegroundColour=192,202,245",
    "-o", "CursorColour=125,207,255",
    "-o", "BoldBlack=86,95,137",
    "-o", "Red=247,118,142",
    "-o", "BoldRed=247,118,142",
    "-o", "Green=158,206,106",
    "-o", "BoldGreen=158,206,106",
    "-o", "Yellow=224,175,104",
    "-o", "BoldYellow=224,175,104",
    "-o", "Blue=122,162,247",
    "-o", "BoldBlue=122,162,247",
    "-o", "Cyan=125,207,255",
    "-o", "BoldCyan=125,207,255",
    "-o", "BoldAsFont=yes",
    "-o", "CursorType=block",
    "-o", "CursorBlinks=no",
    "-o", "Scrollbar=none",
    "-o", "Padding=20",
    "-o", "Window=normal",
    "-o", "Locale=C",
    "-o", "Charset=UTF-8",
    "-s", "104,24",
    "-p", "100,80",
    "-e", "/usr/bin/bash", "--noprofile", "--norc", (To-UnixPath $runShPath)
  )

  $null = Start-Process -FilePath $mintty -ArgumentList $minttyArgs -PassThru

  # Wait for newly spawned mintty child window.
  $hwnd = [IntPtr]::Zero
  for ($i = 0; $i -lt 80; $i++) {
    $hit = Get-Process mintty -ErrorAction SilentlyContinue |
      Where-Object { $existingPids -notcontains $_.Id -and $_.MainWindowHandle -ne [IntPtr]::Zero } |
      Select-Object -First 1
    if ($hit) {
      $hwnd = $hit.MainWindowHandle
      $minttyPid = $hit.Id
      break
    }
    Start-Sleep -Milliseconds 100
  }
  if ($hwnd -eq [IntPtr]::Zero) {
    throw "Failed to find newly spawned mintty window"
  }

  # Bring to front and keep TOPMOST during capture so no other app occludes it.
  [void][WinCap]::ShowWindow($hwnd, 9)
  [void][WinCap]::SetWindowPos($hwnd, [IntPtr](-1), 0, 0, 0, 0, 0x0003) # HWND_TOPMOST | NOSIZE | NOMOVE
  [void][WinCap]::SetForegroundWindow($hwnd)
  Start-Sleep -Milliseconds 600

  # Capture pure dark terminal client area (no white Windows 11 title bar or border).
  $crect = New-Object WinCap+RECT
  if (-not [WinCap]::GetClientRect($hwnd, [ref]$crect)) {
    throw "GetClientRect failed"
  }
  $pt = New-Object WinCap+POINT
  $pt.X = 0
  $pt.Y = 0
  if (-not [WinCap]::ClientToScreen($hwnd, [ref]$pt)) {
    throw "ClientToScreen failed"
  }

  $x = $pt.X
  $y = $pt.Y
  $w = $crect.Right - $crect.Left
  $h = $crect.Bottom - $crect.Top
  if ($w % 2 -ne 0) { $w -= 1 }
  if ($h % 2 -ne 0) { $h -= 1 }
  if ($w -lt 200 -or $h -lt 100) {
    throw "Invalid captured client size: ${w}x${h}"
  }
  Write-Host "Capturing pure mintty client area (no title bar): ${w}x${h} at (${x},${y})"

  $mkv = Join-Path $tmp "demo.mkv"
  $ffArgs = @(
    "-y", "-loglevel", "error",
    "-f", "gdigrab",
    "-framerate", "10",
    "-draw_mouse", "0",
    "-offset_x", "$x",
    "-offset_y", "$y",
    "-video_size", "${w}x${h}",
    "-i", "desktop",
    "-c:v", "libx264",
    "-crf", "16",
    "-preset", "ultrafast",
    "-pix_fmt", "yuv420p",
    $mkv
  )

  $psi = New-Object System.Diagnostics.ProcessStartInfo
  $psi.FileName = "ffmpeg"
  $psi.Arguments = ($ffArgs | ForEach-Object { if ($_ -match '\s') { "`"$_`"" } else { $_ } }) -join " "
  $psi.UseShellExecute = $false
  $psi.RedirectStandardInput = $true
  $psi.RedirectStandardError = $true
  $psi.CreateNoWindow = $true
  $ffProc = [System.Diagnostics.Process]::Start($psi)

  Start-Sleep -Milliseconds 400
  [void][WinCap]::SetForegroundWindow($hwnd)
  Write-Utf8NoBom $startFlag "go"

  $sw = [System.Diagnostics.Stopwatch]::StartNew()
  while (-not (Test-Path $doneFlag) -and $sw.Elapsed.TotalSeconds -lt 45) {
    Start-Sleep -Milliseconds 150
  }
  if (-not (Test-Path $doneFlag)) {
    if (Test-Path $shLog) { Get-Content $shLog | Write-Host }
    throw "Demo script did not finish within 45s"
  }

  try {
    $ffProc.StandardInput.WriteLine("q")
    $ffProc.StandardInput.Flush()
    $ffProc.StandardInput.Close()
  } catch {}
  if (-not $ffProc.WaitForExit(8000)) {
    $ffProc.Kill()
  }
  $ffErr = $ffProc.StandardError.ReadToEnd()
  if ($ffErr) { Write-Host "ffmpeg stderr: $ffErr" }
  if (-not (Test-Path $mkv) -or (Get-Item $mkv).Length -lt 1000) {
    throw "Recorded MKV missing or too small"
  }

  # Clean flat palette with dither=none keeps text razor-sharp and GIF size well under 1 MB.
  $palette = Join-Path $tmp "palette.png"
  & ffmpeg -y -loglevel error -i $mkv -vf "fps=10,scale=920:-1:flags=lanczos,palettegen=max_colors=64:stats_mode=diff" $palette
  if ($LASTEXITCODE -ne 0) { throw "palettegen failed" }
  & ffmpeg -y -loglevel error -i $mkv -i $palette -lavfi "fps=10,scale=920:-1:flags=lanczos [x]; [x][1:v] paletteuse=dither=none" -loop 0 $outFull
  if ($LASTEXITCODE -ne 0) { throw "paletteuse failed" }

  $kb = [math]::Round((Get-Item $outFull).Length / 1KB, 1)
  $probe = & ffprobe -v error -select_streams v:0 -show_entries stream=width,height,r_frame_rate -show_entries format=duration -of compact $outFull
  Write-Host "REAL_DEMO_GIF_OK: $outFull ($kb KB)"
  Write-Host "FFPROBE: $($probe -join ' ')"
  if (Test-Path $shLog) {
    Write-Host "=== sh.log ==="
    Get-Content $shLog | Write-Host
  }
} finally {
  if ($ffProc -and -not $ffProc.HasExited) {
    try { $ffProc.Kill() } catch {}
  }
  if ($minttyPid -gt 0) {
    try { Stop-Process -Id $minttyPid -Force -ErrorAction SilentlyContinue } catch {}
  }
  try { Pop-Location } catch {}
  Start-Sleep -Milliseconds 300
  Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
}

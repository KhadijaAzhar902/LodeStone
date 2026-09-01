# Applies the next Lodestone patch in the current folder and runs the tests for what it changed.
# It never commits or pushes: it prints the commands for you to run.
#   powershell -ExecutionPolicy Bypass -File <this folder>\apply-next.ps1
$ErrorActionPreference = "Continue"
$Root = Split-Path -Parent $MyInvocation.MyCommand.Path
$Index = Get-Content -Raw -Encoding UTF8 (Join-Path $Root "states.json") | ConvertFrom-Json

$done = 0
git rev-parse -q --verify HEAD | Out-Null
if ($LASTEXITCODE -eq 0) { $done = [int](git rev-list --count HEAD) }
if ($done -ge $Index.patches.Count) { Write-Host "All $done patches are committed. Nothing left to apply."; exit 0 }

$pending = git status --porcelain
if ($pending) {
    Write-Host "The folder has uncommitted changes. Commit or discard them before the next patch:" -ForegroundColor Yellow
    $pending | ForEach-Object { Write-Host "  $_" }
    exit 1
}

$p = $Index.patches[$done]
$file = Join-Path $Root ("patches\" + $p.file)
Write-Host ("Patch {0:D4} of {1} ({2}): {3}" -f $p.number, $Index.patches.Count, $p.date, $p.message) -ForegroundColor Cyan

git apply --check $file
if ($LASTEXITCODE -ne 0) { Write-Host "git apply --check failed; nothing was changed." -ForegroundColor Red; exit 1 }
git apply --whitespace=nowarn $file
if ($LASTEXITCODE -ne 0) { Write-Host "git apply failed." -ForegroundColor Red; exit 1 }

if ($p.rust) {
    cargo test --workspace
    if ($LASTEXITCODE -ne 0) { Write-Host "Rust tests failed. Do not commit; see the output above." -ForegroundColor Red; exit 1 }
}

if ($p.python_client) {
    Push-Location clients\python
    if ($p.pyproject_changed -or -not (Test-Path ".venv")) { uv sync --extra dev }
    uv run pytest -q
    $test = $LASTEXITCODE
    Pop-Location
    if ($test -ne 0) { Write-Host "Python tests failed. Do not commit; see the output above." -ForegroundColor Red; exit 1 }
}

function Quote([string]$text) { "'" + $text.Replace("'", "''") + "'" }
$commit = "git commit -m " + (Quote $p.message)
if ($p.body) { $commit += " -m " + (Quote $p.body) }
$push = "git push"
if ($done -eq 0) { $push = "git push -u origin main" }

Write-Host ""
Write-Host "Applied. Review with 'git status' and 'git diff', then run:" -ForegroundColor Green
Write-Host "  git add -A"
Write-Host "  $commit"
Write-Host "  $push"

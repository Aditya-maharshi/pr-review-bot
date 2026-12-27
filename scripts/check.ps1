$ErrorActionPreference = "Stop"

Write-Host "==> Checking Rust core" -ForegroundColor Cyan
cargo clippy --manifest-path core/Cargo.toml --all-targets -- -D warnings
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
cargo test --manifest-path core/Cargo.toml --all-targets
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

Write-Host "==> Checking Python analyzer" -ForegroundColor Cyan
Push-Location analyzer
try {
    & .\.venv\Scripts\ruff.exe check src tests
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    & .\.venv\Scripts\mypy.exe src tests
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    & .\.venv\Scripts\pytest.exe
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
} finally {
    Pop-Location
}

Write-Host "==> Checking Eval harness" -ForegroundColor Cyan
$prevPythonPath = $env:PYTHONPATH
$env:PYTHONPATH = (Get-Location).Path
try {
    & .\analyzer\.venv\Scripts\ruff.exe check eval\harness eval\tools eval\tests
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    & .\analyzer\.venv\Scripts\mypy.exe --strict eval\harness eval\tools eval\tests
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    & .\analyzer\.venv\Scripts\pytest.exe eval\tests
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
} finally {
    $env:PYTHONPATH = $prevPythonPath
}

Write-Host "==> Checking Web frontend" -ForegroundColor Cyan
Push-Location web
try {
    npm run typecheck
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    npm run build
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
} finally {
    Pop-Location
}

Write-Host "All checks passed." -ForegroundColor Green

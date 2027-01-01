$ErrorActionPreference = 'Stop'

$repoRoot = Split-Path -Parent $PSScriptRoot
Push-Location $repoRoot
try {
    Get-Process -Name 'velum', 'velum-setup', 'VelumSetup' -ErrorAction SilentlyContinue |
        Stop-Process -Force -ErrorAction SilentlyContinue

    cargo build --release --bin velum --bin velum-setup
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build failed with exit code $LASTEXITCODE"
    }

    $setupExe = Join-Path $repoRoot 'target\release\velum-setup.exe'
    $velumExe = Join-Path $repoRoot 'target\release\velum.exe'
    $outExe = Join-Path $repoRoot 'target\release\VelumSetup.exe'

    $proc = Start-Process -FilePath $setupExe -ArgumentList @('--pack', "`"$velumExe`"", "`"$outExe`"") -Wait -PassThru -NoNewWindow
    if ($proc.ExitCode -ne 0) {
        throw "velum-setup --pack failed with exit code $($proc.ExitCode)"
    }

    if (-not (Test-Path $outExe)) {
        throw "Expected installer output not found: $outExe"
    }

    $item = Get-Item $outExe
    $sizeMb = [Math]::Round($item.Length / 1MB, 2)
    Write-Host "Built installer: $($item.FullName) ($($item.Length) bytes / $sizeMb MB)"
} finally {
    Pop-Location
}

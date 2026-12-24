param()
$ErrorActionPreference = 'Stop'
if (![System.Runtime.InteropServices.RuntimeInformation]::IsOSPlatform([System.Runtime.InteropServices.OSPlatform]::Windows) -or [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture -ne 'X64') { throw 'This package targets Windows x64 only' }
Push-Location (Split-Path $PSScriptRoot -Parent)
try {
    & mise exec -- cargo build --release --locked
    if ($LASTEXITCODE -ne 0) { throw 'Windows release build failed' }
    $metadata = (& mise exec -- cargo metadata --no-deps --format-version 1 --locked | ConvertFrom-Json)
    if ($LASTEXITCODE -ne 0) { throw 'Cannot locate Cargo build output' }
    $exe = Join-Path $metadata.target_directory 'release/auto-shutdown.exe'
    $destination = Join-Path (Get-Location) 'dist/windows-x64'
    New-Item -ItemType Directory -Force -Path $destination | Out-Null
    Copy-Item -LiteralPath $exe -Destination (Join-Path $destination 'auto-shutdown.exe')
    Copy-Item -LiteralPath 'README.md' -Destination $destination
    Copy-Item -LiteralPath 'manual' -Destination $destination -Recurse -Force
    foreach ($name in @('vcruntime140.dll', 'vcruntime140_1.dll', 'LICENSE-LUCIDE')) {
        $legacyFile = Join-Path $destination $name
        if (Test-Path -LiteralPath $legacyFile) { Remove-Item -LiteralPath $legacyFile -Force }
    }
    $archive = Join-Path (Get-Location) 'dist/auto-shutdown-windows-x64.zip'
    Compress-Archive -LiteralPath (Join-Path $destination 'auto-shutdown.exe'),(Join-Path $destination 'README.md'),'manual' -DestinationPath $archive -Force
    Get-FileHash -LiteralPath $archive -Algorithm SHA256
    Write-Output "Windows package: $archive"
} finally { Pop-Location }

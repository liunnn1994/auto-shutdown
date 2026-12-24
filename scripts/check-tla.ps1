#Requires -Version 7.0
$ErrorActionPreference = 'Stop'
$version = '1.8.0'
$sha256 = '146093074e502bcb04763af8c32bb70d29f7ce7bc1a0f1107b139725385dcf89'
$cache = New-Item -ItemType Directory -Force -Path "$PSScriptRoot/../target/tla"
$jar = Join-Path $cache.FullName "tla2tools-$version.jar"
if (!(Test-Path -LiteralPath $jar)) {
    Invoke-WebRequest "https://github.com/tlaplus/tlaplus/releases/download/v$version/tla2tools.jar" -OutFile $jar -MaximumRetryCount 2
}
if ((Get-FileHash -LiteralPath $jar -Algorithm SHA256).Hash -ne $sha256) {
    throw "TLC SHA-256 mismatch. Check the download and remove $jar before retrying."
}

Push-Location "$PSScriptRoot/../specs"
try {
    foreach ($model in 'AutoShutdown', 'RadioGuard') {
        Write-Host "Checking $model"
        java '-XX:+UseParallelGC' -Xmx2g -jar $jar -workers 2 -noGenerateSpecTE -metadir "$cache/states" $model
        if ($LASTEXITCODE -ne 0) { throw "$model failed (TLC exit $LASTEXITCODE)" }
    }
} finally {
    Pop-Location
}

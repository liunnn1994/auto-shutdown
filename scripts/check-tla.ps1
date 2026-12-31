#Requires -Version 7.0
$ErrorActionPreference = 'Stop'
# tlaplus/tlaplus v1.8.0 (209da27) replaces the JAR under the same tag. Pin this build.
$assetId = '975008454'
$sha256 = '649f217632db06cd5ae2f6e4fc82a0ea0872e6471f7b6b59fe19a3e02db5abdf'
$cache = New-Item -ItemType Directory -Force -Path "$PSScriptRoot/../target/tla"
$jar = Join-Path $cache.FullName "tla2tools-$assetId.jar"
if (!(Test-Path -LiteralPath $jar)) {
    Invoke-WebRequest "https://api.github.com/repos/tlaplus/tlaplus/releases/assets/$assetId" `
        -Headers @{ Accept = 'application/octet-stream' } -OutFile $jar -MaximumRetryCount 2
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

# Exit 0 permits automatic installation, 10 permits manual staging only.
# All other exit codes reject the download.
$ErrorActionPreference = 'Stop'
try {
    $hash = (Get-FileHash -LiteralPath $env:DN_PACKAGE -Algorithm SHA256).Hash
    if (!$hash -or $hash -ne $env:DN_SHA) { exit 11 }
    $info = (Get-Item -LiteralPath $env:DN_PACKAGE).VersionInfo
    if ($info.ProductVersion.Trim() -ne $env:DN_TAG -or $info.ProductName.Trim() -ne 'DynamicNotch') { exit 12 }
    $app = Get-AuthenticodeSignature -LiteralPath $env:DN_CURRENT
    $setup = Get-AuthenticodeSignature -LiteralPath $env:DN_PACKAGE
    if ($setup.Status -eq 'NotSigned' -and $app.Status -eq 'NotSigned') { exit 10 }
    if ($setup.Status -ne 'Valid' -or !$setup.SignerCertificate) { exit 13 }
    if ($app.Status -eq 'NotSigned') { exit 10 }
    if ($app.Status -ne 'Valid' -or !$app.SignerCertificate) { exit 14 }
    if ($app.SignerCertificate.Thumbprint -ne $setup.SignerCertificate.Thumbprint) { exit 15 }
    Write-Output 'DynamicNotch-verified'
    exit 0
} catch {
    exit 16
}

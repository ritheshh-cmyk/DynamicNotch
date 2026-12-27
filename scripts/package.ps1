param(
    [string]$Executable = "target/release/dynamic-notch.exe",
    [ValidateSet("x64","arm64")][string]$Architecture = "x64",
    [switch]$Installer,
    [string]$CertificateThumbprint = $env:NOTCH_CERT_SHA1
)
$ErrorActionPreference = "Stop"
$root = Split-Path $PSScriptRoot -Parent
$exe = (Resolve-Path -LiteralPath $Executable).Path
$pe = [IO.File]::ReadAllBytes($exe)
$machine = [BitConverter]::ToUInt16($pe, [BitConverter]::ToInt32($pe,60)+4)
if ($machine -ne @{x64=0x8664;arm64=0xaa64}[$Architecture]) {throw "Executable does not match $Architecture"}
$dist = Join-Path $root "dist"
$destination = Join-Path $dist "DynamicNotch-windows-$Architecture"
New-Item -ItemType Directory -Force $destination | Out-Null
$binary = Join-Path $destination "dynamic-notch.exe"
Copy-Item -LiteralPath $exe -Destination $binary -Force
$files = @($binary)
foreach($name in 'LICENSE','README.md','CHANGELOG.md','.env.example'){
    $path = Join-Path $destination $name
    Copy-Item -LiteralPath (Join-Path $root $name) -Destination $path -Force
    $files += $path
}
$signArgs = @()
if ($CertificateThumbprint) {
    if ($CertificateThumbprint -notmatch '^[a-fA-F0-9]{40}$') {throw 'Invalid certificate thumbprint'}
    $tool = Get-ChildItem (Join-Path ([Environment]::GetFolderPath("ProgramFilesX86")) 'Windows Kits\10\bin\*\x64\signtool.exe') | Sort-Object FullName -Descending | Select-Object -First 1
    if (!$tool) {throw 'Windows SDK SignTool missing'}
    $stamp = 'http://timestamp.digicert.com'
    & $tool.FullName sign /sha1 $CertificateThumbprint /fd SHA256 /tr $stamp /td SHA256 $binary
    if ($LASTEXITCODE -ne 0) {throw 'Failed to sign app'}
    $signArgs = @('/DSignedBuild',('/Snotch=$q'+$tool.FullName+'$q sign /sha1 '+$CertificateThumbprint+' /fd SHA256 /tr '+$stamp+' /td SHA256 $f'))
} else {Write-Warning "Unsigned build. Set NOTCH_CERT_SHA1 to sign releases."}
# Only package the allowlisted files, even if the staging folder contains user data.
Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem
$zipPath = "$destination.zip"
$zip = [IO.Compression.ZipArchive]::new([IO.File]::Create($zipPath),[IO.Compression.ZipArchiveMode]::Create)
try {
    foreach($file in $files) {
        [IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip,$file,"DynamicNotch/"+[IO.Path]::GetFileName($file)) | Out-Null
    }
} finally { $zip.Dispose() }
$outputs = @($zipPath)
if ($Installer) {
    $iscc = @("$root\target\inno\ISCC.exe","$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe",(Join-Path ([Environment]::GetFolderPath("ProgramFilesX86")) 'Inno Setup 6\ISCC.exe')) | Where-Object {Test-Path -LiteralPath $_} | Select-Object -First 1
    if (!$iscc) {throw "Inno Setup 6 is required for -Installer"}
    $version = (Select-String -Path "$root\Cargo.toml" -Pattern '^version = "([^"]+)"').Matches[0].Groups[1].Value
    & $iscc /Qp "/DArch=$Architecture" "/DAppVersion=$version" @signArgs "$PSScriptRoot\setup.iss"
    if ($LASTEXITCODE -ne 0) {throw 'Installer build failed'}
    $setup = "$dist\DynamicNotch-Setup-$Architecture.exe"
    $outputs += $setup
}
if ($CertificateThumbprint) {
    foreach ($signed in @($binary,$setup)) {
        if ($signed -and (Get-AuthenticodeSignature $signed).Status -ne 'Valid') {throw "Signature check failed on $signed"}
    }
}
Get-FileHash -LiteralPath $outputs -Algorithm SHA256 | ForEach-Object {
    $_.Hash.ToLowerInvariant()+'  '+[IO.Path]::GetFileName($_.Path)
} | Set-Content -Encoding ascii -LiteralPath "$dist\SHA256SUMS-$Architecture.txt"
Get-Content -LiteralPath "$dist\SHA256SUMS-$Architecture.txt"

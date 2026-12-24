$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
if ($PSVersionTable.PSVersion -lt [version]'7.4') { throw 'PowerShell 7.4 is required' }
if ([string]::IsNullOrWhiteSpace($env:VERSION)) { throw 'Missing VERSION' }
$signingKeys = @('WINDOWS_PFX_BASE64','WINDOWS_PFX_PASSWORD','WINDOWS_PUBLISHER','WINDOWS_CERT_SHA256')
$presentSigningKeys = @($signingKeys | Where-Object { -not [string]::IsNullOrWhiteSpace([Environment]::GetEnvironmentVariable($_)) })
$signEnabled = $presentSigningKeys.Count -gt 0
$tool = $null
if ($signEnabled) {
    foreach ($key in $signingKeys) {
        if ([string]::IsNullOrWhiteSpace([Environment]::GetEnvironmentVariable($key))) { throw "Missing $key" }
    }
    if ($env:WINDOWS_CERT_SHA256 -notmatch '^[A-Fa-f0-9]{64}$') { throw 'Invalid signing certificate digest' }
    $tool = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\signtool.exe" |
        Sort-Object { [version]$_.Directory.Parent.Name } -Descending | Select-Object -First 1
    if (!$tool) { throw 'Windows SDK signtool is missing' }
} else {
    Write-Output '::warning::No Windows Authenticode signing secrets configured; building unsigned NSIS/MSI installers.'
}
$root = Join-Path $PWD 'src-tauri\target\release'
$binary = Join-Path $root 'lattice-ai-desktop.exe'
$setup = Join-Path $root "bundle\nsis\Lattice AI_$($env:VERSION)_x64-setup.exe"
$msi = Join-Path $root "bundle\msi\Lattice AI_$($env:VERSION)_x64_en-US.msi"
function Assert-Publisher($cert) {
    if (!$cert -or $cert.Subject -cne $env:WINDOWS_PUBLISHER -or $cert.GetCertHashString([System.Security.Cryptography.HashAlgorithmName]::SHA256) -ne $env:WINDOWS_CERT_SHA256) {
        throw 'Unexpected Windows publisher or signing certificate'
    }
}
function Set-ReleaseSignature($file, $cert) {
    if (!(Test-Path -LiteralPath $file -PathType Leaf)) { throw "Missing $file" }
    & $tool.FullName sign /sha1 $cert.Thumbprint /s My /fd SHA256 /tr http://timestamp.digicert.com /td SHA256 $file
    & $tool.FullName verify /pa /all /tw /v $file
    $signature = Get-AuthenticodeSignature -LiteralPath $file
    if ($signature.Status -ne 'Valid' -or !$signature.TimeStamperCertificate) { throw "Invalid or untimestamped signature on $file" }
    Assert-Publisher $signature.SignerCertificate
}
$pfx = Join-Path $env:RUNNER_TEMP "$([guid]::NewGuid()).pfx"
$imported = @()
try {
    $cert = $null
    $digest = $null
    if ($signEnabled) {
        [IO.File]::WriteAllBytes($pfx, [Convert]::FromBase64String($env:WINDOWS_PFX_BASE64))
        $password = ConvertTo-SecureString $env:WINDOWS_PFX_PASSWORD -AsPlainText -Force
        Remove-Item Env:WINDOWS_PFX_BASE64, Env:WINDOWS_PFX_PASSWORD
        $imported = @(Import-PfxCertificate -FilePath $pfx -CertStoreLocation Cert:\CurrentUser\My -Password $password)
        $keys = @($imported | Where-Object HasPrivateKey)
        if ($keys.Count -ne 1) { throw 'Expected one code signing key' }
        $cert = $keys[0]
        Assert-Publisher $cert
        if ($cert.NotAfter -lt (Get-Date).AddDays(30)) { throw 'Rotate signing certificate before release' }
        Set-ReleaseSignature $binary $cert
        $digest = (Get-FileHash -LiteralPath $binary).Hash
    }
    if (!(Test-Path -LiteralPath $binary -PathType Leaf)) { throw "Missing $binary" }
    & .\node_modules\.bin\tauri.cmd bundle --config src-tauri/helpers.conf.json --ci --bundles 'nsis,msi'
    if ($cert) {
        if ((Get-FileHash -LiteralPath $binary).Hash -ne $digest) { throw 'Executable changed during bundling' }
        Set-ReleaseSignature $setup $cert
        Set-ReleaseSignature $msi $cert
    } else {
        if (!(Test-Path -LiteralPath $setup -PathType Leaf)) { throw "Missing $setup" }
        if (!(Test-Path -LiteralPath $msi -PathType Leaf)) { throw "Missing $msi" }
    }
} finally {
    Remove-Item -LiteralPath $pfx -Force -ErrorAction SilentlyContinue
    foreach ($entry in $imported) {
        Remove-Item "Cert:\CurrentUser\My\$($entry.Thumbprint)" -DeleteKey:$entry.HasPrivateKey
    }
}

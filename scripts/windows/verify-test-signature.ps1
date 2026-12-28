# Test branch only. Verify one embedded SHA-256 signature on an MSVC or
# Inno PE, including its overlay. Never install a certificate or change trust.
#Requires -Version 7.4
param(
    [Parameter(Mandatory)][string]$File,
    [Parameter(Mandatory)][string]$Original
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

# SHA-256 of the DER leaf from SignPath's public test_certificate_2026.pem.
$testLeaf = '67CE5C64AAB8BB950AEC2DB0EE3AC0B2D612D26C5218AA312599FFE12B4B4948'
$sha256 = [Security.Cryptography.HashAlgorithmName]::SHA256
$bytes = [IO.File]::ReadAllBytes($File)
$originalBytes = [IO.File]::ReadAllBytes($Original)
$stream = [IO.MemoryStream]::new($bytes, $false)
try {
    $pe = [System.Reflection.PortableExecutable.PEHeaders]::new($stream)
} finally {
    $stream.Dispose()
}

# For this directory only, the address is a file offset. Accept exactly one
# WIN_CERTIFICATE appended after up to seven bytes of zero alignment padding.
$table = $pe.PEHeader.CertificateTableDirectory
$offset = $table.RelativeVirtualAddress
if ($table.Size -le 8 -or $offset -ne (($originalBytes.Length + 7) -band -8) -or
    $offset + $table.Size -ne $bytes.Length) { throw "Unexpected certificate table on $File" }
for ($i = $originalBytes.Length; $i -lt $offset; $i++) {
    if ($bytes[$i] -ne 0) { throw "Unexpected data before signature on $File" }
}
$length = [BitConverter]::ToInt32($bytes, $offset)
if ($length -le 8 -or (($length + 7) -band -8) -ne $table.Size -or
    [BitConverter]::ToUInt16($bytes, $offset + 6) -ne 2) { throw "Expected one PKCS #7 signature on $File" }

$cms = [Security.Cryptography.Pkcs.SignedCms]::new()
$cms.Decode([byte[]]$bytes[($offset + 8)..($offset + $length - 1)])
if ($cms.SignerInfos.Count -ne 1 -or $cms.ContentInfo.ContentType.Value -ne '1.3.6.1.4.1.311.2.1.4') {
    throw "Expected one Authenticode signer on $File"
}
$cert = $cms.SignerInfos[0].Certificate
$now = [DateTime]::Now
if (-not $cert -or $cert.GetCertHashString($sha256) -cne $testLeaf -or
    $now -lt $cert.NotBefore -or $now -gt $cert.NotAfter) { throw "Unexpected or expired test signer on $File" }
# Pin the test leaf instead of asking Windows to trust a test chain.
$cms.CheckSignature($true)

# SpcIndirectDataContent = SEQUENCE { data, messageDigest }. PKCS #7
# decoders can expose either the sequence itself or its contents.
$reader = [System.Formats.Asn1.AsnReader]::new(
    [System.ReadOnlyMemory[byte]]::new($cms.ContentInfo.Content),
    [System.Formats.Asn1.AsnEncodingRules]::BER)
$data = $reader.ReadSequence()
if (-not $reader.HasData) {
    $reader = $data
    $data = $reader.ReadSequence()
}
if ($data.ReadObjectIdentifier() -ne '1.3.6.1.4.1.311.2.1.15') { throw "Expected PE image data on $File" }
$digest = $reader.ReadSequence()
$reader.ThrowIfNotEmpty()
if ($digest.ReadSequence().ReadObjectIdentifier() -ne '2.16.840.1.101.3.4.2.1') { throw "Expected SHA-256 on $File" }
$expected = [Convert]::ToHexString($digest.ReadOctetString())
$digest.ThrowIfNotEmpty()

# For the contiguous PE32/PE32+ images emitted here, omit the checksum,
# the certificate directory entry and the appended certificate table.
$header = $pe.PEHeaderStartOffset
$checksum = $header + 64
$directory = switch ($pe.PEHeader.Magic) {
    'PE32'     { $header + 128 }
    'PE32Plus' { $header + 144 }
    default    { throw "Unexpected PE format on $File" }
}
if ([BitConverter]::ToInt32($bytes, $directory) -ne $offset -or
    [BitConverter]::ToInt64($originalBytes, $directory) -ne 0) { throw "Expected an unsigned input for $File" }
function Get-ImageDigest([byte[]]$Image) {
    $hash = [Security.Cryptography.IncrementalHash]::CreateHash($sha256)
    try {
        $hash.AppendData($Image, 0, $checksum)
        $hash.AppendData($Image, ($checksum + 4), ($directory - $checksum - 4))
        $hash.AppendData($Image, ($directory + 8), ($offset - $directory - 8))
        return [Convert]::ToHexString($hash.GetHashAndReset())
    } finally {
        $hash.Dispose()
    }
}
[Array]::Resize[byte]([ref]$originalBytes, $offset)
if ((Get-ImageDigest $bytes) -cne $expected -or (Get-ImageDigest $originalBytes) -cne $expected) {
    throw "Signature does not match both the returned image and its unsigned input for $File"
}

# Require the real release gate to reject the test chain even without its
# additional SignPath production certificate check.
foreach ($mode in 'pfx', 'signpath') {
    try {
        & "$PSScriptRoot/verify-signature.ps1" -File $File -Signing $mode
    } catch {
        if ($_.Exception.Message -notlike 'Expected a trusted Authenticode signature*') { throw }
        continue
    }
    throw "The $mode release gate accepted a test file"
}
Write-Host "Verified test signature, original image and production rejection for $File"

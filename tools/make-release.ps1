# Makes what Drakonyx's update system needs, using what is built into Windows, and Node.js for the signature.
#
# Once, to make the key that updates are signed with. It goes into a file outside the source, encrypted for this
# Windows account; the public half goes into assets\update.pub, which has to be built into Drakonyx:
#   powershell -ExecutionPolicy Bypass -File tools\make-release.ps1 new-key -Key D:\keys\ember.key
# For every release, with a higher version in Cargo.toml and a package made by make-installer.ps1:
#   powershell -ExecutionPolicy Bypass -File tools\make-release.ps1 sign -Key D:\keys\ember.key -Msi DrakonyxSetup.msi -Notes "What is new"
# Then upload the package, and "drakonyx.update" and "ember.update" next to it. This script sends nothing anywhere.
#
# -Url: where the package will be, if not next to drakonyx.update: a full address on the same server. For GitHub it is best
# to give the one with the version in it: https://github.com/OWNER/REPO/releases/download/v1.2.3/DrakonyxSetup.msi
param([Parameter(Mandatory, Position = 0)][ValidateSet('new-key', 'sign')][string]$Do, [Parameter(Mandatory)][string]$Key,
    [string]$Msi, [string]$Notes = '', [string]$Url, [string]$Pub)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Security
function Full($path) { [IO.Path]::GetFullPath($ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($path)) }
if (-not $Pub) { $Pub = "$PSScriptRoot\..\assets\update.pub" }
$Key = Full $Key; $Pub = Full $Pub
$purpose = [Text.Encoding]::ASCII.GetBytes('Ember for Windows: update key')

# Everything passes through the pipe as base64: other programs can read a command line, which would show the key.
function Node($code, $lines) {
    $node = (Get-Command node.exe -CommandType Application | Select-Object -First 1).Source
    $out = @($lines) | & $node -e $code
    if ($LASTEXITCODE) { throw 'Node.js failed' }
    @($out)
}

if ($Do -eq 'new-key') {
    $source = (Full "$PSScriptRoot\..").TrimEnd('\') + '\'
    if ($Key.StartsWith($source, 'OrdinalIgnoreCase')) { throw 'Keep the key outside the source, so that it is never shared with it.' }
    if (Test-Path -LiteralPath $Key) { throw "There is already a file $Key. It was left alone: without its key, installed copies of Drakonyx can't be updated any more." }
    if ((Test-Path -LiteralPath $Pub) -and (Get-Item -LiteralPath $Pub).Length) { throw "There is already a public key in $Pub. It was left alone: installed copies of Drakonyx only accept updates signed with it." }
    $private, $public = Node "const k = require('crypto').generateKeyPairSync('ed25519');
        console.log(k.privateKey.export({ type: 'pkcs8', format: 'der' }).toString('base64'));
        console.log(k.publicKey.export({ type: 'spki', format: 'der' }).subarray(-32).toString('base64'))" @()
    $hidden = [Security.Cryptography.ProtectedData]::Protect([Convert]::FromBase64String($private), $purpose, 'CurrentUser')
    $file = [IO.File]::Open($Key, 'CreateNew')
    try { $file.Write($hidden, 0, $hidden.Length); $file.Flush($true) } finally { $file.Dispose() }
    try { [IO.File]::WriteAllText($Pub, "$public`n") } catch { Remove-Item -LiteralPath $Key; throw } # just made, and of no use alone
    "Private key: $Key"
    "Public key:  $Pub  ($public)"
    'Only this Windows account on this PC can use the private key. If it is lost, installed copies of Drakonyx can no longer be updated.'
    return
}

if (-not $Msi) { throw 'Give the package with -Msi.' }
$Msi = (Resolve-Path -LiteralPath $Msi).ProviderPath
# Held open, so that what is read is what is signed.
$file = [IO.File]::Open($Msi, 'Open', 'Read', 'Read')
try {
    $com = New-Object -ComObject WindowsInstaller.Installer
    function Call($o, $name, $a) { $o.GetType().InvokeMember($name, 'InvokeMethod', $null, $o, $a) }
    $db = Call $com OpenDatabase @($Msi, 0) # only reads it
    function Prop($name) {
        $view = Call $db OpenView @("SELECT ``Value`` FROM ``Property`` WHERE ``Property`` = '$name'")
        $null = Call $view Execute $null
        $row = Call $view Fetch $null
        if ($row) { $row.GetType().InvokeMember('StringData', 'GetProperty', $null, $row, @(1)) }
        $null = Call $view Close $null
    }
    $version = Prop ProductVersion
    if ((Prop UpgradeCode) -ne '{6B0F6E43-52C1-4C0B-9C52-7F0B3A1E8D24}' -or $version -notmatch '^\d+\.\d+\.\d+$') { throw "$Msi is not a package of Drakonyx." }
    if ($file.Length -gt 200MB) { throw 'The package is larger than Drakonyx accepts (200 MB).' }
    $sha = [Security.Cryptography.SHA256]::Create()
    $sum = -join ($sha.ComputeHash($file) | ForEach-Object { $_.ToString('x2') })
    if (-not $Url) { $Url = Split-Path $Msi -Leaf }
    if ($Url -notmatch '^(https://[A-Za-z0-9.:-]+/[A-Za-z0-9/._~%+-]+|[A-Za-z0-9._~%+-]+)$' -or $Url.Contains('..')) { throw "Drakonyx would not accept the address $Url" }
    $info = [ordered]@{ version = $version; url = $Url; size = $file.Length; sha256 = $sum; notes = $Notes; date = [DateTime]::UtcNow.ToString('yyyy-MM-dd') }
    $text = [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes((ConvertTo-Json $info -Compress)))
} finally { $file.Dispose() }

$private = [Convert]::ToBase64String([Security.Cryptography.ProtectedData]::Unprotect([IO.File]::ReadAllBytes($Key), $purpose, 'CurrentUser'))
$signed = Node "const c = require('crypto');
    const [key, text] = require('fs').readFileSync(0, 'latin1').split(/\s+/).map(l => Buffer.from(l, 'base64'));
    const k = c.createPrivateKey({ key, format: 'der', type: 'pkcs8' });
    const signature = c.sign(null, Buffer.concat([Buffer.from('Ember update 1\n'), text]), k);
    console.log(c.createPublicKey(k).export({ type: 'spki', format: 'der' }).subarray(-32).toString('base64'));
    console.log(Buffer.concat([Buffer.from(signature.toString('base64') + '\n'), text]).toString('base64'))" @($private, $text)
if (@(Get-Content -LiteralPath $Pub) -notcontains $signed[0]) { throw "This key doesn't belong to $Pub, so installed copies of Drakonyx would refuse the update." }
$data = [Convert]::FromBase64String($signed[1])
if ($data.Length -gt 64KB) { throw 'The notes are too long.' }
$out = Join-Path (Split-Path $Msi) 'drakonyx.update'
[IO.File]::WriteAllBytes($out, $data)
# Versions before 0.13 look for the name the browser had then. Upload both, for as long as anyone may still have one of those.
[IO.File]::WriteAllBytes((Join-Path (Split-Path $Msi) 'ember.update'), $data)
"$out  (version $version, package at $Url)"

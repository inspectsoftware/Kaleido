<#
.SYNOPSIS
  Writes installer\third-party\THIRD_PARTY_NOTICES.txt: every Rust crate compiled into
  Kaleido.exe on Windows, with its licence and the licence files it ships. Identical
  licence texts are written once and referred to after that.

.DESCRIPTION
  tools\release.ps1 runs it before it builds the installer, and the installer puts the
  file next to Kaleido.exe. Run it yourself after a dependency changes. Needs only cargo,
  and works offline once the crates are downloaded. Runs in Windows PowerShell 5.1 and
  PowerShell 7.

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File tools\third-party-notices.ps1
#>
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    $lines = cargo tree -p kaleido -e normal,no-proc-macro --target x86_64-pc-windows-msvc --prefix none -f '{p}'
    if ($LASTEXITCODE -ne 0) { throw 'cargo tree failed' }
    $meta = cargo metadata --format-version 1 | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { throw 'cargo metadata failed' }
} finally {
    Pop-Location
}
$wanted = $lines | ForEach-Object {
    if ($_ -match '^(\S+) v(\S+)') { "$($Matches[1]) $($Matches[2])" }
} | Sort-Object -Unique
$byKey = @{}
foreach ($p in $meta.packages) {
    if ($p.source) { $byKey["$($p.name) $($p.version)"] = $p }
}
$extraFolders = @{
    'epaint_default_fonts' = 'fonts'
}

$out = New-Object System.Text.StringBuilder
[void]$out.AppendLine('Third-party software in Kaleido')
[void]$out.AppendLine('===============================')
[void]$out.AppendLine('')
[void]$out.AppendLine('Each Rust crate below is compiled into Kaleido.exe. Its licence is as its')
[void]$out.AppendLine('author declared it; the licence files it ships follow. A text already given')
[void]$out.AppendLine('above is named instead of repeated. epaint_default_fonts holds the fonts egui')
[void]$out.AppendLine('draws with by default; the licences of those fonts follow its entry.')
[void]$out.AppendLine('')
$seen = @{}
$std = @{}
$count = 0
foreach ($key in $wanted) {
    $p = $byKey[$key]
    if (-not $p) { continue }
    $count++
    $license = if ($p.license) { $p.license } elseif ($p.license_file) { "see $($p.license_file)" } else { 'not declared' }
    [void]$out.AppendLine(('-' * 78))
    [void]$out.AppendLine("$($p.name) $($p.version)  ($license)")
    if ($p.repository) { [void]$out.AppendLine($p.repository) }
    $dir = Split-Path -Parent $p.manifest_path
    $files = @(Get-ChildItem -LiteralPath $dir -File | Where-Object { $_.Name -match '^(LICEN[CS]E|COPYING|NOTICE|UNLICENSE)' } | Sort-Object Name)
    if (-not $files) {
        [void]$out.AppendLine('')
        [void]$out.AppendLine("@@STD@@$license@@")
    }
    $folder = $extraFolders[$p.name]
    if ($folder) {
        $files += @(Get-ChildItem -LiteralPath (Join-Path $dir $folder) -File -Filter '*.txt' | Sort-Object Name)
    }
    foreach ($f in $files) {
        $name = if ($f.DirectoryName -eq $dir) { $f.Name } else { "$folder/$($f.Name)" }
        $text = (Get-Content -LiteralPath $f.FullName -Raw -Encoding utf8).Trim()
        $sha = [System.BitConverter]::ToString(
            [System.Security.Cryptography.SHA256]::Create().ComputeHash([System.Text.Encoding]::UTF8.GetBytes($text))
        )
        [void]$out.AppendLine('')
        if ($seen.ContainsKey($sha)) {
            [void]$out.AppendLine("${name}: the same text as $($seen[$sha]).")
        } else {
            $seen[$sha] = "$name of $($p.name) $($p.version)"
            [void]$out.AppendLine("${name}:")
            [void]$out.AppendLine($text)
        }
        $kind = switch -Regex ($f.Name) {
            '^LICEN[CS]E.*APACHE' { 'Apache-2.0' } '^LICEN[CS]E.*MIT' { 'MIT' } '^LICEN[CS]E.*ZLIB' { 'Zlib' } '^LICEN[CS]E.*BSD' { 'BSD-3-Clause' }
            '^UNLICENSE' { 'Unlicense' } '^LICEN[CS]E.*UNICODE' { 'Unicode-3.0' } default { $null }
        }
        if ($kind -and -not $std.ContainsKey($kind)) { $std[$kind] = $seen[$sha] }
    }
    [void]$out.AppendLine('')
}
$text = [regex]::Replace($out.ToString(), '@@STD@@(.*?)@@', {
    param($m)
    $refs = @()
    foreach ($id in 'Apache-2.0', 'MIT', 'Zlib', 'BSD-3-Clause', 'Unlicense', 'Unicode-3.0') {
        if ($m.Groups[1].Value -match [regex]::Escape($id) -and $std.ContainsKey($id)) { $refs += "$id as in $($std[$id])" }
    }
    if ($refs) { "The package ships no licence file. Its licence text: $($refs -join '; ')." }
    elseif ($m.Groups[1].Value -match 'BSL-1\.0') {
        'The package ships no licence file. The Boost Software License 1.0 asks for no notice in machine-executable code; its text is at https://www.boost.org/LICENSE_1_0.txt.'
    }
    else { 'The package ships no licence file; see its repository.' }
})
$dest = Join-Path $root 'installer\third-party\THIRD_PARTY_NOTICES.txt'
New-Item -ItemType Directory -Force (Split-Path -Parent $dest) | Out-Null
[System.IO.File]::WriteAllText($dest, $text.Replace("`r`n", "`n"), (New-Object System.Text.UTF8Encoding $false))
Write-Host "wrote $dest ($count crates, $($seen.Count) distinct licence texts)"

# Makes a release: sets the version, runs the tests, builds, compiles the installer
# into %USERPROFILE%\Downloads\, starts the built app once to see that it runs, and commits.
#
#   tools\release.ps1 0.9.0 "feat: pause and resume" "What changed, in a sentence or two."
#   tools\release.ps1 0.9.0 "feat: ..." "..." -Hardware    # also the tests that need this PC's display and GPUs
#
# It stops at the first step that fails, before anything is committed.
param(
    [Parameter(Mandatory)][string]$Version,
    [Parameter(Mandatory)][string]$Message,
    [string]$Body = "",
    [switch]$Hardware,
    [switch]$Publish
)
$root = Split-Path $PSScriptRoot
Set-Location $root
$utf8 = New-Object System.Text.UTF8Encoding($false)

function Step($name, [scriptblock]$run) {
    $lines = & $run 2>&1 | ForEach-Object { "$_" }
    if ($LASTEXITCODE -ne 0) {
        # Straight to the screen: the caller filters what comes down the pipeline.
        $lines | Where-Object { $_ -match "FAILED|panicked|error|left:|right:|assert|should|slow|dipped" } | Select-Object -First 30 | ForEach-Object { Write-Host $_ }
        throw "$name failed"
    }
    "ok: $name"
    $lines
}

$toml = "$root\Cargo.toml"
$text = [IO.File]::ReadAllText($toml, $utf8)
[IO.File]::WriteAllText($toml, [regex]::Replace($text, '(?m)^version = "[^"]+"', "version = `"$Version`""), $utf8)

Step "tests" { cargo test --workspace } | Where-Object { $_ -match '^ok:|test result: ok\. [1-9]' }
if ($Hardware) {
    Step "hardware tests" { cargo test -p kaleido-engine --test hardware -- --ignored --test-threads=1 } | Where-Object { $_ -match '^ok:|test result' }
}
Step "release build" { cargo build --release -p kaleido } | Where-Object { $_ -match '^ok:' }
$downloads = Join-Path $env:USERPROFILE "Downloads"
Step "installer" { & "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe" /Q "/O$downloads" installer\kaleido.iss } | Where-Object { $_ -match '^ok:' }

# Run the built app once, hidden, with its own data folder (CLAUDE.md says why),
# and close it through its tray window.
Add-Type -Namespace Kaleido -Name Native -MemberDefinition '[DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern System.IntPtr FindWindowW(string cls, string title); [DllImport("user32.dll")] public static extern bool PostMessageW(System.IntPtr h, uint m, System.IntPtr w, System.IntPtr l);'
$env:KALEIDO_DATA = Join-Path $env:TEMP "kaleido-release-check"
$app = Start-Process -FilePath "$root\target\release\kaleido.exe" -ArgumentList "--hidden" -PassThru
Start-Sleep -Seconds 6
$tray = [Kaleido.Native]::FindWindowW("KaleidoTrayTest", "Kaleido tray")
if ($app.HasExited -or $tray -eq [IntPtr]::Zero) { $env:KALEIDO_DATA = $null; throw "the built app did not stay up" }
[Kaleido.Native]::PostMessageW($tray, 0x8003, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
if (-not $app.WaitForExit(10000)) { Stop-Process -Id $app.Id -Force; $env:KALEIDO_DATA = $null; throw "the built app did not quit when asked" }
$env:KALEIDO_DATA = $null
"ok: the built app starts and quits"

git add -A
git -c core.safecrlf=false commit -q -m $Message -m $Body 2>$null
"committed " + (git log --oneline -1)
$setup = "$downloads\Kaleido-$Version-setup.exe"
Get-Item $setup | ForEach-Object { "installer: $($_.FullName) ($([Math]::Round($_.Length / 1MB, 1)) MB)" }
if ($Publish) {
    Step "git push" { git push origin main } | Where-Object { $_ -match '^ok:' }
    $notes = if ($Body) { "$Message`n`n$Body" } else { $Message }
    Step "github release" { gh release create "v$Version" $setup --title "Kaleido v$Version" --notes $notes } | Where-Object { $_ -match '^ok:' }
}

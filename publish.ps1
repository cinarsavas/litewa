# Publishes LiteWA to GitHub: creates the repo (if needed), pushes the source,
# and makes a release with LiteWA.exe attached.
#
# Usage (from the unzipped litewa folder, with LiteWA.exe next to this script):
#   powershell -ExecutionPolicy Bypass -File .\publish.ps1
#
# Needs a classic personal access token with the "repo" scope
# (github.com -> Settings -> Developer settings -> Personal access tokens -> Tokens (classic)).
# The token is only used for this run and is not saved anywhere.

$ErrorActionPreference = "Stop"
$User    = "cinarsavas"
$Repo    = "litewa"
$Version = "v0.10.1"
$Exe     = Join-Path $PSScriptRoot "LiteWA.exe"

if (-not (Test-Path $Exe)) { throw "LiteWA.exe not found next to publish.ps1" }

# Uses the token saved with:  setx GITHUB_TOKEN "ghp_..."  (asks only when it isn't set)
$Token = $env:GITHUB_TOKEN
if (-not $Token) {
    $sec   = Read-Host "GitHub token (classic, repo scope)" -AsSecureString
    $Token = [Runtime.InteropServices.Marshal]::PtrToStringAuto([Runtime.InteropServices.Marshal]::SecureStringToBSTR($sec))
}
$H = @{ Authorization = "token $Token"; Accept = "application/vnd.github+json"; "User-Agent" = "litewa-publish" }

# 1. repo
try {
    Invoke-RestMethod -Headers $H -Uri "https://api.github.com/repos/$User/$Repo" | Out-Null
    Write-Host "Repo exists."
} catch {
    Write-Host "Creating repo $User/$Repo..."
    $body = @{ name = $Repo; description = "Lightweight native WhatsApp desktop client in Rust (egui)"; private = $false } | ConvertTo-Json
    Invoke-RestMethod -Method Post -Headers $H -Uri "https://api.github.com/user/repos" -Body $body | Out-Null
}

# 2. push source
Push-Location $PSScriptRoot
if (-not (Test-Path ".git")) {
    git init -q -b main
}
git add -A
git -c user.name="$User" -c user.email="$User@users.noreply.github.com" commit -q -m "LiteWA $Version" 2>$null
git -c credential.helper= push -q --force "https://$($User):$Token@github.com/$User/$Repo.git" HEAD:main
git -c credential.helper= push -q --force "https://$($User):$Token@github.com/$User/$Repo.git" "HEAD:refs/tags/$Version"
Pop-Location
Write-Host "Source pushed."

# 3. release + exe
# plain .NET read: Get-Content attaches PSPath/PSDrive… that ConvertTo-Json would send too
[string]$notes = [System.IO.File]::ReadAllText((Join-Path $PSScriptRoot "RELEASE_NOTES.md"), [System.Text.Encoding]::UTF8)
# Windows PowerShell 5 sends text bodies in the wrong encoding: send JSON as UTF-8 bytes
# (built inline: a function returning byte[] gets unrolled into a list of numbers)
$utf8 = New-Object System.Text.UTF8Encoding($false)
try {
    $rel = Invoke-RestMethod -Headers $H -Uri "https://api.github.com/repos/$User/$Repo/releases/tags/$Version"
    # already released: bring the notes up to date
    [byte[]]$bytes = $utf8.GetBytes((@{ name = "LiteWA $Version"; body = $notes } | ConvertTo-Json))
    $rel = Invoke-RestMethod -Method Patch -Headers $H -Uri $rel.url -ContentType "application/json; charset=utf-8" -Body $bytes
    Write-Host "Release $Version exists: notes updated, LiteWA.exe replaced."
} catch {
    [byte[]]$bytes = $utf8.GetBytes((@{ tag_name = $Version; name = "LiteWA $Version"; body = $notes } | ConvertTo-Json))
    $rel = Invoke-RestMethod -Method Post -Headers $H -Uri "https://api.github.com/repos/$User/$Repo/releases" -ContentType "application/json; charset=utf-8" -Body $bytes
}
foreach ($a in $rel.assets) { if ($a.name -eq "LiteWA.exe") { Invoke-RestMethod -Method Delete -Headers $H -Uri $a.url | Out-Null } }
$up = ($rel.upload_url -replace "\{.*\}", "") + "?name=LiteWA.exe"
Write-Host "Uploading LiteWA.exe (about 95 MB)..."
# upload a copy: LiteWA.exe may be running (Windows then keeps it locked)
$Copy = Join-Path $env:TEMP "LiteWA-upload.exe"
Copy-Item -LiteralPath $Exe -Destination $Copy -Force
Invoke-RestMethod -Method Post -Headers $H -ContentType "application/octet-stream" -Uri $up -InFile $Copy | Out-Null
Remove-Item -LiteralPath $Copy -ErrorAction SilentlyContinue

Write-Host ""
Write-Host "Done: https://github.com/$User/$Repo/releases/tag/$Version"

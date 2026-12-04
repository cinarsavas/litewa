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
$Version = "v0.7.1"
$Exe     = Join-Path $PSScriptRoot "LiteWA.exe"

if (-not (Test-Path $Exe)) { throw "LiteWA.exe not found next to publish.ps1" }

$sec   = Read-Host "GitHub token (classic, repo scope)" -AsSecureString
$Token = [Runtime.InteropServices.Marshal]::PtrToStringAuto([Runtime.InteropServices.Marshal]::SecureStringToBSTR($sec))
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
$notes = Get-Content (Join-Path $PSScriptRoot "RELEASE_NOTES.md") -Raw -Encoding UTF8
# Windows PowerShell 5 sends text bodies in the wrong encoding: send JSON as UTF-8 bytes
function Json($o) { [System.Text.Encoding]::UTF8.GetBytes(($o | ConvertTo-Json)) }
try {
    $rel = Invoke-RestMethod -Headers $H -Uri "https://api.github.com/repos/$User/$Repo/releases/tags/$Version"
    # already released: bring the notes up to date
    $rel = Invoke-RestMethod -Method Patch -Headers $H -Uri $rel.url -ContentType "application/json; charset=utf-8" -Body (Json @{ name = "LiteWA $Version"; body = $notes })
    Write-Host "Release $Version exists: notes updated, LiteWA.exe replaced."
} catch {
    $rel = Invoke-RestMethod -Method Post -Headers $H -Uri "https://api.github.com/repos/$User/$Repo/releases" -ContentType "application/json; charset=utf-8" -Body (Json @{ tag_name = $Version; name = "LiteWA $Version"; body = $notes })
}
foreach ($a in $rel.assets) { if ($a.name -eq "LiteWA.exe") { Invoke-RestMethod -Method Delete -Headers $H -Uri $a.url | Out-Null } }
$up = ($rel.upload_url -replace "\{.*\}", "") + "?name=LiteWA.exe"
Invoke-RestMethod -Method Post -Headers ($H + @{ "Content-Type" = "application/octet-stream" }) -Uri $up -InFile $Exe | Out-Null

Write-Host ""
Write-Host "Done: https://github.com/$User/$Repo/releases/tag/$Version"

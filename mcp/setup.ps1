# Installs Spicetify (official GitHub release) and loads the spotify-mcp bridge into the Spotify desktop app.
# Re-run any time (e.g. after a Spotify update) — it's safe to repeat.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$bin = Join-Path $env:LOCALAPPDATA 'spicetify'
$exe = Join-Path $bin 'spicetify.exe'

if (-not (Test-Path $exe)) {
  Write-Host 'Downloading Spicetify from github.com/spicetify/cli ...'
  $rel = Invoke-RestMethod 'https://api.github.com/repos/spicetify/cli/releases/latest' -Headers @{ 'User-Agent' = 'spotify-mcp-setup' }
  $asset = $rel.assets | Where-Object { $_.name -like '*windows-x64.zip' } | Select-Object -First 1
  if (-not $asset) { throw 'No windows-x64 asset in the latest Spicetify release.' }
  Write-Host "  $($rel.tag_name)  $($asset.name)  ($([math]::Round($asset.size/1MB,1)) MB)"
  $zip = Join-Path $env:TEMP $asset.name
  Invoke-WebRequest $asset.browser_download_url -OutFile $zip -UseBasicParsing
  New-Item -ItemType Directory -Force $bin | Out-Null
  Expand-Archive $zip $bin -Force
  Remove-Item $zip
  $userPath = [Environment]::GetEnvironmentVariable('PATH', 'User')
  if ($userPath -notlike "*$bin*") { [Environment]::SetEnvironmentVariable('PATH', "$userPath;$bin", 'User') }
}

Write-Host 'Spicetify version:' (& $exe -v)
& $exe -c | Out-Null   # prints config path; creates config on first run
$ext = Join-Path $env:APPDATA 'spicetify\Extensions'
New-Item -ItemType Directory -Force $ext | Out-Null
Copy-Item (Join-Path $PSScriptRoot 'extension\spotify-mcp.js') $ext -Force
& $exe config extensions spotify-mcp.js
& $exe config inject_css 0 replace_colors 0 inject_theme_js 0
if (Test-Path (Join-Path $env:APPDATA 'spicetify\Backup\*.spa')) { & $exe apply } else { & $exe backup apply }
Write-Host ''
Write-Host 'DONE - Spotify restarted with the bridge loaded.'

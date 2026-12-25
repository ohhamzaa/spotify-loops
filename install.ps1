# Spotify Loops: download the latest release and run it. It installs itself (no admin needed).
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue' # the progress bar makes Windows PowerShell downloads very slow
$exe = Join-Path $env:TEMP 'SpotifyLoops-setup.exe'
Write-Host 'Downloading Spotify Loops...'
Invoke-WebRequest 'https://github.com/ohhamzaa/spotify-loops/releases/latest/download/SpotifyLoops.exe' -OutFile $exe -UseBasicParsing
Start-Process $exe
Write-Host 'Done. Spotify Loops is opening; next time, find it in the Start menu.'

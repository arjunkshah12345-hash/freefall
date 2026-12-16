# Installs the latest Freefall release on Windows, for this user, without admin rights.
#   irm https://arjunkshah12345-hash.github.io/freefall-site/install.ps1 | iex
& {
  $ErrorActionPreference = 'Stop'; $ProgressPreference = 'SilentlyContinue'
  [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
  $base = if ($env:FREEFALL_URL) { $env:FREEFALL_URL } else { 'https://github.com/arjunkshah12345-hash/freefall/releases/latest/download' }
  $name = 'Freefall-windows-x64-setup.exe'
  $dir = Join-Path ([IO.Path]::GetTempPath()) ([Guid]::NewGuid()); New-Item -ItemType Directory $dir | Out-Null
  try {
    if (Get-Process freefall -ErrorAction SilentlyContinue) { throw 'Freefall is running. Quit it from the tray, then run this again.' }
    Write-Host "Downloading $name"
    Invoke-WebRequest "$base/$name" -OutFile "$dir\$name" -UseBasicParsing
    Invoke-WebRequest "$base/SHA256SUMS" -OutFile "$dir\sums" -UseBasicParsing
    $line = Get-Content "$dir\sums" | Where-Object { $_ -match "\s$([regex]::Escape($name))$" }
    if (-not $line -or ($line -split '\s+')[0] -ne (Get-FileHash "$dir\$name" -Algorithm SHA256).Hash) { throw 'The download does not match its checksum, so nothing was installed.' }
    $p = Start-Process "$dir\$name" -ArgumentList '/S' -Wait -PassThru
    if ($p.ExitCode -ne 0) { throw "The installer stopped with code $($p.ExitCode)." }
    Write-Host 'Installed. Open Freefall from the Start menu.'
  } finally { Remove-Item $dir -Recurse -Force -ErrorAction SilentlyContinue }
}

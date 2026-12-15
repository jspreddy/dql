# Install dqlrs from its GitHub Release on Windows:
#
#   irm https://raw.githubusercontent.com/jspreddy/dql/v-rust/scripts/install-dqlrs.ps1 | iex
#
# It downloads the Windows x86_64 build, checks it against the release's .sha256 file, puts
# dqlrs.exe in %LOCALAPPDATA%\Programs\dqlrs, and adds that folder to your user PATH.
#
# Settings, as environment variables set before running it ($env:DQLRS_VERSION = "0.8.0"):
#   DQLRS_VERSION         A version such as 0.8.0 or 0.8.0-alpha.1. Default: the newest
#                         release, pre-releases included.
#   DQLRS_INSTALL_DIR     Where to put dqlrs.exe. Default: %LOCALAPPDATA%\Programs\dqlrs
#   DQLRS_NO_MODIFY_PATH  Set to 1 to leave your user PATH alone.
#   DQLRS_REPO            owner/name on GitHub. Default: jspreddy/dql
#
# It runs inside your PowerShell session (iex), so it never calls `exit`: that would close the
# window. Errors stop it with a message instead. Works on Windows PowerShell 5.1 and PowerShell 7.

function Install-Dqlrs {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'  # The progress bar makes downloads much slower on 5.1.

    $repo = if ($env:DQLRS_REPO) { $env:DQLRS_REPO } else { 'jspreddy/dql' }
    $version = $env:DQLRS_VERSION
    $installDir = if ($env:DQLRS_INSTALL_DIR) { $env:DQLRS_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA 'Programs\dqlrs' }
    # Where the release files are served from. Tests point it at a local server.
    $downloadBase = if ($env:DQLRS_DOWNLOAD_BASE) { $env:DQLRS_DOWNLOAD_BASE } else { "https://github.com/$repo/releases/download" }
    $fromSource = "To build it from source instead (needs Rust/Cargo):`n  cargo install --git https://github.com/$repo.git --branch v-rust --locked dql-cli"

    # Windows PowerShell 5.1 can default to TLS 1.0, which GitHub refuses.
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

    # Only an x86_64 build is published. Windows 11 on ARM runs it under emulation.
    $arch = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
    switch ($arch) {
        'AMD64' { }
        'ARM64' { Write-Host 'dqlrs install: no ARM64 build yet; installing the x86_64 build, which Windows 11 runs under emulation.' }
        default { throw "dqlrs install: there is no dqlrs build for $arch Windows.`n$fromSource" }
    }

    if (-not $version) {
        try {
            $releases = Invoke-RestMethod -UseBasicParsing -Uri "https://api.github.com/repos/$repo/releases?per_page=50"
        } catch {
            throw "dqlrs install: could not list the releases of ${repo}: $($_.Exception.Message)"
        }
        # GitHub lists releases newest first; drafts are not shown without a token.
        $tag = $releases | ForEach-Object { $_.tag_name } | Where-Object { $_ -like 'dqlrs-*' } | Select-Object -First 1
        if (-not $tag) { throw "dqlrs install: $repo has no dqlrs release with prebuilt binaries yet.`n$fromSource" }
        $version = $tag
    }
    $version = $version -replace '^dqlrs-', '' -replace '^v', ''

    $name = "dqlrs-$version-windows-x86_64"
    $url = "$downloadBase/dqlrs-$version/$name.zip"
    $tmp = Join-Path ([IO.Path]::GetTempPath()) ("dqlrs-install-" + [Guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $tmp | Out-Null
    try {
        Write-Host "dqlrs install: downloading dqlrs $version for Windows x86_64"
        $zip = Join-Path $tmp "$name.zip"
        try {
            Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile $zip
            Invoke-WebRequest -UseBasicParsing -Uri "$url.sha256" -OutFile "$zip.sha256"
        } catch {
            throw "dqlrs install: could not download $url (is $version a dqlrs release with binaries?)`n$fromSource"
        }

        $expected = ((Get-Content -Raw "$zip.sha256").Trim() -split '\s+')[0].ToLowerInvariant()
        $actual = (Get-FileHash -Algorithm SHA256 $zip).Hash.ToLowerInvariant()
        if (-not $expected -or $expected -ne $actual) {
            throw 'dqlrs install: the download does not match its SHA-256 checksum; nothing was installed.'
        }

        Expand-Archive -Path $zip -DestinationPath $tmp -Force
        $exe = Join-Path $tmp "$name\dqlrs.exe"
        if (-not (Test-Path $exe)) { throw "dqlrs install: the archive has no $name\dqlrs.exe" }

        New-Item -ItemType Directory -Force -Path $installDir | Out-Null
        $target = Join-Path $installDir 'dqlrs.exe'
        try {
            Copy-Item -Force $exe $target
        } catch {
            throw "dqlrs install: could not write $target. If dqlrs is running, close it and try again."
        }

        $installed = & $target --version
        Write-Host "dqlrs install: installed dqlrs $installed at $target"
    } finally {
        Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
    }

    $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
    $onPath = ($userPath -split ';') -contains $installDir
    if ($onPath) { return }
    if ($env:DQLRS_NO_MODIFY_PATH -eq '1') {
        Write-Host "dqlrs install: $installDir is not on your PATH. Add it to run dqlrs by name."
        return
    }
    $newPath = if ($userPath) { "$userPath;$installDir" } else { $installDir }
    [Environment]::SetEnvironmentVariable('Path', $newPath, 'User')
    $env:Path = "$env:Path;$installDir"
    Write-Host "dqlrs install: added $installDir to your user PATH. Open a new terminal to use it everywhere."
}

# Everything runs from here, so a download cut off halfway runs nothing.
Install-Dqlrs

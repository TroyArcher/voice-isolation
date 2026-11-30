# Builds, packages (Velopack) and publishes a GitHub release for the version in Cargo.toml.
# Requires: .NET SDK, `dotnet tool install -g vpk`, gh logged in as the repo owner.
$ErrorActionPreference = 'Stop'
$env:PATH = "C:\Program Files\dotnet;$env:USERPROFILE\.dotnet\tools;$env:PATH"
Set-Location (Split-Path $PSScriptRoot)

$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
$repo = 'https://github.com/TroyArcher/voice-isolation'
$token = gh auth token

cargo build --release
if ($LASTEXITCODE) { throw 'build failed' }

$stage = 'target/stage'
Remove-Item -Recurse -Force $stage -ErrorAction SilentlyContinue
New-Item -ItemType Directory $stage | Out-Null
Copy-Item target/release/voice-isolation.exe, target/release/DirectML.dll, LICENSE $stage

vpk download github --repoUrl $repo --token $token --outputDir target/releases
vpk pack --packId VoiceIsolation --packVersion $version --packDir $stage --mainExe voice-isolation.exe `
    --packTitle 'Voice Isolation' --packAuthors 'Troy Archer' --icon assets/icon.ico `
    --framework vcredist143-x64 --outputDir target/releases
if ($LASTEXITCODE) { throw 'pack failed' }

vpk upload github --repoUrl $repo --token $token --outputDir target/releases `
    --publish --releaseName "v$version" --tag "v$version"
if ($LASTEXITCODE) { throw 'upload failed' }

$ErrorActionPreference = 'Stop'
Push-Location $PSScriptRoot
try {
    cargo build --release --locked --bins --target x86_64-pc-windows-msvc
    if ($LASTEXITCODE) { throw 'Windows build failed' }
    $dir = 'target/x86_64-pc-windows-msvc/release'
    New-Item -ItemType Directory -Force -Path build | Out-Null
    $zip = 'build/MacDesktopNotify-Windows-x64.zip'
    Compress-Archive -Path "$dir/gpui-nc.exe", "$dir/mdn.exe", 'docs/windows.md' -DestinationPath $zip -Force
    Get-FileHash $zip
} finally {
    Pop-Location
}

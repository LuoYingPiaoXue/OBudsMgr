# Alternative Windows build for machines without the MSVC C++ SDK.
# .\dev.ps1 run  |  .\dev.ps1 test --workspace
$ErrorActionPreference = 'Stop'
$toolchain = 'stable-x86_64-pc-windows-gnu'
$originalPath = $env:Path
$originalFlags = $env:RUSTFLAGS
Push-Location $PSScriptRoot
try {
    $sysroot = & rustup run $toolchain rustc --print sysroot
    if ($LASTEXITCODE -ne 0) { throw "Run: rustup toolchain install $toolchain" }
    $bin = Join-Path $sysroot 'lib\rustlib\x86_64-pc-windows-gnu\bin'
    $ar = Join-Path $bin 'llvm-ar.exe'
    if (!(Test-Path -LiteralPath $ar)) { throw "Run: rustup component add llvm-tools-preview --toolchain $toolchain" }
    $tools = Join-Path $PSScriptRoot 'target\tools'
    [void][IO.Directory]::CreateDirectory($tools)
    # llvm-ar's executable name selects the LLVM dlltool frontend.
    $dlltool = Join-Path $tools 'dlltool.exe'
    if (!(Test-Path -LiteralPath $dlltool) -or ((Get-Item $ar).LastWriteTimeUtc -ne (Get-Item $dlltool).LastWriteTimeUtc)) {
        Copy-Item -LiteralPath $ar -Destination $dlltool -Force
    }
    $env:Path = "$tools;$bin;$originalPath;$sysroot\bin"
    $env:RUSTFLAGS = "$originalFlags -C linker=rust-lld -C linker-flavor=ld.lld".Trim()
    if (!$args.Count) { $args = @('run') }
    & rustup run $toolchain cargo @args
    $result = $LASTEXITCODE
} finally {
    $env:Path = $originalPath
    $env:RUSTFLAGS = $originalFlags
    Pop-Location
}
exit $result

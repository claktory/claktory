# Builds one Windows release of Claktory on the Windows build machine, as its
# build account, from a commit's `git archive`: scripts/build-windows.sh
# copies this script, the archive and ripgrep's crate into
# C:\build\release\in\<stamp>, runs it over ssh and copies back what it
# made, checked by SHA-256 against the lines it prints.
#
#   build-release.ps1 -In DIR -Stamp S -Files F -Version vX.Y.Z -Flavor real|dev|debug [-UpdateUrl URL]
#   build-release.ps1 -In DIR -Setup      the build account's own toolchains, once
#
# Everything it uses is pinned below or in scripts/toolchain.pins (read from
# the archive): Rust, Flutter, Git for Windows, jq and Inno Setup, each
# checked by SHA-256 or by its version. Its PATH is Windows' own folders,
# Git's and Visual Studio's (found by vswhere), and its own under
# C:\build\release: nothing from the account's own PATH.
#
# What it makes, in C:\build\release\out\<stamp>:
#   factory-<version>-windows-x86_64.tar.gz   the release for the update
#       channel: factoryd.exe, its helpers, tools\, backend-version and the
#       changelog at the top, the app in app\
#   Claktory-Setup-<version>.exe   the installer (packaging/windows/claktory.iss),
#       unsigned; Claktory Dev for the dev and debug flavors
# and prints `SHA256 <hash> <file>` for each.
param(
  [switch]$Setup,
  # The folder this script came in, with toolchain.pins beside it.
  [Parameter(Mandatory)][string]$In,
  [string]$Stamp,
  # The SHA-256 of the commit's files as `blob path` lines, in byte order.
  [string]$Files,
  [string]$Version,
  [ValidateSet('real', 'dev', 'debug')][string]$Flavor = 'real',
  [string]$UpdateUrl = '',
  # Where it builds: the build account's own folder.
  [string]$Root = 'C:\build\release'
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$R = $Root

# Pinned downloads: what, where from, and its SHA-256.
$GitVersion = '2.56.1'
$GitUrl = "https://github.com/git-for-windows/git/releases/download/v$GitVersion.windows.1/PortableGit-$GitVersion-64-bit.7z.exe"
$GitSha = '9dd04a608ceb5f6ab32a73709e0ecb159d211da71b697c45ff81f6dd0c6b49c7'
$JqVersion = '1.8.2'
$JqUrl = "https://github.com/jqlang/jq/releases/download/jq-$JqVersion/jq-windows-amd64.exe"
$JqSha = 'a6fc67fedaf9128a3309a1e2ebb8b986aeccf70122ee46d2cb4849e423f0c627'
$InnoVersion = '6.7.4'
$InnoUrl = 'https://github.com/jrsoftware/issrc/releases/download/is-6_7_4/innosetup-6.7.4.exe'
$InnoSha = 'a549929319f9120716677c685535ca4671e4b937b5fdc87e2585f32d8eb30e8c'
$RustupVersion = '1.29.3'
$RustupUrl = "https://static.rust-lang.org/rustup/archive/$RustupVersion/x86_64-pc-windows-msvc/rustup-init.exe"
$RustupSha = '38027d51d69a5d05493627a0634dbea52d6cd793c8f072d2373d3f4163eec7db'

function Say([string]$text) { Write-Output "== $text" }

function Fail([string]$text) { Write-Output "FAILED: $text"; exit 1 }

# Runs a program; stops the build when it fails.
function Run([string]$program, [string[]]$arguments) {
  & $program @arguments
  if ($LASTEXITCODE -ne 0) { Fail "$program $($arguments -join ' ') exited $LASTEXITCODE" }
}

# Deletes a folder without following the links in it (Windows
# PowerShell's Remove-Item -Recurse goes through a junction and deletes
# what it leads to; flutter links its plugins into the pub cache).
function Remove-Tree([string]$folder) {
  if (-not (Test-Path -LiteralPath $folder)) { return }
  & "$([Environment]::GetFolderPath('System'))\cmd.exe" /d /c rmdir /s /q "`"$folder`""
  if (Test-Path -LiteralPath $folder) { Fail "couldn't delete $folder" }
}

function Sha256([string]$file) { (Get-FileHash -Algorithm SHA256 $file).Hash.ToLower() }

# Downloads `url` into the cache once, checked against `sha`; its path.
function Fetch([string]$url, [string]$sha) {
  $cache = Join-Path $R 'cache'
  New-Item -ItemType Directory -Force $cache | Out-Null
  $file = Join-Path $cache ($url.Split('/')[-1])
  if (-not (Test-Path $file) -or (Sha256 $file) -ne $sha) {
    Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile "$file.partial"
    $got = Sha256 "$file.partial"
    if ($got -ne $sha) { Remove-Item -Force "$file.partial"; Fail "$url is $got, not the pinned $sha" }
    Move-Item -Force "$file.partial" $file
  }
  $file
}

# The pins in scripts/toolchain.pins, as a table.
function Pins([string]$file) {
  $pins = @{}
  foreach ($line in Get-Content $file) {
    if ($line -match '^([A-Z0-9_]+)=(.*)$') { $pins[$Matches[1]] = $Matches[2] }
  }
  $pins
}

# Only this build's own environment: Windows', Git's and Visual Studio's
# folders, and the build account's toolchains.
function Use-Environment {
  $system = [Environment]::GetFolderPath('System')
  $windows = [Environment]::GetFolderPath('Windows')
  $env:CARGO_HOME = "$R\cargo"
  $env:RUSTUP_HOME = "$R\rustup"
  $env:PUB_CACHE = "$R\pub-cache"
  $env:TEMP = "$R\tmp"; $env:TMP = "$R\tmp"
  $env:FLUTTER_SUPPRESS_ANALYTICS = 'true'
  $env:DART_SUPPRESS_ANALYTICS = 'true'
  $env:CI = 'true'
  $env:Path = @("$R\cargo\bin", "$R\flutter\bin", "$env:ProgramFiles\Git\cmd", $system, $windows, "$system\WindowsPowerShell\v1.0", "$system\Wbem") -join ';'
  New-Item -ItemType Directory -Force "$R\tmp" | Out-Null
}

function Cmake {
  $vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
  $vs = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
  $cmake = Join-Path $vs 'Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
  if (-not (Test-Path $cmake)) { Fail "Visual Studio's CMake isn't at $cmake" }
  $cmake
}

if ($Setup) {
  # Its folders are its own (git refuses a repository someone else owns),
  # including those an administrator made for it.
  $me = [Security.Principal.WindowsIdentity]::GetCurrent().User
  foreach ($folder in Get-ChildItem $R -Directory) {
    $owner = (Get-Acl $folder.FullName).GetOwner([Security.Principal.SecurityIdentifier])
    if ($owner -ne $me) { Run icacls.exe @($folder.FullName, '/setowner', "*$($me.Value)", '/T', '/C', '/Q') }
  }
  Use-Environment
  $pins = Pins "$In\toolchain.pins"
  Say "Rust $($pins.RUST_VERSION)"
  if (-not (Test-Path "$R\cargo\bin\rustup.exe")) {
    $init = Fetch $RustupUrl $RustupSha
    Run $init @('-y', '--no-modify-path', '--profile', 'minimal', '--default-toolchain', $pins.RUST_VERSION)
  }
  Run "$R\cargo\bin\rustup.exe" @('toolchain', 'install', $pins.RUST_VERSION, '--profile', 'minimal')
  Run "$R\cargo\bin\rustup.exe" @('default', $pins.RUST_VERSION)
  # Windows 11 won't follow a link a standard account made: rustup's
  # proxies (cargo.exe, rustc.exe…) become hard links to rustup.exe instead.
  foreach ($proxy in Get-ChildItem "$R\cargo\bin" -Filter *.exe | Where-Object { $_.LinkType -eq 'SymbolicLink' }) {
    $path = $proxy.FullName
    $proxy.Delete()
    New-Item -ItemType HardLink -Path $path -Target "$R\cargo\bin\rustup.exe" | Out-Null
  }
  $rustc = (& "$R\cargo\bin\rustc.exe" -V)
  if ($rustc -notmatch "^rustc $([regex]::Escape($pins.RUST_VERSION)) ") { Fail "rustc is $rustc" }
  Say "Flutter $($pins.FLUTTER_VERSION) at $($pins.FLUTTER_REVISION)"
  if (-not (Test-Path "$R\flutter\.git")) { Run git @('init', '-q', "$R\flutter") }
  if (@(& git -C "$R\flutter" remote) -contains 'origin') { Run git @('-C', "$R\flutter", 'remote', 'remove', 'origin') }
  Run git @('-C', "$R\flutter", 'remote', 'add', 'origin', 'https://github.com/flutter/flutter.git')
  Run git @('-C', "$R\flutter", 'fetch', '-q', '--depth', '1', 'origin', $pins.FLUTTER_REVISION)
  Run git @('-C', "$R\flutter", 'checkout', '-q', '--force', $pins.FLUTTER_REVISION)
  # Flutter reads its version from its tag, which a shallow fetch leaves
  # out: the release's tag, checked to name the pinned revision, put back.
  $tagged = (& git -C "$R\flutter" ls-remote origin "refs/tags/$($pins.FLUTTER_VERSION)^{}") -split "\s+" | Select-Object -First 1
  if (-not $tagged) { $tagged = (& git -C "$R\flutter" ls-remote origin "refs/tags/$($pins.FLUTTER_VERSION)") -split "\s+" | Select-Object -First 1 }
  if ($tagged -ne $pins.FLUTTER_REVISION) { Fail "Flutter's tag $($pins.FLUTTER_VERSION) is $tagged, not $($pins.FLUTTER_REVISION)" }
  Run git @('-C', "$R\flutter", 'tag', '-f', $pins.FLUTTER_VERSION, $pins.FLUTTER_REVISION)
  Remove-Item -Force -ErrorAction SilentlyContinue "$R\flutter\bin\cache\flutter.version.json"
  Run "$R\flutter\bin\flutter.bat" @('config', '--no-analytics', '--no-cli-animations')
  Run "$R\flutter\bin\flutter.bat" @('precache', '--windows')
  Say "Inno Setup $InnoVersion"
  if (-not (Test-Path "$R\inno\ISCC.exe")) {
    $inno = Fetch $InnoUrl $InnoSha
    $p = Start-Process -FilePath $inno -ArgumentList @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/CURRENTUSER', '/PORTABLE=1', "/DIR=$R\inno") -Wait -PassThru
    if ($p.ExitCode -ne 0 -or -not (Test-Path "$R\inno\ISCC.exe")) { Fail "Inno Setup didn't install ($($p.ExitCode))" }
  }
  Fetch $GitUrl $GitSha | Out-Null
  Fetch $JqUrl $JqSha | Out-Null
  Say 'set up'
  exit 0
}

if ($Stamp -notmatch '^\d{8}T\d{6}Z-[0-9a-f]{12}$' -or $Files -notmatch '^[0-9a-f]{64}$' -or $Version -notmatch '^v\d+\.\d+\.\d+$') { Fail 'usage: build-release.ps1 -Stamp S -Files F -Version vX.Y.Z [-Flavor real|dev|debug] [-UpdateUrl URL]' }
$number = $Version.Substring(1)
$src = "$R\src\$Stamp"
$out = "$R\out\$Stamp"
Use-Environment

# Earlier builds' folders: a finished build's went when its files came
# back; a failed one's stay for a look, the newest few of them.
foreach ($kind in 'in', 'src', 'out') {
  $old = @(Get-ChildItem "$R\$kind" -Directory -ErrorAction SilentlyContinue | Where-Object { $_.Name -notlike "$Stamp*" } | Sort-Object Name -Descending)
  $keep = if ($kind -eq 'src') { 6 } else { 3 }
  foreach ($folder in ($old | Select-Object -Skip $keep)) { Remove-Tree $folder.FullName }
}

Say "source $Files"
Remove-Tree $src
New-Item -ItemType Directory -Force $src, $out | Out-Null
Run "$([Environment]::GetFolderPath('System'))\tar.exe" @('-xf', "$In\source.tar", '-C', $src)
# The files are the commit's own, blob by blob (links, which Windows
# doesn't make here, aside).
foreach ($link in Get-Content "$In\links.txt") { Remove-Item -Force -ErrorAction SilentlyContinue (Join-Path $src $link) }
Run git @('-C', $src, '-c', 'core.autocrlf=false', 'init', '-q')
Run git @('-C', $src, '-c', 'core.autocrlf=false', 'add', '-A', '-f')
$lines = [string[]]@(& git -C $src ls-files -s | ForEach-Object { $f = $_ -split "`t", 2; "$(($f[0] -split ' ')[1]) $($f[1])" })
[Array]::Sort($lines, [StringComparer]::Ordinal)
$list = "$out\files.txt"
[IO.File]::WriteAllText($list, (($lines -join "`n") + "`n"))
$got = Sha256 $list
if ($got -ne $Files) {
  $want = Get-Content "$In\files.txt"
  $diff = @(Compare-Object $want $lines | Select-Object -First 10 | ForEach-Object { "$($_.SideIndicator) $($_.InputObject)" })
  Fail "the source isn't the commit's: its files' list is $got, not $Files`n$($diff -join "`n")"
}
Remove-Tree "$src\.git"
$pins = Pins "$src\scripts\toolchain.pins"
$rustc = (& rustc -V)
if ($rustc -notmatch "^rustc $([regex]::Escape($pins.RUST_VERSION)) ") { Fail "rustc is $rustc, not $($pins.RUST_VERSION): run -Setup" }
$flutterRevision = (& git -C "$R\flutter" rev-parse HEAD).Trim()
if ($flutterRevision -ne $pins.FLUTTER_REVISION) { Fail "Flutter is at $flutterRevision, not $($pins.FLUTTER_REVISION): run -Setup" }
# Nothing a build ran (a crate's build script, say) changed Flutter since.
if (& git -C "$R\flutter" status --porcelain --untracked-files=no) { Fail "Flutter's files in $R\flutter changed since -Setup: run -Setup again" }
$flutterVersion = (& git -C "$R\flutter" describe --tags --exact-match HEAD)
if ($flutterVersion -ne $pins.FLUTTER_VERSION) { Fail "Flutter says it's ${flutterVersion}, not $($pins.FLUTTER_VERSION): run -Setup" }

# Programs with the C runtime linked in, so a fresh Windows needs no
# Visual C++ Redistributable.
$env:RUSTFLAGS = '-C target-feature=+crt-static'
$env:CARGO_TARGET_DIR = "$R\target"
# The app's Rust build goes in a shared folder under the home unless told
# otherwise (app/hook/shared_build.dart): this build's stays its own.
$env:CARGO_BUILD_BUILD_DIR = "$R\target\app-build"
$env:FACTORY_VERSION = $Version
# Crates that build C libraries with CMake (libopus, for voice messages)
# take Visual Studio's, which isn't on this PATH.
$env:CMAKE = Cmake
if ($UpdateUrl) { $env:FACTORY_UPDATE_URL = $UpdateUrl } else { Remove-Item Env:FACTORY_UPDATE_URL -ErrorAction SilentlyContinue }

Say 'backend'
Push-Location $src
Run cargo @('build', '--release', '--locked', '-p', 'factoryd', '-p', 'claktory-apps')
Pop-Location

Say 'ripgrep'
$rgSrc = "$R\src\$Stamp-ripgrep"
Remove-Tree $rgSrc
New-Item -ItemType Directory -Force $rgSrc | Out-Null
Run "$([Environment]::GetFolderPath('System'))\tar.exe" @('-xzf', "$In\ripgrep.crate", '-C', $rgSrc)
$rgDir = (Get-ChildItem $rgSrc -Directory | Select-Object -First 1).FullName
Push-Location $rgDir
Run cargo @('build', '--release', '--locked', '--bin', 'rg', '--target-dir', "$R\target-rg")
Pop-Location

Say "app ($Flavor)"
$app = "$src\app"
# Only the real Claktory names its flavor; Claktory Dev's app is the default.
if ($Flavor -eq 'real') { $env:CLAKTORY_FLAVOR = 'real' } else { Remove-Item Env:CLAKTORY_FLAVOR -ErrorAction SilentlyContinue }
$defines = @("--dart-define=FACTORY_VERSION=$Version", "--build-name=$number", '--build-number=0')
if ($Flavor -eq 'dev') { $defines += '--dart-define=FACTORY_DEV=true' }
Push-Location $app
Run flutter.bat @('pub', 'get', '--enforce-lockfile')
& flutter.bat build windows --release --no-pub @defines
$built = $LASTEXITCODE
if ($built -ne 0) {
  # Windows 11 won't let a standard account follow a link it made itself,
  # and flutter links its plugins on every build, so CMake can't read
  # them: put copies in their place and run CMake as flutter does.
  $links = "$app\windows\flutter\ephemeral\.plugin_symlinks"
  $linked = @(Get-ChildItem $links -ErrorAction SilentlyContinue | Where-Object LinkType)
  if ($linked.Count -eq 0) { Fail "flutter build windows exited $built" }
  foreach ($link in $linked) {
    $target = $link.Target | Select-Object -First 1
    [System.IO.Directory]::Delete($link.FullName)
    Copy-Item -Recurse $target $link.FullName
  }
  $cmake = Cmake
  Run $cmake @('-S', "$app\windows", '-B', "$app\build\windows\x64", '-G', 'Visual Studio 17 2022', '-A', 'x64', '-DFLUTTER_TARGET_PLATFORM=windows-x64')
  Run $cmake @('--build', "$app\build\windows\x64", '--config', 'Release', '--target', 'INSTALL')
}
Pop-Location
$runner = "$app\build\windows\x64\runner\Release"
if (-not (Test-Path "$runner\launcher\Claktory.exe")) { Fail "the app's build has no launcher in $runner" }

Say 'layout'
$stage = "$out\stage"
Remove-Tree $stage
$backend = "$stage\backend"
New-Item -ItemType Directory -Force "$stage\app", "$backend\tools\bin", "$backend\tools\LICENSES" | Out-Null
foreach ($item in Get-ChildItem $runner) {
  if ($item.Extension -in '.pdb', '.lib', '.exp', '.ilk') { continue }
  Copy-Item -Recurse $item.FullName "$stage\app\"
}
foreach ($name in 'factoryd', 'claktory-apps') { Copy-Item "$R\target\release\$name.exe" "$backend\" }
Copy-Item "$R\target-rg\release\rg.exe" "$backend\tools\bin\rg.exe"
Copy-Item (Fetch $JqUrl $JqSha) "$backend\tools\bin\jq.exe"
$gitName = "git-$GitVersion"
$gitInstaller = Fetch $GitUrl $GitSha
$p = Start-Process -FilePath $gitInstaller -ArgumentList @("-o$backend\tools\$gitName", '-y') -Wait -PassThru -NoNewWindow
if ($p.ExitCode -ne 0 -or -not (Test-Path "$backend\tools\$gitName\usr\bin\bash.exe")) { Fail "Git for Windows didn't unpack ($($p.ExitCode))" }
[IO.File]::WriteAllText("$backend\tools\git.txt", "$gitName`r`n")
Copy-Item "$rgDir\UNLICENSE" "$backend\tools\LICENSES\ripgrep.txt" -ErrorAction SilentlyContinue
if (Test-Path "$rgDir\LICENSE-MIT") { Add-Content "$backend\tools\LICENSES\ripgrep.txt" (Get-Content -Raw "$rgDir\LICENSE-MIT") }
Copy-Item "$backend\tools\$gitName\LICENSE.txt" "$backend\tools\LICENSES\git.txt" -ErrorAction SilentlyContinue
[IO.File]::WriteAllText("$backend\tools\LICENSES\jq.txt", "jq $JqVersion, MIT License: https://github.com/jqlang/jq/blob/jq-$JqVersion/COPYING`r`n")
# Claktory's own apps, when the release carries them.
if (Test-Path "$In\apps") { Copy-Item -Recurse "$In\apps" "$backend\apps" }

Say 'channel tarball'
$channel = "$out\channel"
Remove-Tree $channel
New-Item -ItemType Directory -Force $channel | Out-Null
Copy-Item -Recurse "$backend\*" "$channel\"
Copy-Item -Recurse "$stage\app" "$channel\app"
[IO.File]::WriteAllText("$channel\backend-version", "$Version`n")
Copy-Item "$src\docs\CHANGELOG.md" "$channel\CHANGELOG.md"
Copy-Item "$src\LICENSE.md" "$channel\LICENSE.md"
$tarball = "$out\factory-$Version-windows-x86_64.tar.gz"
Run "$([Environment]::GetFolderPath('System'))\tar.exe" @('-czf', $tarball, '-C', $channel, '.')

Say 'installer'
Run "$R\inno\ISCC.exe" @('/Q', "/DAppVersion=$number", "/DSourceDir=$stage", "/DFlavor=$Flavor", "/O$out", "$src\packaging\windows\claktory.iss")
$installer = Get-ChildItem $out -Filter '*Setup*.exe' | Sort-Object LastWriteTime | Select-Object -Last 1
if (-not $installer) { Fail 'Inno Setup made no installer' }

Remove-Tree $channel
foreach ($file in @((Get-Item $tarball), $installer)) { "SHA256 $(Sha256 $file.FullName) $($file.Name)" }
Say 'built'

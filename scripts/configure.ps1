# Names the game's program in game-dir.txt, in this folder: the .exe given, or the one .exe in the
# folder given. Started by configure.cmd.
#
#   configure.cmd                 asks for the game
#   configure.cmd -GameDir D:\Games\Title
#   configure.cmd -GameDir D:\Games\Title\program.exe
param([string]$GameDir)
$ErrorActionPreference = 'Stop'
$here = Split-Path -Parent $PSScriptRoot

if (-not $GameDir) { $GameDir = Read-Host "The game's folder, or its program (the .exe)" }
$GameDir = $GameDir.Trim().Trim('"')
if (-not (Test-Path $GameDir)) { throw "no $GameDir" }
$GameDir = (Resolve-Path $GameDir).Path
if (Test-Path $GameDir -PathType Container) {
    # A folder: its one program. With more than one, the program has to be named.
    $programs = @(Get-ChildItem $GameDir -Filter *.exe -File)
    if ($programs.Count -eq 0) { throw "no .exe in $GameDir" }
    if ($programs.Count -gt 1) {
        throw "more than one .exe in ${GameDir}: give the game's own (configure.cmd -GameDir <folder>\<program>.exe)"
    }
    $GameDir = $programs[0].FullName
} elseif ([IO.Path]::GetExtension($GameDir) -ne '.exe') {
    throw "$GameDir is not a program (.exe)"
}

$file = Join-Path $here 'game-dir.txt'
$GameDir | Set-Content -Encoding utf8 $file
Write-Host "game: $GameDir"
Write-Host 'now start series-x.cmd or series-s.cmd'

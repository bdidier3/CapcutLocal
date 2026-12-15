# Fabrique CutLocal-Setup.exe : un seul fichier a copier sur un autre PC
# (cle USB, cloud...) pour y installer CutLocal en double-cliquant.
#
#   powershell -ExecutionPolicy Bypass -File desktop\fabriquer-installateur.ps1
#
# Contient CutLocal.exe et les outils IA de Topaz (desktop\outils). Le
# resultat est depose sur le Bureau.
$ErrorActionPreference = 'Stop'
Push-Location $PSScriptRoot
try {
    cargo build --release -p cutlocal
    if ($LASTEXITCODE) { throw 'compilation de CutLocal impossible' }
    cargo build --release -p cutlocal-setup
    if ($LASTEXITCODE) { throw "compilation de l'installateur impossible" }
} finally { Pop-Location }
$sortie = Join-Path ([Environment]::GetFolderPath('Desktop')) 'CutLocal-Setup.exe'
Copy-Item -Force (Join-Path $PSScriptRoot 'target\release\cutlocal-setup.exe') $sortie
Write-Host ("Installateur : {0} ({1:N0} Mo)" -f $sortie, ((Get-Item $sortie).Length / 1MB))

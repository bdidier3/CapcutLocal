# Installe l'application de bureau CutLocal pour l'utilisateur courant
# (sans droits administrateur) :
#   %LOCALAPPDATA%\Programs\CutLocal\CutLocal.exe
#   + raccourcis sur le Bureau et dans le menu Demarrer.
#
#   powershell -ExecutionPolicy Bypass -File desktop\installer.ps1 [-Reinitialiser]
#
# -Reinitialiser efface le profil du moteur web (projets crees DANS l'appli de
# bureau). A n'utiliser qu'une fois, pour retirer des projets d'essai.
param([switch]$Reinitialiser)
$ErrorActionPreference = 'Stop'

$source = Join-Path $PSScriptRoot 'target\release\cutlocal.exe'
if (-not (Test-Path $source)) { throw "Compilez d'abord : cargo build --release (dans desktop\)" }

# l'application ne doit pas tourner pendant la copie
Get-Process cutlocal, CutLocal -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 500

$dest = Join-Path $env:LOCALAPPDATA 'Programs\CutLocal'
New-Item -ItemType Directory -Force $dest | Out-Null
$exe = Join-Path $dest 'CutLocal.exe'
Copy-Item -Force $source $exe

# Outils IA de Topaz (Real-ESRGAN, RIFE : ~70 Mo) a cote de l'exe. ffmpeg et
# yt-dlp ne sont pas copies : ceux du systeme servent a tout.
$outils = Join-Path $dest 'outils'
$sources = @((Join-Path $PSScriptRoot 'outils'), (Join-Path ([Environment]::GetFolderPath('Desktop')) 'Logiciel\TopazLocal\tools'))
$src = $sources | Where-Object { Test-Path (Join-Path $_ 'realesrgan\realesrgan-ncnn-vulkan.exe') } | Select-Object -First 1
if ($src) {
    foreach ($d in 'realesrgan', 'rife') {
        $cible = Join-Path $outils $d
        if (-not (Test-Path $cible)) { New-Item -ItemType Directory -Force $outils | Out-Null; Copy-Item -Recurse -Force (Join-Path $src $d) $cible }
    }
    Write-Host "Outils IA : $outils"
} elseif (-not (Test-Path (Join-Path $outils 'realesrgan'))) {
    Write-Warning "Outils IA (Real-ESRGAN, RIFE) introuvables : Topaz fera seulement le nettoyage."
}

if ($Reinitialiser) {
    $profil = Join-Path $env:LOCALAPPDATA 'CutLocal\webview'
    if (Test-Path $profil) { Remove-Item -Recurse -Force $profil }
    Remove-Item -Force (Join-Path $env:LOCALAPPDATA 'CutLocal\cutlocal.log') -ErrorAction SilentlyContinue
}

Copy-Item -Force (Join-Path $PSScriptRoot 'desinstaller.ps1') (Join-Path $dest 'desinstaller.ps1')
& (Join-Path $PSScriptRoot 'inscrire.ps1') -Dossier $dest -Version ((Get-Content (Join-Path $PSScriptRoot 'Cargo.toml') | Select-String '^version\s*=\s*"(.+)"' | Select-Object -First 1).Matches.Groups[1].Value)

$taille = [math]::Round((Get-Item $exe).Length / 1MB, 1)
Write-Host "CutLocal installe : $exe ($taille Mo)"
Write-Host "Raccourcis : Bureau et menu Demarrer."

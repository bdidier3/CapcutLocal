# Desinstalle CutLocal (lance depuis « Programmes et fonctionnalites »).
# Retire l'application, ses raccourcis et son inscription. Les projets et le
# cache (%LOCALAPPDATA%\CutLocal) ne sont supprimes que si on le demande.
param([switch]$Silencieux)
$ErrorActionPreference = 'SilentlyContinue'
Add-Type -AssemblyName System.Windows.Forms

$dest = Join-Path $env:LOCALAPPDATA 'Programs\CutLocal'
$donnees = Join-Path $env:LOCALAPPDATA 'CutLocal'

if (-not $Silencieux) {
    $r = [System.Windows.Forms.MessageBox]::Show(
        "Desinstaller CutLocal ?`n`nL'application et ses raccourcis seront retires.",
        'CutLocal', 'OKCancel', 'Question')
    if ($r -ne 'OK') { exit 0 }
}

Get-Process cutlocal, CutLocal | Stop-Process -Force
Start-Sleep -Milliseconds 800

$bureau = [Environment]::GetFolderPath('Desktop')
Remove-Item -Force (Join-Path $bureau 'CutLocal.lnk')
Remove-Item -Force (Join-Path ([Environment]::GetFolderPath('Programs')) 'CutLocal.lnk')
Remove-Item -Recurse -Force 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\CutLocal'
Remove-Item -Recurse -Force $dest

if (-not $Silencieux -and (Test-Path $donnees)) {
    $r = [System.Windows.Forms.MessageBox]::Show(
        "Supprimer aussi vos projets et le cache de CutLocal ?`n`n$donnees`n`nNon : ils sont conserves pour une prochaine installation.",
        'CutLocal', 'YesNo', 'Question', 'Button2')
    if ($r -eq 'Yes') { Remove-Item -Recurse -Force $donnees }
}

if (-not $Silencieux) {
    [System.Windows.Forms.MessageBox]::Show('CutLocal a ete desinstalle.', 'CutLocal', 'OK', 'Information') | Out-Null
}

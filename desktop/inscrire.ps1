# Inscrit CutLocal dans Windows : raccourcis (Bureau, menu Demarrer) et entree
# de « Programmes et fonctionnalites » avec sa desinstallation. Utilise par
# installer.ps1 et par CutLocal-Setup.exe. Sans droits administrateur.
param([Parameter(Mandatory)] [string]$Dossier, [string]$Version = '2.0.0')
$ErrorActionPreference = 'Stop'
$dest = $Dossier
$exe = Join-Path $dest 'CutLocal.exe'

$shell = New-Object -ComObject WScript.Shell
$bureau = [Environment]::GetFolderPath('Desktop')
$menu = Join-Path ([Environment]::GetFolderPath('Programs')) 'CutLocal.lnk'
foreach ($lnk in @((Join-Path $bureau 'CutLocal.lnk'), $menu)) {
    $s = $shell.CreateShortcut($lnk)
    $s.TargetPath = $exe
    $s.WorkingDirectory = $dest
    $s.IconLocation = "$exe,0"
    $s.Description = 'CutLocal - montage, Topaz, AUTO YTB, TikTok, VLC'
    $s.Save()
}

# Inscription dans « Programmes et fonctionnalites » (pour l'utilisateur
# courant, sans droits administrateur), avec sa desinstallation.
$desinst = Join-Path $dest 'desinstaller.ps1'
$ko = [int]((Get-ChildItem $dest -Recurse -File | Measure-Object Length -Sum).Sum / 1KB)
$cle = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\CutLocal'
New-Item -Force $cle | Out-Null
$ps = Join-Path $env:WINDIR 'System32\WindowsPowerShell\v1.0\powershell.exe'
$valeurs = @{
    DisplayName          = 'CutLocal'
    DisplayVersion       = $version
    Publisher            = 'CutLocal'
    Comments             = 'Montage video, Topaz, AUTO YTB, TikTok, VLC iPhone'
    DisplayIcon          = "$exe,0"
    InstallLocation      = $dest
    InstallDate          = (Get-Date -Format 'yyyyMMdd')
    UninstallString      = "`"$ps`" -NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File `"$desinst`""
    QuietUninstallString = "`"$ps`" -NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File `"$desinst`" -Silencieux"
}
foreach ($k in $valeurs.Keys) { New-ItemProperty -Force -Path $cle -Name $k -Value $valeurs[$k] -PropertyType String | Out-Null }
foreach ($k in 'NoModify', 'NoRepair') { New-ItemProperty -Force -Path $cle -Name $k -Value 1 -PropertyType DWord | Out-Null }
New-ItemProperty -Force -Path $cle -Name 'EstimatedSize' -Value $ko -PropertyType DWord | Out-Null
Write-Host "Inscrit dans Programmes et fonctionnalites (CutLocal $version, $([math]::Round($ko/1024)) Mo)."


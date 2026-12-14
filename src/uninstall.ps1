$ErrorActionPreference='Stop'
function Check-LiWoPath([string]$Path) {
    $attrs=[IO.File]::GetAttributes($Path)
    if(($attrs -band [IO.FileAttributes]::ReparsePoint) -ne 0){throw "Ссылка в папке установки. Проверьте $Path"}
    if($attrs -band [IO.FileAttributes]::Directory){
        foreach($child in [IO.Directory]::EnumerateFileSystemEntries($Path)){
            Check-LiWoPath $child
        }
    }
}
function Clear-LiWoEmpty([string]$Folder) {
    if([IO.Directory]::Exists($Folder) -and ![IO.Directory]::GetFileSystemEntries($Folder).Length){
        [IO.Directory]::Delete($Folder,$false)
    }
}
function Invoke-LiWoRemoval {
    $root=[IO.Path]::GetFullPath($env:LIWO_REMOVE_ROOT).TrimEnd('\')
    if($root -notmatch '^[A-Za-z]:\\[^\\]+' -or ($root -in @($env:USERPROFILE,$env:LOCALAPPDATA,$env:WINDIR,$env:ProgramFiles,$env:APPDATA,[Environment]::GetFolderPath('Desktop'),[Environment]::GetFolderPath('MyDocuments')))){throw 'Недопустимая папка'}
    $control=Join-Path $env:LOCALAPPDATA 'LiWoUpdater'
    $pref=Join-Path $control 'install-location.json'
    $exe=Join-Path $root 'LiWoUpdater.exe'
    $game=Join-Path $root 'game'
    $lock=Join-Path $root 'launcher.lock'
    $upLock=Join-Path $root 'standalone-updater\updater.lock'
    $locationLock=Join-Path $control 'location.lock'
    foreach($dir in @($root,$control,$game,(Join-Path $root 'standalone-updater'))){
        $node=[IO.DirectoryInfo]::new($dir)
        while($node){
            if(!$node.Exists -or ($node.Attributes -band [IO.FileAttributes]::ReparsePoint)){throw "Проверьте папку $dir"}
            $node=$node.Parent
        }
    }
    foreach($file in @($exe,$lock,$upLock,$locationLock,$pref)){
        if(![IO.File]::Exists($file)){throw "Не найден файл $file"}
        Check-LiWoPath $file
    }
    $guards=@()
    try {
        foreach($file in @($locationLock,$upLock,$lock)) {
            $guards+=[IO.File]::Open($file,'Open','ReadWrite','None')
        }
        $record=Get-Content -LiteralPath $pref -Raw -Encoding UTF8|ConvertFrom-Json
        if([IO.Path]::GetFullPath($record.directory).TrimEnd('\') -ne $root){throw 'Папка LiWo изменилась'}
        $sha=[Security.Cryptography.SHA256]::Create()
        $stream=[IO.File]::OpenRead($exe)
        try {$digest=[BitConverter]::ToString($sha.ComputeHash($stream)).Replace('-','')} finally {$stream.Dispose();$sha.Dispose()}
        if($digest -ne $env:LIWO_REMOVE_HASH){throw 'Обновлятор был изменён'}
        $marker=Join-Path $root 'installed.json'
        if(![IO.File]::Exists($marker)){$marker=Join-Path $game '.liwo-installation.json'}
        Check-LiWoPath $marker
        $meta=Get-Content -LiteralPath $marker -Raw -Encoding UTF8|ConvertFrom-Json
        if(!$meta.files -or $meta.release.sha256 -notmatch '^[a-f0-9]{64}$' -or $meta.release.package -ne 'states-client.zip'){throw 'Не удалось подтвердить установку LiWo'}
        $keys=@('base','credentials','downloads','favicons','rust-updates','rust-rebuilt-updates','startup-recovery','settings-backups','pack-transaction','liwo-components','installed.json','settings.json','liwo-sessions.jsonl','liwo-sessions.csv','liwo-launch-history.json','liwo-launch-report.json','minecraft-launch.log','neoforge-install.log','release-history-rust.json','rust-startup-history.json','startup-report.json','startup-report.txt','liwo-pack-check.log','liwo-update-error.log','liwo-servers-error.log','pack-check.log','pack-update-error.log','shortcut-error.log')
        $gameKeys=@('.mixin.out','config','create_radar_debug','data','defaultconfigs','downloads','dynamic-resource-pack-cache','fancymenu_data','farsightpreview','journeymap','kubejs','local','logs','moddata','mods','moonlight-global-datapacks','particular_cache','quickPlay','resourcepacks','shaderpacks','.liwo-installation.json','.liwo-waterfall-defaults-v1','command_history.txt','options.txt','ponders_watched.json','servers.dat','servers.dat_old','servers.dat.before-liwo','servers.dat.before-liwo-domain','TrashSlotSaveState.json','crash-reports','server-resource-packs','usercache.json','usernamecache.json','optionsof.txt','optionsshaders.txt')
        if($env:LIWO_REMOVE_PERSONAL -eq 'yes'){$gameKeys+=@('saves','screenshots')}
        $targets=@()
        foreach($name in $keys){$targets+=(Join-Path $root $name)}
        foreach($name in $gameKeys){$targets+=(Join-Path $game $name)}
        $standalone=Join-Path $root 'standalone-updater'
        foreach($item in Get-ChildItem -LiteralPath $standalone -Force){if($item.Name -ne 'updater.lock'){$targets+=$item.FullName}}
        $shell=New-Object -ComObject WScript.Shell
        foreach($folder in @('Desktop','Programs')){
            $lnk=Join-Path ([Environment]::GetFolderPath($folder)) 'LiWo Launcher.lnk'
            if([IO.File]::Exists($lnk)){
                Check-LiWoPath $lnk
                if($shell.CreateShortcut($lnk).TargetPath -eq $exe){$targets+=$lnk}
            }
        }
        $targets+=@($exe,$pref)
        foreach($item in $targets){if(Test-Path -LiteralPath $item){Check-LiWoPath $item}}
        foreach($item in $targets){if(Test-Path -LiteralPath $item){Remove-Item -LiteralPath $item -Recurse -Force -ErrorAction Stop}}
    } finally {foreach($guard in $guards){$guard.Dispose()}}
    foreach($file in @($lock,$upLock,$locationLock)){[IO.File]::Delete($file)}
    foreach($dir in @($standalone,$game,$root,$control)){Clear-LiWoEmpty $dir}
}
try {
    $parent=Get-Process -Id ([int]$env:LIWO_REMOVE_PID) -ErrorAction SilentlyContinue
    if($parent -and !$parent.WaitForExit(30000)){throw 'Закройте лаунчер и повторите удаление'}
    Invoke-LiWoRemoval
    $msg='Сборка и лаунчер удалены.'
    if([IO.Directory]::Exists($env:LIWO_REMOVE_ROOT)){$msg+=" Личные или дополнительные файлы остались в "+$env:LIWO_REMOVE_ROOT}
} catch {
    $msg='Удаление не завершено. '+$_.Exception.Message
    if($env:LIWO_REMOVE_TEST -eq '1'){throw}
}
if($env:LIWO_REMOVE_TEST -ne '1'){
    Add-Type -AssemblyName System.Windows.Forms
    [void][System.Windows.Forms.MessageBox]::Show($msg,'LiWo')
}
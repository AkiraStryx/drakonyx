# Builds EmberSetup.msi from a finished ember.exe, using only what is built into Windows.
#   powershell -ExecutionPolicy Bypass -File tools\make-installer.ps1 target\release\ember.exe
param([Parameter(Mandatory)][string]$Exe, [string]$Out = 'EmberSetup.msi')
$ErrorActionPreference = 'Stop'
$Exe = (Resolve-Path $Exe).Path
$Out = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Out)
$icon = (Resolve-Path "$PSScriptRoot\..\assets\ember.ico").Path
$info = (Get-Item $Exe).VersionInfo
$version = '{0}.{1}.{2}' -f $info.FileMajorPart, $info.FileMinorPart, $info.FileBuildPart
$about = 'A small web browser with built-in ad and tracker blocking'
$work = Join-Path ([IO.Path]::GetTempPath()) "ember-msi-$PID"
$null = New-Item -ItemType Directory $work

try {
    @(".Set CabinetNameTemplate=ember.cab", ".Set DiskDirectoryTemplate=`"$work`"", ".Set CompressionType=LZX", ".Set CompressionMemory=21",
      ".Set MaxDiskSize=0", ".Set RptFileName=nul", ".Set InfFileName=nul", "`"$Exe`" EmberExe") | Set-Content "$work\ember.ddf" -Encoding ASCII
    & makecab.exe /V0 /F "$work\ember.ddf" | Out-Null
    if ($LASTEXITCODE) { throw 'makecab failed' }

    $com = New-Object -ComObject WindowsInstaller.Installer
    function Call($o, $name, $a) { $o.GetType().InvokeMember($name, 'InvokeMethod', $null, $o, $a) }
    function Assign($o, $name, $a) { $null = $o.GetType().InvokeMember($name, 'SetProperty', $null, $o, $a) }
    $msi = "$work\out.msi"
    $db = Call $com OpenDatabase @($msi, 3)
    function Sql($text, $record) { $v = Call $db OpenView @($text); $null = Call $v Execute @($record); $null = Call $v Close }
    # Creates a table and fills it. A value of [IO.FileInfo] is stored as a stream.
    function Table($name, $columns, $keys, $rows) {
        Sql "CREATE TABLE ``$name`` ($columns PRIMARY KEY $keys)"
        foreach ($row in $rows) { Row $name ([regex]::Matches($columns, '`(\w+)`') | ForEach-Object { $_.Groups[1].Value }) $row }
    }
    function Row($name, $names, $row) {
        $record = Call $com CreateRecord @($row.Count)
        for ($i = 0; $i -lt $row.Count; $i++) {
            if ($row[$i] -is [IO.FileInfo]) { $null = Call $record SetStream @(($i + 1), $row[$i].FullName) }
            elseif ($row[$i] -is [int]) { Assign $record IntegerData @(($i + 1), $row[$i]) }
            elseif ($null -ne $row[$i]) { Assign $record StringData @(($i + 1), [string]$row[$i]) }
        }
        $list = '`' + ($names -join '`, `') + '`'
        $marks = (@('?') * $row.Count) -join ', '
        Sql "INSERT INTO ``$name`` ($list) VALUES ($marks)" $record
    }
    function NewGuid { [guid]::NewGuid().ToString('B').ToUpper() }

    Table Property '`Property` CHAR(72) NOT NULL, `Value` LONGCHAR NOT NULL LOCALIZABLE' '`Property`' @(
        @('ProductName', 'Ember'), @('ProductVersion', $version), @('Manufacturer', 'Ember'), @('ProductLanguage', '1033'),
        @('ProductCode', (NewGuid)), @('UpgradeCode', '{6B0F6E43-52C1-4C0B-9C52-7F0B3A1E8D24}'),
        @('MSIINSTALLPERUSER', '1'), @('SecureCustomProperties', 'OLDFOUND;NEWERFOUND'),
        @('ARPPRODUCTICON', 'ember.ico'), @('ARPCOMMENTS', $about), @('ARPNOMODIFY', '1'), @('ARPNOREPAIR', '1'))
    Table Directory '`Directory` CHAR(72) NOT NULL, `Directory_Parent` CHAR(72), `DefaultDir` CHAR(255) NOT NULL LOCALIZABLE' '`Directory`' @(
        @('TARGETDIR', $null, 'SourceDir'), @('LocalAppDataFolder', 'TARGETDIR', '.'), @('PROGRAMS', 'LocalAppDataFolder', 'Programs'),
        @('INSTALLDIR', 'PROGRAMS', 'Ember'), @('ProgramMenuFolder', 'TARGETDIR', '.'))
    Table Component '`Component` CHAR(72) NOT NULL, `ComponentId` CHAR(38), `Directory_` CHAR(72) NOT NULL, `Attributes` SHORT NOT NULL, `Condition` CHAR(255), `KeyPath` CHAR(72)' '`Component`' @(
        @('Program', '{0D0B5A0E-6E0B-4B43-9C5B-2C2B0C6D3A11}', 'INSTALLDIR', 256, $null, 'EmberExe'),
        @('Browser', '{0D0B5A0E-6E0B-4B43-9C5B-2C2B0C6D3A12}', 'INSTALLDIR', 260, $null, 'Reg1'))
    Table Feature '`Feature` CHAR(38) NOT NULL, `Feature_Parent` CHAR(38), `Title` CHAR(64) LOCALIZABLE, `Description` CHAR(255) LOCALIZABLE, `Display` SHORT, `Level` SHORT NOT NULL, `Directory_` CHAR(72), `Attributes` SHORT NOT NULL' '`Feature`' @(
        , @('Ember', $null, 'Ember', $about, 1, 1, 'INSTALLDIR', 8))
    Table FeatureComponents '`Feature_` CHAR(38) NOT NULL, `Component_` CHAR(72) NOT NULL' '`Feature_`, `Component_`' @(@('Ember', 'Program'), @('Ember', 'Browser'))
    Table File '`File` CHAR(72) NOT NULL, `Component_` CHAR(72) NOT NULL, `FileName` CHAR(255) NOT NULL LOCALIZABLE, `FileSize` LONG NOT NULL, `Version` CHAR(72), `Language` CHAR(20), `Attributes` SHORT, `Sequence` SHORT NOT NULL' '`File`' @(
        , @('EmberExe', 'Program', 'ember.exe', [int](Get-Item $Exe).Length, "$version.0", '0', 512, 1))
    Table Media '`DiskId` SHORT NOT NULL, `LastSequence` SHORT NOT NULL, `DiskPrompt` CHAR(64) LOCALIZABLE, `Cabinet` CHAR(255), `VolumeLabel` CHAR(32), `Source` CHAR(72)' '`DiskId`' @(
        , @(1, 1, $null, '#ember.cab', $null, $null))
    Row _Streams @('Name', 'Data') @('ember.cab', (Get-Item "$work\ember.cab"))
    Table Icon '`Name` CHAR(72) NOT NULL, `Data` OBJECT NOT NULL' '`Name`' @(, @('ember.ico', (Get-Item $icon)))
    Table Shortcut '`Shortcut` CHAR(72) NOT NULL, `Directory_` CHAR(72) NOT NULL, `Name` CHAR(128) NOT NULL LOCALIZABLE, `Component_` CHAR(72) NOT NULL, `Target` CHAR(72) NOT NULL, `Arguments` CHAR(255), `Description` CHAR(255) LOCALIZABLE, `Hotkey` SHORT, `Icon_` CHAR(72), `IconIndex` SHORT, `ShowCmd` SHORT, `WkDir` CHAR(72)' '`Shortcut`' @(
        , @('StartMenu', 'ProgramMenuFolder', 'Ember', 'Browser', '[INSTALLDIR]ember.exe', $null, $about, $null, $null, $null, $null, 'INSTALLDIR'))

    # What Windows needs to offer Ember as a browser and for opening saved web pages.
    $path = '[INSTALLDIR]ember.exe'; $client = 'Software\Clients\StartMenuInternet\Ember'; $caps = "$client\Capabilities"; $class = 'Software\Classes\EmberHTML'
    $values = @(
        @($client, $null, 'Ember'), @("$client\DefaultIcon", $null, "$path,0"), @("$client\shell\open\command", $null, "`"$path`""),
        @($caps, 'ApplicationName', 'Ember'), @($caps, 'ApplicationIcon', "$path,0"), @($caps, 'ApplicationDescription', $about),
        @("$caps\StartMenu", 'StartMenuInternet', 'Ember'), @("$caps\URLAssociations", 'http', 'EmberHTML'), @("$caps\URLAssociations", 'https', 'EmberHTML'),
        @('Software\RegisteredApplications', 'Ember', $caps),
        @($class, $null, 'Web page'), @("$class\DefaultIcon", $null, "$path,0"), @("$class\shell\open\command", $null, "`"$path`" `"%1`""),
        @("$class\Application", 'ApplicationName', 'Ember'), @("$class\Application", 'ApplicationIcon', "$path,0"),
        @('Software\Microsoft\Windows\CurrentVersion\App Paths\ember.exe', $null, $path))
    foreach ($ext in '.htm', '.html', '.xhtml') { $values += , @("$caps\FileAssociations", $ext, 'EmberHTML'); $values += , @("Software\Classes\$ext\OpenWithProgids", 'EmberHTML', '') }
    $n = 0
    Table Registry '`Registry` CHAR(72) NOT NULL, `Root` SHORT NOT NULL, `Key` CHAR(255) NOT NULL LOCALIZABLE, `Name` CHAR(255) LOCALIZABLE, `Value` LONGCHAR LOCALIZABLE, `Component_` CHAR(72) NOT NULL' '`Registry`' @(
        $values | ForEach-Object { $n++; , @("Reg$n", 1, $_[0], $_[1], $_[2], 'Browser') })

    # Ember is asked to close before its file is replaced or removed. 98 = run and carry on if it fails; 226 = also don't wait.
    Table CustomAction '`Action` CHAR(72) NOT NULL, `Type` SHORT NOT NULL, `Source` CHAR(72), `Target` CHAR(255)' '`Action`' @(
        @('CloseEmber', 98, 'INSTALLDIR', "`"$path`" --close"), @('RemovingEmber', 98, 'INSTALLDIR', "`"$path`" --removing"),
        @('Welcome', 226, 'INSTALLDIR', "`"$path`" --welcome"), @('OpenEmber', 226, 'INSTALLDIR', "`"$path`""),
        @('RefuseOlder', 19, $null, 'A newer version of Ember is already installed.'))
    Table Upgrade '`UpgradeCode` CHAR(38) NOT NULL, `VersionMin` CHAR(20), `VersionMax` CHAR(20), `Language` CHAR(255), `Attributes` LONG NOT NULL, `Remove` CHAR(255), `ActionProperty` CHAR(72) NOT NULL' '`UpgradeCode`, `VersionMin`, `VersionMax`, `Language`, `Attributes`' @(
        @('{6B0F6E43-52C1-4C0B-9C52-7F0B3A1E8D24}', '0.0.0', $version, $null, 769, $null, 'OLDFOUND'),
        @('{6B0F6E43-52C1-4C0B-9C52-7F0B3A1E8D24}', $version, $null, $null, 2, $null, 'NEWERFOUND'))
    $sequence = '`Action` CHAR(72) NOT NULL, `Condition` CHAR(255), `Sequence` SHORT'
    $removing = 'REMOVE="ALL" AND NOT UPGRADINGPRODUCTCODE'
    Table InstallUISequence $sequence '`Action`' @(
        @('FindRelatedProducts', $null, 25), @('CostInitialize', $null, 800), @('FileCost', $null, 900), @('CostFinalize', $null, 1000), @('ExecuteAction', $null, 1300))
    Table InstallExecuteSequence $sequence '`Action`' @(
        @('FindRelatedProducts', $null, 25), @('RefuseOlder', 'NEWERFOUND', 50), @('ValidateProductID', $null, 700),
        @('CostInitialize', $null, 800), @('FileCost', $null, 900), @('CostFinalize', $null, 1000), @('MigrateFeatureStates', $null, 1200),
        @('CloseEmber', "OLDFOUND OR ($removing AND UILevel < 3)", 1300), @('RemovingEmber', "$removing AND UILevel > 2", 1310), @('InstallValidate', $null, 1400),
        @('InstallInitialize', $null, 1500), @('RemoveExistingProducts', $null, 1501), @('ProcessComponents', $null, 1600), @('UnpublishFeatures', $null, 1800),
        @('RemoveRegistryValues', $null, 2600), @('RemoveShortcuts', $null, 3200), @('RemoveFiles', $null, 3500), @('RemoveFolders', $null, 3600),
        @('CreateFolders', $null, 3700), @('InstallFiles', $null, 4000), @('CreateShortcuts', $null, 4500), @('WriteRegistryValues', $null, 5000),
        @('RegisterUser', $null, 6000), @('RegisterProduct', $null, 6100), @('PublishFeatures', $null, 6300), @('PublishProduct', $null, 6400), @('InstallFinalize', $null, 6600),
        @('Welcome', 'NOT Installed AND NOT OLDFOUND AND UILevel > 2', 6700), @('OpenEmber', 'OLDFOUND AND UILevel > 2', 6710))

    $summary = $db.GetType().InvokeMember('SummaryInformation', 'GetProperty', $null, $db, @(20))
    # 7: 64-bit, English. 9: package id. 14: needs Windows Installer 5. 15: compressed, and no administrator rights.
    $properties = @{ 1 = 1252; 2 = 'Installation Database'; 3 = "Ember $version"; 4 = 'Ember'; 6 = $about; 7 = 'x64;1033'; 9 = (NewGuid); 14 = 500; 15 = 10; 18 = 'make-installer.ps1' }
    foreach ($key in $properties.Keys) { Assign $summary Property @($key, $properties[$key]) }
    $null = Call $summary Persist
    $null = Call $db Commit
    $summary, $db, $com | ForEach-Object { $null = [Runtime.InteropServices.Marshal]::FinalReleaseComObject($_) }
    [GC]::Collect(); [GC]::WaitForPendingFinalizers()
    Copy-Item $msi $Out -Force
    "$Out  ($([math]::Round((Get-Item $Out).Length / 1MB, 1)) MB, version $version)"
} finally {
    Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
}

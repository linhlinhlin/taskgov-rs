<#
.SYNOPSIS
    Builds and verifies a standard Windows Installer x64 MSI package (`TaskGov-v<ver>-x64.msi`)
    using 100% native Windows components (`makecab.exe` + `WindowsInstaller.Installer` COM + `msiexec /a`).
.DESCRIPTION
    Zero external toolchains (no WiX/.NET SDK download required). Compresses `wtm.exe`,
    `taskgov-service.exe`, `taskgov.toml`, and `README.md` into an embedded LZX:21 cabinet
    (`#taskgov.cab`), populates a standards-compliant x64 per-user Windows Installer database
    (HKCU Registry KeyPaths per ICE38/ICE43, User PATH `Environment` entry, Start Menu & Desktop
    shortcuts with embedded `branding/taskgov.ico`, HKCU Run auto-start, Major Upgrade table,
    and clean uninstall), then runs `msiexec /a` administrative extraction to verify bit-exact
    SHA-256 parity of the unpacked `wtm.exe` without mutating the host OS.
#>
param(
    [Parameter(Mandatory = $true)]
    [string]$WtmExe,
    [Parameter(Mandatory = $true)]
    [string]$SetupExe,
    [Parameter(Mandatory = $true)]
    [string]$ConfigPath,
    [Parameter(Mandatory = $true)]
    [string]$ReadmePath,
    [Parameter(Mandatory = $true)]
    [string]$IconPath,
    [Parameter(Mandatory = $true)]
    [string]$OutMsi,
    [string]$Version = "1.0.0"
)

$ErrorActionPreference = "Stop"

foreach ($p in @($WtmExe, $SetupExe, $ConfigPath, $ReadmePath, $IconPath)) {
    if (-not (Test-Path -LiteralPath $p)) {
        throw "Required MSI input file not found: $p"
    }
}

$WtmExe = (Resolve-Path -LiteralPath $WtmExe).Path
$SetupExe = (Resolve-Path -LiteralPath $SetupExe).Path
$ConfigPath = (Resolve-Path -LiteralPath $ConfigPath).Path
$ReadmePath = (Resolve-Path -LiteralPath $ReadmePath).Path
$IconPath = (Resolve-Path -LiteralPath $IconPath).Path

$outDir = Split-Path -Parent $OutMsi
if (-not [string]::IsNullOrWhiteSpace($outDir)) {
    New-Item -ItemType Directory -Force -Path $outDir | Out-Null
}
$OutMsi = Join-Path (Resolve-Path -LiteralPath $outDir).Path (Split-Path -Leaf $OutMsi)

$workDir = Join-Path ([System.IO.Path]::GetTempPath()) ("taskgov_msi_build_" + [guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force -Path $workDir | Out-Null

function Invoke-MsiSql {
    param(
        $Db,
        [string]$Sql
    )
    try {
        $view = $Db.OpenView($Sql)
        try {
            $view.Execute()
        } finally {
            $view.Close()
            [void][System.Runtime.InteropServices.Marshal]::ReleaseComObject($view)
        }
    } catch {
        throw "MSI SQL failed:`n  SQL: $Sql`n  ERR: $($_.Exception.Message)"
    }
}

function Invoke-MsiInsertStream {
    param(
        $Installer,
        $Db,
        [string]$Table,
        [string]$NameCol,
        [string]$DataCol,
        [string]$KeyName,
        [string]$FilePath
    )
    $sql = "INSERT INTO ``$Table`` (``$NameCol``, ``$DataCol``) VALUES ('$KeyName', ?)"
    $view = $Db.OpenView($sql)
    $rec = $Installer.CreateRecord(1)
    try {
        $rec.SetStream(1, $FilePath)
        $view.Execute($rec)
    } finally {
        $view.Close()
        [void][System.Runtime.InteropServices.Marshal]::ReleaseComObject($rec)
        [void][System.Runtime.InteropServices.Marshal]::ReleaseComObject($view)
    }
}

try {
    # 1. Build embedded LZX:21 CAB using native Windows makecab.exe
    $ddfPath = Join-Path $workDir "taskgov.ddf"
    $cabPath = Join-Path $workDir "taskgov.cab"
    $ddf = @"
.OPTION EXPLICIT
.Set CabinetNameTemplate=taskgov.cab
.Set DiskDirectoryTemplate=$workDir
.Set InfFileName=NUL
.Set RptFileName=NUL
.Set Cabinet=on
.Set Compress=on
.Set CompressionType=LZX
.Set CompressionMemory=21
.Set MaxDiskSize=0
"$WtmExe" FilWtmExe
"$SetupExe" FilServiceExe
"$ConfigPath" FilConfig
"$ReadmePath" FilReadme
"@
    [System.IO.File]::WriteAllText($ddfPath, $ddf, (New-Object System.Text.ASCIIEncoding))

    $mc = Start-Process -FilePath "makecab.exe" -WorkingDirectory $workDir -ArgumentList "/V0", "/F", "`"$ddfPath`"" -Wait -PassThru -NoNewWindow -RedirectStandardOutput (Join-Path $workDir "makecab.log")
    if ($mc.ExitCode -ne 0 -or -not (Test-Path -LiteralPath $cabPath)) {
        throw "makecab.exe failed with exit code $($mc.ExitCode)"
    }

    $wtmLen = (Get-Item -LiteralPath $WtmExe).Length
    $svcLen = (Get-Item -LiteralPath $SetupExe).Length
    $cfgLen = (Get-Item -LiteralPath $ConfigPath).Length
    $rdmLen = (Get-Item -LiteralPath $ReadmePath).Length

    # 2. Create fresh Windows Installer MSI database via native COM API
    if (Test-Path -LiteralPath $OutMsi) { Remove-Item -Force -LiteralPath $OutMsi }

    $productCode = [guid]::NewGuid().ToString("B").ToUpperInvariant()
    $packageCode = [guid]::NewGuid().ToString("B").ToUpperInvariant()
    $upgradeCode = "{8F3E1C42-7B9A-4D25-9E11-4C7A2E881B09}"

    $installer = New-Object -ComObject WindowsInstaller.Installer
    $db = $installer.OpenDatabase($OutMsi, 3) # msiOpenDatabaseModeCreate

    try {
        # Schema tables (exact MSI SQL column types & constraints)
        Invoke-MsiSql $db "CREATE TABLE ``Property`` (``Property`` CHAR(72) NOT NULL, ``Value`` LONGCHAR NOT NULL LOCALIZABLE PRIMARY KEY ``Property``)"
        Invoke-MsiSql $db "CREATE TABLE ``Directory`` (``Directory`` CHAR(72) NOT NULL, ``Directory_Parent`` CHAR(72), ``DefaultDir`` CHAR(255) NOT NULL LOCALIZABLE PRIMARY KEY ``Directory``)"
        Invoke-MsiSql $db "CREATE TABLE ``Feature`` (``Feature`` CHAR(38) NOT NULL, ``Feature_Parent`` CHAR(38), ``Title`` CHAR(64) LOCALIZABLE, ``Description`` CHAR(255) LOCALIZABLE, ``Display`` SHORT, ``Level`` SHORT NOT NULL, ``Directory_`` CHAR(72), ``Attributes`` SHORT NOT NULL PRIMARY KEY ``Feature``)"
        Invoke-MsiSql $db "CREATE TABLE ``Component`` (``Component`` CHAR(72) NOT NULL, ``ComponentId`` CHAR(38), ``Directory_`` CHAR(72) NOT NULL, ``Attributes`` SHORT NOT NULL, ``Condition`` CHAR(255), ``KeyPath`` CHAR(72) PRIMARY KEY ``Component``)"
        Invoke-MsiSql $db "CREATE TABLE ``FeatureComponents`` (``Feature_`` CHAR(38) NOT NULL, ``Component_`` CHAR(72) NOT NULL PRIMARY KEY ``Feature_``, ``Component_``)"
        Invoke-MsiSql $db "CREATE TABLE ``File`` (``File`` CHAR(72) NOT NULL, ``Component_`` CHAR(72) NOT NULL, ``FileName`` CHAR(255) NOT NULL LOCALIZABLE, ``FileSize`` LONG NOT NULL, ``Version`` CHAR(72), ``Language`` CHAR(20), ``Attributes`` SHORT, ``Sequence`` SHORT NOT NULL PRIMARY KEY ``File``)"
        Invoke-MsiSql $db "CREATE TABLE ``Media`` (``DiskId`` SHORT NOT NULL, ``LastSequence`` SHORT NOT NULL, ``DiskPrompt`` CHAR(64) LOCALIZABLE, ``Cabinet`` CHAR(255), ``VolumeLabel`` CHAR(32), ``Source`` CHAR(72) PRIMARY KEY ``DiskId``)"
        Invoke-MsiSql $db "CREATE TABLE ``Registry`` (``Registry`` CHAR(72) NOT NULL, ``Root`` SHORT NOT NULL, ``Key`` CHAR(255) NOT NULL LOCALIZABLE, ``Name`` CHAR(255) LOCALIZABLE, ``Value`` LONGCHAR LOCALIZABLE, ``Component_`` CHAR(72) NOT NULL PRIMARY KEY ``Registry``)"
        Invoke-MsiSql $db "CREATE TABLE ``Environment`` (``Environment`` CHAR(72) NOT NULL, ``Name`` CHAR(255) NOT NULL LOCALIZABLE, ``Value`` CHAR(255) LOCALIZABLE, ``Component_`` CHAR(72) NOT NULL PRIMARY KEY ``Environment``)"
        Invoke-MsiSql $db "CREATE TABLE ``Icon`` (``Name`` CHAR(72) NOT NULL, ``Data`` OBJECT NOT NULL PRIMARY KEY ``Name``)"
        Invoke-MsiSql $db "CREATE TABLE ``Shortcut`` (``Shortcut`` CHAR(72) NOT NULL, ``Directory_`` CHAR(72) NOT NULL, ``Name`` CHAR(128) NOT NULL LOCALIZABLE, ``Component_`` CHAR(72) NOT NULL, ``Target`` CHAR(72) NOT NULL, ``Arguments`` CHAR(255), ``Description`` CHAR(255) LOCALIZABLE, ``Hotkey`` SHORT, ``Icon_`` CHAR(72), ``IconIndex`` SHORT, ``ShowCmd`` SHORT, ``WkDir`` CHAR(72) PRIMARY KEY ``Shortcut``)"
        Invoke-MsiSql $db "CREATE TABLE ``RemoveFile`` (``FileKey`` CHAR(72) NOT NULL, ``Component_`` CHAR(72) NOT NULL, ``FileName`` CHAR(255) LOCALIZABLE, ``DirProperty`` CHAR(72) NOT NULL, ``InstallMode`` SHORT NOT NULL PRIMARY KEY ``FileKey``)"
        Invoke-MsiSql $db "CREATE TABLE ``Upgrade`` (``UpgradeCode`` CHAR(38) NOT NULL, ``VersionMin`` CHAR(20), ``VersionMax`` CHAR(20), ``Language`` CHAR(255), ``Attributes`` LONG NOT NULL, ``Remove`` CHAR(255), ``ActionProperty`` CHAR(72) NOT NULL PRIMARY KEY ``UpgradeCode``, ``VersionMin``, ``VersionMax``, ``Language``, ``Attributes``)"
        Invoke-MsiSql $db "CREATE TABLE ``InstallExecuteSequence`` (``Action`` CHAR(72) NOT NULL, ``Condition`` CHAR(255), ``Sequence`` SHORT PRIMARY KEY ``Action``)"
        Invoke-MsiSql $db "CREATE TABLE ``InstallUISequence`` (``Action`` CHAR(72) NOT NULL, ``Condition`` CHAR(255), ``Sequence`` SHORT PRIMARY KEY ``Action``)"
        Invoke-MsiSql $db "CREATE TABLE ``AdminExecuteSequence`` (``Action`` CHAR(72) NOT NULL, ``Condition`` CHAR(255), ``Sequence`` SHORT PRIMARY KEY ``Action``)"
        Invoke-MsiSql $db "CREATE TABLE ``AdminUISequence`` (``Action`` CHAR(72) NOT NULL, ``Condition`` CHAR(255), ``Sequence`` SHORT PRIMARY KEY ``Action``)"
        Invoke-MsiSql $db "CREATE TABLE ``AdvtExecuteSequence`` (``Action`` CHAR(72) NOT NULL, ``Condition`` CHAR(255), ``Sequence`` SHORT PRIMARY KEY ``Action``)"

        # Properties (per-user install default, zero UAC required)
        $props = @(
            @("ProductCode", $productCode),
            @("UpgradeCode", $upgradeCode),
            @("ProductName", "TaskGov"),
            @("ProductVersion", $Version),
            @("Manufacturer", "The Wiii Lab"),
            @("ProductLanguage", "1033"),
            @("ARPPRODUCTICON", "TaskGovIcon.ico"),
            @("ARPNOMODIFY", "1"),
            @("ARPNOREPAIR", "1"),
            @("ARPCOMMENTS", "Deterministic Windows Task Manager & Resource Governor"),
            @("MSIINSTALLPERUSER", "1"),
            @("SecureCustomProperties", "OLD_TASKGOV_FOUND")
        )
        foreach ($row in $props) {
            $k = $row[0].Replace("'", "''")
            $v = $row[1].Replace("'", "''")
            Invoke-MsiSql $db "INSERT INTO ``Property`` (``Property``, ``Value``) VALUES ('$k', '$v')"
        }

        # Directory tree: %LOCALAPPDATA%\TaskGov\{bin,logs} + Start Menu + Desktop
        Invoke-MsiSql $db "INSERT INTO ``Directory`` (``Directory``, ``Directory_Parent``, ``DefaultDir``) VALUES ('TARGETDIR', '', 'SourceDir')"
        Invoke-MsiSql $db "INSERT INTO ``Directory`` (``Directory``, ``Directory_Parent``, ``DefaultDir``) VALUES ('LocalAppDataFolder', 'TARGETDIR', '.')"
        Invoke-MsiSql $db "INSERT INTO ``Directory`` (``Directory``, ``Directory_Parent``, ``DefaultDir``) VALUES ('INSTALLDIR', 'LocalAppDataFolder', 'TaskGov')"
        Invoke-MsiSql $db "INSERT INTO ``Directory`` (``Directory``, ``Directory_Parent``, ``DefaultDir``) VALUES ('BINDIR', 'INSTALLDIR', 'bin')"
        Invoke-MsiSql $db "INSERT INTO ``Directory`` (``Directory``, ``Directory_Parent``, ``DefaultDir``) VALUES ('LOGDIR', 'INSTALLDIR', 'logs')"
        Invoke-MsiSql $db "INSERT INTO ``Directory`` (``Directory``, ``Directory_Parent``, ``DefaultDir``) VALUES ('ProgramMenuFolder', 'TARGETDIR', '.')"
        Invoke-MsiSql $db "INSERT INTO ``Directory`` (``Directory``, ``Directory_Parent``, ``DefaultDir``) VALUES ('TaskGovMenuDir', 'ProgramMenuFolder', 'TaskGov')"
        Invoke-MsiSql $db "INSERT INTO ``Directory`` (``Directory``, ``Directory_Parent``, ``DefaultDir``) VALUES ('DesktopFolder', 'TARGETDIR', '.')"

        # Feature
        Invoke-MsiSql $db "INSERT INTO ``Feature`` (``Feature``, ``Feature_Parent``, ``Title``, ``Description``, ``Display``, ``Level``, ``Directory_``, ``Attributes``) VALUES ('FeatComplete', '', 'TaskGov Core', 'Deterministic Windows Task Manager, Resource Governor & Background Service', 1, 1, 'INSTALLDIR', 0)"

        # Components (Attributes = 260 = 256 [64-bit] | 4 [HKCU RegistryKeyPath] per ICE38/ICE43)
        $components = @(
            @("CmpWtmExe",          "{2A5D7A41-64B4-4F0D-92D2-9A6A1E9F4101}", "BINDIR",         260, "RegCmpWtm"),
            @("CmpServiceExe",      "{2A5D7A41-64B4-4F0D-92D2-9A6A1E9F4102}", "BINDIR",         260, "RegCmpSvc"),
            @("CmpConfigDocs",      "{2A5D7A41-64B4-4F0D-92D2-9A6A1E9F4103}", "INSTALLDIR",     260, "RegCmpCfg"),
            @("CmpPathEnv",         "{2A5D7A41-64B4-4F0D-92D2-9A6A1E9F4104}", "BINDIR",         260, "RegCmpPath"),
            @("CmpStartShortcut",   "{2A5D7A41-64B4-4F0D-92D2-9A6A1E9F4105}", "TaskGovMenuDir", 260, "RegCmpStart"),
            @("CmpDesktopShortcut", "{2A5D7A41-64B4-4F0D-92D2-9A6A1E9F4106}", "DesktopFolder",  260, "RegCmpDesk")
        )
        foreach ($c in $components) {
            Invoke-MsiSql $db "INSERT INTO ``Component`` (``Component``, ``ComponentId``, ``Directory_``, ``Attributes``, ``Condition``, ``KeyPath``) VALUES ('$($c[0])', '$($c[1])', '$($c[2])', $($c[3]), '', '$($c[4])')"
            Invoke-MsiSql $db "INSERT INTO ``FeatureComponents`` (``Feature_``, ``Component_``) VALUES ('FeatComplete', '$($c[0])')"
        }

        # Files (Attributes = 16384 = msidbFileAttributesCompressed; Sequence matches taskgov.ddf)
        Invoke-MsiSql $db "INSERT INTO ``File`` (``File``, ``Component_``, ``FileName``, ``FileSize``, ``Version``, ``Language``, ``Attributes``, ``Sequence``) VALUES ('FilWtmExe', 'CmpWtmExe', 'wtm.exe', $wtmLen, '$Version.0', '1033', 16384, 1)"
        Invoke-MsiSql $db "INSERT INTO ``File`` (``File``, ``Component_``, ``FileName``, ``FileSize``, ``Version``, ``Language``, ``Attributes``, ``Sequence``) VALUES ('FilServiceExe', 'CmpServiceExe', 'TASKGO~1.EXE|taskgov-service.exe', $svcLen, '$Version.0', '1033', 16384, 2)"
        Invoke-MsiSql $db "INSERT INTO ``File`` (``File``, ``Component_``, ``FileName``, ``FileSize``, ``Version``, ``Language``, ``Attributes``, ``Sequence``) VALUES ('FilConfig', 'CmpConfigDocs', 'TASKGO~1.TOM|taskgov.toml', $cfgLen, '', '', 16384, 3)"
        Invoke-MsiSql $db "INSERT INTO ``File`` (``File``, ``Component_``, ``FileName``, ``FileSize``, ``Version``, ``Language``, ``Attributes``, ``Sequence``) VALUES ('FilReadme', 'CmpConfigDocs', 'README.md', $rdmLen, '', '', 16384, 4)"

        # Media & Embedded CAB stream
        Invoke-MsiSql $db "INSERT INTO ``Media`` (``DiskId``, ``LastSequence``, ``DiskPrompt``, ``Cabinet``, ``VolumeLabel``, ``Source``) VALUES (1, 4, 'TaskGov Media', '#taskgov.cab', '', '')"
        Invoke-MsiInsertStream -Installer $installer -Db $db -Table "_Streams" -NameCol "Name" -DataCol "Data" -KeyName "taskgov.cab" -FilePath $cabPath

        # Embedded Icon stream
        Invoke-MsiInsertStream -Installer $installer -Db $db -Table "Icon" -NameCol "Name" -DataCol "Data" -KeyName "TaskGovIcon.ico" -FilePath $IconPath

        # Registry KeyPaths (Root = 1 = HKCU) + HKCU Logon Auto-Start for background service
        $regKey = "Software\TheWiiiLab\TaskGov\Installed"
        Invoke-MsiSql $db "INSERT INTO ``Registry`` (``Registry``, ``Root``, ``Key``, ``Name``, ``Value``, ``Component_``) VALUES ('RegCmpWtm', 1, '$regKey', 'WtmExe', '1', 'CmpWtmExe')"
        Invoke-MsiSql $db "INSERT INTO ``Registry`` (``Registry``, ``Root``, ``Key``, ``Name``, ``Value``, ``Component_``) VALUES ('RegCmpSvc', 1, '$regKey', 'ServiceExe', '1', 'CmpServiceExe')"
        Invoke-MsiSql $db "INSERT INTO ``Registry`` (``Registry``, ``Root``, ``Key``, ``Name``, ``Value``, ``Component_``) VALUES ('RegCmpCfg', 1, '$regKey', 'ConfigDocs', '1', 'CmpConfigDocs')"
        Invoke-MsiSql $db "INSERT INTO ``Registry`` (``Registry``, ``Root``, ``Key``, ``Name``, ``Value``, ``Component_``) VALUES ('RegCmpPath', 1, '$regKey', 'PathEnv', '1', 'CmpPathEnv')"
        Invoke-MsiSql $db "INSERT INTO ``Registry`` (``Registry``, ``Root``, ``Key``, ``Name``, ``Value``, ``Component_``) VALUES ('RegCmpStart', 1, '$regKey', 'StartShortcut', '1', 'CmpStartShortcut')"
        Invoke-MsiSql $db "INSERT INTO ``Registry`` (``Registry``, ``Root``, ``Key``, ``Name``, ``Value``, ``Component_``) VALUES ('RegCmpDesk', 1, '$regKey', 'DesktopShortcut', '1', 'CmpDesktopShortcut')"
        $runVal = '"[BINDIR]taskgov-service.exe" --supervise --install-dir "[INSTALLDIR]." --pipe "\\.\pipe\taskgov-rs-v1"'
        Invoke-MsiSql $db "INSERT INTO ``Registry`` (``Registry``, ``Root``, ``Key``, ``Name``, ``Value``, ``Component_``) VALUES ('RegAutoStart', 1, 'Software\Microsoft\Windows\CurrentVersion\Run', 'TaskGovService', '$runVal', 'CmpServiceExe')"

        # User PATH (=-PATH: create/append on install, remove on uninstall; HKCU because per-user)
        Invoke-MsiSql $db "INSERT INTO ``Environment`` (``Environment``, ``Name``, ``Value``, ``Component_``) VALUES ('EnvUserPath', '=-PATH', '[~];[BINDIR]', 'CmpPathEnv')"

        # Start Menu & Desktop Shortcuts (using `[INSTALLDIR].` to prevent trailing-backslash quote escaping)
        $scArgs = '--launch-gui --install-dir "[INSTALLDIR]." --pipe "\\.\pipe\taskgov-rs-v1"'
        Invoke-MsiSql $db "INSERT INTO ``Shortcut`` (``Shortcut``, ``Directory_``, ``Name``, ``Component_``, ``Target``, ``Arguments``, ``Description``, ``Icon_``, ``IconIndex``, ``ShowCmd``, ``WkDir``) VALUES ('ScStartMenu', 'TaskGovMenuDir', 'TaskGov', 'CmpStartShortcut', '[BINDIR]taskgov-service.exe', '$scArgs', 'TaskGov — Deterministic Windows Task Manager & Resource Governor', 'TaskGovIcon.ico', 0, 1, 'BINDIR')"
        Invoke-MsiSql $db "INSERT INTO ``Shortcut`` (``Shortcut``, ``Directory_``, ``Name``, ``Component_``, ``Target``, ``Arguments``, ``Description``, ``Icon_``, ``IconIndex``, ``ShowCmd``, ``WkDir``) VALUES ('ScDesktop', 'DesktopFolder', 'TaskGov', 'CmpDesktopShortcut', '[BINDIR]taskgov-service.exe', '$scArgs', 'TaskGov — Deterministic Windows Task Manager & Resource Governor', 'TaskGovIcon.ico', 0, 1, 'BINDIR')"

        # Clean runtime log & folder removal on uninstall (InstallMode = 2 = on uninstall)
        Invoke-MsiSql $db "INSERT INTO ``RemoveFile`` (``FileKey``, ``Component_``, ``FileName``, ``DirProperty``, ``InstallMode``) VALUES ('RemLogFiles', 'CmpConfigDocs', '*.log', 'LOGDIR', 2)"
        Invoke-MsiSql $db "INSERT INTO ``RemoveFile`` (``FileKey``, ``Component_``, ``FileName``, ``DirProperty``, ``InstallMode``) VALUES ('RemLogDir', 'CmpConfigDocs', '', 'LOGDIR', 2)"
        Invoke-MsiSql $db "INSERT INTO ``RemoveFile`` (``FileKey``, ``Component_``, ``FileName``, ``DirProperty``, ``InstallMode``) VALUES ('RemBinDir', 'CmpWtmExe', '', 'BINDIR', 2)"
        Invoke-MsiSql $db "INSERT INTO ``RemoveFile`` (``FileKey``, ``Component_``, ``FileName``, ``DirProperty``, ``InstallMode``) VALUES ('RemInstallDir', 'CmpConfigDocs', '', 'INSTALLDIR', 2)"
        Invoke-MsiSql $db "INSERT INTO ``RemoveFile`` (``FileKey``, ``Component_``, ``FileName``, ``DirProperty``, ``InstallMode``) VALUES ('RemMenuDir', 'CmpStartShortcut', '', 'TaskGovMenuDir', 2)"

        # Major Upgrade support (Attributes = 513 = 1 [MigrateFeatures] | 512 [VersionMaxInclusive] prevents duplicate ARP entries on reinstall)
        Invoke-MsiSql $db "INSERT INTO ``Upgrade`` (``UpgradeCode``, ``VersionMin``, ``VersionMax``, ``Language``, ``Attributes``, ``Remove``, ``ActionProperty``) VALUES ('$upgradeCode', '0.0.0', '$Version', '', 513, '', 'OLD_TASKGOV_FOUND')"

        # Standard Sequences
        $execSeq = @(
            @("LaunchConditions",         100),
            @("FindRelatedProducts",      200),
            @("ValidateProductID",        700),
            @("CostInitialize",           800),
            @("FileCost",                 900),
            @("CostFinalize",             1000),
            @("InstallValidate",          1400),
            @("InstallInitialize",        1500),
            @("ProcessComponents",        1600),
            @("UnpublishFeatures",        1800),
            @("RemoveRegistryValues",     2600),
            @("RemoveShortcuts",          3200),
            @("RemoveEnvironmentStrings", 3300),
            @("RemoveFiles",              3500),
            @("RemoveFolders",            3600),
            @("CreateFolders",            3700),
            @("InstallFiles",             4000),
            @("CreateShortcuts",          4500),
            @("WriteRegistryValues",      5000),
            @("WriteEnvironmentStrings",  5200),
            @("RegisterUser",             6000),
            @("RegisterProduct",          6100),
            @("PublishFeatures",          6300),
            @("PublishProduct",           6400),
            @("RemoveExistingProducts",   6500),
            @("InstallFinalize",          6600)
        )
        foreach ($a in $execSeq) {
            Invoke-MsiSql $db "INSERT INTO ``InstallExecuteSequence`` (``Action``, ``Condition``, ``Sequence``) VALUES ('$($a[0])', '', $($a[1]))"
        }

        foreach ($a in @(
            @("LaunchConditions", 100), @("FindRelatedProducts", 200),
            @("CostInitialize", 800), @("FileCost", 900), @("CostFinalize", 1000),
            @("ExecuteAction", 1300)
        )) {
            Invoke-MsiSql $db "INSERT INTO ``InstallUISequence`` (``Action``, ``Condition``, ``Sequence``) VALUES ('$($a[0])', '', $($a[1]))"
        }

        foreach ($a in @(
            @("CostInitialize", 800), @("FileCost", 900), @("CostFinalize", 1000),
            @("InstallValidate", 1400), @("InstallInitialize", 1500),
            @("InstallAdminPackage", 3900), @("InstallFiles", 4000),
            @("InstallFinalize", 6600)
        )) {
            Invoke-MsiSql $db "INSERT INTO ``AdminExecuteSequence`` (``Action``, ``Condition``, ``Sequence``) VALUES ('$($a[0])', '', $($a[1]))"
        }

        foreach ($a in @(
            @("CostInitialize", 800), @("FileCost", 900), @("CostFinalize", 1000),
            @("ExecuteAction", 1300)
        )) {
            Invoke-MsiSql $db "INSERT INTO ``AdminUISequence`` (``Action``, ``Condition``, ``Sequence``) VALUES ('$($a[0])', '', $($a[1]))"
        }

        foreach ($a in @(
            @("CostInitialize", 800), @("CostFinalize", 1000),
            @("InstallValidate", 1400), @("InstallInitialize", 1500),
            @("CreateShortcuts", 4500), @("PublishFeatures", 6300),
            @("PublishProduct", 6400), @("InstallFinalize", 6600)
        )) {
            Invoke-MsiSql $db "INSERT INTO ``AdvtExecuteSequence`` (``Action``, ``Condition``, ``Sequence``) VALUES ('$($a[0])', '', $($a[1]))"
        }

        # Summary Information Stream (x64;1033, MSI 5.0 per-user zero-UAC: PageCount=500, WordCount=10 = 2 [compressed] | 8 [limited privileges])
        $sum = $db.SummaryInformation(20)
        try {
            $sum.Property(1) = 1252
            $sum.Property(2) = "TaskGov Installation Database"
            $sum.Property(3) = "TaskGov v$Version — Deterministic Windows Task Manager & Resource Governor"
            $sum.Property(4) = "The Wiii Lab"
            $sum.Property(5) = "Installer,TaskGov,Windows,ResourceGovernor"
            $sum.Property(6) = "Self-contained x64 per-user Windows Installer package for TaskGov-RS."
            $sum.Property(7) = "x64;1033"
            $sum.Property(9) = $packageCode
            $sum.Property(12) = [DateTime]::UtcNow
            $sum.Property(13) = [DateTime]::UtcNow
            $sum.Property(14) = 500
            $sum.Property(15) = 10
            $sum.Property(18) = "TaskGov-RS Native Windows Installer Builder"
            $sum.Property(19) = 2
            $sum.Persist()
        } finally {
            [void][System.Runtime.InteropServices.Marshal]::ReleaseComObject($sum)
        }

        $db.Commit()
    } finally {
        [void][System.Runtime.InteropServices.Marshal]::ReleaseComObject($db)
        [void][System.Runtime.InteropServices.Marshal]::ReleaseComObject($installer)
    }

    # 3. End-to-end zero-mutation verification via `msiexec /a` administrative unpack + SHA-256 parity
    $unpackDir = Join-Path $workDir "admin_unpack"
    $msiLog = Join-Path $workDir "msi_verify.log"
    New-Item -ItemType Directory -Force -Path $unpackDir | Out-Null

    $proc = Start-Process -FilePath "msiexec.exe" `
        -ArgumentList "/a", "`"$OutMsi`"", "/qn", "TARGETDIR=`"$unpackDir`"", "/L*v", "`"$msiLog`"" `
        -Wait -PassThru -NoNewWindow
    if ($proc.ExitCode -ne 0) {
        $tail = if (Test-Path $msiLog) { (Get-Content $msiLog -Tail 25) -join "`n" } else { "(no log)" }
        throw "msiexec /a verification failed (exit $($proc.ExitCode)):`n$tail"
    }

    $unpackedWtm = Join-Path $unpackDir "TaskGov\bin\wtm.exe"
    $unpackedSvc = Join-Path $unpackDir "TaskGov\bin\taskgov-service.exe"
    $unpackedCfg = Join-Path $unpackDir "TaskGov\taskgov.toml"
    $unpackedRdm = Join-Path $unpackDir "TaskGov\README.md"
    foreach ($u in @($unpackedWtm, $unpackedSvc, $unpackedCfg, $unpackedRdm)) {
        if (-not (Test-Path -LiteralPath $u)) {
            throw "msiexec /a did not extract expected file: $u"
        }
    }

    $srcWtmHash = (Get-FileHash -Algorithm SHA256 -LiteralPath $WtmExe).Hash
    $dstWtmHash = (Get-FileHash -Algorithm SHA256 -LiteralPath $unpackedWtm).Hash
    if ($srcWtmHash -ne $dstWtmHash) {
        throw "MSI unpacked wtm.exe SHA-256 mismatch: src=$srcWtmHash dst=$dstWtmHash"
    }
    $srcSvcHash = (Get-FileHash -Algorithm SHA256 -LiteralPath $SetupExe).Hash
    $dstSvcHash = (Get-FileHash -Algorithm SHA256 -LiteralPath $unpackedSvc).Hash
    if ($srcSvcHash -ne $dstSvcHash) {
        throw "MSI unpacked taskgov-service.exe SHA-256 mismatch: src=$srcSvcHash dst=$dstSvcHash"
    }

    $msiMb = [math]::Round((Get-Item -LiteralPath $OutMsi).Length / 1MB, 2)
    Write-Host "[PASS] Verified Windows Installer MSI: $OutMsi ($msiMb MiB, SHA-256 parity OK via msiexec /a)" -ForegroundColor Green
} finally {
    if (Test-Path -LiteralPath $workDir) {
        Remove-Item -Recurse -Force -LiteralPath $workDir -ErrorAction SilentlyContinue
    }
}

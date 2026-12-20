# Embedded by platform.rs. Only the fixed, protected Setup installation uses this task.
$ErrorActionPreference = 'Stop'
$dir = Join-Path ([Environment]::GetFolderPath('ProgramFiles')) 'Affinity'
$exe = Join-Path $dir 'affinity-ui.exe'
$id = [Security.Principal.WindowsIdentity]::GetCurrent()
$sid = $id.User.Value
$name = 'Affinity sign-in ' + $sid
$service = New-Object -ComObject Schedule.Service
$service.Connect()
$root = $service.GetFolder('\')
$task = $null
try { $task = $root.GetTask($name) }
catch { if ($_.Exception.HResult -ne -2147024894) { throw } }
if ($task) {
    $def = $task.Definition
    if ($def.Actions.Count -ne 1 -or $def.Actions.Item(1).Path -ne $exe) {
        throw 'Task name already in use'
    }
}
if ($mode -eq 'status') {
    if ($task -and $task.Enabled -and $def.Principal.RunLevel -eq 1 -and
        $def.Actions.Item(1).Arguments -eq '--minimized' -and
        $def.Triggers.Count -eq 1 -and $def.Triggers.Item(1).Type -eq 9 -and
        $def.Triggers.Item(1).Enabled) { exit 0 }
    exit 10
}
if (-not ([Security.Principal.WindowsPrincipal]::new($id)).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    if ($id.Groups.Value -notcontains 'S-1-5-32-544') { throw 'Administrator account required' }
    $child = Start-Process -FilePath (Join-Path $dir 'affinity.exe') -ArgumentList @('startup',$mode) -Verb RunAs -WindowStyle Hidden -Wait -PassThru
    exit $child.ExitCode
}
if ($mode -eq 'off') {
    if ($task) { $root.DeleteTask($name,0) }
    exit 0
}
if ($mode -ne 'on' -or !(Test-Path -LiteralPath $exe -PathType Leaf)) { throw 'Missing Affinity installation' }
$def = $service.NewTask(0)
$def.RegistrationInfo.Description = 'Start Affinity in the tray with administrator rights after sign-in.'
$def.Principal.UserId = $sid
$def.Principal.LogonType = 3 # Interactive token
$def.Principal.RunLevel = 1 # Highest
$trigger = $def.Triggers.Create(9) # Logon
$trigger.UserId = $sid
$action = $def.Actions.Create(0)
$action.Path = $exe
$action.Arguments = '--minimized'
$action.WorkingDirectory = $dir
$def.Settings.StartWhenAvailable = $true
$def.Settings.DisallowStartIfOnBatteries = $false
$def.Settings.StopIfGoingOnBatteries = $false
$def.Settings.ExecutionTimeLimit = 'PT0S'
$def.Settings.MultipleInstances = 2 # Ignore new instance
$def.Settings.RestartInterval = 'PT1M'
$def.Settings.RestartCount = 3
$root.RegisterTaskDefinition($name,$def,6,$sid,$null,3) | Out-Null
# Migrate only known Run commands from this and the previous per-user install.
$key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$old = Get-ItemPropertyValue $key AffinityUI -ErrorAction SilentlyContinue
foreach ($path in @($exe,(Join-Path $env:LOCALAPPDATA 'Programs\Affinity\affinity-ui.exe'))) {
    if ($old -eq ([string][char]34 + $path + [char]34 + ' --minimized')) {
        Remove-ItemProperty $key AffinityUI
    }
}

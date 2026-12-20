function Assert-FixtureLayoutHost {
    if ([Threading.Thread]::CurrentThread.GetApartmentState() -ne 'MTA') {
        throw 'Run this fixture builder in PowerShell started with -Mta.'
    }
}

function Start-FixtureLayoutAccess([string]$Probe) {
    $registration = Get-Item -LiteralPath 'HKLM:\Software\Microsoft\Windows\CurrentVersion\App Paths\MSACCESS.EXE'
    $exe = $registration.GetValue('')
    if (-not [IO.File]::Exists($exe)) { throw 'Could not resolve the installed Access executable.' }
    $info = [Diagnostics.ProcessStartInfo]::new($exe, ((Format-ProcessArguments @($Probe)) + ' /excl'))
    $info.UseShellExecute = $false
    $info.WorkingDirectory = [IO.Path]::GetDirectoryName($Probe)
    $info.EnvironmentVariables['__COMPAT_LAYER'] = 'DPIUNAWARE'
    [Diagnostics.Process]::Start($info)
}

function Get-FixtureLayoutApplication([Diagnostics.Process]$Process, [string]$Probe) {
    if (-not ('AccessFixtureWindowModel' -as [type])) {
        Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;

public static class AccessFixtureWindowModel
{
    private delegate bool EnumWindow(IntPtr window, IntPtr parameter);

    [DllImport("user32.dll", ExactSpelling = true)]
    private static extern bool EnumWindows(EnumWindow callback, IntPtr parameter);

    [DllImport("user32.dll", ExactSpelling = true)]
    private static extern bool EnumChildWindows(IntPtr window, EnumWindow callback, IntPtr parameter);

    [DllImport("user32.dll", ExactSpelling = true)]
    private static extern uint GetWindowThreadProcessId(IntPtr window, out uint pid);

    [DllImport("oleacc.dll", PreserveSig = true)]
    private static extern int AccessibleObjectFromWindow(IntPtr window, uint objectId, ref Guid id,
        [MarshalAs(UnmanagedType.IDispatch)] out object instance);

    public static uint ProcessOf(IntPtr window)
    {
        uint owner;
        GetWindowThreadProcessId(window, out owner);
        return owner;
    }

    public static object Find(uint owned)
    {
        object instance = null;
        Guid dispatch = new Guid("00020400-0000-0000-C000-000000000046");
        EnumWindow child = (window, unused) => ProcessOf(window) != owned ||
            AccessibleObjectFromWindow(window, 0xFFFFFFF0U, ref dispatch, out instance) != 0 ||
            instance == null;
        EnumWindows((window, unused) =>
        {
            if (ProcessOf(window) != owned) return true;
            if (!child(window, unused)) return false;
            EnumChildWindows(window, child, IntPtr.Zero);
            return instance == null;
        }, IntPtr.Zero);
        return instance;
    }
}
'@
    }
    $timer = [Diagnostics.Stopwatch]::StartNew()
    $reason = 'No owned window exposed an automation object.'
    while (-not $Process.HasExited -and $timer.Elapsed.TotalSeconds -lt 15) {
        $native = [AccessFixtureWindowModel]::Find([uint32]$Process.Id)
        if ($null -ne $native) {
            try {
                $app = $native
                try { $handle = $app.hWndAccessApp() } catch {
                    $app = $native.Application
                    $handle = $app.hWndAccessApp()
                }
                if ([AccessFixtureWindowModel]::ProcessOf([IntPtr][long]$handle) -eq $Process.Id -and
                    $app.CurrentProject.FullName -ieq $Probe) {
                    return $app
                }
                $reason = 'The application did not confirm the owned process and probe database.'
            } catch [Management.Automation.RuntimeException] {
                $reason = 'The automation object did not expose the Access application.'
            }
        }
        Start-Sleep -Milliseconds 250
    }
    throw "Could not attach to the owned Access layout process. $reason"
}

function Assert-FixtureLayout96Dpi($App, [string]$Folder) {
    $form = $App.CreateForm()
    $form.RecordSource = 'ProbeRows'
    $control = $App.CreateControl($form.Name, 126, 0, '', '', 300, 100, 1500, 300)
    $control.Name = 'probeAttachment'
    Save-FixtureObject $App 2 $form.Name 'ProbeGeometry'
    $first = Join-Path $Folder 'form.txt'
    $second = Join-Path $Folder 'round-trip.txt'
    $App.SaveAsText(2, 'ProbeGeometry', $first)
    $App.LoadFromText(2, 'ProbeGeometryCopy', $first)
    $App.SaveAsText(2, 'ProbeGeometryCopy', $second)
    foreach ($file in $first, $second) {
        # The attachment's default dimensions are based on pixels, unlike the explicit control size.
        $text = [IO.File]::ReadAllText($file)
        $block = [regex]::Match($text, '(?ms)^ {8}Begin Attachment[ \t]*\r?$(?<size>.*?)^ {8}End[ \t]*\r?$')
        $size = $block.Groups['size'].Value
        if ($size -cnotmatch '(?m)^ {12}Width[ \t]*=[ \t]*4800[ \t]*\r?$' -or
            $size -cnotmatch '(?m)^ {12}Height[ \t]*=[ \t]*3840[ \t]*\r?$') {
            throw 'Access did not round-trip the 96-DPI reference geometry.'
        }
    }
}

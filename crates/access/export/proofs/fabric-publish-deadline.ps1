#requires -Version 7.6
$ErrorActionPreference = 'Stop'
$hostSource = Get-Content -Raw (Join-Path $PSScriptRoot '..\fabric\DacHost.cs')
if ('AccessDacHost' -as [type]) { throw 'Run the publish deadline proof in a fresh PowerShell process.' }
if (!('AccessDacHost' -as [type])) {
    # Compile the actual host against a Deploy that never connects or observes the token.
    Add-Type -TypeDefinition ($hostSource + @'

namespace Microsoft.Data.SqlClient
{
    public class SqlException : Exception { public SqlError[] Errors => []; }
    public class SqlError { public int Number => 0; }
}
namespace Microsoft.SqlServer.Dac
{
    public interface IUniversalAuthProvider { string GetValidAccessToken(); }
    public class DacPackage : IDisposable
    {
        public static DacPackage Load(string path) => new();
        public void Dispose() => DacServices.Finished.Set();
    }
    public class DacDeployOptions
    {
        public int CommandTimeout, LongRunningCommandTimeout;
        public bool ScriptDatabaseOptions, CreateNewDatabase;
    }
    public class DacServicesException : Exception { public Microsoft.Data.SqlClient.SqlError[] Messages => []; }
    public class DacServices(string connection, IUniversalAuthProvider token)
    {
        public static int Calls;
        public static readonly ManualResetEventSlim Started = new();
        public static readonly ManualResetEventSlim Finished = new();
        public void Deploy(DacPackage package, string database, bool upgrade, DacDeployOptions options, CancellationToken ct)
        {
            if (connection != "invented" || token.GetValidAccessToken() != "" || options.CreateNewDatabase)
                throw new InvalidOperationException("Non-synthetic publish");
            Interlocked.Increment(ref Calls);
            Started.Set();
            Thread.Sleep(3200);
        }
    }
}
'@) -CompilerOptions '/nullable:enable'
}

$stub = [Microsoft.SqlServer.Dac.DacServices]
foreach ($kind in 'deadline','stop') {
    $stub::Calls = 0
    $stub::Started.Reset()
    $stub::Finished.Reset()
    $cancel = [Threading.CancellationTokenSource]::new()
    try {
        $seconds = if ($kind -eq 'deadline') { 1 } else { 20 }
        if ($kind -eq 'stop') { $cancel.CancelAfter(600) }
        $clock = [Diagnostics.Stopwatch]::StartNew()
        $message = try { [AccessDacHost]::Publish('invented', 'invented', 'invented', '', $seconds, $cancel.Token) }
            catch { $_.Exception.GetBaseException().Message }
        $clock.Stop()
        $expected = if ($kind -eq 'deadline') { 'Publish deadline exceeded.' } else { 'Publish stopped.' }
        if ($clock.Elapsed.TotalSeconds -ge 2.6 -or $message -cne $expected -or
            !$stub::Started.IsSet -or $stub::Calls -ne 1 -or $stub::Finished.IsSet) {
            throw "A blocked publish must return on $kind without retrying ($($clock.ElapsedMilliseconds) ms; $message)."
        }
        "Publish ${kind}: returned in $($clock.ElapsedMilliseconds) ms while the single provider call was still blocked."
    } finally {
        $cancel.Dispose()
        if (!$stub::Finished.Wait(5000)) { throw 'Stand-in did not finish and dispose its package.' }
    }
}

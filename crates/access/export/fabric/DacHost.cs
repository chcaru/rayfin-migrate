using System;
using System.Threading;
using System.Threading.Tasks;
using Microsoft.Data.SqlClient;
using Microsoft.SqlServer.Dac;

public static class AccessDacHost
{
    private sealed class Token(string value) : IUniversalAuthProvider
    {
        public string GetValidAccessToken() => value;
    }

    public static string Check(string path)
    {
        using var package = DacPackage.Load(path);
        return typeof(DacServices).Assembly.GetName().Version!.ToString();
    }

    public static void Publish(string path, string connection, string database, string token, int seconds,
        CancellationToken cancellation)
    {
        var timeout = CancellationTokenSource.CreateLinkedTokenSource(cancellation);
        timeout.CancelAfter(TimeSpan.FromSeconds(seconds));
        var ct = timeout.Token;
        // DacFx may not return promptly on cancellation. Bound the caller's wait independently.
        var publish = Task.Run(() => Deploy(path, connection, database, token, seconds, ct), ct);
        try { publish.WaitAsync(ct).GetAwaiter().GetResult(); }
        catch (OperationCanceledException) when (ct.IsCancellationRequested)
        {
            if (cancellation.IsCancellationRequested)
                throw new OperationCanceledException("Publish stopped.", cancellation);
            throw new TimeoutException("Publish deadline exceeded.");
        }
        finally
        {
            // The abandoned call still owns the package and token source until it really exits.
            _ = publish.ContinueWith(finished =>
            {
                _ = finished.Exception;
                timeout.Dispose();
            }, CancellationToken.None, TaskContinuationOptions.ExecuteSynchronously, TaskScheduler.Default);
        }
    }

    private static void Deploy(string path, string connection, string database, string token, int seconds,
        CancellationToken cancellation)
    {
        cancellation.ThrowIfCancellationRequested();
        using var package = DacPackage.Load(path);
        cancellation.ThrowIfCancellationRequested();
        try
        {
            new DacServices(connection, new Token(token)).Deploy(package, database, true, new DacDeployOptions
            {
                CommandTimeout = Math.Min(60, seconds),
                LongRunningCommandTimeout = Math.Min(60, seconds),
                ScriptDatabaseOptions = false,
                CreateNewDatabase = false
            }, cancellation);
        }
        catch (DacServicesException error)
        {
            var codes = new System.Collections.Generic.List<string>();
            foreach (var message in error.Messages)
                codes.Add($"DAC:{message.Number}");
            for (Exception? cause = error; cause != null; cause = cause.InnerException)
                if (cause is SqlException sql)
                    foreach (SqlError item in sql.Errors)
                        codes.Add($"SQL:{item.Number}");
            throw new InvalidOperationException("DacFx publish failed: " + string.Join(" ", codes));
        }
    }
}

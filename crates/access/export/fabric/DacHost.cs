using System;
using System.Threading;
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
        using var timeout = CancellationTokenSource.CreateLinkedTokenSource(cancellation);
        timeout.CancelAfter(TimeSpan.FromSeconds(seconds));
        using var package = DacPackage.Load(path);
        try
        {
            new DacServices(connection, new Token(token)).Deploy(package, database, true, new DacDeployOptions
            {
                CommandTimeout = Math.Min(60, seconds),
                LongRunningCommandTimeout = Math.Min(60, seconds),
                ScriptDatabaseOptions = false,
                CreateNewDatabase = false
            }, timeout.Token);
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

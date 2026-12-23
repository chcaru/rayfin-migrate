using System;
using System.Reflection;
using System.Runtime.Loader;

public sealed class AccessDacLoadContext : AssemblyLoadContext
{
    private readonly AssemblyDependencyResolver resolver;
    public AccessDacLoadContext(string entry) : base(isCollectible: true)
    {
        resolver = new AssemblyDependencyResolver(entry);
    }

    protected override Assembly Load(AssemblyName name)
    {
        var path = resolver.ResolveAssemblyToPath(name);
        return path == null ? null : LoadFromAssemblyPath(path);
    }

    protected override IntPtr LoadUnmanagedDll(string name)
    {
        var path = resolver.ResolveUnmanagedDllToPath(name);
        return path == null ? IntPtr.Zero : LoadUnmanagedDllFromPath(path);
    }
}

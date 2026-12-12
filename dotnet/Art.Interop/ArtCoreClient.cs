using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;

namespace Art.Interop;

public sealed class ArtCoreClient : IDisposable
{
    static ArtCoreClient()
    {
        NativeLibrary.SetDllImportResolver(typeof(NativeMethods).Assembly, (libraryName, _, _) =>
        {
            if (!string.Equals(libraryName, "art_core", StringComparison.OrdinalIgnoreCase))
            {
                return IntPtr.Zero;
            }
            var baseDir = AppContext.BaseDirectory;
            string[] candidates =
            [
                Path.Combine(baseDir, "art-res", "runtime", "art_core.dll"),
                Path.Combine(baseDir, "art-res", "art_core.dll"),
                Path.Combine(baseDir, "art_core.dll"),
            ];
            foreach (var path in candidates)
            {
                if (File.Exists(path) && NativeLibrary.TryLoad(path, out var handle))
                {
                    return handle;
                }
            }
            return IntPtr.Zero;
        });
    }

    private static event Action<TaskEvent>? OnNativeEvent;
    public event Action<TaskEvent>? TaskEventReceived;

    public ArtCoreClient()
    {
        OnNativeEvent += HandleEvent;
        unsafe { NativeMethods.art_register_event_callback(&NativeEventTrampoline); }
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static unsafe void NativeEventTrampoline(ulong taskId, byte* jsonPtr, nuint jsonLen)
    {
        if (jsonPtr == null || jsonLen == 0) return;
        try
        {
            var span = new ReadOnlySpan<byte>(jsonPtr, checked((int)jsonLen));
            var evt = JsonSerializer.Deserialize<TaskEvent>(span);
            if (evt is not null) OnNativeEvent?.Invoke(evt);
        }
        catch { }
    }

    private void HandleEvent(TaskEvent evt) => TaskEventReceived?.Invoke(evt);

    public string GetCoreVersion() { unsafe { return ConsumeEnvelope<string>(NativeMethods.art_core_version()); } }

    public unsafe ProjectSummary CreateProject(string rootPath) => WithUtf8(rootPath, p => ConsumeEnvelope<ProjectSummary>(NativeMethods.art_create_project(p)));
    public unsafe ProjectSummary ScanProject(string rootPath) => WithUtf8(rootPath, p => ConsumeEnvelope<ProjectSummary>(NativeMethods.art_scan_project(p)));
    public unsafe SettingsLoadResult LoadSettings(string settingsPath) => WithUtf8(settingsPath, p => ConsumeEnvelope<SettingsLoadResult>(NativeMethods.art_load_settings(p)));
    public unsafe ToolchainDiagnostics DiagnoseToolchain(string settingsPath) => WithUtf8(settingsPath, p => ConsumeEnvelope<ToolchainDiagnostics>(NativeMethods.art_diagnose_toolchain(p)));
    public unsafe AvbFooterInfo InspectAvbFooter(string imagePath) => WithUtf8(imagePath, p => ConsumeEnvelope<AvbFooterInfo>(NativeMethods.art_inspect_avb_footer(p)));

    public unsafe void SaveSettings(string settingsPath, UiSettings settings)
    {
        var json = JsonSerializer.Serialize(settings);
        WithUtf8(settingsPath, json, (p1, p2) => _ = ConsumeEnvelope<bool>(NativeMethods.art_save_settings(p1, p2)));
    }

    public unsafe ulong StartImportFile(string root, string src) => WithUtf8Ret(root, src, (p1, p2) => NativeMethods.art_start_import_file(p1, p2));
    public unsafe ulong StartUnpack(string root, string inp, string settingsPath) => WithUtf8Ret(root, inp, settingsPath, (p1, p2, p3) => NativeMethods.art_start_unpack(p1, p2, p3));
    public unsafe ulong StartRepack(RepackOptions opts, string settingsPath) => WithUtf8Ret(JsonSerializer.Serialize(opts), settingsPath, (p1, p2) => NativeMethods.art_start_repack(p1, p2));
    public unsafe ulong StartAutofillMetadata(string root, string part) => WithUtf8Ret(root, part, (p1, p2) => NativeMethods.art_start_autofill_metadata(p1, p2));
    public unsafe ulong StartSparseConvert(string inp, string outPath, bool toSparse) => WithUtf8Ret(inp, outPath, (p1, p2) => NativeMethods.art_start_sparse_convert(p1, p2, toSparse));
    public unsafe ulong StartSuperBuild(SuperBuildSpec spec, string settingsPath) => WithUtf8Ret(JsonSerializer.Serialize(spec), settingsPath, (p1, p2) => NativeMethods.art_start_super_build(p1, p2));
    public unsafe ulong StartAvbSign(AvbSignRequest req, string settingsPath) => WithUtf8Ret(JsonSerializer.Serialize(req), settingsPath, (p1, p2) => NativeMethods.art_start_avb_sign(p1, p2));
    public unsafe ulong StartAvbEraseFooter(string img) => WithUtf8(img, p => NativeMethods.art_start_avb_erase_footer(p));
    public unsafe ulong StartOtaPatch(OtaPatchRequest req, string settingsPath) => WithUtf8Ret(JsonSerializer.Serialize(req), settingsPath, (p1, p2) => NativeMethods.art_start_ota_patch(p1, p2));
    public bool CancelTask(ulong taskId) => NativeMethods.art_cancel_task(taskId);

    private static byte[] ToUtf8(string s)
    {
        var buf = new byte[Encoding.UTF8.GetByteCount(s) + 1];
        Encoding.UTF8.GetBytes(s, buf);
        return buf;
    }

    private unsafe delegate T PtrFunc1<T>(byte* p1);
    private unsafe delegate void PtrAct2(byte* p1, byte* p2);
    private unsafe delegate T PtrFunc2<T>(byte* p1, byte* p2);
    private unsafe delegate T PtrFunc3<T>(byte* p1, byte* p2, byte* p3);

    private static unsafe T WithUtf8<T>(string s1, PtrFunc1<T> fn)
    {
        var b1 = ToUtf8(s1);
        fixed (byte* p1 = b1) return fn(p1);
    }

    private static unsafe void WithUtf8(string s1, string s2, PtrAct2 fn)
    {
        var b1 = ToUtf8(s1);
        var b2 = ToUtf8(s2);
        fixed (byte* p1 = b1) fixed (byte* p2 = b2) fn(p1, p2);
    }

    private static unsafe T WithUtf8Ret<T>(string s1, string s2, PtrFunc2<T> fn)
    {
        var b1 = ToUtf8(s1);
        var b2 = ToUtf8(s2);
        fixed (byte* p1 = b1) fixed (byte* p2 = b2) return fn(p1, p2);
    }

    private static unsafe T WithUtf8Ret<T>(string s1, string s2, string s3, PtrFunc3<T> fn)
    {
        var b1 = ToUtf8(s1);
        var b2 = ToUtf8(s2);
        var b3 = ToUtf8(s3);
        fixed (byte* p1 = b1) fixed (byte* p2 = b2) fixed (byte* p3 = b3) return fn(p1, p2, p3);
    }

    private static unsafe T ConsumeEnvelope<T>(byte* ptr)
    {
        if (ptr == null) throw new InvalidOperationException("Rust Core 返回空指针。");
        try
        {
            var json = Marshal.PtrToStringUTF8((nint)ptr) ?? "{}";
            var env = JsonSerializer.Deserialize<FfiEnvelope<T>>(json)
                ?? throw new InvalidOperationException("无法解析 Rust Core 返回数据。");
            if (!env.Ok || env.Data is null) throw new InvalidOperationException(env.Error ?? "未知错误");
            return env.Data;
        }
        finally { NativeMethods.art_free_string(ptr); }
    }

    public void Dispose() => OnNativeEvent -= HandleEvent;
}

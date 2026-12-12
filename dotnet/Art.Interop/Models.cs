using System.Text.Json.Serialization;

namespace Art.Interop;

public sealed record FfiEnvelope<T>(
    [property: JsonPropertyName("ok")] bool Ok,
    [property: JsonPropertyName("data")] T? Data,
    [property: JsonPropertyName("error")] string? Error
);

public static class SizeHelper
{
    public static string Format(ulong bytes) => bytes switch
    {
        >= 1UL << 30 => $"{bytes / (double)(1UL << 30):0.00} GB",
        >= 1UL << 20 => $"{bytes / (double)(1UL << 20):0.00} MB",
        >= 1UL << 10 => $"{bytes / (double)(1UL << 10):0.0} KB",
        _ => $"{bytes} B"
    };
}

public sealed record InputFileItem(
    [property: JsonPropertyName("name")] string Name,
    [property: JsonPropertyName("display_name")] string DisplayName,
    [property: JsonPropertyName("format")] string Format,
    [property: JsonPropertyName("size_bytes")] ulong SizeBytes,
    [property: JsonPropertyName("full_path")] string FullPath
)
{
    public string SizeFormatted => SizeHelper.Format(SizeBytes);
}

public sealed record PartitionItem(
    [property: JsonPropertyName("name")] string Name,
    [property: JsonPropertyName("detected_fs")] string DetectedFs,
    [property: JsonPropertyName("has_fsconfig")] bool HasFsconfig,
    [property: JsonPropertyName("has_contexts")] bool HasContexts,
    [property: JsonPropertyName("path")] string Path
)
{
    public string DisplayLabel => $"{Name} ({DetectedFs})";
    public string MetadataStatus => (HasFsconfig, HasContexts) switch
    {
        (true, true) => "完整 (fs+ctx)",
        (true, false) => "仅 fsconfig",
        (false, true) => "仅 contexts",
        _ => "待补齐"
    };
}

public sealed record OutputFileItem(
    [property: JsonPropertyName("name")] string Name,
    [property: JsonPropertyName("display_name")] string DisplayName,
    [property: JsonPropertyName("size_bytes")] ulong SizeBytes,
    [property: JsonPropertyName("full_path")] string FullPath
)
{
    public string SizeFormatted => SizeHelper.Format(SizeBytes);
}

public sealed record ProjectSummary(
    [property: JsonPropertyName("project_name")] string ProjectName,
    [property: JsonPropertyName("root_path")] string RootPath,
    [property: JsonPropertyName("input_files")] List<InputFileItem> InputFiles,
    [property: JsonPropertyName("partitions")] List<PartitionItem> Partitions,
    [property: JsonPropertyName("output_files")] List<OutputFileItem> OutputFiles
);

public sealed record UiSettings(
    [property: JsonPropertyName("theme")] string Theme,
    [property: JsonPropertyName("backend")] string Backend,
    [property: JsonPropertyName("windows_tools_dir")] string WindowsToolsDir,
    [property: JsonPropertyName("last_project_dir")] string LastProjectDir
);

public sealed record SettingsLoadResult(
    [property: JsonPropertyName("settings")] UiSettings Settings,
    [property: JsonPropertyName("warning")] string? Warning
);

public sealed record ToolDiagnostic(
    [property: JsonPropertyName("name")] string Name,
    [property: JsonPropertyName("category")] string Category,
    [property: JsonPropertyName("found")] bool Found,
    [property: JsonPropertyName("path")] string Path
)
{
    public string StatusText => Found ? "就绪" : "缺失";
}

public sealed record ToolchainDiagnostics(
    [property: JsonPropertyName("backend")] string Backend,
    [property: JsonPropertyName("native_bin_dir")] string NativeBinDir,
    [property: JsonPropertyName("e2fsprogs_dir")] string E2fsprogsDir,
    [property: JsonPropertyName("wsl_available")] bool WslAvailable,
    [property: JsonPropertyName("tools")] List<ToolDiagnostic> Tools
);

public sealed record AvbFooterInfo(
    [property: JsonPropertyName("has_footer")] bool HasFooter,
    [property: JsonPropertyName("version_major")] uint VersionMajor,
    [property: JsonPropertyName("version_minor")] uint VersionMinor,
    [property: JsonPropertyName("original_image_size")] ulong OriginalImageSize,
    [property: JsonPropertyName("vbmeta_offset")] ulong VbmetaOffset,
    [property: JsonPropertyName("vbmeta_size")] ulong VbmetaSize
);

public sealed record RepackOptions(
    [property: JsonPropertyName("project_root")] string ProjectRoot,
    [property: JsonPropertyName("partition")] string Partition,
    [property: JsonPropertyName("fs_type")] string FsType,
    [property: JsonPropertyName("output_format")] string OutputFormat,
    [property: JsonPropertyName("erofs_compression")] string ErofsCompression,
    [property: JsonPropertyName("brotli_level")] uint BrotliLevel,
    [property: JsonPropertyName("avb_key_mode")] string AvbKeyMode,
    [property: JsonPropertyName("custom_pem_path")] string CustomPemPath,
    [property: JsonPropertyName("generate_fec")] bool GenerateFec
);

public sealed record SuperBuildSpec(
    [property: JsonPropertyName("out_dir")] string OutDir,
    [property: JsonPropertyName("group_name")] string GroupName,
    [property: JsonPropertyName("device_size_bytes")] ulong DeviceSizeBytes,
    [property: JsonPropertyName("metadata_size_bytes")] ulong MetadataSizeBytes,
    [property: JsonPropertyName("sparse")] bool Sparse,
    [property: JsonPropertyName("ab_slots")] bool AbSlots,
    [property: JsonPropertyName("image_paths")] List<string> ImagePaths
);

public sealed record AvbSignRequest(
    [property: JsonPropertyName("image_path")] string ImagePath,
    [property: JsonPropertyName("partition_name")] string PartitionName,
    [property: JsonPropertyName("key_mode")] string KeyMode,
    [property: JsonPropertyName("custom_pem_path")] string CustomPemPath,
    [property: JsonPropertyName("generate_fec")] bool GenerateFec,
    [property: JsonPropertyName("auto_size")] bool AutoSize
);

public sealed record OtaPatchRequest(
    [property: JsonPropertyName("input_ota_zip")] string InputOtaZip,
    [property: JsonPropertyName("output_ota_zip")] string OutputOtaZip,
    [property: JsonPropertyName("key_avb_path")] string KeyAvbPath,
    [property: JsonPropertyName("key_ota_path")] string KeyOtaPath,
    [property: JsonPropertyName("cert_ota_path")] string CertOtaPath,
    [property: JsonPropertyName("extra_args")] List<string> ExtraArgs
);

public sealed record TaskEvent(
    [property: JsonPropertyName("kind")] string Kind,
    [property: JsonPropertyName("task_id")] ulong TaskId,
    [property: JsonPropertyName("title")] string? Title,
    [property: JsonPropertyName("percent")] int? Percent,
    [property: JsonPropertyName("stage")] string? Stage,
    [property: JsonPropertyName("level")] string? Level,
    [property: JsonPropertyName("message")] string? Message,
    [property: JsonPropertyName("summary")] string? Summary,
    [property: JsonPropertyName("error")] string? Error
);

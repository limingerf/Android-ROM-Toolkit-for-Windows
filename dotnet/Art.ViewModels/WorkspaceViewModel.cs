using System.Collections.ObjectModel;
using System.IO;
using Art.Interop;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;

namespace Art.ViewModels;

public partial class WorkspaceViewModel : ObservableObject
{
    private readonly ArtCoreClient _core;
    private readonly string _settingsPath;

    [ObservableProperty] private string _projectRoot = string.Empty;
    [ObservableProperty] private string _projectName = "未打开工程";
    [ObservableProperty] private InputFileItem? _selectedInput;
    [ObservableProperty] private PartitionItem? _selectedPartition;
    [ObservableProperty] private string _repackFsType = "EXT4";
    [ObservableProperty] private string _repackOutputFormat = "raw";
    [ObservableProperty] private string _erofsCompression = "lz4hc";
    [ObservableProperty] private string _avbKeyMode = "none";

    public string[] FsTypes { get; } = ["EXT4", "EROFS", "BOOT"];
    public string[] OutputFormats { get; } = ["raw", "sparse", "dat", "dat.br"];
    public string[] ErofsCompressions { get; } = ["lz4hc", "zstd", "none"];
    public string[] AvbKeyModes { get; } = ["none", "rsa4096", "rsa2048"];

    public ObservableCollection<InputFileItem> InputFiles { get; } = [];
    public ObservableCollection<PartitionItem> Partitions { get; } = [];
    public ObservableCollection<OutputFileItem> OutputFiles { get; } = [];

    public WorkspaceViewModel(ArtCoreClient core, string settingsPath)
    {
        _core = core;
        _settingsPath = settingsPath;
    }

    [RelayCommand]
    private void InitOrOpenProject()
    {
        if (string.IsNullOrWhiteSpace(ProjectRoot)) return;
        var summary = _core.CreateProject(ProjectRoot);
        ApplySummary(summary);
    }

    [RelayCommand]
    private void RefreshProject()
    {
        if (string.IsNullOrWhiteSpace(ProjectRoot)) return;
        ApplySummary(_core.ScanProject(ProjectRoot));
    }

    public void ImportFile(string sourcePath)
    {
        if (string.IsNullOrWhiteSpace(ProjectRoot) || string.IsNullOrWhiteSpace(sourcePath)) return;
        _ = _core.StartImportFile(ProjectRoot, sourcePath);
    }

    [RelayCommand]
    private void UnpackSelectedInput()
    {
        if (string.IsNullOrWhiteSpace(ProjectRoot) || SelectedInput is null) return;
        _ = _core.StartUnpack(ProjectRoot, SelectedInput.FullPath, _settingsPath);
    }

    [RelayCommand]
    private void ConvertSelectedSparse()
    {
        if (string.IsNullOrWhiteSpace(ProjectRoot) || SelectedInput is null) return;
        var isSparse = string.Equals(SelectedInput.Format, "AndroidSparse", StringComparison.OrdinalIgnoreCase);
        var outDir = Path.Combine(ProjectRoot, "OUT");
        Directory.CreateDirectory(outDir);
        var suffix = isSparse ? "_raw.img" : "_sparse.img";
        var outPath = Path.Combine(outDir, Path.GetFileNameWithoutExtension(SelectedInput.Name) + suffix);
        _ = _core.StartSparseConvert(SelectedInput.FullPath, outPath, !isSparse);
    }

    [RelayCommand]
    private void RepackSelectedPartition()
    {
        if (string.IsNullOrWhiteSpace(ProjectRoot) || SelectedPartition is null) return;
        var opts = new RepackOptions(
            ProjectRoot, SelectedPartition.Name, RepackFsType, RepackOutputFormat,
            ErofsCompression, 6, AvbKeyMode, string.Empty, true);
        _ = _core.StartRepack(opts, _settingsPath);
    }

    [RelayCommand]
    private void AutofillSelectedMetadata()
    {
        if (string.IsNullOrWhiteSpace(ProjectRoot) || SelectedPartition is null) return;
        _ = _core.StartAutofillMetadata(ProjectRoot, SelectedPartition.Name);
    }

    private void ApplySummary(ProjectSummary summary)
    {
        ProjectName = summary.ProjectName;
        InputFiles.Clear();
        foreach (var i in summary.InputFiles) InputFiles.Add(i);
        Partitions.Clear();
        foreach (var p in summary.Partitions) Partitions.Add(p);
        OutputFiles.Clear();
        foreach (var o in summary.OutputFiles) OutputFiles.Add(o);
    }
}

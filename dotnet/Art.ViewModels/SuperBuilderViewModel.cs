using System.Collections.ObjectModel;
using System.IO;
using Art.Interop;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;

namespace Art.ViewModels;

public partial class SuperBuilderViewModel : ObservableObject
{
    private readonly ArtCoreClient _core;
    private readonly string _settingsPath;

    [ObservableProperty] private string _outDir = string.Empty;
    [ObservableProperty] private string _groupName = "qti_dynamic_partitions";
    [ObservableProperty] private ulong _deviceSizeGb = 9;
    [ObservableProperty] private bool _sparse = true;
    [ObservableProperty] private bool _abSlots = true;

    public ObservableCollection<string> SelectedImagePaths { get; } = [];

    public SuperBuilderViewModel(ArtCoreClient core, string settingsPath)
    {
        _core = core;
        _settingsPath = settingsPath;
    }

    public void AddImages(IEnumerable<string> paths)
    {
        foreach (var p in paths)
        {
            if (!SelectedImagePaths.Contains(p)) SelectedImagePaths.Add(p);
        }
    }

    [RelayCommand]
    private void ClearImages() => SelectedImagePaths.Clear();

    [RelayCommand]
    private void BuildSuper()
    {
        if (string.IsNullOrWhiteSpace(OutDir) || SelectedImagePaths.Count == 0) return;
        var spec = new SuperBuildSpec(
            OutDir,
            GroupName,
            DeviceSizeGb * 1024UL * 1024UL * 1024UL,
            65536,
            Sparse,
            AbSlots,
            [.. SelectedImagePaths]);
        _ = _core.StartSuperBuild(spec, _settingsPath);
    }
}

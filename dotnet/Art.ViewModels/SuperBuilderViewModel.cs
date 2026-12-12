using System.Collections.ObjectModel;
using System.Collections.Specialized;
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

    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(DeviceSizeGb))]
    [NotifyPropertyChangedFor(nameof(CapacitySummary))]
    private string _deviceSizeGbText = "9";

    [ObservableProperty] private bool _sparse = true;
    [ObservableProperty] private bool _abSlots = true;
    [ObservableProperty] private string _statusHint = string.Empty;

    public ObservableCollection<string> SelectedImagePaths { get; } = [];

    public ulong DeviceSizeGb =>
        ulong.TryParse(DeviceSizeGbText?.Trim(), out var gb) && gb > 0 ? gb : 0;

    public ulong TotalSelectedBytes
    {
        get
        {
            ulong total = 0;
            foreach (var p in SelectedImagePaths)
            {
                try
                {
                    if (File.Exists(p)) total += (ulong)new FileInfo(p).Length;
                }
                catch { }
            }
            return total;
        }
    }

    public string CapacitySummary
    {
        get
        {
            if (SelectedImagePaths.Count == 0)
            {
                return "请先「从 OUT 载入」或「添加镜像」";
            }
            var totalStr = SizeHelper.Format(TotalSelectedBytes);
            var capGb = DeviceSizeGb;
            if (capGb == 0)
            {
                return $"已选合计 {totalStr} · 请输入有效容量 (GB)";
            }
            var capBytes = capGb * 1024UL * 1024UL * 1024UL;
            return TotalSelectedBytes > capBytes
                ? $"已选合计 {totalStr}（超出 {capGb} GB，请调大容量或点「自动估算」）"
                : $"已选合计 {totalStr} / 配置容量 {capGb} GB";
        }
    }

    public SuperBuilderViewModel(ArtCoreClient core, string settingsPath)
    {
        _core = core;
        _settingsPath = settingsPath;
        SelectedImagePaths.CollectionChanged += OnImagesChanged;
    }

    private void OnImagesChanged(object? sender, NotifyCollectionChangedEventArgs e)
    {
        OnPropertyChanged(nameof(TotalSelectedBytes));
        OnPropertyChanged(nameof(CapacitySummary));
    }

    public void AddImages(IEnumerable<string> paths)
    {
        var added = 0;
        foreach (var p in paths)
        {
            if (!string.IsNullOrWhiteSpace(p) && !SelectedImagePaths.Contains(p))
            {
                SelectedImagePaths.Add(p);
                added++;
            }
        }
        StatusHint = added > 0 ? $"已加入 {added} 个子分区镜像" : string.Empty;
    }

    [RelayCommand]
    private void ClearImages()
    {
        SelectedImagePaths.Clear();
        StatusHint = "已清空待合成列表";
    }

    [RelayCommand]
    private void RemoveImage(string? path)
    {
        if (!string.IsNullOrWhiteSpace(path)) SelectedImagePaths.Remove(path);
    }

    [RelayCommand]
    private void AutoEstimateSize()
    {
        var total = TotalSelectedBytes;
        if (total == 0)
        {
            StatusHint = "列表中暂无可估算的镜像文件";
            return;
        }
        // 预留约 15% + 64MB 元数据余量并向上取整到 GB
        var needed = (ulong)(total * 1.15) + 64UL * 1024UL * 1024UL;
        var gb = Math.Max(1UL, (needed + (1UL << 30) - 1) / (1UL << 30));
        DeviceSizeGbText = gb.ToString();
        StatusHint = $"已自动估算建议容量为 {gb} GB";
    }

    [RelayCommand]
    private void LoadFromOutDir()
    {
        if (string.IsNullOrWhiteSpace(OutDir) || !Directory.Exists(OutDir))
        {
            StatusHint = "当前工程尚未生成 OUT 目录，请先打开工程并回包分区";
            return;
        }
        var excluded = new HashSet<string>(StringComparer.OrdinalIgnoreCase)
        {
            "super.img", "boot.img", "init_boot.img", "vendor_boot.img", "dtbo.img", "vbmeta.img", "vbmeta_system.img", "vbmeta_vendor.img"
        };
        var imgs = Directory.EnumerateFiles(OutDir, "*.img")
            .Where(f => !excluded.Contains(Path.GetFileName(f)) && !Path.GetFileName(f).StartsWith("super", StringComparison.OrdinalIgnoreCase))
            .ToList();
        if (imgs.Count == 0)
        {
            StatusHint = "OUT 目录中没有可合成的逻辑分区镜像";
            return;
        }
        AddImages(imgs);
        if (TotalSelectedBytes > DeviceSizeGb * 1024UL * 1024UL * 1024UL)
        {
            AutoEstimateSize();
        }
    }

    [RelayCommand]
    private void BuildSuper()
    {
        if (string.IsNullOrWhiteSpace(OutDir))
        {
            StatusHint = "请先在工作台创建或打开一个工程";
            return;
        }
        if (SelectedImagePaths.Count == 0)
        {
            StatusHint = "请先添加至少一个待合成的子分区镜像";
            return;
        }
        var gb = DeviceSizeGb;
        if (gb == 0)
        {
            StatusHint = "容量 (GB) 必须为正整数";
            return;
        }
        Directory.CreateDirectory(OutDir);
        var group = string.IsNullOrWhiteSpace(GroupName) ? "qti_dynamic_partitions" : GroupName.Trim();
        var spec = new SuperBuildSpec(
            OutDir,
            group,
            gb * 1024UL * 1024UL * 1024UL,
            65536,
            Sparse,
            AbSlots,
            [.. SelectedImagePaths]);
        StatusHint = $"正在合成 super.img（{group}, {gb} GB, {(Sparse ? "Sparse" : "RAW")}, {(AbSlots ? "A/B" : "A-only")}）…";
        _ = _core.StartSuperBuild(spec, _settingsPath);
    }
}

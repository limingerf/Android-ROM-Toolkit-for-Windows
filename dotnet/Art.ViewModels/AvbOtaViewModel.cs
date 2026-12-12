using Art.Interop;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;

namespace Art.ViewModels;

public partial class AvbOtaViewModel : ObservableObject
{
    private readonly ArtCoreClient _core;
    private readonly string _settingsPath;

    [ObservableProperty] private string _imagePath = string.Empty;
    [ObservableProperty] private string _partitionName = "vendor";
    [ObservableProperty] private string _keyMode = "rsa4096";
    [ObservableProperty] private string _customPemPath = string.Empty;
    [ObservableProperty] private bool _generateFec = true;
    [ObservableProperty] private string _footerSummary = "尚未检测";

    [ObservableProperty] private string _inputOtaZip = string.Empty;
    [ObservableProperty] private string _outputOtaZip = string.Empty;
    [ObservableProperty] private string _otaCertPath = string.Empty;
    [ObservableProperty] private string _otaExtraArgs = string.Empty;

    public string[] KeyModes { get; } = ["none", "rsa2048", "rsa4096", "custom"];

    public AvbOtaViewModel(ArtCoreClient core, string settingsPath)
    {
        _core = core;
        _settingsPath = settingsPath;
    }

    partial void OnImagePathChanged(string value)
    {
        if (string.IsNullOrWhiteSpace(value)) return;
        var stem = System.IO.Path.GetFileNameWithoutExtension(value.Trim());
        if (!string.IsNullOrWhiteSpace(stem))
        {
            PartitionName = stem;
        }
    }

    [RelayCommand]
    private void InspectFooter()
    {
        if (string.IsNullOrWhiteSpace(ImagePath)) return;
        try
        {
            var info = _core.InspectAvbFooter(ImagePath);
            FooterSummary = info.HasFooter
                ? $"含 AVB Footer v{info.VersionMajor}.{info.VersionMinor} | 原始大小: {SizeHelper.Format(info.OriginalImageSize)} | vbmeta: {info.VbmetaSize} B"
                : $"未检测到 AVB Footer（文件大小: {SizeHelper.Format(info.OriginalImageSize)}）";
        }
        catch (Exception ex) { FooterSummary = $"检测失败: {ex.Message}"; }
    }

    [RelayCommand]
    private void SignImage()
    {
        if (string.IsNullOrWhiteSpace(ImagePath)) return;
        var req = new AvbSignRequest(ImagePath, PartitionName, KeyMode, CustomPemPath, GenerateFec, true);
        _ = _core.StartAvbSign(req, _settingsPath);
    }

    [RelayCommand]
    private void EraseFooter()
    {
        if (string.IsNullOrWhiteSpace(ImagePath)) return;
        _ = _core.StartAvbEraseFooter(ImagePath);
    }

    [RelayCommand]
    private void PatchOta()
    {
        if (string.IsNullOrWhiteSpace(InputOtaZip) || string.IsNullOrWhiteSpace(OutputOtaZip)) return;
        var extra = OtaExtraArgs.Split(' ', StringSplitOptions.RemoveEmptyEntries).ToList();
        var req = new OtaPatchRequest(InputOtaZip, OutputOtaZip, CustomPemPath, CustomPemPath, OtaCertPath, extra);
        _ = _core.StartOtaPatch(req, _settingsPath);
    }
}

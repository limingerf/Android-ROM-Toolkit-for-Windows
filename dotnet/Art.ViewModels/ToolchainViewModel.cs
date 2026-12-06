using System.Collections.ObjectModel;
using Art.Interop;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;

namespace Art.ViewModels;

public partial class ToolchainViewModel : ObservableObject
{
    private readonly ArtCoreClient _core;
    private readonly string _settingsPath;

    [ObservableProperty] private string _selectedBackend = "native";
    [ObservableProperty] private string _windowsToolsDir = string.Empty;
    [ObservableProperty] private string _coreVersion = "未连接";
    [ObservableProperty] private string _wslStatus = "未知";

    public string[] AvailableBackends { get; } = ["native", "wsl"];
    public ObservableCollection<ToolDiagnostic> Tools { get; } = [];

    public ToolchainViewModel(ArtCoreClient core, string settingsPath)
    {
        _core = core;
        _settingsPath = settingsPath;
        Refresh();
    }

    [RelayCommand]
    private void Refresh()
    {
        try
        {
            CoreVersion = _core.GetCoreVersion();
            var cfg = _core.LoadSettings(_settingsPath).Settings;
            SelectedBackend = cfg.Backend;
            WindowsToolsDir = cfg.WindowsToolsDir;

            var diag = _core.DiagnoseToolchain(_settingsPath);
            WslStatus = diag.WslAvailable ? "WSL 可用" : "未检测到 WSL";
            Tools.Clear();
            foreach (var t in diag.Tools) Tools.Add(t);
        }
        catch (Exception ex) { CoreVersion = $"加载失败: {ex.Message}"; }
    }

    [RelayCommand]
    private void Save()
    {
        var current = _core.LoadSettings(_settingsPath).Settings;
        _core.SaveSettings(_settingsPath, current with { Backend = SelectedBackend, WindowsToolsDir = WindowsToolsDir });
        Refresh();
    }
}

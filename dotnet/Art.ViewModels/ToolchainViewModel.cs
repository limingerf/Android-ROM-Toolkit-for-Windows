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
    [ObservableProperty] private bool _isBusy;

    public string[] AvailableBackends { get; } = ["native", "wsl"];
    public ObservableCollection<ToolDiagnostic> Tools { get; } = [];

    public ToolchainViewModel(ArtCoreClient core, string settingsPath)
    {
        _core = core;
        _settingsPath = settingsPath;
        // Probing the toolchain shells out to wsl.exe and walks 11 binaries on
        // disk; doing that here would block the UI thread for the entire first
        // paint. The page calls RefreshAsync once it is actually shown instead.
    }

    /// <summary>
    /// Runs the blocking probe off the UI thread, then marshals the results
    /// back so the bound collections are touched on the dispatcher only.
    /// </summary>
    public async Task RefreshAsync()
    {
        if (IsBusy) return;
        IsBusy = true;
        try
        {
            var result = await Task.Run(() =>
            {
                var version = _core.GetCoreVersion();
                var cfg = _core.LoadSettings(_settingsPath).Settings;
                var diag = _core.DiagnoseToolchain(_settingsPath);
                return (version, cfg, diag);
            }).ConfigureAwait(true);

            CoreVersion = result.version;
            SelectedBackend = result.cfg.Backend;
            WindowsToolsDir = result.cfg.WindowsToolsDir;
            WslStatus = result.diag.WslAvailable ? "WSL 可用" : "未检测到 WSL";

            Tools.Clear();
            foreach (var t in result.diag.Tools) Tools.Add(t);
        }
        catch (Exception ex) { CoreVersion = $"加载失败: {ex.Message}"; }
        finally { IsBusy = false; }
    }

    [RelayCommand]
    private Task Refresh() => RefreshAsync();

    [RelayCommand]
    private async Task Save()
    {
        try
        {
            var backend = SelectedBackend;
            var toolsDir = WindowsToolsDir;
            await Task.Run(() =>
            {
                var current = _core.LoadSettings(_settingsPath).Settings;
                _core.SaveSettings(_settingsPath, current with { Backend = backend, WindowsToolsDir = toolsDir });
            }).ConfigureAwait(true);
        }
        catch (Exception ex) { CoreVersion = $"保存失败: {ex.Message}"; return; }

        await RefreshAsync();
    }
}

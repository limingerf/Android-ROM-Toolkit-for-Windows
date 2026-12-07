using System.Collections.ObjectModel;
using Art.Interop;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;

namespace Art.ViewModels;

public partial class MainWindowViewModel : ObservableObject
{
    private readonly ArtCoreClient _core;
    private readonly Action<bool> _applyTheme;
    private readonly Action<Action> _dispatchToUi;
    private readonly string _settingsPath;

    [ObservableProperty] private string _applicationTitle = "Android ROM Toolkit (Rust Core)";
    [ObservableProperty] private bool _isDarkTheme;
    [ObservableProperty] private string _statusText = "就绪";
    [ObservableProperty] private int _taskProgress;
    /// <summary>
    /// The console badge reads 空闲 while nothing is running, which is a
    /// different string from the header status pill ("就绪"). Tauri keeps the
    /// two independent, so they are separate properties here too.
    /// </summary>
    [ObservableProperty] private string _consoleStatus = "空闲";
    [ObservableProperty] private ulong _activeTaskId;

    public ObservableCollection<string> LogLines { get; } = [];

    public MainWindowViewModel(
        ArtCoreClient core,
        Action<bool> applyTheme,
        Action<Action> dispatchToUi,
        string settingsPath)
    {
        _core = core;
        _applyTheme = applyTheme;
        _dispatchToUi = dispatchToUi;
        _settingsPath = settingsPath;
        _core.TaskEventReceived += evt => _dispatchToUi(() => HandleTaskEventOnUi(evt));
        LoadInitialSettings();
    }

    private void LoadInitialSettings()
    {
        try
        {
            var res = _core.LoadSettings(_settingsPath);
            IsDarkTheme = string.Equals(res.Settings.Theme, "dark", StringComparison.OrdinalIgnoreCase);
            _applyTheme(IsDarkTheme);
            if (!string.IsNullOrWhiteSpace(res.Warning)) AppendLog($"[WARN] {res.Warning}");
        }
        catch (Exception ex)
        {
            AppendLog($"[WARN] 加载设置失败: {ex.Message}");
        }
    }

    [RelayCommand]
    private void ToggleTheme()
    {
        IsDarkTheme = !IsDarkTheme;
        _applyTheme(IsDarkTheme);
        try
        {
            var current = _core.LoadSettings(_settingsPath).Settings;
            _core.SaveSettings(_settingsPath, current with { Theme = IsDarkTheme ? "dark" : "light" });
        }
        catch (Exception ex) { AppendLog($"[WARN] 保存主题失败: {ex.Message}"); }
    }

    [RelayCommand]
    private void CancelActiveTask()
    {
        if (ActiveTaskId != 0) _core.CancelTask(ActiveTaskId);
    }

    [RelayCommand]
    private void ClearLogs() => LogLines.Clear();

    private void HandleTaskEventOnUi(TaskEvent evt)
    {
        switch (evt.Kind)
        {
            case "started":
                ActiveTaskId = evt.TaskId;
                StatusText = evt.Title ?? "任务运行中...";
                ConsoleStatus = evt.Title ?? "运行中";
                TaskProgress = 0;
                AppendLog($"[INFO] 启动任务 #{evt.TaskId}: {evt.Title}");
                break;
            case "progress":
                TaskProgress = evt.Percent ?? TaskProgress;
                if (!string.IsNullOrWhiteSpace(evt.Stage))
                {
                    StatusText = evt.Stage;
                    ConsoleStatus = evt.Stage;
                }
                break;
            case "log":
                AppendLog($"[{evt.Level ?? "INFO"}] {evt.Message}");
                break;
            case "completed":
                TaskProgress = 100;
                ActiveTaskId = 0;
                ConsoleStatus = "空闲";
                StatusText = evt.Summary ?? "已完成";
                AppendLog($"[OK] {evt.Summary}");
                break;
            case "failed":
                ActiveTaskId = 0;
                ConsoleStatus = "空闲";
                StatusText = $"失败: {evt.Error}";
                AppendLog($"[ERROR] {evt.Error}");
                break;
            case "cancelled":
                ActiveTaskId = 0;
                ConsoleStatus = "空闲";
                StatusText = "任务已取消";
                AppendLog($"[WARN] 任务 #{evt.TaskId} 已取消");
                break;
        }
    }

    public void AppendLog(string line)
    {
        LogLines.Add($"[{DateTime.Now:HH:mm:ss}] {line}");
        while (LogLines.Count > 2000) LogLines.RemoveAt(0);
    }
}

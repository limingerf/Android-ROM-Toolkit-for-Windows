using System.Collections.ObjectModel;
using System.IO;
using Art.Interop;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;

namespace Art.ViewModels;

public sealed record ProjectEntry(
    string Name,
    string FullPath,
    int InputCount,
    int PartitionCount,
    int OutputCount,
    bool IsCurrent);

public partial class SelectableInputItem : ObservableObject
{
    private readonly Action _onSelectionChanged;

    public InputFileItem Item { get; }
    public string Name => Item.Name;
    public string DisplayName => Item.DisplayName;
    public string Format => Item.Format;
    public ulong SizeBytes => Item.SizeBytes;
    public string SizeFormatted => Item.SizeFormatted;
    public string FullPath => Item.FullPath;

    [ObservableProperty] private bool _isSelected;

    public SelectableInputItem(InputFileItem item, bool isSelected, Action onSelectionChanged)
    {
        Item = item;
        _isSelected = isSelected;
        _onSelectionChanged = onSelectionChanged;
    }

    partial void OnIsSelectedChanged(bool value) => _onSelectionChanged();
}

public partial class SelectablePartitionItem : ObservableObject
{
    private readonly Action _onSelectionChanged;

    public PartitionItem Item { get; }
    public string Name => Item.Name;
    public string DetectedFs => Item.DetectedFs;
    public bool HasFsconfig => Item.HasFsconfig;
    public bool HasContexts => Item.HasContexts;
    public string Path => Item.Path;
    public string DisplayLabel => Item.DisplayLabel;
    public string MetadataStatus => Item.MetadataStatus;

    [ObservableProperty] private bool _isSelected;

    public SelectablePartitionItem(PartitionItem item, bool isSelected, Action onSelectionChanged)
    {
        Item = item;
        _isSelected = isSelected;
        _onSelectionChanged = onSelectionChanged;
    }

    partial void OnIsSelectedChanged(bool value) => _onSelectionChanged();
}

public partial class WorkspaceViewModel : ObservableObject, IDisposable
{
    private readonly ArtCoreClient _core;
    private readonly string _settingsPath;
    private readonly Queue<Func<ulong>> _pendingTasks = new();
    private readonly List<FileSystemWatcher> _watchers = [];
    private Timer? _refreshDebounceTimer;
    private Action<Action>? _dispatchToUi;
    private bool _suppressSelectAllSync;
    private bool _disposed;

    public string ProjectsRoot { get; }

    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(HasProject))]
    private string _projectRoot = string.Empty;
    [ObservableProperty] private string _projectName = "未打开工程";
    [ObservableProperty] private string _searchQuery = string.Empty;
    [ObservableProperty] private string _lastError = string.Empty;
    [ObservableProperty] private SelectableInputItem? _selectedInput;
    [ObservableProperty] private SelectablePartitionItem? _selectedPartition;
    [ObservableProperty] private string _repackFsType = "EXT4";
    [ObservableProperty] private string _repackOutputFormat = "raw";
    [ObservableProperty] private string _erofsCompression = "lz4hc";
    [ObservableProperty] private uint _repackBrotliLevel = 6;
    [ObservableProperty] private string _avbKeyMode = "none";
    [ObservableProperty] private string _repackCustomPemPath = string.Empty;
    [ObservableProperty] private bool _repackGenerateFec = true;

    [ObservableProperty] private bool _selectAllInputs;
    [ObservableProperty] private bool _selectAllPartitions;

    public bool HasProject => !string.IsNullOrWhiteSpace(ProjectRoot);

    public int CheckedInputsCount => InputFiles.Count(i => i.IsSelected);
    public int CheckedPartitionsCount => Partitions.Count(p => p.IsSelected);

    public string InputSelectionHint => CheckedInputsCount > 0
        ? $"已勾选 {CheckedInputsCount} 个输入文件，点击右侧按钮将依次批量执行"
        : "勾选多行可批量提取/转换，或直接点击行内「提取」";

    public string UnpackButtonLabel => CheckedInputsCount > 1
        ? $"批量提取 ({CheckedInputsCount})"
        : "提取所选";

    public string PartitionSelectionHint => CheckedPartitionsCount > 0
        ? $"已勾选 {CheckedPartitionsCount} 个分区，点击「回包所选分区」弹出参数配置"
        : "勾选多行可批量回包，或点击行内「回包」配置打包参数";

    public string RepackButtonLabel => CheckedPartitionsCount > 1
        ? $"批量回包 ({CheckedPartitionsCount})"
        : "回包所选分区";

    public string[] FsTypes { get; } = ["EXT4", "EROFS", "F2FS", "BOOT"];
    public string[] OutputFormats { get; } = ["raw", "sparse", "dat", "dat.br"];
    public string[] ErofsCompressions { get; } = ["lz4hc", "zstd", "none"];
    public string[] AvbKeyModes { get; } = ["none", "rsa4096", "rsa2048", "custom"];

    public ObservableCollection<ProjectEntry> Projects { get; } = [];
    public ObservableCollection<ProjectEntry> FilteredProjects { get; } = [];
    public ObservableCollection<SelectableInputItem> InputFiles { get; } = [];
    public ObservableCollection<SelectablePartitionItem> Partitions { get; } = [];
    public ObservableCollection<OutputFileItem> OutputFiles { get; } = [];

    public WorkspaceViewModel(ArtCoreClient core, string settingsPath)
    {
        _core = core;
        _settingsPath = settingsPath;
        ProjectsRoot = System.IO.Path.Combine(AppContext.BaseDirectory, "projects");
        try { Directory.CreateDirectory(ProjectsRoot); } catch { }
        TryRestoreLastProject();
    }

    public void SetUiDispatcher(Action<Action> dispatchToUi)
    {
        _dispatchToUi = dispatchToUi;
        RebuildWatchers();
    }

    partial void OnSearchQueryChanged(string value) => ApplyProjectFilter();

    partial void OnSelectAllInputsChanged(bool value)
    {
        if (_suppressSelectAllSync) return;
        _suppressSelectAllSync = true;
        foreach (var item in InputFiles) item.IsSelected = value;
        _suppressSelectAllSync = false;
        NotifyInputSelectionProperties();
    }

    partial void OnSelectAllPartitionsChanged(bool value)
    {
        if (_suppressSelectAllSync) return;
        _suppressSelectAllSync = true;
        foreach (var item in Partitions) item.IsSelected = value;
        _suppressSelectAllSync = false;
        NotifyPartitionSelectionProperties();
    }

    partial void OnSelectedPartitionChanged(SelectablePartitionItem? value)
    {
        if (value is null) return;
        ApplyRecommendedFsForPartition(value.DetectedFs);
    }

    public void ApplyRecommendedFsForPartition(string detectedFs)
    {
        var fs = (detectedFs ?? string.Empty).ToUpperInvariant();
        if (fs == "VENDOR_BOOT") fs = "BOOT";
        if (FsTypes.Contains(fs))
        {
            RepackFsType = fs;
        }
    }

    private void OnSingleInputCheckedChanged()
    {
        if (_suppressSelectAllSync) return;
        _suppressSelectAllSync = true;
        SelectAllInputs = InputFiles.Count > 0 && InputFiles.All(i => i.IsSelected);
        _suppressSelectAllSync = false;
        NotifyInputSelectionProperties();
    }

    private void OnSinglePartitionCheckedChanged()
    {
        if (_suppressSelectAllSync) return;
        _suppressSelectAllSync = true;
        SelectAllPartitions = Partitions.Count > 0 && Partitions.All(p => p.IsSelected);
        _suppressSelectAllSync = false;
        NotifyPartitionSelectionProperties();
    }

    private void NotifyInputSelectionProperties()
    {
        OnPropertyChanged(nameof(CheckedInputsCount));
        OnPropertyChanged(nameof(InputSelectionHint));
        OnPropertyChanged(nameof(UnpackButtonLabel));
    }

    private void NotifyPartitionSelectionProperties()
    {
        OnPropertyChanged(nameof(CheckedPartitionsCount));
        OnPropertyChanged(nameof(PartitionSelectionHint));
        OnPropertyChanged(nameof(RepackButtonLabel));
    }

    private void TryRestoreLastProject()
    {
        try
        {
            var lastDir = _core.LoadSettings(_settingsPath).Settings.LastProjectDir;
            if (!string.IsNullOrWhiteSpace(lastDir) && Directory.Exists(lastDir))
            {
                ProjectRoot = lastDir;
                ApplySummary(_core.ScanProject(lastDir));
            }
        }
        catch { }

        RefreshProjectList();

        if (!HasProject && Projects.Count > 0)
        {
            SelectProject(Projects[0]);
        }
    }

    private void RebuildWatchers()
    {
        foreach (var w in _watchers)
        {
            try { w.EnableRaisingEvents = false; w.Dispose(); } catch { }
        }
        _watchers.Clear();
        if (_disposed || _dispatchToUi is null) return;

        void WatchDir(string dir, bool includeSubdirs = false)
        {
            if (string.IsNullOrWhiteSpace(dir) || !Directory.Exists(dir)) return;
            try
            {
                var w = new FileSystemWatcher(dir)
                {
                    IncludeSubdirectories = includeSubdirs,
                    NotifyFilter = NotifyFilters.FileName | NotifyFilters.DirectoryName | NotifyFilters.Size | NotifyFilters.LastWrite,
                    EnableRaisingEvents = true
                };
                FileSystemEventHandler onFs = (_, _) => ScheduleAutoRefresh();
                RenamedEventHandler onRen = (_, _) => ScheduleAutoRefresh();
                w.Created += onFs;
                w.Deleted += onFs;
                w.Changed += onFs;
                w.Renamed += onRen;
                _watchers.Add(w);
            }
            catch { }
        }

        WatchDir(ProjectsRoot, includeSubdirs: false);
        if (!string.IsNullOrWhiteSpace(ProjectRoot) && Directory.Exists(ProjectRoot))
        {
            WatchDir(System.IO.Path.Combine(ProjectRoot, "INPUT"), includeSubdirs: false);
            WatchDir(System.IO.Path.Combine(ProjectRoot, "WORKSPACE"), includeSubdirs: false);
            WatchDir(System.IO.Path.Combine(ProjectRoot, "OUT"), includeSubdirs: false);
        }
    }

    private void ScheduleAutoRefresh()
    {
        if (_disposed || _dispatchToUi is null) return;
        _refreshDebounceTimer?.Dispose();
        _refreshDebounceTimer = new Timer(_ =>
        {
            if (_disposed) return;
            _dispatchToUi?.Invoke(() =>
            {
                if (_disposed) return;
                RefreshProjectCommand.Execute(null);
            });
        }, null, 350, Timeout.Infinite);
    }

    public void RefreshProjectList()
    {
        Projects.Clear();
        try
        {
            Directory.CreateDirectory(ProjectsRoot);
            var dirs = new DirectoryInfo(ProjectsRoot)
                .GetDirectories()
                .OrderByDescending(d => d.LastWriteTimeUtc);

            foreach (var dir in dirs)
            {
                var inputDir = System.IO.Path.Combine(dir.FullName, "INPUT");
                var wsDir = System.IO.Path.Combine(dir.FullName, "WORKSPACE");
                var outDir = System.IO.Path.Combine(dir.FullName, "OUT");

                var inputCount = Directory.Exists(inputDir) ? Directory.GetFiles(inputDir).Length : 0;
                var partCount = Directory.Exists(wsDir)
                    ? Directory.GetDirectories(wsDir).Count(d => !string.Equals(System.IO.Path.GetFileName(d), "config", StringComparison.OrdinalIgnoreCase))
                    : 0;
                var outCount = Directory.Exists(outDir) ? Directory.GetFiles(outDir).Length : 0;
                var isCurrent = !string.IsNullOrWhiteSpace(ProjectRoot) &&
                                string.Equals(System.IO.Path.GetFullPath(dir.FullName), System.IO.Path.GetFullPath(ProjectRoot), StringComparison.OrdinalIgnoreCase);

                Projects.Add(new ProjectEntry(dir.Name, dir.FullName, inputCount, partCount, outCount, isCurrent));
            }
        }
        catch (Exception ex)
        {
            LastError = $"扫描私有工程目录失败: {ex.Message}";
        }

        ApplyProjectFilter();
    }

    private void ApplyProjectFilter()
    {
        FilteredProjects.Clear();
        var q = SearchQuery.Trim();
        foreach (var p in Projects)
        {
            if (string.IsNullOrEmpty(q) || p.Name.Contains(q, StringComparison.OrdinalIgnoreCase))
            {
                FilteredProjects.Add(p);
            }
        }
    }

    public (bool Ok, string Error) CreateNamedProject(string rawName)
    {
        var name = (rawName ?? string.Empty).Trim();
        if (string.IsNullOrWhiteSpace(name))
        {
            return (false, "请输入工程名称");
        }
        if (name is "." or ".." || name.IndexOfAny(System.IO.Path.GetInvalidFileNameChars()) >= 0 || name.Contains('/') || name.Contains('\\'))
        {
            return (false, "工程名称包含非法字符，建议使用英文、数字、下划线或短横线");
        }

        var targetDir = System.IO.Path.Combine(ProjectsRoot, name);
        if (Directory.Exists(targetDir))
        {
            return (false, $"工程 \"{name}\" 已存在，请更换名称或直接切换");
        }

        OpenOrInitProject(targetDir);
        if (!string.IsNullOrWhiteSpace(LastError))
        {
            return (false, LastError);
        }
        return (true, string.Empty);
    }

    public void SelectProject(ProjectEntry entry)
    {
        if (entry is null || !Directory.Exists(entry.FullPath)) return;
        OpenOrInitProject(entry.FullPath);
    }

    public (bool Ok, string Error) DeleteProject(ProjectEntry entry)
    {
        if (entry is null) return (false, "无效工程");
        try
        {
            var rootFull = System.IO.Path.GetFullPath(ProjectsRoot).TrimEnd(System.IO.Path.DirectorySeparatorChar) + System.IO.Path.DirectorySeparatorChar;
            var targetFull = System.IO.Path.GetFullPath(entry.FullPath);
            if (!targetFull.StartsWith(rootFull, StringComparison.OrdinalIgnoreCase))
            {
                return (false, "只能删除应用私有目录内的工程");
            }

            if (Directory.Exists(targetFull))
            {
                Directory.Delete(targetFull, recursive: true);
            }

            var wasCurrent = !string.IsNullOrWhiteSpace(ProjectRoot) &&
                             string.Equals(System.IO.Path.GetFullPath(ProjectRoot), targetFull, StringComparison.OrdinalIgnoreCase);

            if (wasCurrent)
            {
                ProjectRoot = string.Empty;
                ProjectName = "未打开工程";
                InputFiles.Clear();
                Partitions.Clear();
                OutputFiles.Clear();
                RebuildWatchers();
            }

            RefreshProjectList();
            if (wasCurrent && Projects.Count > 0)
            {
                SelectProject(Projects[0]);
            }
            return (true, string.Empty);
        }
        catch (Exception ex)
        {
            LastError = $"删除工程失败: {ex.Message}";
            return (false, LastError);
        }
    }

    public void OpenOrInitProject(string folderPath)
    {
        if (string.IsNullOrWhiteSpace(folderPath)) return;
        ProjectRoot = folderPath.Trim();
        InitOrOpenProject();
    }

    [RelayCommand]
    private void InitOrOpenProject()
    {
        if (string.IsNullOrWhiteSpace(ProjectRoot)) return;
        try
        {
            LastError = string.Empty;
            var summary = _core.CreateProject(ProjectRoot);
            ApplySummary(summary);
            try
            {
                var current = _core.LoadSettings(_settingsPath).Settings;
                _core.SaveSettings(_settingsPath, current with { LastProjectDir = ProjectRoot });
            }
            catch { }
            RefreshProjectList();
            RebuildWatchers();
        }
        catch (Exception ex)
        {
            LastError = $"打开/初始化工程失败: {ex.Message}";
        }
    }

    [RelayCommand]
    private void RefreshProject()
    {
        RefreshProjectList();
        if (string.IsNullOrWhiteSpace(ProjectRoot)) return;
        try
        {
            LastError = string.Empty;
            ApplySummary(_core.ScanProject(ProjectRoot));
            RefreshProjectList();
        }
        catch (Exception ex)
        {
            LastError = $"扫描工程失败: {ex.Message}";
        }
    }

    private void EnqueueTasks(IEnumerable<Func<ulong>> tasks)
    {
        var list = tasks.ToList();
        if (list.Count == 0) return;
        var wasEmpty = _pendingTasks.Count == 0;
        foreach (var t in list) _pendingTasks.Enqueue(t);
        if (wasEmpty)
        {
            TryRunNextQueuedTask();
        }
    }

    public void TryRunNextQueuedTask()
    {
        if (_pendingTasks.Count == 0) return;
        var next = _pendingTasks.Dequeue();
        try
        {
            _ = next();
        }
        catch (Exception ex)
        {
            LastError = $"启动批量任务失败: {ex.Message}";
            _pendingTasks.Clear();
        }
    }

    public void ClearPendingQueue() => _pendingTasks.Clear();

    public void ImportFile(string sourcePath)
    {
        if (string.IsNullOrWhiteSpace(ProjectRoot) || string.IsNullOrWhiteSpace(sourcePath)) return;
        _ = _core.StartImportFile(ProjectRoot, sourcePath);
    }

    public void ImportFiles(IEnumerable<string> sourcePaths)
    {
        if (string.IsNullOrWhiteSpace(ProjectRoot)) return;
        var valid = sourcePaths.Where(p => !string.IsNullOrWhiteSpace(p) && File.Exists(p)).ToList();
        if (valid.Count == 0) return;
        EnqueueTasks(valid.Select(p => (Func<ulong>)(() => _core.StartImportFile(ProjectRoot, p))));
    }

    public List<SelectableInputItem> GetTargetInputs()
    {
        var checkedItems = InputFiles.Where(i => i.IsSelected).ToList();
        if (checkedItems.Count > 0) return checkedItems;
        return SelectedInput is not null ? [SelectedInput] : [];
    }

    public List<SelectablePartitionItem> GetTargetPartitions()
    {
        var checkedItems = Partitions.Where(p => p.IsSelected).ToList();
        if (checkedItems.Count > 0) return checkedItems;
        return SelectedPartition is not null ? [SelectedPartition] : [];
    }

    [RelayCommand]
    private void UnpackSelectedInput()
    {
        if (string.IsNullOrWhiteSpace(ProjectRoot)) return;
        var targets = GetTargetInputs();
        if (targets.Count == 0) return;
        EnqueueTasks(targets.Select(t => (Func<ulong>)(() => _core.StartUnpack(ProjectRoot, t.FullPath, _settingsPath))));
    }

    public bool UnpackByBatchType(string batchType)
    {
        if (string.IsNullOrWhiteSpace(ProjectRoot) || InputFiles.Count == 0) return false;
        var matches = InputFiles.Where(f => MatchesBatchType(f.Item, batchType)).ToList();
        if (matches.Count == 0) return false;
        SelectedInput = matches[0];
        EnqueueTasks(matches.Select(m => (Func<ulong>)(() => _core.StartUnpack(ProjectRoot, m.FullPath, _settingsPath))));
        return true;
    }

    private static bool MatchesBatchType(InputFileItem item, string batchType)
    {
        var fmt = item.Format.ToUpperInvariant();
        var name = item.Name.ToLowerInvariant();
        return batchType switch
        {
            "Payload.bin" => fmt == "PAYLOAD" || name == "payload.bin",
            "new.dat" => fmt == "NEW.DAT" || name.EndsWith(".new.dat"),
            "new.dat.br" => fmt == "DAT.BR" || name.EndsWith(".new.dat.br"),
            "super.img" => fmt == "SUPER" || name.StartsWith("super"),
            _ => fmt is "EXT4" or "EROFS" or "F2FS" or "SPARSE" or "BOOT" or "VENDOR_BOOT" or "RAW"
        };
    }

    [RelayCommand]
    private void ConvertSelectedToSparse() => ConvertSelectedImage(toSparse: true);

    [RelayCommand]
    private void ConvertSelectedToRaw() => ConvertSelectedImage(toSparse: false);

    private void ConvertSelectedImage(bool toSparse)
    {
        if (string.IsNullOrWhiteSpace(ProjectRoot)) return;
        var targets = GetTargetInputs();
        if (targets.Count == 0) return;
        var outDir = System.IO.Path.Combine(ProjectRoot, "OUT");
        Directory.CreateDirectory(outDir);
        var suffix = toSparse ? "_sparse.img" : "_raw.img";
        EnqueueTasks(targets.Select(t => (Func<ulong>)(() =>
        {
            var outPath = System.IO.Path.Combine(outDir, System.IO.Path.GetFileNameWithoutExtension(t.Name) + suffix);
            return _core.StartSparseConvert(t.FullPath, outPath, toSparse);
        })));
    }

    public void StartRepackPartitions(IReadOnlyList<SelectablePartitionItem> targets)
    {
        if (string.IsNullOrWhiteSpace(ProjectRoot) || targets.Count == 0) return;
        var fs = RepackFsType;
        var fmt = RepackOutputFormat;
        var erofsComp = ErofsCompression;
        var brotli = RepackBrotliLevel;
        var avbMode = AvbKeyMode;
        var pem = RepackCustomPemPath ?? string.Empty;
        var fec = RepackGenerateFec;

        EnqueueTasks(targets.Select(t => (Func<ulong>)(() =>
        {
            // 批量回包时若目标本身是 BOOT/VENDOR_BOOT 而全局选择了普通 FS，则保留其 BOOT 类型
            var effectiveFs = targets.Count > 1 &&
                              (t.DetectedFs.Equals("BOOT", StringComparison.OrdinalIgnoreCase) ||
                               t.DetectedFs.Equals("VENDOR_BOOT", StringComparison.OrdinalIgnoreCase))
                ? "BOOT"
                : fs;
            var opts = new RepackOptions(
                ProjectRoot, t.Name, effectiveFs, fmt,
                erofsComp, brotli, avbMode, pem, fec);
            return _core.StartRepack(opts, _settingsPath);
        })));
    }

    [RelayCommand]
    private void RepackSelectedPartition()
    {
        var targets = GetTargetPartitions();
        StartRepackPartitions(targets);
    }

    [RelayCommand]
    private void AutofillSelectedMetadata()
    {
        if (string.IsNullOrWhiteSpace(ProjectRoot)) return;
        var targets = GetTargetPartitions();
        if (targets.Count == 0) return;
        EnqueueTasks(targets.Select(t => (Func<ulong>)(() => _core.StartAutofillMetadata(ProjectRoot, t.Name))));
    }

    private void ApplySummary(ProjectSummary summary)
    {
        ProjectName = summary.ProjectName;

        var checkedInputs = InputFiles.Where(i => i.IsSelected).Select(i => i.FullPath).ToHashSet(StringComparer.OrdinalIgnoreCase);
        var selectedInputPath = SelectedInput?.FullPath;

        var checkedParts = Partitions.Where(p => p.IsSelected).Select(p => p.Name).ToHashSet(StringComparer.OrdinalIgnoreCase);
        var selectedPartName = SelectedPartition?.Name;

        _suppressSelectAllSync = true;
        InputFiles.Clear();
        foreach (var i in summary.InputFiles)
        {
            InputFiles.Add(new SelectableInputItem(i, checkedInputs.Contains(i.FullPath), OnSingleInputCheckedChanged));
        }
        SelectedInput = selectedInputPath is null
            ? null
            : InputFiles.FirstOrDefault(i => string.Equals(i.FullPath, selectedInputPath, StringComparison.OrdinalIgnoreCase));
        SelectAllInputs = InputFiles.Count > 0 && InputFiles.All(i => i.IsSelected);

        Partitions.Clear();
        foreach (var p in summary.Partitions)
        {
            Partitions.Add(new SelectablePartitionItem(p, checkedParts.Contains(p.Name), OnSinglePartitionCheckedChanged));
        }
        SelectedPartition = selectedPartName is null
            ? null
            : Partitions.FirstOrDefault(p => string.Equals(p.Name, selectedPartName, StringComparison.OrdinalIgnoreCase));
        SelectAllPartitions = Partitions.Count > 0 && Partitions.All(p => p.IsSelected);
        _suppressSelectAllSync = false;

        NotifyInputSelectionProperties();
        NotifyPartitionSelectionProperties();

        OutputFiles.Clear();
        foreach (var o in summary.OutputFiles) OutputFiles.Add(o);
    }

    public void Dispose()
    {
        _disposed = true;
        _refreshDebounceTimer?.Dispose();
        foreach (var w in _watchers)
        {
            try { w.Dispose(); } catch { }
        }
        _watchers.Clear();
    }
}

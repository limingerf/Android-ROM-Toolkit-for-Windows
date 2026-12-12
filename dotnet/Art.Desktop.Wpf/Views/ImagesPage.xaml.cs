using System.Diagnostics;
using System.IO;
using System.Windows;
using System.Windows.Controls;
using Art.ViewModels;
using Microsoft.Win32;

namespace Art.Desktop.Shell.Views;

/// <summary>
/// The image pipeline page: one segmented pill bar that swaps between three
/// full panels (INPUT files, WORKSPACE partitions, SUPER assembly).
/// </summary>
public partial class ImagesPage : Page
{
    private readonly WorkspaceViewModel _vm;
    private readonly SuperBuilderViewModel _superVm;
    private int _pendingStage = -1;

    public ImagesPage(WorkspaceViewModel viewModel, SuperBuilderViewModel superViewModel)
    {
        _vm = viewModel;
        _superVm = superViewModel;
        DataContext = viewModel;
        InitializeComponent();

        // The super stage edits super-builder state, not workspace state.
        SuperPanel.DataContext = superViewModel;

        Loaded += (_, _) =>
        {
            SyncSuperOutDir();
            _vm.RefreshProjectCommand.Execute(null);
            var stage = _pendingStage >= 0
                ? _pendingStage
                : StageWorkspace.IsChecked == true ? 1 : StageSuper.IsChecked == true ? 2 : 0;
            _pendingStage = -1;
            ApplyStageRadio(stage);
            ShowStage(stage);
        };
    }

    public void SelectStage(int stage)
    {
        var clamped = Math.Clamp(stage, 0, 2);
        if (!IsLoaded)
        {
            _pendingStage = clamped;
            return;
        }
        ApplyStageRadio(clamped);
        ShowStage(clamped);
    }

    private void ApplyStageRadio(int index)
    {
        if (StageInput is null || StageWorkspace is null || StageSuper is null) return;
        StageInput.IsChecked = index == 0;
        StageWorkspace.IsChecked = index == 1;
        StageSuper.IsChecked = index == 2;
    }

    private void SyncSuperOutDir()
    {
        if (!string.IsNullOrWhiteSpace(_vm.ProjectRoot))
        {
            _superVm.OutDir = Path.Combine(_vm.ProjectRoot, "OUT");
        }
    }

    private void ShowStage(int index)
    {
        if (InputPanel is null || WorkspacePanel is null || SuperPanel is null) return;

        InputPanel.Visibility = index == 0 ? Visibility.Visible : Visibility.Collapsed;
        WorkspacePanel.Visibility = index == 1 ? Visibility.Visible : Visibility.Collapsed;
        SuperPanel.Visibility = index == 2 ? Visibility.Visible : Visibility.Collapsed;

        if (index == 2)
        {
            SyncSuperOutDir();
        }
    }

    private void OnStageChanged(object sender, RoutedEventArgs e)
    {
        if (sender is not RadioButton radio) return;
        var idx = int.TryParse(radio.Tag?.ToString(), out var index) ? index : 0;
        ShowStage(idx);
        if (IsLoaded && !string.IsNullOrWhiteSpace(_vm.ProjectRoot))
        {
            _vm.RefreshProjectCommand.Execute(null);
        }
    }

    private void OnBatchExtractClick(object sender, RoutedEventArgs e)
    {
        var selectedType = (BatchTypeBox.SelectedItem as ComboBoxItem)?.Content?.ToString() ?? string.Empty;
        _vm.UnpackByBatchType(selectedType);
    }

    private void OnRowExtract(object sender, RoutedEventArgs e)
    {
        if (sender is FrameworkElement { Tag: SelectableInputItem item })
        {
            _vm.SelectedInput = item;
            if (!string.IsNullOrWhiteSpace(_vm.ProjectRoot))
            {
                // 行内「提取」仅提取当前行，不干扰多选勾选
                var prevChecked = _vm.InputFiles.Where(i => i.IsSelected).ToList();
                foreach (var x in prevChecked) x.IsSelected = false;
                _vm.UnpackSelectedInputCommand.Execute(null);
                foreach (var x in prevChecked) x.IsSelected = true;
            }
            return;
        }
        _vm.UnpackSelectedInputCommand.Execute(null);
    }

    private void OnRowRepack(object sender, RoutedEventArgs e)
    {
        if (sender is FrameworkElement { Tag: SelectablePartitionItem item })
        {
            _vm.SelectedPartition = item;
            ShowRepackDialogAndStart([item]);
        }
    }

    private void OnRepackSelectedClick(object sender, RoutedEventArgs e)
    {
        var targets = _vm.GetTargetPartitions();
        if (targets.Count == 0)
        {
            MessageBox.Show("请先勾选或选中至少一个要回包的分区。", "提示", MessageBoxButton.OK, MessageBoxImage.Information);
            return;
        }
        ShowRepackDialogAndStart(targets);
    }

    private void ShowRepackDialogAndStart(IReadOnlyList<SelectablePartitionItem> targets)
    {
        if (targets.Count == 0) return;
        var dlg = new RepackDialog(_vm, targets) { Owner = Window.GetWindow(this) };
        if (dlg.ShowDialog() == true)
        {
            _vm.StartRepackPartitions(targets);
        }
    }

    private void OnRemoveSuperImageClick(object sender, RoutedEventArgs e)
    {
        if (sender is FrameworkElement { Tag: string path })
        {
            _superVm.RemoveImageCommand.Execute(path);
        }
    }

    private void OnAddSuperImagesClick(object sender, RoutedEventArgs e)
    {
        SyncSuperOutDir();
        var dlg = new OpenFileDialog
        {
            Title = "选择要加入 Super 的分区镜像",
            Filter = "分区镜像|*.img;*.bin|All Files|*.*",
            Multiselect = true
        };
        if (dlg.ShowDialog() != true) return;
        _superVm.AddImages(dlg.FileNames);
    }

    private void OnClearSuperImagesClick(object sender, RoutedEventArgs e) =>
        _superVm.ClearImagesCommand.Execute(null);

    private void OnImportFileClick(object sender, RoutedEventArgs e) => PickAndImport(
        "选择要导入的 ROM / 镜像文件",
        "Android ROM / Image|*.zip;*.bin;*.img;*.br;*.dat;*.win|All Files|*.*",
        multiselect: true);

    private void OnImportRomZipClick(object sender, RoutedEventArgs e) => PickAndImport(
        "选择 ROM ZIP",
        "ROM ZIP|*.zip|All Files|*.*",
        multiselect: false);

    private void PickAndImport(string title, string filter, bool multiselect)
    {
        var dlg = new OpenFileDialog { Title = title, Filter = filter, Multiselect = multiselect };
        if (dlg.ShowDialog() != true) return;
        if (dlg.FileNames.Length > 1)
        {
            _vm.ImportFiles(dlg.FileNames);
        }
        else if (dlg.FileNames.Length == 1)
        {
            _vm.ImportFile(dlg.FileName);
        }
    }

    private void OnOpenWorkspaceDirClick(object sender, RoutedEventArgs e)
    {
        if (string.IsNullOrWhiteSpace(_vm.ProjectRoot)) return;
        var wsDir = Path.Combine(_vm.ProjectRoot, "WORKSPACE");
        if (!Directory.Exists(wsDir)) return;
        Process.Start(new ProcessStartInfo { FileName = wsDir, UseShellExecute = true });
    }

    private void OnOpenOutputClick(object sender, RoutedEventArgs e)
    {
        if (string.IsNullOrWhiteSpace(_vm.ProjectRoot)) return;
        var outDir = Path.Combine(_vm.ProjectRoot, "OUT");
        if (!Directory.Exists(outDir)) return;
        Process.Start(new ProcessStartInfo { FileName = outDir, UseShellExecute = true });
    }
}

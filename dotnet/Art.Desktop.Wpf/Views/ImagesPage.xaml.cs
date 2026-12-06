using System.Windows;
using System.Windows.Controls;
using Art.Interop;
using Art.ViewModels;
using Microsoft.Win32;

namespace Art.Desktop.Shell.Views;

/// <summary>
/// The image pipeline page: one segmented pill bar that swaps between three
/// full panels (INPUT files, WORKSPACE partitions, SUPER assembly), mirroring
/// the Tauri "#page-images" page.
/// </summary>
public partial class ImagesPage : Page
{
    private readonly WorkspaceViewModel _vm;
    private readonly SuperBuilderViewModel _superVm;

    public ImagesPage(WorkspaceViewModel viewModel, SuperBuilderViewModel superViewModel)
    {
        _vm = viewModel;
        _superVm = superViewModel;
        DataContext = viewModel;
        InitializeComponent();

        // The super stage edits super-builder state, not workspace state.
        SuperPanel.DataContext = superViewModel;

        Loaded += (_, _) => ShowStage(0);
    }

    /// <summary>
    /// Each pipeline stage owns a whole panel (header + table + footer), because
    /// the Tauri page swaps the entire sub-view rather than only the table body.
    /// </summary>
    private void ShowStage(int index)
    {
        if (InputPanel is null || WorkspacePanel is null || SuperPanel is null) return;

        InputPanel.Visibility = index == 0 ? Visibility.Visible : Visibility.Collapsed;
        WorkspacePanel.Visibility = index == 1 ? Visibility.Visible : Visibility.Collapsed;
        SuperPanel.Visibility = index == 2 ? Visibility.Visible : Visibility.Collapsed;
    }

    private void OnStageChanged(object sender, RoutedEventArgs e)
    {
        // The Checked event also fires during InitializeComponent, before the
        // panels on the far side of the XAML exist.
        if (sender is not RadioButton radio) return;
        ShowStage(int.TryParse(radio.Tag?.ToString(), out var index) ? index : 0);
    }

    private void OnSelectAllChecked(object sender, RoutedEventArgs e)
    {
        // Checkbox churn happens during load; only act once the collections exist.
        if (!IsLoaded || _vm is null) return;
        if (sender is not CheckBox box || box.IsChecked != true) return;
        _vm.SelectedInput ??= _vm.InputFiles.FirstOrDefault();
    }

    private void OnRowExtract(object sender, RoutedEventArgs e)
    {
        if (sender is FrameworkElement { Tag: InputFileItem item })
        {
            _vm.SelectedInput = item;
        }
        _vm.UnpackSelectedInputCommand.Execute(null);
    }

    private void OnConvertRawClick(object sender, RoutedEventArgs e)
    {
        _vm.RepackOutputFormat = "raw";
        _vm.ConvertSelectedSparseCommand.Execute(null);
    }

    private void OnAddSuperImagesClick(object sender, RoutedEventArgs e)
    {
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
        "Android ROM / Image|*.zip;*.bin;*.img;*.br;*.dat;*.win|All Files|*.*");

    private void OnImportRomZipClick(object sender, RoutedEventArgs e) => PickAndImport(
        "选择 ROM ZIP",
        "ROM ZIP|*.zip|All Files|*.*");

    private void PickAndImport(string title, string filter)
    {
        var dlg = new OpenFileDialog { Title = title, Filter = filter };
        if (dlg.ShowDialog() == true) _vm.ImportFile(dlg.FileName);
    }

    private void OnOpenOutputClick(object sender, RoutedEventArgs e)
    {
        // OUT lives under the project root; without a project there is nothing to open.
        if (string.IsNullOrWhiteSpace(_vm.ProjectRoot)) return;
        var outDir = System.IO.Path.Combine(_vm.ProjectRoot, "OUT");
        if (!System.IO.Directory.Exists(outDir)) return;
        System.Diagnostics.Process.Start(new System.Diagnostics.ProcessStartInfo
        {
            FileName = outDir,
            UseShellExecute = true
        });
    }
}

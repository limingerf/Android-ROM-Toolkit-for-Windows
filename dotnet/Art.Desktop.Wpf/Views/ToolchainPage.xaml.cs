using System.IO;
using System.Windows;
using System.Windows.Controls;
using Art.ViewModels;
using Microsoft.Win32;

namespace Art.Desktop.Shell.Views;

public partial class ToolchainPage : Page
{
    private readonly ToolchainViewModel _vm;
    private bool _loadedOnce;

    public ToolchainPage(ToolchainViewModel viewModel)
    {
        _vm = viewModel;
        DataContext = viewModel;
        InitializeComponent();

        // The probe shells out to wsl.exe and stats 12 binaries. Kick it off
        // only once the page is actually on screen so navigating to it never
        // freezes the shell.
        Loaded += async (_, _) =>
        {
            if (_loadedOnce) return;
            _loadedOnce = true;
            await _vm.RefreshAsync();
        };
    }

    private void OnBrowseToolsDirClick(object sender, RoutedEventArgs e)
    {
        var dlg = new OpenFolderDialog
        {
            Title = "选择 Windows 原生工具链目录 (bin-win-amd64)",
            InitialDirectory = Directory.Exists(_vm.WindowsToolsDir) ? _vm.WindowsToolsDir : string.Empty
        };
        if (dlg.ShowDialog() == true)
        {
            _vm.WindowsToolsDir = dlg.FolderName;
        }
    }
}

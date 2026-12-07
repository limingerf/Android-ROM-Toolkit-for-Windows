using System.Windows.Controls;
using Art.ViewModels;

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

        // The probe shells out to wsl.exe and stats 11 binaries. Kick it off
        // only once the page is actually on screen so navigating to it never
        // freezes the shell.
        Loaded += async (_, _) =>
        {
            if (_loadedOnce) return;
            _loadedOnce = true;
            await _vm.RefreshAsync();
        };
    }
}

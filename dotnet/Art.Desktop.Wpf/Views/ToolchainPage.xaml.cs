using System.Windows.Controls;
using Art.ViewModels;

namespace Art.Desktop.Shell.Views;

public partial class ToolchainPage : Page
{
    public ToolchainPage(ToolchainViewModel viewModel)
    {
        DataContext = viewModel;
        InitializeComponent();
    }
}

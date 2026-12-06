using System.Windows.Controls;
using Art.ViewModels;

namespace Art.Desktop.Shell.Views;

public partial class AvbOtaPage : Page
{
    public AvbOtaPage(AvbOtaViewModel viewModel)
    {
        DataContext = viewModel;
        InitializeComponent();
    }
}

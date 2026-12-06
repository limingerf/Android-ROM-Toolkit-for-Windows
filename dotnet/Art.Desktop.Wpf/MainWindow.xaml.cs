using Art.Desktop.Shell.Views;
using Art.ViewModels;
using Wpf.Ui.Controls;

namespace Art.Desktop.Shell;

public partial class MainWindow : FluentWindow
{
    public MainWindow(MainWindowViewModel viewModel, IServiceProvider services)
    {
        DataContext = viewModel;
        InitializeComponent();
        RootNavigation.SetServiceProvider(services);
        Loaded += (_, _) => RootNavigation.Navigate(typeof(WorkspacePage));
    }
}

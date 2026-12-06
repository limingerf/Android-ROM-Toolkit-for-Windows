using System.Windows;
using System.Windows.Controls;
using Art.ViewModels;

namespace Art.Desktop.Shell.Views;

public partial class WorkspacePage : Page
{
    private readonly WorkspaceViewModel _vm;
    private Action? _navigateToImages;

    public WorkspacePage(WorkspaceViewModel viewModel)
    {
        _vm = viewModel;
        DataContext = viewModel;
        InitializeComponent();
    }

    /// <summary>
    /// The shell owns navigation, so the "进入" action asks it to switch to the
    /// image pipeline rather than opening a second window.
    /// </summary>
    public void SetNavigator(Action navigateToImages) => _navigateToImages = navigateToImages;

    private void OnEnterProjectClick(object sender, RoutedEventArgs e) => _navigateToImages?.Invoke();

    private void OnSearchChanged(object sender, TextChangedEventArgs e)
    {
        // Reserved for filtering the project grid once multiple projects exist.
    }
}

using System.Diagnostics;
using System.IO;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using Art.ViewModels;

namespace Art.Desktop.Shell.Views;

public partial class WorkspacePage : Page
{
    private readonly WorkspaceViewModel _vm;
    private Action<int>? _navigateToImagesStage;

    public WorkspacePage(WorkspaceViewModel viewModel)
    {
        _vm = viewModel;
        DataContext = viewModel;
        InitializeComponent();

        _vm.FilteredProjects.CollectionChanged += (_, _) => UpdateEmptyState();
        Loaded += (_, _) =>
        {
            _vm.RefreshProjectCommand.Execute(null);
            UpdateEmptyState();
        };
    }

    private void UpdateEmptyState()
    {
        if (EmptyProjectsCard is not null)
        {
            EmptyProjectsCard.Visibility = _vm.FilteredProjects.Count == 0
                ? Visibility.Visible
                : Visibility.Collapsed;
        }
    }

    public void SetNavigator(Action<int> navigateToImagesStage) =>
        _navigateToImagesStage = navigateToImagesStage;

    private void OnNewProjectClick(object sender, RoutedEventArgs e)
    {
        var dlg = new NewProjectDialog(_vm) { Owner = Window.GetWindow(this) };
        dlg.ShowDialog();
        UpdateEmptyState();
    }

    private void OnOpenProjectsRootClick(object sender, RoutedEventArgs e)
    {
        Directory.CreateDirectory(_vm.ProjectsRoot);
        Process.Start(new ProcessStartInfo { FileName = _vm.ProjectsRoot, UseShellExecute = true });
    }

    private void OnOpenProjectFolderClick(object sender, RoutedEventArgs e)
    {
        var path = sender is FrameworkElement { Tag: ProjectEntry entry }
            ? entry.FullPath
            : _vm.ProjectRoot;
        if (string.IsNullOrWhiteSpace(path) || !Directory.Exists(path)) return;
        Process.Start(new ProcessStartInfo { FileName = path, UseShellExecute = true });
    }

    private void OnDeleteProjectClick(object sender, RoutedEventArgs e)
    {
        if (sender is not FrameworkElement { Tag: ProjectEntry entry }) return;
        var res = MessageBox.Show(
            $"确定永久删除私有工程 \"{entry.Name}\" 及其内部分区与输出文件吗？",
            "删除工程",
            MessageBoxButton.YesNo,
            MessageBoxImage.Warning);
        if (res != MessageBoxResult.Yes) return;

        var (ok, err) = _vm.DeleteProject(entry);
        if (!ok && !string.IsNullOrWhiteSpace(err))
        {
            MessageBox.Show(err, "删除失败", MessageBoxButton.OK, MessageBoxImage.Error);
        }
        UpdateEmptyState();
    }

    private void OnEnterProjectClick(object sender, RoutedEventArgs e)
    {
        if (sender is FrameworkElement { Tag: ProjectEntry entry })
        {
            _vm.SelectProject(entry);
        }
        else if (!_vm.HasProject)
        {
            OnNewProjectClick(sender, e);
            if (!_vm.HasProject) return;
        }
        _navigateToImagesStage?.Invoke(0);
    }

    private void OnStatInputClick(object sender, MouseButtonEventArgs e) => NavigateIfHasProject(0);
    private void OnStatWorkspaceClick(object sender, MouseButtonEventArgs e) => NavigateIfHasProject(1);
    private void OnStatOutputClick(object sender, MouseButtonEventArgs e) => NavigateIfHasProject(2);

    private void NavigateIfHasProject(int stage)
    {
        if (!_vm.HasProject) return;
        _navigateToImagesStage?.Invoke(stage);
    }

    private void OnSearchChanged(object sender, TextChangedEventArgs e)
    {
        if (SearchPlaceholder is not null)
        {
            SearchPlaceholder.Visibility = string.IsNullOrEmpty(SearchBox.Text)
                ? Visibility.Visible
                : Visibility.Collapsed;
        }
    }
}

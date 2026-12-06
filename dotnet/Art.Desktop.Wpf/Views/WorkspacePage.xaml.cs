using System.Windows;
using System.Windows.Controls;
using Art.ViewModels;
using Microsoft.Win32;

namespace Art.Desktop.Shell.Views;

public partial class WorkspacePage : Page
{
    private readonly WorkspaceViewModel _vm;

    public WorkspacePage(WorkspaceViewModel viewModel)
    {
        _vm = viewModel;
        DataContext = viewModel;
        InitializeComponent();
    }

    private void OnImportFileClick(object sender, RoutedEventArgs e)
    {
        var dlg = new OpenFileDialog
        {
            Title = "选择要导入的 ROM / 镜像文件",
            Filter = "Android ROM / Image|*.zip;*.bin;*.img;*.br;*.dat;*.win|All Files|*.*"
        };
        if (dlg.ShowDialog() == true) _vm.ImportFile(dlg.FileName);
    }
}

using System.Windows;
using System.Windows.Controls;
using Art.ViewModels;
using Microsoft.Win32;

namespace Art.Desktop.Shell.Views;

public partial class SuperBuilderPage : Page
{
    private readonly SuperBuilderViewModel _vm;

    public SuperBuilderPage(SuperBuilderViewModel viewModel)
    {
        _vm = viewModel;
        DataContext = viewModel;
        InitializeComponent();
    }

    private void OnAddImagesClick(object sender, RoutedEventArgs e)
    {
        var dlg = new OpenFileDialog
        {
            Title = "选择要合成的分区镜像",
            Filter = "IMG Files|*.img|All Files|*.*",
            Multiselect = true
        };
        if (dlg.ShowDialog() == true) _vm.AddImages(dlg.FileNames);
    }
}

using System.Windows;
using System.Windows.Controls;
using Art.ViewModels;
using Microsoft.Win32;

namespace Art.Desktop.Shell.Views;

public partial class AvbOtaPage : Page
{
    private readonly AvbOtaViewModel _vm;

    public AvbOtaPage(AvbOtaViewModel viewModel)
    {
        _vm = viewModel;
        DataContext = viewModel;
        InitializeComponent();
    }

    private void OnBrowseImageClick(object sender, RoutedEventArgs e)
    {
        var dlg = new OpenFileDialog
        {
            Title = "选择要检测或签名的镜像文件",
            Filter = "镜像文件|*.img;*.bin|All Files|*.*"
        };
        if (dlg.ShowDialog() == true) _vm.ImagePath = dlg.FileName;
    }

    private void OnBrowsePemClick(object sender, RoutedEventArgs e)
    {
        var dlg = new OpenFileDialog
        {
            Title = "选择 PEM 私钥文件",
            Filter = "PEM / Key|*.pem;*.key|All Files|*.*"
        };
        if (dlg.ShowDialog() == true) _vm.CustomPemPath = dlg.FileName;
    }

    private void OnBrowseInputOtaClick(object sender, RoutedEventArgs e)
    {
        var dlg = new OpenFileDialog
        {
            Title = "选择输入 OTA ZIP",
            Filter = "OTA ZIP|*.zip|All Files|*.*"
        };
        if (dlg.ShowDialog() == true) _vm.InputOtaZip = dlg.FileName;
    }

    private void OnBrowseOutputOtaClick(object sender, RoutedEventArgs e)
    {
        var dlg = new SaveFileDialog
        {
            Title = "选择输出 OTA ZIP 路径",
            Filter = "OTA ZIP|*.zip|All Files|*.*",
            DefaultExt = ".zip"
        };
        if (dlg.ShowDialog() == true) _vm.OutputOtaZip = dlg.FileName;
    }
}

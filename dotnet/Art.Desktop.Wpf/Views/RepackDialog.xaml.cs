using System.Windows;
using System.Windows.Controls;
using Art.ViewModels;
using Microsoft.Win32;

namespace Art.Desktop.Shell.Views;

public partial class RepackDialog : Window
{
    private readonly WorkspaceViewModel _vm;

    public RepackDialog(WorkspaceViewModel vm, IReadOnlyList<SelectablePartitionItem> targets)
    {
        _vm = vm;
        DataContext = vm;
        InitializeComponent();

        if (targets.Count == 1)
        {
            var t = targets[0];
            _vm.ApplyRecommendedFsForPartition(t.DetectedFs);
            TargetSummaryText.Text = $"目标分区：{t.Name}（原文件系统：{t.DetectedFs}，元数据：{t.MetadataStatus}）";
            ConfirmButton.Content = "开始回包";
        }
        else
        {
            var names = string.Join("、", targets.Take(4).Select(t => t.Name));
            if (targets.Count > 4) names += $" 等 {targets.Count} 个分区";
            TargetSummaryText.Text = $"批量回包 {targets.Count} 个分区：{names}（BOOT/VENDOR_BOOT 分区将自动保留 BOOT 回包模式）";
            ConfirmButton.Content = $"开始批量回包 ({targets.Count})";
        }

        Loaded += (_, _) => UpdateFieldVisibility();
    }

    private void OnOptionChanged(object sender, SelectionChangedEventArgs e) => UpdateFieldVisibility();

    private void UpdateFieldVisibility()
    {
        if (ErofsGroup is null || BrotliGroup is null || CustomPemPanel is null || FecCheckBox is null || BootHintPanel is null)
            return;

        var isBoot = string.Equals(_vm.RepackFsType, "BOOT", StringComparison.OrdinalIgnoreCase);
        BootHintPanel.Visibility = isBoot ? Visibility.Visible : Visibility.Collapsed;

        var isErofs = string.Equals(_vm.RepackFsType, "EROFS", StringComparison.OrdinalIgnoreCase);
        ErofsGroup.Visibility = isErofs ? Visibility.Visible : Visibility.Collapsed;

        var isDatBr = string.Equals(_vm.RepackOutputFormat, "dat.br", StringComparison.OrdinalIgnoreCase);
        BrotliGroup.Visibility = isDatBr ? Visibility.Visible : Visibility.Collapsed;

        var isAvbNone = string.Equals(_vm.AvbKeyMode, "none", StringComparison.OrdinalIgnoreCase);
        FecCheckBox.Visibility = isAvbNone ? Visibility.Collapsed : Visibility.Visible;

        var isCustom = string.Equals(_vm.AvbKeyMode, "custom", StringComparison.OrdinalIgnoreCase);
        CustomPemPanel.Visibility = isCustom ? Visibility.Visible : Visibility.Collapsed;
    }

    private void OnBrowsePemClick(object sender, RoutedEventArgs e)
    {
        var dlg = new OpenFileDialog
        {
            Title = "选择自定义 AVB PEM 私钥",
            Filter = "PEM Key|*.pem;*.key|All Files|*.*"
        };
        if (dlg.ShowDialog(this) == true)
        {
            _vm.RepackCustomPemPath = dlg.FileName;
        }
    }

    private void OnConfirmClick(object sender, RoutedEventArgs e)
    {
        if (string.Equals(_vm.RepackOutputFormat, "dat.br", StringComparison.OrdinalIgnoreCase))
        {
            if (!uint.TryParse(BrotliLevelBox.Text?.Trim(), out var lvl) || lvl < 1 || lvl > 11)
            {
                ErrorText.Text = "Brotli 压缩级别必须为 1 到 11 之间的整数。";
                ErrorText.Visibility = Visibility.Visible;
                return;
            }
            _vm.RepackBrotliLevel = lvl;
        }

        if (string.Equals(_vm.AvbKeyMode, "custom", StringComparison.OrdinalIgnoreCase) &&
            string.IsNullOrWhiteSpace(_vm.RepackCustomPemPath))
        {
            ErrorText.Text = "选择 custom 模式时，请指定自定义 PEM 私钥路径。";
            ErrorText.Visibility = Visibility.Visible;
            return;
        }

        ErrorText.Visibility = Visibility.Collapsed;
        DialogResult = true;
        Close();
    }

    private void OnCancelClick(object sender, RoutedEventArgs e)
    {
        DialogResult = false;
        Close();
    }
}

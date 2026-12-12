using System.IO;
using System.Windows;
using System.Windows.Input;
using Art.ViewModels;

namespace Art.Desktop.Shell.Views;

public partial class NewProjectDialog : Window
{
    private readonly WorkspaceViewModel _vm;

    public NewProjectDialog(WorkspaceViewModel vm)
    {
        _vm = vm;
        InitializeComponent();
        UpdatePreview();
        NameBox.TextChanged += (_, _) =>
        {
            ErrorText.Visibility = Visibility.Collapsed;
            UpdatePreview();
        };
        Loaded += (_, _) =>
        {
            NameBox.Focus();
            NameBox.SelectAll();
        };
    }

    private void UpdatePreview()
    {
        var name = string.IsNullOrWhiteSpace(NameBox.Text) ? "<工程名>" : NameBox.Text.Trim();
        PathPreviewText.Text = $"保存位置: {Path.Combine(_vm.ProjectsRoot, name)}";
    }

    private void OnNameKeyDown(object sender, KeyEventArgs e)
    {
        if (e.Key == Key.Enter)
        {
            TryCreate();
            e.Handled = true;
        }
        else if (e.Key == Key.Escape)
        {
            DialogResult = false;
            Close();
            e.Handled = true;
        }
    }

    private void OnCreateClick(object sender, RoutedEventArgs e) => TryCreate();

    private void OnCancelClick(object sender, RoutedEventArgs e)
    {
        DialogResult = false;
        Close();
    }

    private void TryCreate()
    {
        var (ok, error) = _vm.CreateNamedProject(NameBox.Text);
        if (!ok)
        {
            ErrorText.Text = error;
            ErrorText.Visibility = Visibility.Visible;
            NameBox.Focus();
            return;
        }

        DialogResult = true;
        Close();
    }
}

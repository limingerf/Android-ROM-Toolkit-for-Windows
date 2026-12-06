using Art.Desktop.Shell.Views;
using Art.ViewModels;
using System.Windows;
using Wpf.Ui.Controls;

namespace Art.Desktop.Shell;

public partial class MainWindow : FluentWindow
{
    public MainWindow(MainWindowViewModel viewModel, IServiceProvider services)
    {
        DataContext = viewModel;
        InitializeComponent();
        FitToWorkingArea();
        RootNavigation.SetServiceProvider(services);
        Loaded += (_, _) => RootNavigation.Navigate(typeof(WorkspacePage));
    }

    /// <summary>
    /// The XAML declares a preferred 1240x800 in device-independent units, which
    /// fits a typical 150% display. On a genuinely smaller working area, however,
    /// WPF would honour the XAML size and push the right-hand columns (OUT) off
    /// screen. Clamp the preferred size and the minimum size to the working area
    /// so the whole layout always stays reachable.
    /// </summary>
    private void FitToWorkingArea()
    {
        Rect area = SystemParameters.WorkArea;

        if (Width > area.Width)
        {
            Width = area.Width;
        }

        if (Height > area.Height)
        {
            Height = area.Height;
        }

        MinWidth = Math.Min(MinWidth, area.Width);
        MinHeight = Math.Min(MinHeight, area.Height);
    }
}

using System.Collections.Specialized;
using System.IO;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using Art.Desktop.Shell.Theming;
using Art.Desktop.Shell.Views;
using Art.ViewModels;
using Microsoft.Extensions.DependencyInjection;
using Microsoft.Win32;

namespace Art.Desktop.Shell;

/// <summary>
/// The Liquid Glass shell. Owns navigation between the workspaces, the
/// collapsible log drawer, and the macaron backdrop.
/// </summary>
public partial class MainWindow : Window
{
    private readonly IServiceProvider _services;
    private bool _drawerExpanded;
    private bool _sidebarCollapsed;
    private bool _initialized;

    public MainWindow(MainWindowViewModel viewModel, IServiceProvider services)
    {
        _services = services;
        DataContext = viewModel;
        InitializeComponent();
        FitToWorkingArea();
        ApplyWindowChromeGeometry();
        SizeChanged += (_, _) =>
        {
            ApplyWindowChromeGeometry();
            ApplyMacarons();
        };
        StateChanged += (_, _) => ApplyWindowChromeGeometry();

        Loaded += (_, _) =>
        {
            if (_initialized) return;
            _initialized = true;

            ApplyMacarons();

            var workspaceVm = _services.GetRequiredService<WorkspaceViewModel>();
            var superVm = _services.GetRequiredService<SuperBuilderViewModel>();
            workspaceVm.SetUiDispatcher(action => Dispatcher.BeginInvoke(action));
            ProjectSelect.DataContext = workspaceVm;
            ProjectPopupList.DataContext = workspaceVm;

            if (!string.IsNullOrWhiteSpace(workspaceVm.ProjectRoot) && string.IsNullOrWhiteSpace(superVm.OutDir))
            {
                superVm.OutDir = Path.Combine(workspaceVm.ProjectRoot, "OUT");
            }
            workspaceVm.PropertyChanged += (_, e) =>
            {
                if (e.PropertyName == nameof(WorkspaceViewModel.ProjectRoot) &&
                    !string.IsNullOrWhiteSpace(workspaceVm.ProjectRoot))
                {
                    superVm.OutDir = Path.Combine(workspaceVm.ProjectRoot, "OUT");
                }
                else if (e.PropertyName == nameof(WorkspaceViewModel.LastError) &&
                         !string.IsNullOrWhiteSpace(workspaceVm.LastError))
                {
                    viewModel.AppendLog($"[ERROR] {workspaceVm.LastError}");
                }
            };

            viewModel.PropertyChanged += (_, e) =>
            {
                switch (e.PropertyName)
                {
                    case nameof(MainWindowViewModel.TaskProgress):
                        UpdateConsoleProgress(viewModel);
                        break;
                    case nameof(MainWindowViewModel.ActiveTaskId):
                        CancelTaskButton.IsEnabled = viewModel.ActiveTaskId != 0;
                        UpdateConsoleProgress(viewModel);
                        UpdateStatusDot(viewModel);
                        if (viewModel.ActiveTaskId == 0)
                        {
                            if (!string.IsNullOrWhiteSpace(workspaceVm.ProjectRoot))
                            {
                                workspaceVm.RefreshProjectCommand.Execute(null);
                            }
                            if (viewModel.StatusText.StartsWith("任务已取消", StringComparison.Ordinal))
                            {
                                workspaceVm.ClearPendingQueue();
                            }
                            else
                            {
                                workspaceVm.TryRunNextQueuedTask();
                            }
                        }
                        break;
                    case nameof(MainWindowViewModel.StatusText):
                        UpdateStatusDot(viewModel);
                        break;
                }
            };

            viewModel.LogLines.CollectionChanged += (_, args) =>
            {
                if (args.Action == NotifyCollectionChangedAction.Add && _drawerExpanded && LogList.Items.Count > 0)
                {
                    LogList.ScrollIntoView(LogList.Items[^1]);
                }
            };

            UpdateConsoleProgress(viewModel);
            UpdateStatusDot(viewModel);
            CancelTaskButton.IsEnabled = false;

            NavList.SelectedIndex = 0;
            Navigate("workspace");
        };
    }

    // ---------------------------------------------------------------- header

    private void OnCloseClick(object sender, RoutedEventArgs e) => Close();

    private void OnMinimizeClick(object sender, RoutedEventArgs e) =>
        WindowState = WindowState.Minimized;

    private void OnMaximizeClick(object sender, RoutedEventArgs e) =>
        WindowState = WindowState == WindowState.Maximized
            ? WindowState.Normal
            : WindowState.Maximized;

    /// <summary>
    /// Collapses the sidebar down to its icons, mirroring btn-toggle-sidebar.
    /// The column width is animated rather than the border, so the page gets the
    /// reclaimed space back immediately.
    /// </summary>
    private void OnToggleSidebarClick(object sender, RoutedEventArgs e)
    {
        _sidebarCollapsed = !_sidebarCollapsed;

        // ColumnDefinition.Width is a GridLength, which DoubleAnimation cannot
        // drive, so the rail is resized with a plain assignment instead.
        SidebarColumn.Width = new GridLength(_sidebarCollapsed ? 64 : 196);
        SidebarBorder.Padding = _sidebarCollapsed ? new Thickness(7, 10, 7, 10) : new Thickness(10);

        var items = new[] { NavItem0, NavItem1, NavItem2, NavItem3, NavItem4 };
        foreach (var item in items)
        {
            item.Padding = _sidebarCollapsed ? new Thickness(0, 7, 0, 7) : new Thickness(10, 7, 10, 7);
            item.HorizontalContentAlignment = _sidebarCollapsed
                ? HorizontalAlignment.Center
                : HorizontalAlignment.Left;
        }

        var iconBoxes = new[] { NavIconBox0, NavIconBox1, NavIconBox2, NavIconBox3, NavIconBox4 };
        foreach (var box in iconBoxes)
        {
            box.Margin = _sidebarCollapsed ? new Thickness(0) : new Thickness(0, 0, 10, 0);
        }

        // Icon mode: the labels disappear rather than getting clipped.
        var labels = new[] { NavLabel0, NavLabel1, NavLabel2, NavLabel3, NavLabel4 };
        foreach (var label in labels)
        {
            label.Visibility = _sidebarCollapsed ? Visibility.Collapsed : Visibility.Visible;
        }

        // The backend row holds the "Native" badge, which cannot shrink into
        // 64px without clipping, so icon mode drops the whole footer block
        // rather than leaving a truncated badge behind.
        FooterBackendRow.Visibility = _sidebarCollapsed ? Visibility.Collapsed : Visibility.Visible;
        FooterTagline.Visibility = _sidebarCollapsed ? Visibility.Collapsed : Visibility.Visible;
    }

    /// <summary>
    /// The status pill doubles as btn-header-console: it opens the same drawer the
    /// chevron toggles, which is how the Tauri build wires header-task-dot.
    /// </summary>
    private void OnStatusPillClick(object sender, RoutedEventArgs e) =>
        OnDrawerToggle(sender, e);

    private void OnProjectSwitcherClick(object sender, RoutedEventArgs e)
    {
        var workspace = _services.GetRequiredService<WorkspaceViewModel>();
        workspace.RefreshProjectList();
        ProjectPopupEmptyText.Visibility = workspace.Projects.Count == 0
            ? Visibility.Visible
            : Visibility.Collapsed;
        ProjectSwitcherPopup.IsOpen = !ProjectSwitcherPopup.IsOpen;
    }

    private void OnPopupProjectItemClick(object sender, RoutedEventArgs e)
    {
        if (sender is FrameworkElement { Tag: ProjectEntry entry })
        {
            var workspace = _services.GetRequiredService<WorkspaceViewModel>();
            workspace.SelectProject(entry);
        }
        ProjectSwitcherPopup.IsOpen = false;
    }

    private void OnQuickNewProjectClick(object sender, RoutedEventArgs e)
    {
        ProjectSwitcherPopup.IsOpen = false;
        var workspace = _services.GetRequiredService<WorkspaceViewModel>();
        var dlg = new NewProjectDialog(workspace) { Owner = this };
        dlg.ShowDialog();
    }

    /// <summary>
    /// The XAML prefers 1100x620, matching the Tauri build. On a display whose
    /// working area is smaller than that, WPF would honour the preferred size and
    /// push the console drawer off screen, so clamp the size — including the
    /// minimum, which would otherwise re-expand past a small work area.
    /// </summary>
    private void FitToWorkingArea()
    {
        Rect area = SystemParameters.WorkArea;

        MinWidth = Math.Min(MinWidth, area.Width);
        MinHeight = Math.Min(MinHeight, area.Height);

        if (Width > area.Width)
        {
            Width = area.Width;
        }

        if (Height > area.Height)
        {
            Height = area.Height;
        }
    }

    private void ApplyWindowChromeGeometry()
    {
        if (WindowFrame is null || ActualWidth <= 0 || ActualHeight <= 0)
        {
            return;
        }

        if (WindowState == WindowState.Maximized)
        {
            WindowFrame.Margin = new Thickness(7);
            WindowFrame.CornerRadius = new CornerRadius(0);
            if (HeaderBar is not null) HeaderBar.CornerRadius = new CornerRadius(0);
            WindowFrame.Clip = null;
        }
        else
        {
            WindowFrame.Margin = new Thickness(0);
            WindowFrame.CornerRadius = new CornerRadius(20);
            if (HeaderBar is not null) HeaderBar.CornerRadius = new CornerRadius(20, 20, 0, 0);
            WindowFrame.Clip = new RectangleGeometry(
                new Rect(0, 0, ActualWidth, ActualHeight), 20, 20);
        }
    }

    private void UpdateStatusDot(MainWindowViewModel vm)
    {
        if (HeaderStatusDot is null) return;
        if (vm.ActiveTaskId != 0)
        {
            HeaderStatusDot.Fill = (Brush)FindResource("AccentBrush");
        }
        else if (vm.StatusText.StartsWith("失败", StringComparison.Ordinal))
        {
            HeaderStatusDot.Fill = new SolidColorBrush(Color.FromRgb(0xEF, 0x44, 0x44));
        }
        else
        {
            HeaderStatusDot.Fill = (Brush)FindResource("SuccessBrush");
        }
    }

    /// <summary>
    /// Paints the macaron radials the web shell layers over its linear base
    /// gradient (index.html:80-103). The CSS stops are
    /// rgba(...) 0% → transparent 60..65%, so each blob must reach full
    /// transparency at that same fraction of its 900x560-ish radius — fading to
    /// zero at 100% instead would double the visible spread and wash the whole
    /// window into one grey-blue haze. WPF has no radial-gradient fill, so the
    /// blobs are drawn into a DrawingGroup sized to the window.
    /// </summary>
    private void ApplyMacarons()
    {
        if (MacaronLayer is null || ActualWidth <= 0 || ActualHeight <= 0)
        {
            return;
        }

        var dark = ThemeManager.IsDark;

        // Tauri swaps a moon for a sun once the dark theme is active, so the
        // affordance always shows where the click will take you.
        if (ThemeGlyph != null)
        {
            ThemeGlyph.Data = (Geometry)FindResource(dark ? "IconSun" : "IconMoon");
        }

        var w = ActualWidth;
        var h = ActualHeight;

        var drawing = new DrawingGroup();

        // (color, centre x%, centre y%, radius x, radius y, fade stop)
        (Color color, double cx, double cy, double rx, double ry, double fade)[] blobs = dark
            ? [
                (Color.FromArgb(82, 37, 99, 235), 0.06, 0.00, 900, 560, 0.60),
                (Color.FromArgb(72, 124, 58, 237), 0.96, 0.00, 900, 620, 0.62),
                (Color.FromArgb(61, 13, 148, 136), 0.90, 1.00, 900, 640, 0.65),
              ]
            : [
                (Color.FromArgb(140, 147, 197, 253), 0.06, 0.00, 900, 560, 0.60),
                (Color.FromArgb(140, 196, 181, 253), 0.96, 0.00, 900, 620, 0.62),
                (Color.FromArgb(140, 167, 243, 208), 0.90, 1.00, 900, 640, 0.65),
                (Color.FromArgb(128, 125, 211, 252), 0.04, 1.00, 900, 600, 0.65),
              ];

        foreach (var (color, cx, cy, rx, ry, fade) in blobs)
        {
            // The CSS radii are absolute (900px), so keep them absolute and let
            // a short window simply crop its blobs — scaling them with the
            // window would change the gradient's feel.
            var center = new Point(w * cx, h * cy);

            var brush = new RadialGradientBrush
            {
                MappingMode = BrushMappingMode.Absolute,
                Center = center,
                GradientOrigin = center,
                RadiusX = rx,
                RadiusY = ry,
            };
            // The CSS declares `transparent 60%` (60..65 per blob). Fading at
            // 1.0 instead spreads each blob over 1/0.6 = 1.67x the intended area,
            // and four overlapping blobs at 55% alpha then wash the pale base
            // gradient into one grey-blue haze.
            var clear = Color.FromArgb(0, color.R, color.G, color.B);
            brush.GradientStops.Add(new GradientStop(color, 0));
            brush.GradientStops.Add(new GradientStop(clear, fade));
            brush.GradientStops.Add(new GradientStop(clear, 1));

            drawing.Children.Add(new GeometryDrawing(
                brush, null, new RectangleGeometry(new Rect(0, 0, w, h))));
        }

        MacaronLayer.Background = new DrawingBrush(drawing)
        {
            Stretch = Stretch.None,
            AlignmentX = AlignmentX.Left,
            AlignmentY = AlignmentY.Top,
            ViewboxUnits = BrushMappingMode.Absolute,
            Viewbox = new Rect(0, 0, w, h),
            ViewportUnits = BrushMappingMode.Absolute,
            Viewport = new Rect(0, 0, w, h),
        };
    }

    /// <summary>
    /// Re-paints the backdrop after a light/dark switch, because the macaron
    /// palette is generated in code rather than stored in the dictionary.
    /// </summary>
    /// <summary>
    /// #console-progress-wrap stays hidden until a task reports progress, then
    /// shows a 96px track whose fill is the reported percentage.
    /// </summary>
    private void UpdateConsoleProgress(MainWindowViewModel vm)
    {
        if (ConsoleProgressWrap is null || ConsoleProgressBar is null) return;

        var percent = Math.Clamp(vm.TaskProgress, 0, 100);
        var running = vm.ActiveTaskId != 0;

        ConsoleProgressWrap.Visibility = running || percent > 0
            ? Visibility.Visible
            : Visibility.Collapsed;
        ConsoleProgressBar.Width = 96d * percent / 100d;
    }
    public void RefreshBackdrop() => ApplyMacarons();

    /// <summary>
    /// The console drawer mirrors #console-drawer: a 40px header strip that
    /// expands to reveal the log body. Kept in code so the collapsed height
    /// stays exactly 40px regardless of content.
    /// </summary>
    private void OnDrawerToggle(object sender, RoutedEventArgs e)
    {
        _drawerExpanded = !_drawerExpanded;
        LogScroll.Visibility = _drawerExpanded ? Visibility.Visible : Visibility.Collapsed;

        // Chevron points up while collapsed (expand affordance) and down once
        // the drawer is open, matching #btn-toggle-console in the web build.
        DrawerChevron.Data = (Geometry)FindResource(_drawerExpanded ? "IconChevronDown" : "IconChevronUp");
    }

    private void OnNavSelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (NavList.SelectedItem is not ListBoxItem { Tag: string tag })
        {
            return;
        }

        Navigate(tag);
    }

    private void Navigate(string tag)
    {
        object page;

        switch (tag)
        {
            case "images":
                page = _services.GetRequiredService<ImagesPage>();
                break;
            case "super":
                page = _services.GetRequiredService<SuperBuilderPage>();
                break;
            case "toolchain":
                page = _services.GetRequiredService<ToolchainPage>();
                break;
            case "mcp":
                page = _services.GetRequiredService<McpPage>();
                break;
            case "avbota":
                page = _services.GetRequiredService<AvbOtaPage>();
                break;
            default:
                var dashboard = _services.GetRequiredService<WorkspacePage>();
                dashboard.SetNavigator(stage =>
                {
                    var imagesPage = _services.GetRequiredService<ImagesPage>();
                    imagesPage.SelectStage(stage);
                    NavList.SelectedIndex = 1;
                    Navigate("images");
                });
                page = dashboard;
                break;
        }

        PageHost.Navigate(page);
    }
}

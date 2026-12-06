using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using Art.Desktop.Shell.Theming;
using Art.Desktop.Shell.Views;
using Art.ViewModels;
using Microsoft.Extensions.DependencyInjection;

namespace Art.Desktop.Shell;

/// <summary>
/// The Liquid Glass shell. Owns navigation between the workspaces, the
/// collapsible log drawer, and the macaron backdrop.
/// </summary>
public partial class MainWindow : Window
{
    private readonly IServiceProvider _services;
    private bool _drawerExpanded;

    public MainWindow(MainWindowViewModel viewModel, IServiceProvider services)
    {
        _services = services;
        DataContext = viewModel;
        InitializeComponent();
        FitToWorkingArea();
        ApplyRoundedClip();
        SizeChanged += (_, _) => ApplyRoundedClip();

        Loaded += (_, _) =>
        {
            ApplyMacarons();
            NavList.SelectedIndex = 0;
            Navigate("workspace");

            var tm = new System.Windows.Threading.DispatcherTimer { Interval = TimeSpan.FromSeconds(2) };
            tm.Tick += (_, _) =>
            {
                tm.Stop();
                var pg = PageHost.Content as Page;
                System.IO.File.WriteAllLines(
                    System.IO.Path.Combine(AppContext.BaseDirectory, "probe-nav.txt"),
                    new[]
                    {
                        $"SelectedIndex={NavList.SelectedIndex}",
                        $"Tag={(NavList.SelectedItem as ListBoxItem)?.Tag}",
                        $"Page={(pg == null ? "<null>" : pg.GetType().Name)}",
                        $"Count={NavList.Items.Count}",
                    });
            };
            tm.Start();
        };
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

    /// <summary>
    /// A transparent WPF window cannot have rounded corners through the window
    /// style alone, so the content is clipped to the same 20px radius the Tauri
    /// shell uses. Recomputed on every resize because the clip is in absolute units.
    /// </summary>
    private void ApplyRoundedClip()
    {
        if (WindowFrame is null || ActualWidth <= 0 || ActualHeight <= 0)
        {
            return;
        }

        WindowFrame.Clip = new RectangleGeometry(
            new Rect(0, 0, ActualWidth, ActualHeight), 20, 20);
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
        DrawerToggle.Content = _drawerExpanded ? "\u25BE" : "\u25B4";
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
                // The dashboard's "进入" action asks the shell to continue to
                // the image pipeline, exactly like the Tauri card click.
                var dashboard = _services.GetRequiredService<WorkspacePage>();
                dashboard.SetNavigator(() =>
                {
                    NavList.SelectedIndex = 1;
                    Navigate("images");
                });
                page = dashboard;
                break;
        }

        PageHost.Navigate(page);
    }
}

using System.IO;
using System.Windows;
using Art.Desktop.Shell.Theming;
using Art.Desktop.Shell.Views;
using Art.Interop;
using Art.ViewModels;
using Microsoft.Extensions.DependencyInjection;

namespace Art.Desktop.Shell;

public partial class App : Application
{
    public IServiceProvider Services { get; }

    public App()
    {
        var sc = new ServiceCollection();
        var settingsPath = Path.Combine(AppContext.BaseDirectory, "art-res", "ui-settings.json");

        sc.AddSingleton<ArtCoreClient>();
        sc.AddSingleton(sp => new MainWindowViewModel(
            sp.GetRequiredService<ArtCoreClient>(),
            ApplyTheme,
            action => Dispatcher.BeginInvoke(action),
            settingsPath));
        sc.AddSingleton(sp => new WorkspaceViewModel(sp.GetRequiredService<ArtCoreClient>(), settingsPath));
        sc.AddSingleton(sp => new SuperBuilderViewModel(sp.GetRequiredService<ArtCoreClient>(), settingsPath));
        sc.AddSingleton(sp => new AvbOtaViewModel(sp.GetRequiredService<ArtCoreClient>(), settingsPath));
        sc.AddSingleton(sp => new ToolchainViewModel(sp.GetRequiredService<ArtCoreClient>(), settingsPath));

        sc.AddSingleton<WorkspacePage>();
        sc.AddSingleton<ImagesPage>();
        sc.AddSingleton<SuperBuilderPage>();
        sc.AddSingleton<AvbOtaPage>();
        sc.AddSingleton<ToolchainPage>();
        sc.AddSingleton<McpPage>();
        sc.AddSingleton<MainWindow>();

        Services = sc.BuildServiceProvider();
    }

    protected override void OnStartup(StartupEventArgs e)
    {
        base.OnStartup(e);

        // The saved preference is applied by MainWindowViewModel during DI
        // construction, which happens inside the MainWindow factory below, so the
        // shell is already on the correct theme by the time it first paints.
        Services.GetRequiredService<MainWindow>().Show();
    }

    /// <summary>
    /// Swaps the Liquid Glass palette and re-paints the macaron backdrop.
    /// Called from the view-model on the UI dispatcher, both on first load and
    /// whenever the user hits the theme toggle.
    /// </summary>
    private void ApplyTheme(bool dark)
    {
        ThemeManager.Apply(dark);

        if (Current.MainWindow is MainWindow shell)
        {
            shell.RefreshBackdrop();
        }
    }
}
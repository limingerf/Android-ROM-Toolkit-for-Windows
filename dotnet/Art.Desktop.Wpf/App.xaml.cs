using System.IO;
using System.Windows;
using Art.Desktop.Shell.Views;
using Art.Interop;
using Art.ViewModels;
using Microsoft.Extensions.DependencyInjection;
using Wpf.Ui.Appearance;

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
            isDark => Dispatcher.Invoke(() =>
                ApplicationThemeManager.Apply(isDark ? ApplicationTheme.Dark : ApplicationTheme.Light)),
            action => Dispatcher.BeginInvoke(action),
            settingsPath));
        sc.AddSingleton(sp => new WorkspaceViewModel(sp.GetRequiredService<ArtCoreClient>(), settingsPath));
        sc.AddSingleton(sp => new SuperBuilderViewModel(sp.GetRequiredService<ArtCoreClient>(), settingsPath));
        sc.AddSingleton(sp => new AvbOtaViewModel(sp.GetRequiredService<ArtCoreClient>(), settingsPath));
        sc.AddSingleton(sp => new ToolchainViewModel(sp.GetRequiredService<ArtCoreClient>(), settingsPath));

        sc.AddSingleton<WorkspacePage>();
        sc.AddSingleton<SuperBuilderPage>();
        sc.AddSingleton<AvbOtaPage>();
        sc.AddSingleton<ToolchainPage>();
        sc.AddSingleton<MainWindow>();

        Services = sc.BuildServiceProvider();
    }

    protected override void OnStartup(StartupEventArgs e)
    {
        base.OnStartup(e);
        Services.GetRequiredService<MainWindow>().Show();
    }
}

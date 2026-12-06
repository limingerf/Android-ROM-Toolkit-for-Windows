using System.IO;
using System.Reflection;
using System.Windows;
using System.Windows.Controls;

namespace Art.Desktop.Shell.Views;

/// <summary>
/// MCP connection page: hands the user a copy-paste stdio config for the
/// bundled native bridge (art-mcp.exe), mirroring the Tauri "#page-mcp" page.
/// </summary>
public partial class McpPage : Page
{
    public McpPage()
    {
        InitializeComponent();
        ConfigJson.Text = BuildConfig();
    }

    /// <summary>
    /// The bridge ships next to the executable, so the absolute path keeps the
    /// snippet working no matter which client launches it from. Forward slashes
    /// keep the JSON readable and need no backslash escaping.
    /// </summary>
    private static string BuildConfig()
    {
        var bridge = Path.Combine(AppContext.BaseDirectory, "art-mcp.exe").Replace("\\", "/");
        return "{\n" +
               "  \"mcpServers\": {\n" +
               "    \"android-rom-toolkit\": {\n" +
               "      \"command\": \"" + bridge + "\",\n" +
               "      \"args\": []\n" +
               "    }\n" +
               "  }\n" +
               "}";
    }

    private void OnCopyConfigClick(object sender, RoutedEventArgs e)
    {
        try
        {
            Clipboard.SetText(ConfigJson.Text);
            CopyHint.Text = "已复制到剪贴板";
        }
        catch (Exception ex)
        {
            // Clipboard access can fail when another process holds it open.
            CopyHint.Text = "复制失败：" + ex.Message;
        }
    }

    private void OnCopyPathClick(object sender, RoutedEventArgs e)
    {
        try
        {
            Clipboard.SetText(Path.Combine(AppContext.BaseDirectory, "art-mcp.exe"));
            CopyHint.Text = "已复制 art-mcp.exe 路径";
        }
        catch (Exception ex)
        {
            CopyHint.Text = "复制失败：" + ex.Message;
        }
    }
}

using System.Windows;
using System.Windows.Media;

namespace Art.Desktop.Shell.Theming;

/// <summary>
/// Swaps the Liquid Glass brush set between light and dark.
///
/// Themes/LiquidGlass.xaml stores every appearance-dependent brush twice, keyed
/// with a <c>Light</c> / <c>Dark</c> suffix. Controls bind to the suffix-free key
/// with <c>DynamicResource</c>, and this class is the only thing that creates
/// those suffix-free entries: it copies the selected variant into
/// <see cref="Application.Resources"/> so the lookup shadows the merged
/// dictionary and a single toggle restyles the whole shell without rebuilding a
/// visual tree.
///
/// The suffix-free keys used to be declared in the XAML as
/// <c>&lt;StaticResource ResourceKey="…Light" /&gt;</c> aliases, which is tidier
/// but did not survive compilation: the compiled dictionary dropped two keys
/// (ShellGradientDark, SlimScrollBar) and, worse, the ShellGradient alias came
/// back holding the *dark* gradient in a light-themed app even though
/// ShellGradientLight itself resolved correctly. Writing concrete brush
/// instances from code removes that indirection entirely.
/// </summary>
public static class ThemeManager
{
    private const string SourcePrefix = "Light";
    private const string TargetPrefix = "Dark";

    public static bool IsDark { get; private set; }

    public static void Apply(bool dark)
    {
        IsDark = dark;
        var app = Application.Current;
        if (app is null)
        {
            return;
        }

        // Read the variants out of whichever dictionary owns them …
        var source = new Dictionary<string, Brush>();
        foreach (var owner in ThemedDictionaries(app.Resources))
        {
            foreach (var key in owner.Keys)
            {
                if (key is not string name || !name.EndsWith(SourcePrefix, StringComparison.Ordinal))
                {
                    continue;
                }

                var baseKey = name[..^SourcePrefix.Length];
                var chosen = baseKey + (dark ? TargetPrefix : SourcePrefix);
                if (owner.Contains(chosen) is false)
                {
                    // Only mirror keys that actually have both variants.
                    continue;
                }

                if (source.ContainsKey(baseKey))
                {
                    continue;
                }

                if (owner[chosen] is Brush brush)
                {
                    source[baseKey] = brush;
                }
            }
        }

        // … then publish them under the suffix-free key. Writing into
        // Application.Resources (which owns no keys of its own) keeps these
        // entries in front of the merged dictionary for DynamicResource lookups.
        foreach (var (baseKey, brush) in source)
        {
            app.Resources[baseKey] = brush;
        }
    }

    /// <summary>Yields every dictionary below <paramref name="root"/> that owns theme keys.</summary>
    private static IEnumerable<ResourceDictionary> ThemedDictionaries(ResourceDictionary root)
    {
        yield return root;

        foreach (ResourceDictionary merged in root.MergedDictionaries)
        {
            foreach (var nested in ThemedDictionaries(merged))
            {
                yield return nested;
            }
        }
    }
}

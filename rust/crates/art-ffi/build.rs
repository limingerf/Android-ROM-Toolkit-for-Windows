fn main() {
    println!("cargo:rerun-if-changed=src/lib.rs");

    csbindgen::Builder::default()
        .input_extern_file("src/lib.rs")
        .csharp_dll_name("art_core")
        .csharp_namespace("Art.Interop")
        .csharp_class_name("NativeMethods")
        .csharp_use_function_pointer(true)
        .generate_csharp_file("../../../dotnet/Art.Interop/NativeMethods.g.cs")
        .expect("Failed to generate C# P/Invoke bindings via csbindgen");
}

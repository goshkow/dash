# Microsoft WebView2 Loader

This folder contains the unmodified Microsoft x64 redistributable WebView2Loader.dll 1.0.3800.47 from the x64 directory of [webview2-com-sys 0.39.1](https://crates.io/crates/webview2-com-sys/0.39.1). SHA-256 is `86545b66cdb0603bc26b626fb9ad610cb6e71f28d468f5ea66df23b03dda96d5`.

The Windows GNU build includes this loader in DASH so the standalone executable needs no adjacent DLL. It is loaded on demand for the Epic sign-in window. MSVC builds use the static loader. The Edge WebView2 Runtime is provided separately by Windows or Microsoft. See [Microsoft distribution instructions](https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/distribution) and [WebView2 SDK license terms](https://www.nuget.org/packages/Microsoft.Web.WebView2/1.0.3800.47/License).

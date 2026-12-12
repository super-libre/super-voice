// SPDX-License-Identifier: GPL-3.0-only
//! The consent dialog's icon, version resource and manifest on Windows: see
//! `build-support/windows_resource.rs`.
//!
//! The manifest asks for version 6 of the common controls, which is the one
//! with the task dialog the dialog is (`TaskDialogIndirect`; without it the
//! program does not start), and for sharp text on every display's scale.

include!("../build-support/windows_resource.rs");

/// See the module doc.
const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <dependency>
    <dependentAssembly>
      <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0"
        processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
    </dependentAssembly>
  </dependency>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
    </windowsSettings>
  </application>
</assembly>
"#;

fn main() {
    windows_resource("Super Voice consent dialog", Some(MANIFEST));
}

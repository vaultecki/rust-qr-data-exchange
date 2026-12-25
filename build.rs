// Copyright 2025 ecki
// SPDX-License-Identifier: Apache-2.0

//! Gives the Windows programs their icon and version information.

fn main() {
    println!("cargo:rerun-if-changed=packaging/icon.ico");
    #[cfg(windows)]
    winresource::WindowsResource::new()
        .set_icon("packaging/icon.ico")
        .set("ProductName", "QR Data Exchange")
        .compile()
        .expect("the resources of the exe could not be compiled");
}

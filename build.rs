fn main() {
    // This script only declares platform link libraries. Without an explicit
    // dependency Cargo watches the whole package, including generated UniFFI
    // files that the Xcode build copies back into the repository, making every
    // Release build invalidate itself.
    println!("cargo:rerun-if-changed=build.rs");
    // objc 0.2's `msg_send!`/`sel_impl!` expand `cfg(feature = "cargo-clippy")` into
    // this crate (0.2.7 is that line's final release). Declare only that value.
    println!("cargo:rustc-check-cfg=cfg(feature, values(\"cargo-clippy\"))");

    #[cfg(target_os = "macos")]
    {
        println!("cargo:rustc-link-lib=framework=ApplicationServices");
        println!("cargo:rustc-link-lib=framework=SystemConfiguration");
        println!("cargo:rustc-link-lib=framework=IOKit");
        // CoreServices contains the Metadata framework (MDItem*), used by
        // applications::usage to read Spotlight's kMDItemLastUsedDate.
        println!("cargo:rustc-link-lib=framework=CoreServices");
    }
}

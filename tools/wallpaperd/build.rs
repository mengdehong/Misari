fn main() {
    if std::env::var_os("CARGO_FEATURE_UI").is_some() {
        println!(
            "cargo:rustc-link-arg-bin=wallpaperd-ui=-Wl,-rpath,$ORIGIN:$ORIGIN/../lib/wallpaperd"
        );
    }
    if std::env::var_os("CARGO_FEATURE_WEB").is_some() {
        let paths = "$ORIGIN:$ORIGIN/..:$ORIGIN/../lib/wallpaperd/web";
        println!("cargo:rustc-link-arg-bin=wallpaperd=-Wl,-rpath,{paths}");
        println!("cargo:rustc-link-arg-tests=-Wl,-rpath,{paths}");
    }
}

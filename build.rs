fn main() {
    println!("cargo:rerun-if-changed=assets/puerh_star.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/puerh_star.ico");
        if let Err(err) = res.compile() {
            println!("cargo:warning=Could not embed Windows icon resource: {err}");
        }
    }
}
fn main() {
    // The UI only exists on Windows; on other hosts we just build the storage
    // code so its unit tests can run anywhere.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let config = slint_build::CompilerConfiguration::new().with_style("fluent".into());
        slint_build::compile_with_config("ui/app.slint", config).expect("Slint UI compile failed");
    }
}

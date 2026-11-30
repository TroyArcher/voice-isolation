fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico")
            .set("ProductName", "Voice Isolation")
            .set("FileDescription", "Voice Isolation - AI noise removal for your microphone")
            .set("CompanyName", "Troy Archer")
            .set("LegalCopyright", "Copyright (c) 2026 Troy Archer. MIT License.");
        res.compile().expect("embedding icon");
    }
}

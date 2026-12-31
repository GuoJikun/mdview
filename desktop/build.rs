fn main() {
    println!("cargo:rerun-if-changed=../design/icons/export/icon.ico");
    #[cfg(target_os = "windows")]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../design/icons/export/icon.ico");
        res.set("ProductName", "mdview");
        res.set("FileDescription", "mdview");
        res.set("OriginalFilename", "mdview.exe");
        res.set("LegalCopyright", "MIT OR Apache-2.0");
        if let Err(err) = res.compile() {
            panic!("embed Windows resources failed: {err}");
        }
    }
}

fn main() {
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../../assets/d-remote.ico");
        res.set("ProductName", "D-Remote");
        res.set("FileDescription", "D-Remote Desktop & Direct File Sync");
        if let Err(e) = res.compile() {
            println!("cargo:warning=failed to embed Windows icon resource: {}", e);
        }
    }
    println!("cargo:rerun-if-changed=../../assets/d-remote.ico");
}
